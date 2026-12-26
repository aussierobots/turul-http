//! A `futures_io` byte stream as a hyper one. Reads go through a scratch buffer and `put_slice`, so no `unsafe` is
//! needed; the price is one copy per read.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_io::{AsyncRead, AsyncWrite};
use hyper::rt::{Read, ReadBufCursor, Write};

use crate::socket::SocketState;

const MAX_READ: usize = 64 * 1024;

pub(crate) struct Io<T> {
    inner: T,
    scratch: Vec<u8>,
    /// Where what becomes of writes is noted, when it is noted here.
    watched: Option<Arc<SocketState>>,
}

impl<T> Io<T> {
    pub(crate) fn new(inner: T) -> Self {
        Self::watching(inner, None)
    }

    pub(crate) fn watching(inner: T, watched: Option<Arc<SocketState>>) -> Self {
        Self {
            inner,
            scratch: Vec::new(),
            watched,
        }
    }

    fn saw<R>(&self, outcome: &Poll<io::Result<R>>) {
        if let Some(watched) = &self.watched {
            watched.saw(outcome);
        }
    }
}

impl<T: AsyncRead + Unpin> Read for Io<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        this.scratch.resize(buf.remaining().min(MAX_READ), 0);
        match Pin::new(&mut this.inner).poll_read(cx, &mut this.scratch) {
            Poll::Ready(Ok(read)) => {
                buf.put_slice(&this.scratch[..read]);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T: AsyncWrite + Unpin> Write for Io<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let outcome = Pin::new(&mut self.inner).poll_write(cx, buf);
        self.saw(&outcome);
        outcome
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let outcome = Pin::new(&mut self.inner).poll_flush(cx);
        self.saw(&outcome);
        outcome
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let outcome = Pin::new(&mut self.inner).poll_close(cx);
        self.saw(&outcome);
        outcome
    }
}
