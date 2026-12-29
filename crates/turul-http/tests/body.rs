//! `Body`, `BodySender`, `Limits`, the errors and `RequestContext`, on the tokio backend.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use turul_http::http::HeaderMap;
use turul_http::{Body, BodyError, Bytes, HttpError, Limits, RequestContext, RequestId};
use turul_rt::{CancellationToken, Runtime, RuntimeHandle};
use turul_rt_core::{Backend, BoxFuture, ErasedTask, Instant, SystemTime};

fn run<F: std::future::Future>(check: impl FnOnce(RuntimeHandle) -> F) -> F::Output {
    let runtime = Runtime::builder()
        .backend("tokio")
        .worker_threads(2)
        .build()
        .expect("runtime builds");
    let handle = runtime.handle();
    runtime.block_on(check(handle))
}

async fn next(body: &mut Body) -> Option<Result<http_body::Frame<Bytes>, BodyError>> {
    poll_fn(|cx| http_body::Body::poll_frame(Pin::new(&mut *body), cx)).await
}

#[test]
fn constructors_and_conversions_carry_their_bytes() {
    run(|_| async {
        assert!(Body::empty().collect(10).await.unwrap().is_empty());
        assert!(http_body::Body::is_end_stream(&Body::empty()));
        assert!(Body::default().collect(10).await.unwrap().is_empty());
        for body in [
            Body::full(Bytes::from_static(b"abc")),
            Body::from(Bytes::from_static(b"abc")),
            Body::from(b"abc".to_vec()),
            Body::from("abc".to_owned()),
            Body::from("abc"),
        ] {
            assert_eq!(&body.collect(3).await.unwrap()[..], b"abc");
        }
        assert!(format!("{:?}", Body::empty()).contains("Body"));
    });
}

#[test]
fn collect_stops_at_the_limit_and_not_before() {
    run(|_| async {
        assert_eq!(Body::from("12345").collect(5).await.unwrap().len(), 5);
        let error = Body::from("123456").collect(5).await.unwrap_err();
        assert!(matches!(error, BodyError::TooLarge { limit: 5 }));
    });
}

#[test]
fn limited_ends_the_body_with_an_error_once_the_limit_is_passed() {
    run(|_| async {
        let (sender, body) = Body::channel(4, 1024);
        let mut body = body.limited(10);
        sender.send(Bytes::from_static(b"123456")).await.unwrap();
        assert!(next(&mut body).await.unwrap().is_ok());
        sender.send(Bytes::from_static(b"123456")).await.unwrap();
        assert!(matches!(
            next(&mut body).await,
            Some(Err(BodyError::TooLarge { limit: 10 }))
        ));
    });
}

#[test]
fn a_limited_body_is_over_once_the_limit_is_passed() {
    run(|_| async {
        let (sender, body) = Body::channel(4, 1024);
        let mut body = body.limited(3);
        sender.send(Bytes::from_static(b"123456")).await.unwrap();
        sender.send_trailers(HeaderMap::new()).await.unwrap();
        assert!(matches!(
            next(&mut body).await,
            Some(Err(BodyError::TooLarge { limit: 3 }))
        ));
        assert!(next(&mut body).await.is_none());
    });
}

#[test]
fn a_channel_splits_large_writes_and_delivers_in_order() {
    run(|handle| async move {
        let (sender, body) = Body::channel(2, 4);
        handle.spawn(async move {
            sender
                .send(Bytes::from_static(b"abcdefghij"))
                .await
                .unwrap();
        });
        let mut body = body;
        let mut frames = Vec::new();
        while let Some(frame) = next(&mut body).await {
            frames.push(frame.unwrap().into_data().unwrap());
        }
        assert_eq!(frames, [&b"abcd"[..], b"efgh", b"ij"]);
    });
}

