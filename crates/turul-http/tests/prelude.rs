//! Both preludes together: every name the HTTP prelude promises is there, whatever features are on, and none of them
//! collides with the runtime's.

use turul_http::prelude::*;
use turul_rt::prelude::*;

/// Names every item, which fails to compile if one is missing or ambiguous.
#[allow(dead_code)]
struct Names {
    body: (Body, BodyError, BodySender, Bytes),
    handler: Box<dyn Handler>,
    client: (
        Box<dyn HttpClient>,
        HttpError,
        SendOptions,
        TcpConnector<Net>,
    ),
    message: (
        Request<Body>,
        Response<Body>,
        Method,
        StatusCode,
        Uri,
        HeaderMap,
    ),
    context: (HttpRequestContext, RequestId, Limits, StreamsFull),
    runtime: (Runtime, RuntimeHandle, CancellationToken, Net),
    sockets: (TcpListener, TcpStream),
}

#[test]
fn the_preludes_live_together() {
    assert_eq!(Method::GET.as_str(), "GET");
}
