use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;
use std::task::{Context, Poll};

use bytes::{Bytes, BytesMut};
use futures_core::Stream;
use http::HeaderMap;
use http_body::{Frame, SizeHint};
use turul_rt_core::{CancellationToken, CancelledFuture, Duration, RuntimeHandle};

use crate::BodyError;
use crate::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
type Wrapped = Pin<Box<dyn http_body::Body<Data = Bytes, Error = BodyError> + Send>>;
#[cfg(target_arch = "wasm32")]
type Wrapped = Pin<Box<dyn http_body::Body<Data = Bytes, Error = BodyError>>>;

type Item = Result<Frame<Bytes>, BodyError>;

/// A message body: empty, whole, streamed through a bounded channel, or wrapped from any `http_body::Body`.
///
/// It is demand-driven: a channel body is read only when the host can take more bytes, and `BodySender::send` waits
/// while the channel is full, so back-pressure reaches the producer.
pub struct Body {
    kind: Kind,
}

enum Kind {
    Empty,
    Full(Option<Bytes>),
    Channel {
        receiver: Pin<Box<async_channel::Receiver<Item>>>,
        shared: Arc<Shared>,
    },
    Wrapped(Wrapped),
    Limited {
        inner: Pin<Box<Body>>,
        limit: usize,
        seen: usize,
    },
    Heartbeat {
        inner: Pin<Box<Body>>,
        interval: Duration,
        frame: Bytes,
        /// When the body was last found with nothing to send, having sent something before that.
        quiet_since: Option<turul_rt_core::Instant>,
        /// One timer for the whole body. A frame leaves it running: when it ends before the silence does, another is
        /// set for the rest, so a busy stream sets a timer an interval and not one a frame.
        sleep: Option<turul_rt_core::Sleep>,
    },
    Until {
        inner: Pin<Box<Body>>,
        stop: Pin<Box<CancelledFuture>>,
    },
    Coalesce(Box<Coalesce>),
}

/// What the two ends of a channel body share.
struct Shared {
    /// Cancelled when the body is dropped.
    consumer_gone: CancellationToken,
    /// Cancelled when the producer fails the body.
    failed: CancellationToken,
    failure: Mutex<Option<BodyError>>,
}

impl Shared {
    /// The producer's failure, once it has failed the body: the error it gave the first time, `Disconnected` after.
    fn failure(&self) -> Option<BodyError> {
        self.failed.is_cancelled().then(|| {
            self.failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .unwrap_or(BodyError::Disconnected)
        })
    }
}

impl Body {
    pub fn empty() -> Self {
        Self { kind: Kind::Empty }
    }

