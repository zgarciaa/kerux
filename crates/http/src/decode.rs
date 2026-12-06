//! Response bodies decoded from their `Content-Encoding` while they arrive:
//! the wire size is counted before decoding, and the body cap applies to
//! the decoded bytes, so a small compressed body that inflates to gigabytes
//! stops at the cap instead of filling memory.
//!
//! `gzip` (and `x-gzip`), `deflate` and `br` are decoded, in any stack
//! (`Content-Encoding: gzip, br` is decoded `br` first). `deflate` is zlib
//! (RFC 1950) or, as some servers send it, raw deflate (RFC 1951): the first
//! two bytes tell which, as browsers do. A body with any other coding is
//! kept as received.

use std::io::{self, Write};

use brotli_decompressor::DecompressorWriter;
use flate2::write::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use reqwest::header::{CONTENT_ENCODING, HeaderMap};

/// A content coding the client decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coding {
    Gzip,
    Deflate,
    Br,
}

impl Coding {
    fn name(self) -> &'static str {
        match self {
            Coding::Gzip => "gzip",
            Coding::Deflate => "deflate",
            Coding::Br => "br",
        }
    }
}

/// The value the client sends as `Accept-Encoding` when the request sets
/// none.
pub(crate) const ACCEPT_ENCODING: &str = "gzip, deflate, br";

/// How a response's body is encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// In the order they were applied; empty for no coding (or `identity`).
    Decoded(Vec<Coding>),
    /// A coding the client does not decode: the whole `Content-Encoding`,
    /// and the body is kept as received.
    Unsupported(String),
}

/// The codings of `headers`' `Content-Encoding` (every such header, in
/// order).
pub(crate) fn encoding(headers: &HeaderMap) -> Encoding {
    let mut codings = Vec::new();
    let mut names = Vec::new();
    let mut unsupported = false;
    for value in headers.get_all(CONTENT_ENCODING) {
        let value = String::from_utf8_lossy(value.as_bytes());
        for name in value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            names.push(name.to_owned());
            match name.to_ascii_lowercase().as_str() {
                "gzip" | "x-gzip" => codings.push(Coding::Gzip),
                "deflate" => codings.push(Coding::Deflate),
                "br" => codings.push(Coding::Br),
                "identity" => {}
                _ => unsupported = true,
            }
        }
    }
    if unsupported {
        Encoding::Unsupported(names.join(", "))
    } else {
        Encoding::Decoded(codings)
    }
}

/// Where the decoded body goes: at most `cap` bytes. A write past the cap
/// keeps what fits, sets `truncated` and fails with [`Full`], which stops
/// the decoders above it.
#[derive(Debug)]
pub(crate) struct Capped {
    pub(crate) body: Vec<u8>,
    cap: usize,
    pub(crate) truncated: bool,
}

impl Capped {
    /// `expected` reserves room up front (the response's
    /// `Content-Length`), up to the cap.
    pub(crate) fn new(cap: usize, expected: usize) -> Self {
        Capped {
            body: Vec::with_capacity(expected.min(cap)),
            cap,
            truncated: false,
        }
    }
}

impl Write for Capped {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let room = self.cap - self.body.len();
        if buf.len() > room {
            self.body.extend_from_slice(&buf[..room]);
            self.truncated = true;
            return Err(io::Error::other(Full));
        }
        self.body.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The error a [`Capped`] write fails with at the cap.
#[derive(Debug)]
struct Full;

impl std::fmt::Display for Full {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the body cap is reached")
    }
}

impl std::error::Error for Full {}

/// Why decoding stopped early.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The cap is reached: the body is complete as far as it is kept.
    Full,
    /// The body is not valid in `coding`.
    Corrupt {
        coding: &'static str,
        reason: String,
    },
}