#[test]
fn trailers_arrive_after_the_data() {
    run(|_| async {
        let (sender, mut body) = Body::channel(4, 64);
        sender.send(Bytes::from_static(b"x")).await.unwrap();
        let mut trailers = HeaderMap::new();
        trailers.insert("x-done", "yes".parse().unwrap());
        sender.send_trailers(trailers).await.unwrap();
        assert!(next(&mut body).await.unwrap().unwrap().is_data());
        let frame = next(&mut body).await.unwrap().unwrap();
        assert_eq!(frame.into_trailers().unwrap()["x-done"], "yes");
    });
}

#[test]
fn dropping_the_body_closes_the_sender() {
    run(|_| async {
        let (sender, body) = Body::channel(1, 64);
        assert!(!sender.is_closed());
        drop(body);
        sender.closed().await;
        assert!(sender.is_closed());
        assert!(matches!(
            sender.send(Bytes::from_static(b"x")).await,
            Err(BodyError::Disconnected)
        ));
    });
}

#[test]
fn dropping_the_sender_ends_the_body_cleanly() {
    run(|_| async {
        let (sender, mut body) = Body::channel(1, 64);
        drop(sender);
        assert!(next(&mut body).await.is_none());
    });
}

#[test]
fn a_failed_sender_gives_the_consumer_an_error_and_cancels_the_failure_signal() {
    run(|_| async {
        let (sender, mut body) = Body::channel(4, 64);
        let signal = body
            .failure_signal()
            .expect("a channel body has a failure signal");
        assert!(Body::empty().failure_signal().is_none());
        sender.send(Bytes::from_static(b"queued")).await.unwrap();
        sender.fail(BodyError::Disconnected);
        assert!(signal.is_cancelled());
        assert!(
            matches!(next(&mut body).await, Some(Err(BodyError::Disconnected))),
            "the failure comes before queued data"
        );
        assert!(matches!(
            sender.send(Bytes::from_static(b"late")).await,
            Err(BodyError::Disconnected)
        ));
    });
}

#[test]
fn until_ends_the_body_when_the_token_is_cancelled() {
    run(|handle| async move {
        let stop = CancellationToken::new();
        let (_sender, body) = Body::channel(1, 64);
        let mut body = body.until(&stop);
        let stopper = stop.clone();
        handle.spawn(async move { stopper.cancel() });
        assert!(next(&mut body).await.is_none());
    });
}

#[test]
fn heartbeat_fills_silence_and_never_delays_data() {
    run(|_| async {
        let (sender, body) = Body::channel(4, 64);
        let mut body = body.heartbeat(Duration::from_millis(20), Bytes::from_static(b":\n\n"));
        assert_eq!(
            &next(&mut body).await.unwrap().unwrap().into_data().unwrap()[..],
            b":\n\n"
        );
        sender.send(Bytes::from_static(b"real")).await.unwrap();
        assert_eq!(
            &next(&mut body).await.unwrap().unwrap().into_data().unwrap()[..],
            b"real"
        );
    });
}

#[test]
fn heartbeat_counts_silence_from_the_last_frame() {
    run(|handle| async move {
        let interval = Duration::from_millis(200);
        let (sender, body) = Body::channel(4, 64);
        let mut body = body.heartbeat(interval, Bytes::from_static(b":\n\n"));
        // Frames closer together than the interval, over more than it in all.
        let runtime = handle.clone();
        handle.spawn(async move {
            for _ in 0..5 {
                runtime
                    .sleep_until(runtime.now() + Duration::from_millis(80))
                    .await;
                sender.send(Bytes::from_static(b"data")).await.unwrap();
            }
            runtime.sleep_until(runtime.now() + 4 * interval).await;
        });
        for _ in 0..5 {
            let frame = next(&mut body).await.unwrap().unwrap();
            assert_eq!(&frame.into_data().unwrap()[..], b"data");
        }
        let quiet = handle.now();
        let frame = next(&mut body).await.unwrap().unwrap();
        assert_eq!(&frame.into_data().unwrap()[..], b":\n\n");
        let waited = handle.now() - quiet;
        assert!(waited >= interval, "a keep-alive after {waited:?}");
    });
}

