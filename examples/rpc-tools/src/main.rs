//! A JSON-RPC server with no configuration, and two calls to it.

use example_rpc_tools::{methods, serve};
use turul_http::hyper::{Client, Config};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = serve(listener, methods(), Config::default())?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;

    for method in ["status", "sum"] {
        let call = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}"}}"#);
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("http://{}/rpc", server.local_addr()))
            .body(Body::from(call))?;
        let response = client.send(request, SendOptions::default()).await?;
        let reply = response.into_body().collect(1 << 16).await?;
        println!("{method}: {}", String::from_utf8_lossy(&reply));
    }

    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