/// Feeds the body, as received, through its decoders into a [`Capped`].
pub(crate) struct Decoder<'a> {
    head: Box<dyn Stage + 'a>,
    /// The outermost coding (the first to decode), for errors.
    outer: Option<Coding>,
    /// Bytes written so far: an empty body (`HEAD`, `204`) is not decoded.
    written: bool,
}

impl<'a> Decoder<'a> {
    /// Decodes `codings` (in the order they were applied) into `sink`.
    pub(crate) fn new(codings: &[Coding], sink: &'a mut Capped) -> Self {
        let mut head: Box<dyn Stage + 'a> = Box::new(sink);
        for &coding in codings {
            head = match coding {
                Coding::Gzip => Box::new(Gz(MultiGzDecoder::new(head))),
                Coding::Deflate => Box::new(Deflate::Undecided {
                    first: Vec::new(),
                    next: head,
                }),
                Coding::Br => Box::new(Br(DecompressorWriter::new(head, 32 * 1024))),
            };
        }
        Decoder {
            head,
            outer: codings.last().copied(),
            written: false,
        }
    }

    /// Decodes the next bytes of the body. Bytes after the end of a
    /// complete stream are ignored.
    pub(crate) fn write(&mut self, mut chunk: &[u8]) -> Result<(), Stop> {
        self.written |= !chunk.is_empty();
        while !chunk.is_empty() {
            match self.head.write(chunk) {
                Ok(0) => return Ok(()),
                Ok(n) => chunk = &chunk[n..],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(self.stop(err)),
            }
        }
        Ok(())
    }

    /// Ends the body: flushes what the decoders hold and checks that their
    /// streams are complete (as far as the format says: a gzip or br stream
    /// cut short is an error).
    pub(crate) fn finish(self) -> Result<(), Stop> {
        if !self.written {
            return Ok(());
        }
        let outer = self.outer;
        self.head.finish().map_err(|err| stop(outer, err))
    }

    fn stop(&self, err: io::Error) -> Stop {
        stop(self.outer, err)
    }
}

fn stop(outer: Option<Coding>, err: io::Error) -> Stop {
    if err.get_ref().is_some_and(|inner| inner.is::<Full>()) {
        return Stop::Full;
    }
    Stop::Corrupt {
        coding: outer.map_or("identity", Coding::name),
        reason: err.to_string(),
    }
}

/// One decoder of the chain, writing into the next; the last is the
/// [`Capped`].
trait Stage: Write + Send {
    /// Flushes what it holds into the next stage, checks that its stream
    /// is complete, and finishes the next stage.
    fn finish(self: Box<Self>) -> io::Result<()>;
}

impl Stage for &mut Capped {
    fn finish(self: Box<Self>) -> io::Result<()> {
        Ok(())
    }
}

/// Forwards `Write` to the decoder it wraps.
macro_rules! forward_write {
    ($wrapper:ident) => {
        impl Write for $wrapper<'_> {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
    };
}

struct Gz<'a>(MultiGzDecoder<Box<dyn Stage + 'a>>);
forward_write!(Gz);

impl Stage for Gz<'_> {
    fn finish(self: Box<Self>) -> io::Result<()> {
        self.0.finish()?.finish()
    }
}

struct Br<'a>(DecompressorWriter<Box<dyn Stage + 'a>>);
forward_write!(Br);

impl Stage for Br<'_> {
    fn finish(self: Box<Self>) -> io::Result<()> {
        let mut decoder = self.0;
        decoder.close()?;
        match decoder.into_inner() {
            Ok(next) => next.finish(),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the br stream is incomplete",
            )),
        }
    }
}