    /// A body of one chunk.
    pub fn full(bytes: impl Into<Bytes>) -> Self {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return Self::empty();
        }
        Self {
            kind: Kind::Full(Some(bytes)),
        }
    }

    /// A body fed by the returned sender. The channel holds at most `capacity` frames of at most `max_frame_bytes`
    /// each.
    pub fn channel(capacity: usize, max_frame_bytes: usize) -> (BodySender, Body) {
        let (sender, receiver) = async_channel::bounded(capacity.max(1));
        let shared = Arc::new(Shared {
            consumer_gone: CancellationToken::new(),
            failed: CancellationToken::new(),
            failure: Mutex::new(None),
        });
        (
            BodySender {
                sender,
                shared: Arc::clone(&shared),
                max_frame_bytes: max_frame_bytes.max(1),
            },
            Body {
                kind: Kind::Channel {
                    receiver: Box::pin(receiver),
                    shared,
                },
            },
        )
    }

    /// Wraps any body whose data is `Bytes`.
    pub fn wrap<B>(body: B) -> Self
    where
        B: http_body::Body<Data = Bytes, Error = BodyError> + turul_rt_core::MaybeSend + 'static,
    {
        Self {
            kind: Kind::Wrapped(Box::pin(body)),
        }
    }

    /// Ends the body with `BodyError::TooLarge` as soon as more than `limit` data bytes have passed; nothing follows the
    /// error.
    pub fn limited(self, limit: usize) -> Self {
        Self {
            kind: Kind::Limited {
                inner: Box::pin(self),
                limit,
                seen: 0,
            },
        }
    }

    /// Sends `frame` whenever the body has produced nothing for `interval`, which keeps an idle stream from being
    /// closed as dead. It needs the current runtime handle, so it does nothing when polled outside a task.
    pub fn heartbeat(self, interval: Duration, frame: Bytes) -> Self {
        Self {
            kind: Kind::Heartbeat {
                inner: Box::pin(self),
                interval,
                frame,
                quiet_since: None,
                sleep: None,
            },
        }
    }

    /// Ends the body cleanly, as if its producer had finished, once `stop` is cancelled.
    pub fn until(self, stop: &CancellationToken) -> Self {
        Self {
            kind: Kind::Until {
                inner: Box::pin(self),
                stop: Box::pin(stop.cancelled()),
            },
        }
    }

    /// Joins data frames into one while they keep arriving, so that a host writes them at once. A batch ends once it
    /// holds `max_bytes`.
    ///
    /// The first frame of the body is passed on as it arrives. After that, a frame with nothing ready behind it is held
    /// while the task yields, so that its producer can add more, until two yields in a row bring nothing: a producer may
    /// need a turn of its own between frames. When a batch gains nothing by yielding, the batches after it are passed on
    /// without yielding: one the first time, then twice as many each time, up to 64. No timer is used. Trailers and the
    /// end follow what is held, and a failure discards it.
    ///
    /// Frames that are ready together reach a host as one write without this; it helps only a producer that yields
    /// between frames it could have had ready.
    ///
    /// The price is the time between events: held frames arrive together, so the longest gaps grow. Measured on
    /// saturated streams, the 99th percentile gap rose from 0.4 ms to 1.6 ms on tokio and doubled on native. Use it
    /// where throughput matters more than an even flow, and leave it off where each event should leave as it is made.
    pub fn coalesce(self, max_bytes: usize) -> Self {
        Self {
            kind: Kind::Coalesce(Box::new(Coalesce {
                inner: self,
                max_bytes,
                started: false,
                single: None,
                joined: BytesMut::new(),
                after: None,
                yielded: None,
                skip: 0,
                backoff: 0,
            })),
        }
    }

    /// Reads the body to its end, failing with `BodyError::TooLarge` as soon as the total passes `limit`.
    pub async fn collect(self, limit: usize) -> Result<Bytes, BodyError> {
        let mut body = self;
        let mut data = BytesMut::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await
        {
            if let Ok(chunk) = frame?.into_data() {
                if chunk.len() > limit - data.len() {
                    return Err(BodyError::TooLarge { limit });
                }
                data.extend_from_slice(&chunk);
            }
        }
        Ok(data.freeze())
    }

    /// Cancelled when the producer of a channel body fails it, so a host can drop the connection instead of waiting
    /// for a client that has stopped reading. `None` for every other body.
    pub fn failure_signal(&self) -> Option<CancellationToken> {
        match &self.kind {
            Kind::Channel { shared, .. } => Some(shared.failed.clone()),
            Kind::Limited { inner, .. }
            | Kind::Heartbeat { inner, .. }
            | Kind::Until { inner, .. } => inner.failure_signal(),
            Kind::Coalesce(coalesce) => coalesce.inner.failure_signal(),
            _ => None,
        }
    }
}

impl Default for Body {
    fn default() -> Self {
        Self::empty()
    }
}

impl From<Bytes> for Body {
    fn from(bytes: Bytes) -> Self {
        Self::full(bytes)
    }
}

impl From<Vec<u8>> for Body {
    fn from(bytes: Vec<u8>) -> Self {
        Self::full(bytes)
    }
}

