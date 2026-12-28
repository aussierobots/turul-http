//! A server to call: `/port` answers with the port the request came from, and `/stuck` never answers.

use std::future::pending;

use turul_http::prelude::*;

pub async fn serve(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    if request.uri().path() == "/stuck" {
        return pending().await;
    }
    Response::new(Body::from(
        cx.remote_addr
            .map(|addr| addr.port())
            .unwrap_or(0)
            .to_string(),
    ))
}
