//! Host names resolved by the system (`getaddrinfo` on tokio's blocking
//! pool, as reqwest's default resolver does), behind an error type of our
//! own: a failed lookup reaches the request's error as
//! [`HttpErrorKind::Dns`](kerux_core::HttpErrorKind::Dns) instead of a
//! connect error, whatever the words of the OS message.

use std::fmt;
use std::net::SocketAddr;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Resolves with the system's resolver.
pub(crate) struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            // Port 0: the connector sets the URL's port on each address.
            let found = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map(|addrs| addrs.collect::<Vec<SocketAddr>>());
            match found {
                Ok(addrs) => {
                    if addrs.is_empty() {
                        return Err(LookupFailed {
                            host,
                            reason: "no address found".into(),
                        }
                        .into());
                    }
                    Ok(Box::new(addrs.into_iter()) as Addrs)
                }
                Err(err) => Err(LookupFailed {
                    host,
                    reason: err.to_string(),
                }
                .into()),
            }
        })
    }
}

/// A host name that did not resolve.
#[derive(Debug)]
pub(crate) struct LookupFailed {
    pub(crate) host: String,
    pub(crate) reason: String,
}

impl fmt::Display for LookupFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot resolve host `{}`: {}", self.host, self.reason)
    }
}

impl std::error::Error for LookupFailed {}
