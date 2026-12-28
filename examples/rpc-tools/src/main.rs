//! JSON-RPC calls over HTTP, by `turul-rpc`: a short one, one that computes, a notification and one that only ever ends
//! by being cancelled. The calls run first against a server and client with no configuration, then against ones with
//! limits of their own.

use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::prelude::*;
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{JsonRpcDispatcher, JsonRpcHandler, JsonRpcMessage, RequestParams, SessionContext};
use turul_rt::TaskClass;
use turul_rt::prelude::*;

#[derive(Debug)]
struct Unknown;

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unknown method")
    }
}

impl std::error::Error for Unknown {}

impl ToJsonRpcError for Unknown {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        JsonRpcErrorObject::method_not_found("unknown")
    }
}

/// How many `wait` calls are running.
#[derive(Clone, Default)]
struct Waiting(Arc<AtomicUsize>);

/// Counts one `wait` call for as long as it lives, so that a cancelled call is seen to be dropped.
struct One(Waiting);

impl Drop for One {
    fn drop(&mut self) {
        (self.0).0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Methods(Waiting);

#[async_trait]
impl JsonRpcHandler for Methods {
    type Error = Unknown;

    async fn handle(
        &self,
        method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<Value, Unknown> {
        match method {
            "status" => Ok(json!("ready")),
            "sum" => Ok(json!((1..=1_000_000_u64).sum::<u64>())),
            "wait" => {
                (self.0).0.fetch_add(1, Ordering::SeqCst);
                let _running = One(self.0.clone());
                Ok(pending().await)
            }
            _ => Err(Unknown),
        }
    }

    async fn handle_notification(
        &self,
        _method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
    ) -> Result<(), Unknown> {
        Ok(())
    }
}

/// Answers one body. A single call is parsed once, here. A framework knows from the method which call computes, and says so where it
/// dispatches: the application that registers the methods says nothing to the transport. A batch, a notification or a
/// body that is no message goes to the dispatcher whole, which parses it again, unclassified.
async fn dispatch(
    methods: Arc<JsonRpcDispatcher<Unknown>>,
    body: String,
    cx: &HttpRequestContext,
) -> Result<Option<String>, JoinError> {
    let response = match parse_json_rpc_message(&body) {
        Ok(JsonRpcMessage::Request(request)) if request.method == "sum" => {
            // snippet:begin classify
            // On the request's scope, so it is cancelled with the request.
            let computed = cx
                .task()
                .class(TaskClass::Cpu)
                .spawn(async move { methods.handle_request(request).await });
            computed.await?
            // snippet:end classify
        }
        // In the handler's own future, which is dropped if the request ends.
        Ok(JsonRpcMessage::Request(request)) => methods.handle_request(request).await,
        _ => return Ok(methods.handle_batch(&body).await),
    };
    Ok(serde_json::to_string(&response).ok())
}

async fn serve(
    methods: Arc<JsonRpcDispatcher<Unknown>>,
    request: Request<Body>,
    cx: HttpRequestContext,
) -> Response<Body> {
    // The server's body limit bounds this as well.
    let Ok(body) = request.into_body().collect(usize::MAX).await else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Ok(body) = String::from_utf8(body.to_vec()) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Ok(reply) = dispatch(methods, body, &cx).await else {
        return status(StatusCode::INTERNAL_SERVER_ERROR);
    };
    match reply {
        Some(reply) => Response::new(Body::from(reply)),
        None => status(StatusCode::ACCEPTED),
    }
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}

type Error = Box<dyn std::error::Error>;

async fn start(config: Config, waiting: &Waiting) -> Result<Server, Error> {
    let mut methods = JsonRpcDispatcher::new();
    methods.register_methods(
        ["status", "sum", "wait"].map(str::to_owned).to_vec(),
        Methods(waiting.clone()),
    );
    let methods = Arc::new(methods);
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let handler = move |request, cx| serve(Arc::clone(&methods), request, cx);
    // snippet:begin server
    let server = Server::builder()
        .listener(listener)
        .handler(handler)
        .config(config) // left out, the defaults apply
        .build()?;
    // snippet:end server
    Ok(server)
}

/// Sends one message and returns the status and the reply.
async fn call(
    client: &impl HttpClient,
    server: &Server,
    message: Value,
    options: SendOptions,
) -> Result<(StatusCode, String), HttpError> {
    let mut request = Request::new(Body::from(message.to_string()));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = format!("http://{}/rpc", server.local_addr())
        .parse()
        .expect("an address makes a URI");
    let response = client.send(request, options).await?;
    let status = response.status();
    let body = response.into_body().collect(1 << 16).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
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

/// No configuration: the default limits and timeouts, one pooled connection, and a call cancelled by its caller.
async fn defaults() -> Result<(), Error> {
    let waiting = Waiting::default();
    let server = start(Config::default(), &waiting).await?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;

    for method in ["status", "sum"] {
        let (status, reply) =
            call(&client, &server, request(method), SendOptions::default()).await?;
        println!("{method}: {status} {reply}");
        assert_eq!(status, StatusCode::OK);
    }
    let notification = json!({ "jsonrpc": "2.0", "method": "status" });
    let (status, _) = call(&client, &server, notification, SendOptions::default()).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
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
    let handle = RuntimeHandle::current();
    let observed = waiting.clone();
    handle.spawn(async move {
        running(&observed, 1).await;
        cancel.cancel();
    });
    let cancelled = call(&client, &server, request("wait"), options).await;
    assert!(matches!(cancelled, Err(HttpError::Cancelled)));
    running(&waiting, 0).await;
    println!("wait: cancelled by the caller, and dropped by the server");

    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}

/// Overrides: a small body, one handler at a time, a short deadline for it, and a bounded pool.
async fn overrides() -> Result<(), Error> {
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
    let (status, _) = call(&*client, &server, large, SendOptions::default()).await?;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let (caller, address) = (Arc::clone(&client), server.local_addr());
    let held = RuntimeHandle::current().spawn(async move {
        let mut request = Request::new(Body::from(request("wait").to_string()));
        *request.method_mut() = Method::POST;
        *request.uri_mut() = format!("http://{address}/rpc").parse().expect("a URI");
        let response = caller.send(request, SendOptions::default()).await?;
        Ok::<_, HttpError>(response.status())
    });
    running(&waiting, 1).await;
    // The one place is taken, so even `status` is refused, without reaching the handler.
    let (status, _) = call(&*client, &server, request("status"), SendOptions::default()).await?;
    println!("a call over the handler limit is answered {status}");
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    // The deadline ends the call that holds the place.
    assert_eq!(held.await??, StatusCode::SERVICE_UNAVAILABLE);
    running(&waiting, 0).await;
    println!("wait: ended by the server's deadline");

    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}

#[turul_rt::main]
async fn main() -> Result<(), Error> {
    // Bounds every wait above, so that a fault fails the run instead of hanging it.
    RuntimeHandle::current()
        .timeout(Duration::from_secs(60), async {
            defaults().await?;
            overrides().await
        })
        .await?
}
