use std::io;

use futures_io::{AsyncRead, AsyncWrite};
use http::Uri;
use turul_rt_core::net::Connect;
use turul_rt_core::{BoxFuture, MaybeSend, MaybeSync, RuntimeHandle};

/// Opens a connection to the authority of `uri`. It sees the scheme, so one client can serve plain and TLS
/// connections through one connector.
pub trait Connector: MaybeSend + MaybeSync + 'static {
    type Io: AsyncRead + AsyncWrite + Unpin + MaybeSend + 'static;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, io::Result<Self::Io>>;

    /// Whether it connects for `scheme`. A client refuses a request for one it does not, so that an `https` request is
    /// never sent in the clear by a connector that does not look.
    fn supports(&self, scheme: &str) -> bool {
        scheme == "http"
    }

    /// The runtime its sockets belong to, when they belong to one. A client takes it as its own, and refuses another.
    fn runtime(&self) -> Option<RuntimeHandle> {
        None
    }
}

/// The host and port `uri` names, with its scheme's port when it names none, 443 for `https` and 80 otherwise; the brackets around an IPv6 host are not part of it.
pub(crate) fn authority(uri: &Uri) -> Option<(&str, u16)> {
    let host = uri.host()?.trim_start_matches('[').trim_end_matches(']');
    let default = if uri.scheme_str() == Some("https") {
        443
    } else {
        80
    };
    Some((host, uri.port_u16().unwrap_or(default)))
}

/// Plain TCP over anything that connects: the host and port of a URI, port 80 when it has none.
#[derive(Debug, Clone, Copy, Default)]
pub struct TcpConnector<C>(C);

impl<C> TcpConnector<C> {
    pub fn new(connect: C) -> Self {
        Self(connect)
    }
}

impl<C: Connect> Connector for TcpConnector<C> {
    type Io = C::Io;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, io::Result<C::Io>> {
        match authority(uri) {
            Some((host, port)) => self.0.connect(host, port),
            None => Box::pin(async {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "uri has no host",
                ))
            }),
        }
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.0.runtime()
    }
}

/// The runtime to run on: the one asked for and the one the sockets belong to, which must agree where both are known.
#[cfg(feature = "hyper")]
pub(crate) fn runtime_for(
    asked: Option<RuntimeHandle>,
    sockets: Option<RuntimeHandle>,
) -> io::Result<RuntimeHandle> {
    let invalid = |why| io::Error::new(io::ErrorKind::InvalidInput, why);
    match (asked, sockets) {
        (Some(asked), Some(sockets)) if asked != sockets => Err(invalid(
            "the sockets belong to another runtime than the one asked for",
        )),
        (Some(runtime), _) | (None, Some(runtime)) => Ok(runtime),
        (None, None) => Err(invalid(
            "name the runtime: the sockets do not say which they belong to",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_names_its_host_and_port_with_80_by_default_and_no_brackets() {
        let of = |uri: &str| {
            let uri: Uri = uri.parse().expect("a uri");
            authority(&uri).map(|(host, port)| (host.to_owned(), port))
        };
        assert_eq!(
            of("http://example.test/a"),
            Some(("example.test".into(), 80))
        );
        assert_eq!(
            of("http://example.test:81/"),
            Some(("example.test".into(), 81))
        );
        assert_eq!(of("http://[::1]:8080/"), Some(("::1".into(), 8080)));
        assert_eq!(of("http://[::1]/"), Some(("::1".into(), 80)));
        assert_eq!(
            of("https://example.test/"),
            Some(("example.test".into(), 443))
        );
        assert_eq!(of("/only/a/path"), None);
    }
}
