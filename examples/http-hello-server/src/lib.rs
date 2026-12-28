//! The handler: `/hello` answers, and anything else is `404`.

use turul_http::prelude::*;

pub async fn hello(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    match request.uri().path() {
        "/hello" => Response::new(Body::from(format!("hello from request {}", cx.request_id))),
        _ => {
            let mut missing = Response::new(Body::from("no such page"));
            *missing.status_mut() = StatusCode::NOT_FOUND;
            missing
        }
    }
}