/// A runtime that counts the timers asked of it, and otherwise is the one it wraps.
struct Counting {
    inner: RuntimeHandle,
    timers: Arc<AtomicUsize>,
}

impl Backend for Counting {
    fn spawn(&self, _task: ErasedTask) {
        unreachable!("a body spawns nothing");
    }

    fn sleep_until(&self, deadline: Instant) -> BoxFuture<'static, ()> {
        self.timers.fetch_add(1, Ordering::SeqCst);
        Box::pin(self.inner.sleep_until(deadline))
    }

    fn now(&self) -> Instant {
        self.inner.now()
    }

    fn wall_now(&self) -> SystemTime {
        self.inner.wall_now()
    }
}

#[test]
fn heartbeat_keeps_one_timer_however_many_frames_pass() {
    run(|handle| async move {
        let timers = Arc::new(AtomicUsize::new(0));
        let counting = RuntimeHandle::new(Counting {
            inner: handle,
            timers: timers.clone(),
        });
        let (sender, body) = Body::channel(4, 64);
        let mut body = body.heartbeat(Duration::from_secs(60), Bytes::from_static(b":\n\n"));
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..16 {
            {
                let _entered = counting.enter();
                assert!(http_body::Body::poll_frame(Pin::new(&mut body), &mut cx).is_pending());
            }
            sender.send(Bytes::from_static(b"data")).await.unwrap();
            assert!(next(&mut body).await.is_some());
        }
        assert_eq!(timers.load(Ordering::SeqCst), 1);
    });
}

/// Whether a task was woken, for a body polled by hand.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// One poll of `body`: the data it gave, or `None` when it asked to be polled again. A body that is pending without
/// having woken its task, ended or failed panics here.
fn poll_data(body: &mut Body) -> Option<Bytes> {
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    match http_body::Body::poll_frame(Pin::new(body), &mut Context::from_waker(&waker)) {
        Poll::Ready(Some(Ok(frame))) => Some(frame.into_data().unwrap()),
        Poll::Pending => {
            assert!(woken.0.load(Ordering::SeqCst), "nothing will wake the task");
            None
        }
        other => panic!("{other:?}"),
    }
}

async fn put(sender: &turul_http::BodySender, data: &'static str) {
    sender
        .send(Bytes::from_static(data.as_bytes()))
        .await
        .unwrap();
}

#[test]
fn coalesce_passes_the_first_frame_on_at_once_and_joins_those_behind_it() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 64);
        let mut body = body.coalesce(1024);
        put(&sender, "a").await;
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"a"[..]));
        put(&sender, "b").await;
        put(&sender, "c").await;
        // Both are ready, so they are one frame after two yields that bring nothing more.
        assert_eq!(poll_data(&mut body), None);
        assert_eq!(poll_data(&mut body), None);
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"bc"[..]));
    });
}

#[test]
fn coalesce_holds_a_frame_for_as_long_as_each_yield_brings_more() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 64);
        let mut body = body.coalesce(1024);
        put(&sender, "a").await;
        poll_data(&mut body);
        for part in ["b", "c", "d"] {
            put(&sender, part).await;
            assert_eq!(poll_data(&mut body), None);
            assert!(!http_body::Body::is_end_stream(&body));
            // One yield in between that brings nothing does not end the batch.
            assert_eq!(poll_data(&mut body), None);
        }
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"bcd"[..]));
    });
}

#[test]
fn coalesce_stops_yielding_when_yields_bring_nothing() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 64);
        let mut body = body.coalesce(1024);
        put(&sender, "a").await;
        poll_data(&mut body);
        // The frames that are passed on at once after each fruitless yield: one, then two, then four.
        for skipped in [1, 2, 4] {
            put(&sender, "b").await;
            assert_eq!(poll_data(&mut body), None);
            assert_eq!(poll_data(&mut body), None);
            assert_eq!(poll_data(&mut body).as_deref(), Some(&b"b"[..]));
            for _ in 0..skipped {
                put(&sender, "c").await;
                assert_eq!(poll_data(&mut body).as_deref(), Some(&b"c"[..]));
            }
        }
    });
}

