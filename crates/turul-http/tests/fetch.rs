//! The `fetch` client in a browser, against `scripts/host-test-server.py`. `scripts/check-wasm.sh` runs it.
#![cfg(all(feature = "fetch", target_arch = "wasm32", target_os = "unknown"))]

use std::time::Duration;

use turul_http::fetch::FetchClient;
use turul_http::{Body, HttpClient, HttpError, Method, Request, SendOptions};
use turul_rt::Runtime;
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

async fn left(client: &FetchClient) -> String {
    let response = client
        .send(get("/left"), SendOptions::default())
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
    let before = left(&client).await;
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
        left(&client).await,
        before,
        "the server still has its reader"
    );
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
