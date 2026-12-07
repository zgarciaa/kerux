//! curl's command line: which options take a value, and which ones say
//! nothing about the request.

use super::CurlError;

/// An argument of the command.
pub(super) enum Arg {
    /// An option by its long name (`header`), with its value (empty for a
    /// flag).
    Option(String, String),
    Url(String),
    /// A short option curl does not have.
    Unknown(char),
}

/// The options that take a value (curl 8.23). Every other one is a flag.
const TAKES_VALUE: &str = "abstract-unix-socket alt-svc aws-sigv4 cacert capath cert cert-type \
    ciphers config connect-timeout connect-to continue-at cookie cookie-jar create-file-mode \
    crlfile curves data data-ascii data-binary data-raw data-urlencode delegation dns-interface \
    dns-ipv4-addr dns-ipv6-addr dns-servers doh-url dump-header ech egd-file engine etag-compare \
    etag-save expect100-timeout form form-string ftp-account ftp-alternative-to-user ftp-method \
    ftp-port ftp-ssl-ccc-mode happy-eyeballs-timeout-ms haproxy-clientip header hostpubmd5 \
    hostpubsha256 hsts interface ip-tos ipfs-gateway json keepalive-cnt keepalive-time key \
    key-type knownhosts krb libcurl limit-rate local-port login-options mail-auth mail-from \
    mail-rcpt max-filesize max-redirs max-time netrc-file noproxy oauth2-bearer output \
    output-dir parallel-max parallel-max-host pass pinnedpubkey preproxy proto proto-default \
    proto-redir proxy proxy-cacert proxy-capath proxy-cert proxy-cert-type proxy-ciphers \
    proxy-crlfile proxy-header proxy-key proxy-key-type proxy-pass proxy-pinnedpubkey \
    proxy-service-name proxy-tls13-ciphers proxy-tlsauthtype proxy-tlspassword proxy-tlsuser \
    proxy-user proxy1.0 pubkey quote random-file range rate referer request request-target \
    resolve retry retry-delay retry-max-time sasl-authzid service-name sigalgs socks4 socks4a \
    socks5 socks5-gssapi-service socks5-hostname speed-limit speed-time ssl-sessions stderr \
    telnet-option tftp-blksize time-cond tls-max tls13-ciphers tlsauthtype tlspassword tlsuser \
    trace trace-ascii trace-config unix-socket upload-file upload-flags url url-query user \
    user-agent variable vlan-priority write-out";

/// Options left out without a warning: what curl prints and where, and what
/// Kerux does anyway (follow redirects) or chooses itself (the HTTP
/// version, which Firefox used to write).
const SILENT: &str = "basic cookie-jar create-dirs disable dump-header fail fail-early \
    fail-with-body http1.1 http2 http3 include location no-buffer no-progress-meter \
    no-styled-output output output-dir progress-bar remote-header-name remote-name \
    remote-name-all show-error show-headers silent stderr styled-output trace trace-ascii \
    trace-config trace-ids trace-time verbose write-out";

fn listed(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|n| n == name)
}

pub(super) fn is_silent(name: &str) -> bool {
    listed(SILENT, name)
}

/// The long name of a short option.
fn long_name(short: char) -> Option<&'static str> {
    Some(match short {
        '0' => "http1.0",
        '1' => "tlsv1",
        '2' => "sslv2",
        '3' => "sslv3",
        '4' => "ipv4",
        '6' => "ipv6",
        ':' => "next",
        '#' => "progress-bar",
        'a' => "append",
        'A' => "user-agent",
        'b' => "cookie",
        'B' => "use-ascii",
        'c' => "cookie-jar",
        'C' => "continue-at",
        'd' => "data",
        'D' => "dump-header",
        'e' => "referer",
        'E' => "cert",
        'f' => "fail",
        'F' => "form",
        'g' => "globoff",
        'G' => "get",
        'h' => "help",
        'H' => "header",
        'i' => "show-headers",
        'I' => "head",
        'j' => "junk-session-cookies",
        'J' => "remote-header-name",
        'k' => "insecure",
        'K' => "config",
        'l' => "list-only",
        'L' => "location",
        'm' => "max-time",
        'M' => "manual",
        'n' => "netrc",
        'N' => "no-buffer",
        'o' => "output",
        'O' => "remote-name",
        'p' => "proxytunnel",
        'P' => "ftp-port",
        'q' => "disable",
        'Q' => "quote",
        'r' => "range",
        'R' => "remote-time",
        's' => "silent",
        'S' => "show-error",
        't' => "telnet-option",
        'T' => "upload-file",
        'u' => "user",
        'U' => "proxy-user",
        'v' => "verbose",
        'V' => "version",
        'w' => "write-out",
        'x' => "proxy",
        'X' => "request",
        'y' => "speed-time",
        'Y' => "speed-limit",
        'z' => "time-cond",
        'Z' => "parallel",
        _ => return None,
    })
}

/// Reads the words after `curl`: `--long value`, `--long=value`, `-Xvalue`,
/// `-X value`, `-sSL`.
pub(super) fn parse(words: Vec<String>) -> Result<Vec<Arg>, CurlError> {
    let mut args = Vec::new();
    let mut words = words.into_iter();
    let mut only_urls = false;
    while let Some(word) = words.next() {
        if only_urls || !word.starts_with('-') || word == "-" {
            args.push(Arg::Url(word));
        } else if word == "--" {
            only_urls = true;
        } else if let Some(long) = word.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) if listed(TAKES_VALUE, name) => (name, Some(value.to_owned())),
                _ => (long, None),
            };
            let value = match attached {
                Some(value) => value,
                None if listed(TAKES_VALUE, name) => words
                    .next()
                    .ok_or_else(|| CurlError::MissingValue(word.clone()))?,
                None => String::new(),
            };
            args.push(Arg::Option(name.to_owned(), value));
        } else {
            let mut shorts = word[1..].chars();
            while let Some(short) = shorts.next() {
                let Some(name) = long_name(short) else {
                    args.push(Arg::Unknown(short));
                    continue;
                };
                if !listed(TAKES_VALUE, name) {
                    args.push(Arg::Option(name.to_owned(), String::new()));
                    continue;
                }
                let value = match shorts.as_str() {
                    "" => words
                        .next()
                        .ok_or_else(|| CurlError::MissingValue(format!("-{short}")))?,
                    attached => attached.to_owned(),
                };
                args.push(Arg::Option(name.to_owned(), value));
                break;
            }
        }
    }
    Ok(args)
}