#[test]
fn coalesce_holds_no_more_than_its_limit_and_one_frame() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 4);
        let mut body = body.coalesce(6);
        put(&sender, "0123").await;
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"0123"[..]));
        put(&sender, "4567").await;
        put(&sender, "89ab").await;
        put(&sender, "cdef").await;
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"456789ab"[..]));
        // What is over the limit stays in the channel, where it holds the producer back.
        assert_eq!(poll_data(&mut body), None);
        assert_eq!(poll_data(&mut body), None);
        assert_eq!(poll_data(&mut body).as_deref(), Some(&b"cdef"[..]));
    });
}

#[test]
fn coalesce_passes_on_what_it_holds_before_the_trailers_and_the_end() {
    run(|_| async {
        for trailers in [false, true] {
            let (sender, body) = Body::channel(8, 64);
            let mut body = body.coalesce(1024);
            put(&sender, "a").await;
            poll_data(&mut body);
            put(&sender, "b").await;
            put(&sender, "c").await;
            if trailers {
                sender.send_trailers(HeaderMap::new()).await.unwrap();
            }
            drop(sender);
            assert_eq!(poll_data(&mut body).as_deref(), Some(&b"bc"[..]));
            if trailers {
                assert!(next(&mut body).await.unwrap().unwrap().is_trailers());
            }
            assert!(next(&mut body).await.is_none());
        }
    });
}

#[test]
fn coalesce_discards_what_it_holds_when_the_producer_fails() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 64);
        let mut body = body.coalesce(1024);
        let failed = body.failure_signal().expect("the channel's signal");
        put(&sender, "a").await;
        poll_data(&mut body);
        put(&sender, "b").await;
        assert_eq!(poll_data(&mut body), None);
        sender.fail(BodyError::Disconnected);
        assert!(failed.is_cancelled());
        assert!(matches!(next(&mut body).await, Some(Err(_))));
    });
}

#[test]
fn a_dropped_coalesced_body_tells_its_producer() {
    run(|_| async {
        let (sender, body) = Body::channel(8, 64);
        let mut body = body.coalesce(1024);
        put(&sender, "a").await;
        poll_data(&mut body);
        put(&sender, "b").await;
        assert_eq!(poll_data(&mut body), None);
        drop(body);
        assert!(sender.is_closed());
        sender.closed().await;
    });
}

#[test]
fn wrap_adopts_any_body_of_bytes() {
    run(|_| async {
        let inner = http_body_util_full(Bytes::from_static(b"wrapped"));
        assert_eq!(
            &Body::wrap(inner).collect(16).await.unwrap()[..],
            b"wrapped"
        );
    });
}

/// A one-chunk body from outside this crate, to prove `wrap` takes foreign bodies.
fn http_body_util_full(
    bytes: Bytes,
) -> impl http_body::Body<Data = Bytes, Error = BodyError> + Send + Sync + 'static {
    struct One(Option<Bytes>);
    impl http_body::Body for One {
        type Data = Bytes;
        type Error = BodyError;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
            std::task::Poll::Ready(self.0.take().map(|bytes| Ok(http_body::Frame::data(bytes))))
        }
    }
    One(Some(bytes))
}

#[test]
fn limits_default_to_the_documented_values() {
    let limits = Limits::default();
    assert_eq!(
        (
            limits.max_header_bytes,
            limits.max_headers,
            limits.max_body_bytes,
            limits.max_frame_bytes,
            limits.max_sse_event_bytes
        ),
        (64 * 1024, 100, 8 * 1024 * 1024, 64 * 1024, 64 * 1024)
    );
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(
        BodyError::TooLarge { limit: 7 }.to_string(),
        "body is larger than the limit of 7 bytes"
    );
    assert_eq!(
        BodyError::Disconnected.to_string(),
        "the other end of the body is gone"
    );
    assert!(
        BodyError::Source("inner".into())
            .to_string()
            .contains("inner")
    );
    assert_eq!(HttpError::Timeout.to_string(), "request deadline passed");
    assert_eq!(HttpError::Cancelled.to_string(), "request cancelled");
    assert!(
        HttpError::Connect(std::io::Error::other("refused"))
            .to_string()
            .contains("refused")
    );
    assert!(
        HttpError::Protocol("bad".into())
            .to_string()
            .contains("bad")
    );
}

