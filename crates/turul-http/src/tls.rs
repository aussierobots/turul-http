//! TLS over any backend's sockets, with `futures-rustls`: [`TlsListener`] for a server and [`TlsConnector`] for a
//! client.
//!
//! The application supplies the `rustls` configuration, and with it the crypto provider, the certificates and what is
//! trusted. Nothing here chooses any of them. The server and client speak HTTP/1.1, so a configuration that offers any
//! other protocol by ALPN is refused.
//!
//! A server that asks clients for certificates, through the configuration's verifier, gives each request the ones its
//! client proved it holds: [`RequestContext::peer_certificates`](crate::RequestContext::peer_certificates).

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, ready};

use bytes::Bytes;
use futures_io::{AsyncRead, AsyncWrite};
use http::Uri;
use turul_rt_core::net::{Connect, Listener};
use turul_rt_core::{BoxFuture, MaybeSend, RuntimeHandle};

pub use futures_rustls::{pki_types, rustls};

use futures_rustls::pki_types::ServerName;
use futures_rustls::rustls::{ClientConfig, ServerConfig};
use futures_rustls::{Accept, client, server};

use crate::io::authority;
use crate::socket::SocketState;
use crate::{Acceptor, ConnectionInfo, Connector};

/// The configuration may offer HTTP/1.1 by ALPN, or nothing: a peer that chose another protocol would be answered in
/// this one.
fn only_http1(protocols: &[Vec<u8>]) -> io::Result<()> {
    if protocols.iter().all(|protocol| protocol == b"http/1.1") {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the TLS configuration offers a protocol other than http/1.1 by ALPN",
        ))
    }
}

/// Accepts connections from `L` and serves TLS on them.
///
/// `accept` returns as soon as the connection is made. The handshake runs when the connection is first read or written,
/// so a peer that is slow at it holds up only itself, and a server's header read timeout bounds it.
pub struct TlsListener<L> {
    inner: L,
    acceptor: futures_rustls::TlsAcceptor,
}

impl<L: Listener> TlsListener<L> {
    pub fn new(inner: L, config: Arc<ServerConfig>) -> io::Result<Self> {
        only_http1(&config.alpn_protocols)?;
        Ok(Self {
            inner,
            acceptor: config.into(),
        })
    }
}

impl<L: Listener> Acceptor for TlsListener<L> {
    type Io = ServerStream<L::Io>;

    fn accept(&self) -> BoxFuture<'_, io::Result<(Self::Io, SocketAddr, ConnectionInfo)>> {
        Box::pin(async {
            let (io, peer) = self.inner.accept().await?;
            let info = ConnectionInfo::new();
            let socket = Arc::clone(&info.known().expect("made to report").socket);
            socket.handshaking.store(true, Ordering::Relaxed);
            let io = Watched { io, socket };
            let stream = ServerStream {
                state: State::Handshaking(Box::new(self.acceptor.accept(io))),
                info: info.clone(),
            };
            Ok((stream, peer, info))
        })
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.inner.runtime()
    }
}

/// The server's end of a TLS connection. Until the handshake is done, reading and writing wait on it through one waker,
/// so both are polled from one task.
pub struct ServerStream<Io> {
    state: State<Io>,
    info: ConnectionInfo,
}

enum State<Io> {
    Handshaking(Box<Accept<Watched<Io>>>),
    Open(Box<server::TlsStream<Watched<Io>>>),
    Failed,
}

