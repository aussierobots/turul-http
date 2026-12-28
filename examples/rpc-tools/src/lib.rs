//! JSON-RPC over HTTP with `turul-rpc`: the methods, and the handler that serves them.

use std::sync::Arc;

use turul_http::hyper::{Config, Server};
use turul_http::prelude::*;
use turul_rpc::JsonRpcMessage;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::prelude::{
    JsonRpcDispatcher, JsonRpcErrorObject, ToJsonRpcError, TypedError, typed,
};
use turul_rt::TaskClass;
use turul_rt::prelude::*;

/// The error of methods that cannot fail. An application's own error type says which JSON-RPC error each failure is,
/// by implementing `ToJsonRpcError`.
#[derive(Debug, thiserror::Error)]
pub enum Failure {}

impl ToJsonRpcError for Failure {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        match *self {}
    }
}

/// What the dispatcher of typed functions answers failures with.
pub type Methods = JsonRpcDispatcher<TypedError<Failure>>;

async fn readiness(_: ()) -> Result<&'static str, Failure> {
    Ok("ready")
}

async fn sum(_: ()) -> Result<u64, Failure> {
    Ok((1..=1_000_000).sum())
}

/// `status` answers at once; `sum` computes. Parameters a method does not take are answered `-32602`, and a method
/// that is not registered `-32601`.
pub fn methods() -> Methods {
    let mut methods = Methods::new();
    methods.register_method("status".into(), typed(readiness));
    methods.register_method("sum".into(), typed(sum));
    methods
}

/// Serves `methods` on `listener`. `Config::default()` needs nothing said.
pub fn serve(listener: TcpListener, methods: Methods, config: Config) -> std::io::Result<Server> {
    let methods = Arc::new(methods);
    let handler = move |request, cx| answer(Arc::clone(&methods), request, cx);
    // snippet:begin server
    let server = Server::builder()
        .listener(listener)
        .handler(handler)
        .config(config) // left out, the defaults apply
        .build()?;
    // snippet:end server
    Ok(server)
}

async fn answer(
    methods: Arc<Methods>,
    request: Request<Body>,
    cx: HttpRequestContext,
) -> Response<Body> {
    // The server's body limit bounds this as well.
    let body = request.into_body().collect(usize::MAX).await.ok();
    let Some(body) = body.and_then(|body| String::from_utf8(body.to_vec()).ok()) else {
        return status(StatusCode::BAD_REQUEST);
    };
    match dispatch(methods, body, &cx).await {
        Ok(Some(reply)) => Response::new(Body::from(reply)),
        Ok(None) => status(StatusCode::ACCEPTED),
        Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// Answers one body. A single call is parsed once, here. A framework knows from the method which call computes, and
/// says so where it dispatches: whoever writes the methods says nothing to the transport. A batch, a notification or a
/// body that is no message goes to the dispatcher whole, which parses it again, unclassified.
async fn dispatch(
    methods: Arc<Methods>,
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

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}