#[test]
fn a_request_context_spawns_on_its_scope_and_sees_cancellation() {
    run(|handle| async move {
        let scope = handle.scope();
        let shutdown = CancellationToken::new();
        let cx = RequestContext::new(RequestId(7), scope.handle(), shutdown.clone(), None, None);
        assert_eq!(cx.request_id.to_string(), "7");
        assert!(format!("{cx:?}").contains("RequestContext"));
        assert_eq!(cx.spawn(async { 5 }).await.unwrap(), 5);
        assert!(!cx.shutdown().is_cancelled());
        shutdown.cancel();
        assert!(cx.shutdown().is_cancelled());
        let cancelled = cx.cancelled();
        scope.cancel();
        cancelled.await;
    });
}

#[test]
fn a_sender_dropped_by_a_panic_fails_the_body_and_any_other_drop_ends_it() {
    run(|handle| async move {
        let (sender, body) = Body::channel(2, 1024);
        let producer = handle.spawn(async move {
            let _sender = sender;
            panic!("producer failed on purpose");
        });
        assert!(producer.await.is_err());
        assert!(matches!(
            body.collect(10).await,
            Err(BodyError::ProducerPanicked)
        ));

        let (sender, body) = Body::channel(2, 1024);
        sender.send(Bytes::from_static(b"done")).await.unwrap();
        drop(sender);
        assert_eq!(body.collect(10).await.unwrap(), Bytes::from_static(b"done"));
    });
}

/// A failure that lands while the consumer is polling is never read as the end of the body. The body's channel is
/// closed only by `fail` here, so ending without an error is wrong however the two interleave; the offset between the
/// consumer's first poll and the failure sweeps across rounds.
#[test]
fn a_failure_racing_a_poll_is_never_read_as_the_end_of_the_body() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
    use std::task::{Context, Poll, Waker};

    const ROUNDS: usize = 300_000;
    const NONE: u8 = 0;
    const ENDED: u8 = 1;
    const FAILED: u8 = 2;
    let slot: Mutex<Option<Body>> = Mutex::new(None);
    let ready = AtomicBool::new(false);
    let outcome = AtomicU8::new(NONE);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut cx = Context::from_waker(Waker::noop());
            while !done.load(Ordering::Acquire) {
                if !ready.swap(false, Ordering::AcqRel) {
                    std::thread::yield_now();
                    continue;
                }
                let mut body = slot.lock().unwrap().take().expect("a body was handed over");
                let result = loop {
                    match http_body::Body::poll_frame(Pin::new(&mut body), &mut cx) {
                        Poll::Pending => std::hint::spin_loop(),
                        Poll::Ready(None) => break ENDED,
                        Poll::Ready(Some(Err(_))) => break FAILED,
                        Poll::Ready(Some(Ok(_))) => {}
                    }
                };
                outcome.store(result, Ordering::Release);
            }
        });
        let mut failed_round = None;
        for round in 0..ROUNDS {
            let (sender, body) = Body::channel(1, 1024);
            *slot.lock().unwrap() = Some(body);
            ready.store(true, Ordering::Release);
            for _ in 0..round % 300 {
                std::hint::spin_loop();
            }
            sender.fail(BodyError::Disconnected);
            while outcome.load(Ordering::Acquire) == NONE {
                std::thread::yield_now();
            }
            if outcome.swap(NONE, Ordering::AcqRel) != FAILED {
                failed_round = Some(round);
                break;
            }
        }
        // The consumer thread is released before the result is judged, so a failure does not leave it spinning.
        done.store(true, Ordering::Release);
        assert_eq!(failed_round, None, "a failed body ended as a finished one");
    });
}