/// `deflate`: zlib or raw, decided by the first two bytes.
enum Deflate<'a> {
    Undecided {
        first: Vec<u8>,
        next: Box<dyn Stage + 'a>,
    },
    Zlib(ZlibDecoder<Box<dyn Stage + 'a>>),
    Raw(DeflateDecoder<Box<dyn Stage + 'a>>),
    /// Only while switching from `Undecided`.
    Gone,
}

impl Deflate<'_> {
    /// Picks the decoder for `first` (two bytes, or fewer at the end) and
    /// gives it those bytes.
    fn decide(&mut self) -> io::Result<()> {
        let Deflate::Undecided { first, next } = std::mem::replace(self, Deflate::Gone) else {
            unreachable!("decided twice")
        };
        // RFC 1950: CM = 8 and the header is a multiple of 31.
        let zlib = matches!(first.as_slice(), [cmf, flg, ..]
            if cmf & 0x0F == 8 && (u16::from(*cmf) << 8 | u16::from(*flg)) % 31 == 0);
        *self = if zlib {
            Deflate::Zlib(ZlibDecoder::new(next))
        } else {
            Deflate::Raw(DeflateDecoder::new(next))
        };
        self.write_all(&first)
    }
}

impl Write for Deflate<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Deflate::Undecided { first, .. } => {
                let take = buf.len().min(2 - first.len());
                first.extend_from_slice(&buf[..take]);
                if first.len() == 2 {
                    self.decide()?;
                }
                Ok(take)
            }
            Deflate::Zlib(decoder) => decoder.write(buf),
            Deflate::Raw(decoder) => decoder.write(buf),
            Deflate::Gone => unreachable!("a failed switch is not written to"),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Deflate::Zlib(decoder) => decoder.flush(),
            Deflate::Raw(decoder) => decoder.flush(),
            Deflate::Undecided { .. } | Deflate::Gone => Ok(()),
        }
    }
}

