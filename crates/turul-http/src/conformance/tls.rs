//! The checks' transport with TLS at both ends. The checks ask for `http` addresses and for raw connections, so the
//! client's connector uses TLS whatever the scheme, and a raw connection handshakes when first used, as the server
//! does: one the server drops is then seen where the checks look, at the first read or write.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use futures_io::{AsyncRead, AsyncWrite};
use futures_rustls::pki_types::ServerName;
use futures_rustls::rustls;
use futures_rustls::{Connect as Connecting, client};
use http::Uri;
use turul_rt_core::net::Connect;
use turul_rt_core::{BoxFuture, MaybeSend, RuntimeHandle};

use super::{RawIo, Transport};
use crate::hyper::{Client, ClientConfig, Config, Server};
use crate::tls::{TlsConnector, TlsListener};
use crate::{Connector, Handler, HttpClient, Listener};

/// [`SocketTransport`](super::SocketTransport) over TLS. The server's certificate is for the loopback address the
/// server listens on, and the client trusts it.
pub struct TlsSocketTransport<C, B> {
    runtime: RuntimeHandle,
    connect: C,
    bind: B,
    server: Arc<rustls::ServerConfig>,
    client: Arc<rustls::ClientConfig>,
}

impl<C, B, L> TlsSocketTransport<C, B>
where
    C: Connect + Clone,
    B: Fn() -> BoxFuture<'static, io::Result<L>> + Send + Sync,
    L: Listener,
{
    pub fn new(
        runtime: RuntimeHandle,
        connect: C,
        bind: B,
        server: Arc<rustls::ServerConfig>,
        client: Arc<rustls::ClientConfig>,
    ) -> Self {
        Self {
            runtime,
            connect,
            bind,
            server,
            client,
        }
    }
}

/// Uses TLS for an `http` address too.
struct AlwaysTls<C>(TlsConnector<C>);

impl<C: Connect> Connector for AlwaysTls<C>
where
    client::TlsStream<C::Io>: MaybeSend,
{
    type Io = <TlsConnector<C> as Connector>::Io;

    fn connect(&self, uri: &Uri) -> BoxFuture<'static, io::Result<Self::Io>> {
        let mut parts = uri.clone().into_parts();
        parts.scheme = Some(http::uri::Scheme::HTTPS);
        self.0
            .connect(&Uri::from_parts(parts).expect("an absolute uri"))
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.0.runtime()
    }
}

impl<C, B, L> Transport for TlsSocketTransport<C, B>
where
    C: Connect + Clone,
    B: Fn() -> BoxFuture<'static, io::Result<L>> + Send + Sync,
    L: Listener,
    client::TlsStream<C::Io>: Send,
{
    fn runtime(&self) -> RuntimeHandle {
        self.runtime.clone()
    }

    fn serve(
        &self,
        handler: Arc<dyn Handler>,
        config: Config,
    ) -> BoxFuture<'_, io::Result<Server>> {
        Box::pin(async move {
            let listener = TlsListener::new((self.bind)().await?, Arc::clone(&self.server))?;
            Server::builder()
                .listener(listener)
                .handler(handler)
                .config(config)
                .runtime(&self.runtime)
                .build()
        })
    }

    fn client(&self, config: ClientConfig) -> Arc<dyn HttpClient> {
        let connector = TlsConnector::new(self.connect.clone(), Arc::clone(&self.client))
            .expect("the configuration offers http/1.1 or nothing");
        Arc::new(
            Client::builder()
                .connector(AlwaysTls(connector))
                .runtime(&self.runtime)
                .config(config)
                .build()
                .expect("the runtime is named"),
        )
    }

    fn connect(&self, addr: SocketAddr) -> BoxFuture<'static, io::Result<Box<dyn RawIo>>> {
        let connecting = self.connect.connect(&addr.ip().to_string(), addr.port());
        let connector = futures_rustls::TlsConnector::from(Arc::clone(&self.client));
        Box::pin(async move {
            let name = ServerName::from(addr.ip());
            let handshake = connector.connect(name, connecting.await?);
            Ok(Box::new(Raw::Handshaking(Box::new(handshake))) as Box<dyn RawIo>)
        })
    }
}

/// A raw client connection, which handshakes when first read or written.
enum Raw<Io> {
    Handshaking(Box<Connecting<Io>>),
    Open(Box<client::TlsStream<Io>>),
    Failed,
}

impl<Io: AsyncRead + AsyncWrite + Unpin> Raw<Io> {
    fn poll_open(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<&mut client::TlsStream<Io>>> {
        if let Raw::Handshaking(handshake) = self {
            match ready!(Pin::new(handshake).poll(cx)) {
                Ok(stream) => *self = Raw::Open(Box::new(stream)),
                Err(error) => {
                    *self = Raw::Failed;
                    return Poll::Ready(Err(error));
                }
            }
        }
        match self {
            Raw::Open(stream) => Poll::Ready(Ok(stream)),
            _ => Poll::Ready(Err(io::ErrorKind::NotConnected.into())),
        }
    }
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncRead for Raw<Io> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let stream = ready!(self.get_mut().poll_open(cx))?;
        Pin::new(stream).poll_read(cx, buf)
    }
}

impl<Io: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Raw<Io> {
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
        let stream = ready!(self.get_mut().poll_open(cx))?;
        Pin::new(stream).poll_close(cx)
    }
}
