//! JSON-RPC over HTTP with `turul-rpc`: the methods, and the handler that serves them.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use turul_http::hyper::{Config, Server};
use turul_http::prelude::*;
use turul_rpc::r#async::ToJsonRpcError;
use turul_rpc::dispatch::parse_json_rpc_message;
use turul_rpc::error::JsonRpcErrorObject;
use turul_rpc::{JsonRpcDispatcher, JsonRpcHandler, JsonRpcMessage, RequestParams, SessionContext};
use turul_rt::TaskClass;
use turul_rt::prelude::*;

#[derive(Debug, thiserror::Error)]
#[error("unknown method")]
pub struct Unknown;

impl ToJsonRpcError for Unknown {
    fn to_error_object(&self) -> JsonRpcErrorObject {
        JsonRpcErrorObject::method_not_found("unknown")
    }
}

struct Methods;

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
            _ => Err(Unknown),
        }
    }
}

/// `status` answers at once; `sum` computes.
pub fn methods() -> JsonRpcDispatcher<Unknown> {
    let mut methods = JsonRpcDispatcher::new();
    methods.register_methods(["status", "sum"].map(str::to_owned).to_vec(), Methods);
    methods
}

/// Serves `methods` on `listener`. `Config::default()` needs nothing said.
pub fn serve(
    listener: TcpListener,
    methods: JsonRpcDispatcher<Unknown>,
    config: Config,
) -> std::io::Result<Server> {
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
    methods: Arc<JsonRpcDispatcher<Unknown>>,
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

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}