impl From<String> for Body {
    fn from(text: String) -> Self {
        Self::full(text)
    }
}

impl From<&'static str> for Body {
    fn from(text: &'static str) -> Self {
        Self::full(Bytes::from_static(text.as_bytes()))
    }
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Body").finish_non_exhaustive()
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        if let Kind::Channel { shared, .. } = &self.kind {
            shared.consumer_gone.cancel();
        }
    }
}

impl http_body::Body for Body {
    type Data = Bytes;
    type Error = BodyError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Item>> {
        match &mut self.kind {
            Kind::Empty => Poll::Ready(None),
            Kind::Full(bytes) => Poll::Ready(bytes.take().map(|bytes| Ok(Frame::data(bytes)))),
            Kind::Channel { receiver, shared } => {
                if let Some(error) = shared.failure() {
                    return Poll::Ready(Some(Err(error)));
                }
                match receiver.as_mut().poll_next(cx) {
                    // A failure that landed after the check above closed the channel: the end is the failure's.
                    Poll::Ready(None) => match shared.failure() {
                        Some(error) => Poll::Ready(Some(Err(error))),
                        None => Poll::Ready(None),
                    },
                    other => other,
                }
            }
            Kind::Wrapped(body) => body.as_mut().poll_frame(cx),
            Kind::Until { inner, stop } => {
                if stop.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                inner.as_mut().poll_frame(cx)
            }
            Kind::Heartbeat {
                inner,
                interval,
                frame,
                quiet_since,
                sleep,
            } => {
                if let ready @ Poll::Ready(_) = inner.as_mut().poll_frame(cx) {
                    *quiet_since = None;
                    return ready;
                }
                let Some(runtime) = RuntimeHandle::try_current() else {
                    return Poll::Pending;
                };
                let due = *quiet_since.get_or_insert_with(|| runtime.now()) + *interval;
                loop {
                    let waiting = sleep.get_or_insert_with(|| runtime.sleep_until(due));
                    if Pin::new(waiting).poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                    *sleep = None;
                    if runtime.now() >= due {
                        *quiet_since = None;
                        return Poll::Ready(Some(Ok(Frame::data(frame.clone()))));
                    }
                }
            }
            // Once the limit is passed the body is over: nothing that follows is let through.
            Kind::Limited { limit, seen, .. } if *seen > *limit => Poll::Ready(None),
            Kind::Limited { inner, limit, seen } => match inner.as_mut().poll_frame(cx) {
                Poll::Ready(Some(Ok(frame))) => {
                    if let Some(data) = frame.data_ref() {
                        *seen = seen.saturating_add(data.len());
                        if *seen > *limit {
                            return Poll::Ready(Some(Err(BodyError::TooLarge { limit: *limit })));
                        }
                    }
                    Poll::Ready(Some(Ok(frame)))
                }
                other => other,
            },
            Kind::Coalesce(coalesce) => coalesce.poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match &self.kind {
            Kind::Empty => true,
            Kind::Full(bytes) => bytes.is_none(),
            Kind::Channel { .. } => false,
            Kind::Wrapped(body) => body.is_end_stream(),
            Kind::Limited { inner, .. }
            | Kind::Heartbeat { inner, .. }
            | Kind::Until { inner, .. } => inner.is_end_stream(),
            Kind::Coalesce(coalesce) => coalesce.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match &self.kind {
            Kind::Empty => SizeHint::with_exact(0),
            Kind::Full(bytes) => {
                SizeHint::with_exact(bytes.as_ref().map_or(0, |bytes| bytes.len() as u64))
            }
            Kind::Channel { .. } => SizeHint::default(),
            Kind::Wrapped(body) => body.size_hint(),
            Kind::Limited { inner, .. } => inner.size_hint(),
            Kind::Heartbeat { .. } | Kind::Until { .. } | Kind::Coalesce(_) => SizeHint::default(),
        }
    }
}

/// The yields made for one batch of [`Body::coalesce`].
struct Yields {
    /// How much was held at the first of them, and at the latest.
    first: usize,
    latest: usize,
    /// How many in a row have brought nothing.
    empty: u8,
}

/// The state of [`Body::coalesce`].
struct Coalesce {
    inner: Body,
    max_bytes: usize,
    /// Whether the first data frame has been passed on.
    started: bool,
    /// The data held, when it is one frame, which is then passed on without a copy.
    single: Option<Bytes>,
    /// The data held, when it is several frames.
    joined: BytesMut,
    /// What follows the data held: trailers, or the end.
    after: Option<Option<Item>>,
    /// What the yields for this batch have brought, once there has been one.
    yielded: Option<Yields>,
    /// Batches still to pass on without yielding.
    skip: u32,
    /// What `skip` was last set to.
    backoff: u32,
}

impl Coalesce {
    fn held(&self) -> usize {
        self.single.as_ref().map_or(self.joined.len(), Bytes::len)
    }

    fn hold(&mut self, data: Bytes) {
        if self.held() == 0 {
            self.single = Some(data);
            return;
        }
        if let Some(first) = self.single.take() {
            self.joined.extend_from_slice(&first);
        }
        self.joined.extend_from_slice(&data);
    }

    /// Passes on what is held, and settles whether yielding for this batch was worth it.
    fn release(&mut self) -> Poll<Option<Item>> {
        if let Some(yields) = self.yielded.take() {
            self.backoff = if self.held() > yields.first {
                0
            } else {
                (self.backoff * 2).clamp(1, 64)
            };
            self.skip = self.backoff;
        }
        let data = self
            .single
            .take()
            .unwrap_or_else(|| self.joined.split().freeze());
        Poll::Ready(Some(Ok(Frame::data(data))))
    }

    /// Passes on `next`, after what is held if anything is.
    fn then(&mut self, next: Option<Item>) -> Poll<Option<Item>> {
        if self.held() == 0 {
            return Poll::Ready(next);
        }
        self.after = Some(next);
        self.release()
    }

    fn poll_frame(&mut self, cx: &mut Context<'_>) -> Poll<Option<Item>> {
        if let Some(after) = self.after.take() {
            return Poll::Ready(after);
        }
        loop {
            match http_body::Body::poll_frame(Pin::new(&mut self.inner), cx) {
                Poll::Ready(Some(Ok(frame))) => match frame.into_data() {
                    Ok(data) if !self.started => {
                        self.started = true;
                        return Poll::Ready(Some(Ok(Frame::data(data))));
                    }
                    Ok(data) => {
                        self.hold(data);
                        if self.held() >= self.max_bytes {
                            return self.release();
                        }
                    }
                    Err(trailers) => return self.then(Some(Ok(trailers))),
                },
                Poll::Ready(Some(Err(error))) => {
                    self.single = None;
                    self.joined.clear();
                    return Poll::Ready(Some(Err(error)));
                }
                Poll::Ready(None) => return self.then(None),
                Poll::Pending => {
                    let held = self.held();
                    if held == 0 {
                        return Poll::Pending;
                    }
                    if self.skip > 0 {
                        self.skip -= 1;
                        return self.release();
                    }
                    match &mut self.yielded {
                        None => {
                            self.yielded = Some(Yields {
                                first: held,
                                latest: held,
                                empty: 0,
                            });
                        }
                        Some(yields) if held > yields.latest => {
                            yields.latest = held;
                            yields.empty = 0;
                        }
                        Some(yields) => {
                            yields.empty += 1;
                            if yields.empty == 2 {
                                return self.release();
                            }
                        }
                    }
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.held() == 0
            && match &self.after {
                Some(after) => after.is_none(),
                None => http_body::Body::is_end_stream(&self.inner),
            }
    }
}

/// The producing end of a channel body.
pub struct BodySender {
    sender: async_channel::Sender<Item>,
    shared: Arc<Shared>,
    max_frame_bytes: usize,
}

impl Drop for BodySender {
    /// A producer that panics fails its body: dropped any other way, a sender ends the body as a finished one.
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.fail(BodyError::ProducerPanicked);
        }
    }
}

impl BodySender {
    /// Sends `bytes`, split into frames of at most the body's frame limit, and waits while the channel is full.
    /// Fails with `BodyError::Disconnected` once the consumer has dropped the body.
    pub async fn send(&self, mut bytes: Bytes) -> Result<(), BodyError> {
        while !bytes.is_empty() {
            let chunk = bytes.split_to(bytes.len().min(self.max_frame_bytes));
            self.push(Frame::data(chunk)).await?;
        }
        Ok(())
    }

    pub async fn send_trailers(&self, trailers: HeaderMap) -> Result<(), BodyError> {
        self.push(Frame::trailers(trailers)).await
    }

    async fn push(&self, frame: Frame<Bytes>) -> Result<(), BodyError> {
        self.sender
            .send(Ok(frame))
            .await
            .map_err(|_| BodyError::Disconnected)
    }

    /// Completes when the consumer drops the body.
    pub async fn closed(&self) {
        self.shared.consumer_gone.cancelled().await;
    }

    pub fn is_closed(&self) -> bool {
        self.shared.consumer_gone.is_cancelled()
    }

    /// Ends the body with `error` at once, ahead of frames still queued, and signals the host (see
    /// [`Body::failure_signal`]) so it drops the connection.
    pub fn fail(&self, error: BodyError) {
        *self
            .shared
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(error);
        self.shared.failed.cancel();
        self.sender.close();
    }
}

#[cfg(all(loom, test))]
mod model {
    use super::*;
    use loom::future::block_on;
    use loom::thread;
    use std::future::poll_fn;

    /// The channel is held in an `Arc` that is not loom's, so loom cannot see that freeing it follows the other
    /// threads' use of it. A receiver kept until they are joined frees it where loom can.
    fn channel() -> (BodySender, Body, async_channel::Receiver<Item>) {
        let (sender, body) = Body::channel(1, 16);
        let Kind::Channel { receiver, .. } = &body.kind else {
            unreachable!("a channel body");
        };
        let kept = async_channel::Receiver::clone(receiver);
        (sender, body, kept)
    }

    fn end_of(mut body: Body) -> Option<BodyError> {
        block_on(async move {
            loop {
                match poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut body), cx)).await {
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Some(error),
                    None => return None,
                }
            }
        })
    }

