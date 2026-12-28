//! A JSON endpoint: it reads the body with a size limit, parses it, and answers with JSON. A body that is not JSON
//! gets a 400.

use serde_json::{Value, json};
use turul_http::http::header::{CONTENT_TYPE, HeaderValue};
use turul_http::prelude::*;

pub async fn echo(request: Request<Body>, _cx: HttpRequestContext) -> Response<Body> {
    let bytes = match request.into_body().collect(64 * 1024).await {
        Ok(bytes) => bytes,
        Err(error) => {
            let status = match error {
                BodyError::TooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::BAD_REQUEST,
            };
            return reply(status, json!({"error": error.to_string()}));
        }
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => reply(StatusCode::OK, json!({"echo": value, "bytes": bytes.len()})),
        Err(error) => reply(StatusCode::BAD_REQUEST, json!({"error": error.to_string()})),
    }
}

fn reply(status: StatusCode, value: Value) -> Response<Body> {
    let mut response = Response::new(Body::from(value.to_string()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}
