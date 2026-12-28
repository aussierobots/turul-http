//! The application on its defaults and with limits, with a method of the test's own, `wait`, that only ever ends by
//! being cancelled.

use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use example_rpc_tools::{Failure, methods, serve};
use serde_json::{Value, json};
use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::prelude::*;
use turul_rpc::typed;
use turul_rt::Runtime;
use turul_rt::prelude::*;

type Error = Box<dyn std::error::Error>;

/// How many `wait` calls are running.
#[derive(Clone, Default)]
struct Waiting(Arc<AtomicUsize>);

/// Counts one call for as long as it lives, so that a cancelled call is seen to be dropped.
struct One(Waiting);

impl Drop for One {
    fn drop(&mut self) {
        (self.0).0.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn start(config: Config, waiting: &Waiting) -> Result<Server, Error> {
    let mut methods = methods();
    let waiting = waiting.clone();
    methods.register_method(
        "wait".into(),
        typed(move |(): ()| {
            let waiting = waiting.clone();
            async move {
                waiting.0.fetch_add(1, Ordering::SeqCst);
                let _running = One(waiting);
                pending::<Result<Value, Failure>>().await
            }
        }),
    );
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    Ok(serve(listener, methods, config)?)
}

fn post(server: &Server, message: &Value) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(format!("http://{}/rpc", server.local_addr()))
        .body(Body::from(message.to_string()))
        .expect("a request")
}

async fn call(
    client: &impl HttpClient,
    server: &Server,
    message: Value,
) -> Result<(StatusCode, String), Error> {
    let response = client
        .send(post(server, &message), SendOptions::default())
        .await?;
    let status = response.status();
    let body = response.into_body().collect(1 << 16).await?;
    Ok((status, String::from_utf8(body.to_vec())?))
}

fn request(method: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method })
}

/// Returns once `count` calls of `wait` are running.
async fn running(waiting: &Waiting, count: usize) {
    let runtime = RuntimeHandle::current();
    while waiting.0.load(Ordering::SeqCst) != count {
        runtime
            .sleep_until(runtime.now() + Duration::from_millis(5))
            .await;
    }
}

/// Runs a test on the backend `TURUL_BACKEND` names, and bounds its waits, so that a fault fails it instead of
/// hanging it.
fn run(test: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
    let runtime = Runtime::builder().build()?;
    let handle = runtime.handle();
    runtime.block_on(async move { handle.timeout(Duration::from_secs(60), test).await? })
}

#[test]
fn the_defaults_answer_reuse_a_connection_and_drop_a_cancelled_call() -> Result<(), Error> {
    run(async {
        let waiting = Waiting::default();
        let server = start(Config::default(), &waiting).await?;
        let client = Client::builder()
            .connector(TcpConnector::new(Net::current()?))
            .build()?;

        for (method, result) in [("status", r#""ready""#), ("sum", "500000500000")] {
            let (status, reply) = call(&client, &server, request(method)).await?;
            assert_eq!(status, StatusCode::OK);
            let reply: Value = serde_json::from_str(&reply)?;
            assert_eq!(reply["result"], serde_json::from_str::<Value>(result)?);
            assert_eq!(reply["id"], 1);
        }
        for (message, code) in [
            (request("absent"), -32601),
            (
                json!({ "jsonrpc": "2.0", "id": 1, "method": "sum", "params": [1] }),
                -32602,
            ),
        ] {
            let (_, reply) = call(&client, &server, message).await?;
            assert_eq!(
                serde_json::from_str::<Value>(&reply)?["error"]["code"],
                code
            );
        }
        let notification = json!({ "jsonrpc": "2.0", "method": "status" });
        let (status, _) = call(&client, &server, notification).await?;
        assert_eq!(status, StatusCode::ACCEPTED);
        let batch = json!([request("status"), request("sum")]);
        let (status, reply) = call(&client, &server, batch).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(serde_json::from_str::<Vec<Value>>(&reply)?.len(), 2);
        assert_eq!(
            client.idle_connections(),
            1,
            "one connection served them all"
        );

        // Cancelling closes the connection, and the server drops the call.
        let cancel = CancellationToken::new();
        let options = SendOptions {
            deadline: None,
            cancel: Some(cancel.clone()),
        };
        let observed = waiting.clone();
        RuntimeHandle::current().spawn(async move {
            running(&observed, 1).await;
            cancel.cancel();
        });
        let cancelled = client.send(post(&server, &request("wait")), options).await;
        assert!(matches!(cancelled, Err(HttpError::Cancelled)));
        running(&waiting, 0).await;

        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}

#[test]
fn limits_refuse_a_large_body_and_a_second_call_and_the_deadline_ends_the_first()
-> Result<(), Error> {
    run(async {
        let waiting = Waiting::default();
        let mut config = Config {
            max_handlers: Some(1),
            request_timeout: Some(Duration::from_secs(3)),
            ..Config::default()
        };
        config.limits.max_body_bytes = 1024;
        let server = start(config, &waiting).await?;
        let client = Arc::new(
            Client::builder()
                .connector(TcpConnector::new(Net::current()?))
                .config(ClientConfig {
                    max_connections_per_authority: Some(2),
                    connect_timeout: Some(Duration::from_secs(5)),
                    ..ClientConfig::default()
                })
                .build()?,
        );

        let large =
            json!({ "jsonrpc": "2.0", "id": 1, "method": "status", "params": ["x".repeat(2048)] });
        let (status, _) = call(&*client, &server, large).await?;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

        let held = client.send(post(&server, &request("wait")), SendOptions::default());
        let held = RuntimeHandle::current().spawn(held);
        running(&waiting, 1).await;
        // The one place is taken, so even `status` is refused, without reaching the handler.
        let (status, _) = call(&*client, &server, request("status")).await?;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        // The deadline ends the call that holds the place.
        assert_eq!(held.await??.status(), StatusCode::SERVICE_UNAVAILABLE);
        running(&waiting, 0).await;

        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
