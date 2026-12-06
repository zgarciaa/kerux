//! Request bodies on the wire. `core` encodes a body into chunks of bytes
//! and files ([`RequestBody`]); here the files are checked before the
//! request goes out (a missing one fails it with
//! [`HttpErrorKind::BodyFile`], naming it) and read while it is sent, a block
//! at a time, so a large file is streamed rather than held. The body's
//! length is known from the files' sizes, so it is sent with a
//! `Content-Length`.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::Bytes;
use http_body::{Frame, SizeHint};
use kerux_core::{BodyChunk, HttpErrorKind, RequestBody};
use tokio::io::{AsyncRead, ReadBuf};

/// The most of a file read at a time.
const BLOCK: usize = 256 * 1024;

/// A body whose files exist: what each request of an exchange (the first
/// one and a `307`/`308` redirect) sends, opened again each time.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pieces: Vec<Planned>,
    len: u64,
}

#[derive(Clone, Debug)]
enum Planned {
    /// Shared: sending it again does not copy it.
    Bytes(Bytes),
    File {
        path: PathBuf,
        len: u64,
    },
}

impl Plan {
    /// The body's pieces, with each file's size; `None` for no body.
    pub(crate) async fn check(body: RequestBody) -> Result<Option<Plan>, HttpErrorKind> {
        if body.is_none() {
            return Ok(None);
        }
        let mut pieces = Vec::with_capacity(body.chunks().len());
        let mut len = 0u64;
        for chunk in body.into_chunks() {
            let piece = match chunk {
                BodyChunk::Bytes(bytes) => Planned::Bytes(Bytes::from(bytes)),
                BodyChunk::File(path) => {
                    let metadata = tokio::fs::metadata(&path)
                        .await
                        .map_err(|err| file_error(&path, &err))?;
                    if !metadata.is_file() {
                        return Err(HttpErrorKind::BodyFile {
                            path,
                            reason: "it is not a file".into(),
                        });
                    }
                    Planned::File {
                        path,
                        len: metadata.len(),
                    }
                }
            };
            len += match &piece {
                Planned::Bytes(bytes) => bytes.len() as u64,
                Planned::File { len, .. } => *len,
            };
            pieces.push(piece);
        }
        Ok(Some(Plan { pieces, len }))
    }

    /// The body's length in bytes.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// The body to send: shared bytes when it has no file, otherwise a
    /// stream that opens its files now and reads them as it goes.
    pub(crate) async fn open(&self) -> Result<reqwest::Body, HttpErrorKind> {
        if let [Planned::Bytes(bytes)] = self.pieces.as_slice() {
            return Ok(reqwest::Body::from(bytes.clone()));
        }
        let mut pieces = VecDeque::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            pieces.push_back(match piece {
                Planned::Bytes(bytes) => Piece::Bytes(bytes.clone()),
                Planned::File { path, len } => Piece::File {
                    file: tokio::fs::File::open(path)
                        .await
                        .map_err(|err| file_error(path, &err))?,
                    path: path.clone(),
                    left: *len,
                },
            });
        }
        Ok(reqwest::Body::wrap(Stream {
            pieces,
            remaining: self.len,
            buf: Vec::new(),
        }))
    }
}

fn file_error(path: &Path, err: &io::Error) -> HttpErrorKind {
    let reason = match err.kind() {
        io::ErrorKind::NotFound => "the file does not exist".to_owned(),
        _ => err.to_string(),
    };
    HttpErrorKind::BodyFile {
        path: path.to_owned(),
        reason,
    }
}

/// A body being sent: bytes as they are, files a block at a time.
struct Stream {
    pieces: VecDeque<Piece>,
    /// Bytes not sent yet: the exact size hint.
    remaining: u64,
    /// Where a file block is read; allocated on the first read.
    buf: Vec<u8>,
}

enum Piece {
    Bytes(Bytes),
    File {
        file: tokio::fs::File,
        path: PathBuf,
        /// Bytes of the file not read yet. Reading stops there, so a file
        /// that grew since it was checked still matches `Content-Length`.
        left: u64,
    },
}

impl http_body::Body for Stream {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = self.get_mut();
        loop {
            let Some(piece) = this.pieces.front_mut() else {
                return Poll::Ready(None);
            };
            match piece {
                Piece::Bytes(bytes) => {
                    let bytes = std::mem::take(bytes);
                    this.pieces.pop_front();
                    if bytes.is_empty() {
                        continue;
                    }
                    this.remaining -= bytes.len() as u64;
                    return Poll::Ready(Some(Ok(Frame::data(bytes))));
                }
                Piece::File { file, path, left } => {
                    if *left == 0 {
                        this.pieces.pop_front();
                        continue;
                    }
                    let want = usize::try_from(*left).unwrap_or(usize::MAX).min(BLOCK);
                    if this.buf.len() < want {
                        this.buf.resize(want, 0);
                    }
                    let mut read = ReadBuf::new(&mut this.buf[..want]);
                    if let Err(err) = ready!(Pin::new(file).poll_read(cx, &mut read)) {
                        let message = format!("cannot read body file `{}`: {err}", path.display());
                        return Poll::Ready(Some(Err(io::Error::new(err.kind(), message))));
                    }
                    let block = read.filled();
                    if block.is_empty() {
                        let message = format!(
                            "body file `{}` ended {left} bytes early: it changed while it \
                             was sent",
                            path.display()
                        );
                        return Poll::Ready(Some(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            message,
                        ))));
                    }
                    let n = block.len() as u64;
                    let block = Bytes::copy_from_slice(block);
                    *left -= n;
                    this.remaining -= n;
                    return Poll::Ready(Some(Ok(Frame::data(block))));
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}