impl<Io: AsyncRead + AsyncWrite + Unpin> ServerStream<Io> {
    fn poll_open(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<&mut server::TlsStream<Watched<Io>>>> {
        if let State::Handshaking(handshake) = &mut self.state {
            let done = ready!(Pin::new(handshake).poll(cx));
            if let Some(known) = self.info.known() {
                known.socket.handshaking.store(false, Ordering::Relaxed);
            }
            match done {
                Ok(stream) => {
                    // The handshake has verified them.
                    if let Some(certificates) = stream.get_ref().1.peer_certificates() {
                        self.info.set_peer_certificates(
                            certificates
                                .iter()
                                .map(|der| Bytes::copy_from_slice(der))
                                .collect(),
                        );
                    }
                    self.state = State::Open(Box::new(stream));
                }
                Err(error) => {
                    self.state = State::Failed;
                    return Poll::Ready(Err(error));
                }
            }
        }
        match &mut self.state {
            State::Open(stream) => Poll::Ready(Ok(stream)),
            _ => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the TLS handshake failed",
            ))),
        }
    }
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncRead for ServerStream<Io> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let stream = ready!(self.get_mut().poll_open(cx))?;
        Pin::new(stream).poll_read(cx, buf)
    }
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ServerStream<Io> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let stream = ready!(self.get_mut().poll_open(cx))?;
        Pin::new(stream).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let stream = ready!(self.get_mut().poll_open(cx))?;
        Pin::new(stream).poll_flush(cx)
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // A connection closed before its handshake is done has nothing to say: dropping it closes the socket.
        match &mut self.get_mut().state {
            State::Open(stream) => Pin::new(stream).poll_close(cx),
            _ => Poll::Ready(Ok(())),
        }
    }
}

/// The socket beneath TLS, which reports what becomes of writes. Above TLS they cannot be told: it takes what it is
/// given into a buffer of its own.
struct Watched<Io> {
    io: Io,
    socket: Arc<SocketState>,
}

impl<Io: AsyncRead + Unpin> AsyncRead for Watched<Io> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<Io: AsyncWrite + Unpin> AsyncWrite for Watched<Io> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let outcome = Pin::new(&mut self.io).poll_write(cx, buf);
        self.socket.saw(&outcome);
        outcome
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let outcome = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.socket.saw(&outcome);
        outcome
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let outcome = Pin::new(&mut self.io).poll_flush(cx);
        self.socket.saw(&outcome);
        outcome
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let outcome = Pin::new(&mut self.io).poll_close(cx);
        self.socket.saw(&outcome);
        outcome
    }
}

/// Connects with `C`: with TLS for an `https` address, and without for an `http` one.
pub struct TlsConnector<C> {
    inner: C,
    connector: futures_rustls::TlsConnector,
}

impl<C: Connect> TlsConnector<C> {
    pub fn new(inner: C, config: Arc<ClientConfig>) -> io::Result<Self> {
        only_http1(&config.alpn_protocols)?;
        Ok(Self {
            inner,
            connector: config.into(),
        })
    }
}

impl<C: Connect> Connector for TlsConnector<C>
where
    client::TlsStream<C::Io>: MaybeSend,
{
    type Io = ClientStream<C::Io>;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, io::Result<Self::Io>> {
        let invalid = |why| io::Error::new(io::ErrorKind::InvalidInput, why);
        let secure = uri.scheme_str() == Some("https");
        let Some((host, port)) = authority(uri) else {
            return Box::pin(async move { Err(invalid("uri has no host")) });
        };
        // The name the server's certificate must be for.
        let name = secure.then(|| ServerName::try_from(host.to_owned()));
        let connecting = self.inner.connect(host, port);
        let connector = self.connector.clone();
        Box::pin(async move {
            let Some(name) = name else {
                return Ok(ClientStream(Either::Plain(connecting.await?)));
            };
            let name =
                name.map_err(|_| invalid("the host is not a name a certificate can be for"))?;
            let stream = connector.connect(name, connecting.await?).await?;
            Ok(ClientStream(Either::Tls(Box::new(stream))))
        })
    }

    fn supports(&self, scheme: &str) -> bool {
        matches!(scheme, "http" | "https")
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.inner.runtime()
    }
}

/// The client's end of a connection a [`TlsConnector`] made.
pub struct ClientStream<Io>(Either<Io>);

enum Either<Io> {
    Plain(Io),
    Tls(Box<client::TlsStream<Io>>),
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncRead for ClientStream<Io> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().0 {
            Either::Plain(io) => Pin::new(io).poll_read(cx, buf),
            Either::Tls(io) => Pin::new(io).poll_read(cx, buf),
        }
    }
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ClientStream<Io> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().0 {
            Either::Plain(io) => Pin::new(io).poll_write(cx, buf),
            Either::Tls(io) => Pin::new(io).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            Either::Plain(io) => Pin::new(io).poll_flush(cx),
            Either::Tls(io) => Pin::new(io).poll_flush(cx),
        }
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            Either::Plain(io) => Pin::new(io).poll_close(cx),
            Either::Tls(io) => Pin::new(io).poll_close(cx),
        }
    }
}
