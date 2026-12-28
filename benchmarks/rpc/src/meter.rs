//! What a process spends on what it serves: CPU time, socket calls, and the times a task moves to another thread.
//!
//! A sample is taken in the process it describes, so its CPU time and its count of finished operations are of the same
//! instant, and the cost of part of a run is the difference between two samples.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::thread::ThreadId;

use futures_io::{AsyncRead, AsyncWrite};
use rustix::time::{ClockId, clock_gettime};
use turul_http::Listener;
use turul_rt::BoxFuture;
use turul_rt::RuntimeHandle;

fn nanos(clock: ClockId) -> u64 {
    let at = clock_gettime(clock);
    u64::try_from(at.tv_sec).unwrap_or(0) * 1_000_000_000 + u64::try_from(at.tv_nsec).unwrap_or(0)
}

/// The host's monotonic clock, which two processes on it read alike.
pub fn monotonic_ns() -> u64 {
    nanos(ClockId::Monotonic)
}

macro_rules! usage {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {
        /// What a process had done when it was asked.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct Usage {
            /// The monotonic clock.
            pub at_us: u64,
            /// CPU time of the whole process.
            pub cpu_us: u64,
            $($(#[$meta])* pub $name: u64,)+
        }

        /// The running counts of a process.
        #[derive(Default)]
        pub struct Meter {
            $(pub $name: AtomicU64,)+
        }

        impl Meter {
            pub fn sample(&self) -> Usage {
                Usage {
                    at_us: monotonic_ns() / 1_000,
                    cpu_us: nanos(ClockId::ProcessCPUTime) / 1_000,
                    $($name: self.$name.load(Ordering::SeqCst),)+
                }
            }
        }

        impl Usage {
            /// What was done between `earlier` and this sample.
            #[must_use]
            pub fn since(self, earlier: Self) -> Self {
                Self {
                    at_us: self.at_us.saturating_sub(earlier.at_us),
                    cpu_us: self.cpu_us.saturating_sub(earlier.cpu_us),
                    $($name: self.$name.saturating_sub(earlier.$name),)+
                }
            }

            /// The values in the order [`Usage::parse`] reads them.
            pub fn line(&self) -> String {
                [self.at_us, self.cpu_us, $(self.$name),+].map(|value| value.to_string()).join(" ")
            }

            /// Reads what [`Usage::line`] wrote, taking its values from `numbers`.
            pub fn parse(numbers: &mut impl Iterator<Item = u64>) -> Option<Self> {
                Some(Self {
                    at_us: numbers.next()?,
                    cpu_us: numbers.next()?,
                    $($name: numbers.next()?,)+
                })
            }
        }
    };
}

usage! {
    /// Requests answered and response streams ended.
    served,
    /// Socket writes that took bytes, and the bytes they took.
    writes,
    written,
    /// Socket reads that gave bytes.
    reads,
    /// Socket reads and writes that had to wait.
    pending,
    /// Times a connection's task made a socket call on another thread than its last.
    connection_moves,
    /// Times a stream's producer ran on another thread than before.
    producer_moves,
    /// Calls a handler answered with a result.
    results,
    /// Requests and notifications that named nothing that answers them, and streams that ended in an error.
    refused,
    /// Notifications handled.
    notified,
    /// Streamed requests taken on, the frames sent for them and the final results among those.
    streams,
    frames,
    finals,
    /// Computing calls run inside Tokio's `block_in_place`.
    in_place,
    /// Events sent on streams that are held open.
    live_events,
}

/// The thread something last ran on.
#[derive(Default)]
pub struct Home(Option<ThreadId>);

impl Home {
    /// Counts in `moves` if this is another thread than the last visit's.
    pub fn visit(&mut self, moves: &AtomicU64) {
        let here = std::thread::current().id();
        if self.0.replace(here).is_some_and(|last| last != here) {
            moves.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A listener whose connections count their socket calls.
pub struct Listening<L> {
    pub inner: L,
    /// Where the socket calls are counted, if they are.
    pub meter: Option<Arc<Meter>>,
}

impl<L: Listener> Listener for Listening<L> {
    type Io = Counted<L::Io>;

    fn accept(&self) -> BoxFuture<'_, io::Result<(Self::Io, SocketAddr)>> {
        Box::pin(async move {
            let (inner, peer) = self.inner.accept().await?;
            let counted = Counted {
                inner,
                meter: self.meter.clone(),
                home: Home::default(),
            };
            Ok((counted, peer))
        })
    }

    fn runtime(&self) -> Option<RuntimeHandle> {
        self.inner.runtime()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// A connection that counts its socket calls.
pub struct Counted<T> {
    inner: T,
    meter: Option<Arc<Meter>>,
    home: Home,
}

impl<T> Counted<T> {
    fn count(&mut self, outcome: &Poll<io::Result<usize>>, done: fn(&Meter, u64)) {
        let Some(meter) = &self.meter else {
            return;
        };
        self.home.visit(&meter.connection_moves);
        match outcome {
            Poll::Ready(Ok(bytes)) if *bytes > 0 => done(meter, *bytes as u64),
            Poll::Pending => {
                meter.pending.fetch_add(1, Ordering::Relaxed);
            }
            Poll::Ready(_) => {}
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Counted<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        self.count(&read, |meter, _| {
            meter.reads.fetch_add(1, Ordering::Relaxed);
        });
        read
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Counted<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.inner).poll_write(cx, buf);
        self.count(&wrote, |meter, bytes| {
            meter.writes.fetch_add(1, Ordering::Relaxed);
            meter.written.fetch_add(bytes, Ordering::Relaxed);
        });
        wrote
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_close(cx)
    }
}
