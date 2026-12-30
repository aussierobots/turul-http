//! `/slow` answers after a while, and any other path opens a stream that stays idle until the server shuts down.

use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{EventStream, StreamConfig};

pub async fn serve(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    match request.uri().path() {
        "/slow" => {
            sleep(Duration::from_millis(300)).await;
            Response::new(Body::from("finished"))
        }
        _ => {
            let (sender, response) = EventStream::response(StreamConfig::default(), cx.shutdown());
            // The sender stays on the request scope, so the stream is open and idle until shutdown ends it.
            cx.spawn(async move { sender.closed().await });
            response
        }
    }
}
