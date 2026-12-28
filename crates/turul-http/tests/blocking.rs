//! `RequestContext::spawn_blocking`: a job belongs to its request while it waits for a thread, and not once it runs.

use std::future::pending;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use turul_http::hyper::{Client, Server};
use turul_http::{
    Body, HttpClient, HttpError, Request, RequestContext, Response, SendOptions, TcpConnector,
};
use turul_rt::net::{Net, TcpListener};
use turul_rt::{CancellationToken, Runtime, RuntimeHandle};

/// Sets its flag when dropped, with whatever held it.
struct Dropped(Arc<AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Seen {
    accepted: AtomicBool,
    ran: AtomicBool,
    dropped: Arc<AtomicBool>,
    /// What the job waits for, so that the test says when it ends.
    finish: Mutex<Option<mpsc::Receiver<()>>>,
    finished: Arc<AtomicBool>,
}

/// Hands one job to a blocking thread and never answers.
async fn submit(seen: Arc<Seen>, cx: RequestContext) -> Response<Body> {
    let held = Dropped(Arc::clone(&seen.dropped));
    let inner = Arc::clone(&seen);
    let wait = seen.finish.lock().unwrap().take();
    cx.spawn_blocking(move || {
        let _held = held;
        inner.ran.store(true, Ordering::SeqCst);
        if let Some(wait) = wait {
            let _ = wait.recv();
        }
        inner.finished.store(true, Ordering::SeqCst);
    })
    .expect("a blocking job is accepted");
    seen.accepted.store(true, Ordering::SeqCst);
    pending().await
}

async fn until(handle: &RuntimeHandle, flag: &AtomicBool) {
    while !flag.load(Ordering::SeqCst) {
        handle
            .sleep_until(handle.now() + Duration::from_millis(5))
            .await;
    }
}

/// Runs `check` on every backend, with one thread for blocking work.
fn run<F: Future<Output = ()>>(check: impl Fn(RuntimeHandle) -> F) {
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .worker_threads(2)
            .max_blocking_threads(1)
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            handle
                .clone()
                .timeout(Duration::from_secs(30), check(handle))
                .await
                .expect("finished within its limit");
        })
    }
}

/// Sends a request, waits for `until_` and then leaves.
async fn request_and_leave(handle: &RuntimeHandle, seen: &Arc<Seen>, ready: &AtomicBool) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into())
        .await
        .expect("bind");
    let for_handler = Arc::clone(seen);
    let server = Server::builder()
        .listener(listener)
        .handler(move |_: Request<Body>, cx| submit(Arc::clone(&for_handler), cx))
        .build()
        .expect("server builds");
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current().expect("a runtime")))
        .build()
        .expect("client builds");
    let request = Request::builder()
        .uri(format!("http://{}/", server.local_addr()))
        .body(Body::empty())
        .expect("a request");
    let cancel = CancellationToken::new();
    let sent = handle.spawn(client.send(
        request,
        SendOptions {
            deadline: None,
            cancel: Some(cancel.clone()),
        },
    ));
    until(handle, ready).await;
    cancel.cancel();
    assert!(matches!(
        sent.await.expect("the send ran"),
        Err(HttpError::Cancelled)
    ));
    server.shutdown(Duration::from_secs(1)).await;
}

#[test]
fn a_job_waiting_for_a_thread_is_dropped_with_its_request() {
    run(|handle| async move {
        let (release, held) = mpsc::channel::<()>();
        let taken = Arc::new(AtomicBool::new(false));
        let started = Arc::clone(&taken);
        let blocker = handle
            .spawn_blocking(move || {
                started.store(true, Ordering::SeqCst);
                let _ = held.recv();
            })
            .expect("the one thread takes it");
        until(&handle, &taken).await;

        let seen = Arc::new(Seen::default());
        request_and_leave(&handle, &seen, &seen.accepted).await;
        until(&handle, &seen.dropped).await;
        assert!(!seen.ran.load(Ordering::SeqCst), "it never had a thread");

        release.send(()).expect("the blocker waits");
        blocker.await.expect("the blocker ends");
    });
}

#[test]
fn a_job_that_has_started_runs_on_after_its_request_ends() {
    run(|handle| async move {
        let (finish, wait) = mpsc::channel();
        let seen = Arc::new(Seen {
            finish: Mutex::new(Some(wait)),
            ..Seen::default()
        });
        request_and_leave(&handle, &seen, &seen.ran).await;
        assert!(!seen.finished.load(Ordering::SeqCst));
        finish.send(()).expect("the job waits");
        until(&handle, &seen.finished).await;
    });
}