    /// A producer that fails its body and goes away is never read as having ended it cleanly, however the failure, the
    /// channel closing and the consumer's polls fall.
    #[test]
    fn model_a_failure_is_never_read_as_the_end() {
        loom::model(|| {
            let (sender, body, kept) = channel();
            let producer = thread::spawn(move || sender.fail(BodyError::ProducerPanicked));
            assert!(end_of(body).is_some());
            producer.join().unwrap();
            drop(kept);
        });
    }

    /// The same with a frame still queued, which a failure may overtake but not turn into a clean end.
    #[test]
    fn model_a_failure_behind_a_queued_frame_is_never_read_as_the_end() {
        loom::model(|| {
            let (sender, body, kept) = channel();
            let producer = thread::spawn(move || {
                block_on(async {
                    let _ = sender.send(Bytes::from_static(b"a")).await;
                });
                sender.fail(BodyError::ProducerPanicked);
            });
            assert!(end_of(body).is_some());
            producer.join().unwrap();
            drop(kept);
        });
    }

    /// A producer waiting for its consumer to go is told, whenever the consumer goes.
    #[test]
    fn model_a_producer_hears_its_consumer_leave() {
        loom::model(|| {
            let (sender, body, kept) = channel();
            let consumer = thread::spawn(move || drop(body));
            block_on(sender.closed());
            consumer.join().unwrap();
            drop(kept);
        });
    }
}