impl Stage for Deflate<'_> {
    fn finish(mut self: Box<Self>) -> io::Result<()> {
        if matches!(*self, Deflate::Undecided { .. }) {
            self.decide()?;
        }
        match *self {
            Deflate::Zlib(decoder) => decoder.finish()?.finish(),
            Deflate::Raw(decoder) => decoder.finish()?.finish(),
            Deflate::Undecided { .. } | Deflate::Gone => unreachable!("decided above"),
        }
    }
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
    use reqwest::header::HeaderValue;

    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn raw_deflate(data: &[u8]) -> Vec<u8> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    /// `/json/65536` of bench-server, compressed by the reference encoder
    /// (`brotli -q 11`, 1.1.0).
    const JSON_BR: &[u8] = include_bytes!("../tests/fixtures/json-65536.br");

    fn json() -> Vec<u8> {
        xtask::server::json_body(65536)
    }

    /// Decodes `wire` fed `piece` bytes at a time.
    fn decode(
        codings: &[Coding],
        wire: &[u8],
        piece: usize,
        cap: usize,
    ) -> (Capped, Result<(), Stop>) {
        let mut sink = Capped::new(cap, 0);
        let outcome = {
            let mut decoder = Decoder::new(codings, &mut sink);
            let mut outcome = Ok(());
            for chunk in wire.chunks(piece) {
                outcome = decoder.write(chunk);
                if outcome.is_err() {
                    break;
                }
            }
            match outcome {
                Ok(()) => decoder.finish(),
                stop => stop,
            }
        };
        (sink, outcome)
    }

    fn text() -> Vec<u8> {
        (0..20_000u32)
            .flat_map(|i| format!("line {i}: {}\n", i * 7919 % 10007).into_bytes())
            .collect()
    }

    #[test]
    fn reads_content_encoding() {
        let mut headers = HeaderMap::new();
        assert_eq!(encoding(&headers), Encoding::Decoded(vec![]));
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("gzip, identity"));
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("BR"));
        assert_eq!(
            encoding(&headers),
            Encoding::Decoded(vec![Coding::Gzip, Coding::Br])
        );
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("zstd"));
        assert_eq!(
            encoding(&headers),
            Encoding::Unsupported("gzip, identity, BR, zstd".into())
        );
    }

    #[test]
    fn decodes_each_coding_in_any_pieces() {
        let text = text();
        for (coding, wire) in [
            (Coding::Gzip, gzip(&text)),
            (Coding::Deflate, zlib(&text)),
            (Coding::Deflate, raw_deflate(&text)),
        ] {
            for piece in [1, 2, 7, 4096, wire.len()] {
                let (sink, outcome) = decode(&[coding], &wire, piece, usize::MAX);
                assert_eq!(outcome, Ok(()), "{coding:?} in pieces of {piece}");
                assert!(sink.body == text, "{coding:?} in pieces of {piece}");
                assert!(!sink.truncated);
            }
        }
        for piece in [1, 5, 4096, JSON_BR.len()] {
            let (sink, outcome) = decode(&[Coding::Br], JSON_BR, piece, usize::MAX);
            assert_eq!(outcome, Ok(()), "br in pieces of {piece}");
            assert!(sink.body == json(), "br in pieces of {piece}");
        }
    }

    #[test]
    fn stacked_codings_decode_last_first() {
        let text = text();
        let wire = zlib(&gzip(&text));
        let (sink, outcome) = decode(&[Coding::Gzip, Coding::Deflate], &wire, 1000, usize::MAX);
        assert_eq!(outcome, Ok(()));
        assert!(sink.body == text);
        let wire = gzip(JSON_BR);
        let (sink, outcome) = decode(&[Coding::Br, Coding::Gzip], &wire, 300, usize::MAX);
        assert_eq!(outcome, Ok(()));
        assert!(sink.body == json());
    }

    #[test]
    fn concatenated_gzip_members_are_one_body() {
        let mut wire = gzip(b"first ");
        wire.extend(gzip(b"second"));
        let (sink, outcome) = decode(&[Coding::Gzip], &wire, 4, usize::MAX);
        assert_eq!(outcome, Ok(()));
        assert_eq!(sink.body, b"first second");
    }

    #[test]
    fn the_cap_applies_to_decoded_bytes() {
        // 64 MiB of zeros is about 64 KiB of gzip.
        let zeros = vec![0u8; 64 << 20];
        let wire = gzip(&zeros);
        assert!(wire.len() < 1 << 20, "{}", wire.len());
        let (sink, outcome) = decode(&[Coding::Gzip], &wire, 16 * 1024, 1000);
        assert_eq!(outcome, Err(Stop::Full));
        assert!(sink.truncated);
        assert_eq!(sink.body, vec![0u8; 1000]);
        // Plain bodies too.
        let (sink, outcome) = decode(&[], b"0123456789", 4, 6);
        assert_eq!(outcome, Err(Stop::Full));
        assert_eq!(sink.body, b"012345");
        // At the cap exactly is not truncated.
        let (sink, outcome) = decode(&[], b"012345", 4, 6);
        assert_eq!(outcome, Ok(()));
        assert!(!sink.truncated);
    }

    #[test]
    fn corrupt_and_cut_bodies_fail() {
        let (_, outcome) = decode(&[Coding::Gzip], b"this is not gzip", 100, usize::MAX);
        assert!(
            matches!(outcome, Err(Stop::Corrupt { coding: "gzip", .. })),
            "{outcome:?}"
        );
        let wire = gzip(&text());
        let (_, outcome) = decode(&[Coding::Gzip], &wire[..wire.len() - 4], 100, usize::MAX);
        assert!(matches!(outcome, Err(Stop::Corrupt { .. })), "{outcome:?}");
        let (_, outcome) = decode(
            &[Coding::Br],
            &JSON_BR[..JSON_BR.len() / 2],
            100,
            usize::MAX,
        );
        assert!(
            matches!(outcome, Err(Stop::Corrupt { coding: "br", .. })),
            "{outcome:?}"
        );
    }

    #[test]
    fn an_empty_body_is_not_decoded() {
        for coding in [Coding::Gzip, Coding::Deflate, Coding::Br] {
            let (sink, outcome) = decode(&[coding], b"", 1, usize::MAX);
            assert_eq!(outcome, Ok(()), "{coding:?}");
            assert!(sink.body.is_empty());
        }
    }
}
