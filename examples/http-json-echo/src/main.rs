//! A JSON endpoint: it reads the body with a size limit, parses it, and answers with JSON. A body that is not JSON
//! gets a 400.

use std::time::Duration;

use serde_json::{Value, json};

use turul_http::http::header::{CONTENT_TYPE, HeaderValue};
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

async fn echo(request: Request<Body>, _cx: HttpRequestContext) -> Response<Body> {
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

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Bounds every wait in `run`, so that a fault fails the run instead of hanging it.
    RuntimeHandle::current()
        .timeout(Duration::from_secs(60), run())
        .await?
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder().listener(listener).handler(echo).build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let uri: Uri = format!("http://{}/", server.local_addr()).parse()?;

    for (body, expected) in [
        (r#"{"name":"turul","tags":[1,2]}"#, StatusCode::OK),
        ("not json", StatusCode::BAD_REQUEST),
    ] {
        let request = Request::builder()
            .method(Method::POST)
            .uri(uri.clone())
            .body(Body::from(body))?;
        let response = client.send(request, SendOptions::default()).await?;
        let status = response.status();
        let text = response.into_body().collect(4096).await?;
        println!("{status}: {}", String::from_utf8_lossy(&text));
        assert_eq!(status, expected);
    }
    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}
