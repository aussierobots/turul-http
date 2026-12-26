use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::Poll;

use bytes::Bytes;
use futures_io::{AsyncRead, AsyncWrite};
use http::Uri;
use turul_rt_core::net::{Connect, Listener};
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

/// What is known about a connection beyond its bytes and its peer's address. A clone shares it, so that an [`Acceptor`]
/// can hand it over at once and its stream can fill it in later.
///
/// What it says is trusted as authentication, so only this crate fills it in: `tls::TlsListener` does, from a handshake
/// that the application's `rustls` verifier accepted, and that verifier decides what "verified" means. Another
/// [`Acceptor`] gives [`ConnectionInfo::default`], or passes on the one an acceptor it wraps gave for the same
/// connection.
///
/// ```compile_fail
/// turul_http::ConnectionInfo::default().set_peer_certificates(Vec::new());
/// ```
#[derive(Clone, Default, Debug)]
pub struct ConnectionInfo(Option<Arc<Known>>);

/// What a connection's stream tells the server that serves it, and the handlers of its requests.
#[cfg_attr(not(feature = "hyper"), allow(dead_code))]
#[derive(Default, Debug)]
pub(crate) struct Known {
    certificates: OnceLock<Vec<Bytes>>,
    /// Set while a TLS handshake is under way.
    pub(crate) handshaking: AtomicBool,
    pub(crate) writes: Writes,
}

/// What a socket has done with what was written to it. Whoever writes it and whoever reads this are one task.
#[derive(Default, Debug)]
pub(crate) struct Writes {
    blocked: AtomicBool,
    taken: AtomicUsize,
}

#[cfg_attr(not(feature = "hyper"), allow(dead_code))]
impl Writes {
    /// Notes how a write, a flush or a close came out.
    pub(crate) fn saw<T>(&self, outcome: &Poll<io::Result<T>>) {
        match outcome {
            Poll::Pending => self.blocked.store(true, Ordering::Relaxed),
            Poll::Ready(Ok(_)) => {
                self.blocked.store(false, Ordering::Relaxed);
                self.taken.fetch_add(1, Ordering::Relaxed);
            }
            Poll::Ready(Err(_)) => {}
        }
    }

    /// Whether the socket refused the last thing it was given.
    pub(crate) fn blocked(&self) -> bool {
        self.blocked.load(Ordering::Relaxed)
    }

    /// Changes whenever the socket takes something.
    pub(crate) fn taken(&self) -> usize {
        self.taken.load(Ordering::Relaxed)
    }
}

impl ConnectionInfo {
    /// For a connection that may have something to tell. [`ConnectionInfo::default`] is for one that never will, and
    /// costs nothing.
    #[cfg(all(feature = "tls", not(target_arch = "wasm32")))]
    pub(crate) fn new() -> Self {
        Self(Some(Arc::default()))
    }

    /// Records the certificates the peer proved it holds, in DER, its own first. They are set once, and only by what
    /// has verified them.
    #[cfg(all(feature = "tls", not(target_arch = "wasm32")))]
    pub(crate) fn set_peer_certificates(&self, certificates: Vec<Bytes>) {
        if let Some(known) = &self.0 {
            let _ = known.certificates.set(certificates);
        }
    }

    /// The peer's verified certificates, its own first; empty where it gave none.
    pub fn peer_certificates(&self) -> &[Bytes] {
        self.0
            .as_ref()
            .and_then(|known| known.certificates.get())
            .map_or(&[], Vec::as_slice)
    }

    /// What the stream reports, where the acceptor made the connection one that can.
    #[cfg_attr(not(feature = "hyper"), allow(dead_code))]
    pub(crate) fn known(&self) -> Option<&Arc<Known>> {
        self.0.as_ref()
    }
}

/// Accepts connections for a server, with what is known about each. Every [`Listener`] is one that knows nothing more
/// than the peer's address; a listener with more to tell, such as a TLS one, implements this itself.
///
/// It shares method names with [`Listener`], so it is left out of the prelude: only an implementer imports it.
pub trait Acceptor: MaybeSend + MaybeSync + 'static {
    type Io: AsyncRead + AsyncWrite + Unpin + MaybeSend + 'static;

    /// Waits for the next connection.
    fn accept(&self) -> BoxFuture<'_, io::Result<(Self::Io, SocketAddr, ConnectionInfo)>>;

    /// The address listened on.
    fn local_addr(&self) -> io::Result<SocketAddr>;

    /// The runtime its sockets belong to, when they belong to one.
    fn runtime(&self) -> Option<RuntimeHandle> {
        None
    }
}

impl<L: Listener> Acceptor for L {
    type Io = L::Io;

    fn accept(&self) -> BoxFuture<'_, io::Result<(L::Io, SocketAddr, ConnectionInfo)>> {
        let accepting = Listener::accept(self);
        Box::pin(async {
            let (io, peer) = accepting.await?;
            Ok((io, peer, ConnectionInfo::default()))
        })
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Listener::local_addr(self)
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        Listener::runtime(self)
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
