//! The `fetch` client in a browser, against `scripts/host-test-server.py`. `scripts/check-wasm.sh` runs it.
#![cfg(all(feature = "fetch", target_arch = "wasm32", target_os = "unknown"))]

use std::future::poll_fn;
use std::pin::Pin;
use std::time::Duration;

use http_body::Body as _;
use turul_http::fetch::FetchClient;
use turul_http::http::HeaderValue;
use turul_http::{Body, Bytes, HeaderMap, HttpClient, HttpError, Method, Request, SendOptions};
use turul_rt::{CancellationToken, Runtime};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

/// Where the test server listens; the address is fixed when the test is built.
const SERVER: &str = match option_env!("HOST_TEST_SERVER") {
    Some(server) => server,
    None => "http://127.0.0.1:18440",
};

fn get(path: &str) -> Request<Body> {
    Request::get(format!("{SERVER}{path}"))
        .body(Body::empty())
        .expect("a request")
}

/// A count the server keeps.
async fn count(client: &FetchClient, path: &str) -> String {
    let response = client
        .send(get(path), SendOptions::default())
        .await
        .expect("an answer");
    let bytes = response.into_body().collect(64).await.expect("a body");
    String::from_utf8_lossy(&bytes).into_owned()
}

#[wasm_bindgen_test]
async fn echoes_a_body_and_headers() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let client = FetchClient::new(runtime.handle());
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("{SERVER}/echo"))
        .header("x-ask", "this")
        .body(Body::full("hello"))
        .expect("a request");
    let response = client
        .send(request, SendOptions::default())
        .await
        .expect("an answer");
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-answer"], "this");
    let bytes = response.into_body().collect(1024).await.expect("a body");
    assert_eq!(&bytes[..], b"hello");
}

#[wasm_bindgen_test]
async fn events_arrive_as_they_are_sent() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let handle = runtime.handle();
    let client = FetchClient::new(handle.clone());
    let started = handle.now();
    let response = client
        .send(get("/events"), SendOptions::default())
        .await
        .expect("an answer");
    let head = handle.now() - started;
    let bytes = response.into_body().collect(1024).await.expect("a body");
    let all = handle.now() - started;
    assert_eq!(bytes.len(), 5 * "data: 0\n\n".len());
    assert!(
        head < Duration::from_millis(500),
        "the head waited for the body: {head:?}"
    );
    assert!(
        all >= Duration::from_millis(800),
        "the events were not spread: {all:?}"
    );
}

#[wasm_bindgen_test]
async fn a_deadline_ends_the_wait() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let handle = runtime.handle();
    let client = FetchClient::new(handle.clone());
    let options = SendOptions {
        deadline: Some(handle.now() + Duration::from_millis(300)),
        cancel: None,
    };
    let result = client.send(get("/slow"), options).await;
    assert!(matches!(result, Err(HttpError::Timeout)));
}

#[wasm_bindgen_test]
async fn dropping_the_body_aborts_the_request() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let handle = runtime.handle();
    let client = FetchClient::new(handle.clone());
    let before = count(&client, "/left").await;
    let response = client
        .send(get("/forever"), SendOptions::default())
        .await
        .expect("an answer");
    handle
        .sleep_until(handle.now() + Duration::from_millis(300))
        .await;
    drop(response);
    handle
        .sleep_until(handle.now() + Duration::from_millis(1500))
        .await;
    assert_ne!(
        count(&client, "/left").await,
        before,
        "the server still has its reader"
    );
}

#[wasm_bindgen_test]
async fn cancelling_ends_the_wait_and_aborts_the_request() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let handle = runtime.handle();
    let client = FetchClient::new(handle.clone());
    let before = count(&client, "/let-go").await;
    let token = CancellationToken::new();
    let stopper = token.clone();
    let later = handle.clone();
    drop(handle.spawn(async move {
        later
            .sleep_until(later.now() + Duration::from_millis(300))
            .await;
        stopper.cancel();
    }));
    let cancelled = || SendOptions {
        deadline: None,
        cancel: Some(token.clone()),
    };
    let result = client.send(get("/hold"), cancelled()).await;
    assert!(matches!(result, Err(HttpError::Cancelled)));
    // A token already cancelled ends a request before it is made.
    let result = client.send(get("/hold"), cancelled()).await;
    assert!(matches!(result, Err(HttpError::Cancelled)));
    handle
        .sleep_until(handle.now() + Duration::from_millis(500))
        .await;
    assert_ne!(
        count(&client, "/let-go").await,
        before,
        "the server still has its caller"
    );
}

/// A browser neither sends a request's trailers nor shows a response's. The data crosses both ways and the body ends
/// cleanly.
#[wasm_bindgen_test]
async fn trailers_do_not_cross_a_browser() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let client = FetchClient::new(runtime.handle());
    let (sender, body) = Body::channel(2, 1024);
    sender.send(Bytes::from("ping")).await.expect("room");
    let mut trailers = HeaderMap::new();
    trailers.insert("x-checksum", HeaderValue::from_static("from-page"));
    sender.send_trailers(trailers).await.expect("room");
    drop(sender);
    let request = Request::post(format!("{SERVER}/trailers"))
        .body(body)
        .expect("a request");
    let response = client
        .send(request, SendOptions::default())
        .await
        .expect("an answer");
    let mut body = response.into_body();
    let mut data = Vec::new();
    while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        let bytes = frame.expect("a clean body").into_data();
        data.extend_from_slice(&bytes.expect("data and no trailers"));
    }
    // What the server says reached it.
    assert_eq!(data, b"ping, trailer none");
}

#[wasm_bindgen_test]
async fn nothing_listening_is_a_connect_failure() {
    let runtime = Runtime::builder().build().expect("the runtime builds");
    let client = FetchClient::new(runtime.handle());
    let request = Request::get("http://127.0.0.1:1/")
        .body(Body::empty())
        .expect("a request");
    let result = client.send(request, SendOptions::default()).await;
    assert!(matches!(result, Err(HttpError::Connect(_))));
}
