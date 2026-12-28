//! The application on its defaults, then over TLS with a limit on streams. The test's own method, `watched`, says when
//! its producer has stopped.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use example_rpc_stream::{Unknown, serve, streams};
use futures_core::Stream;
use futures_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use futures_rustls::rustls::{self, RootCertStore, crypto};
use serde_json::{Value, json};
use turul_http::hyper::{Client, Config};
use turul_http::prelude::*;
use turul_http::tls::{TlsConnector, TlsListener};
use turul_rpc::RequestId as RpcRequestId;
use turul_rpc::prelude::{
    JsonRpcFrame, RequestParams, SessionContext, StreamingJsonRpcDispatcher,
    StreamingJsonRpcHandler,
};
use turul_rt::Runtime;
use turul_rt::prelude::*;
use turul_sse::{EventReader, StreamConfig};

type Error = Box<dyn std::error::Error>;

/// How many `watched` producers there are.
#[derive(Clone, Default)]
struct Producing(Arc<AtomicUsize>);

/// An endless stream of progress, counted for as long as its producer keeps it.
struct Watched(Producing, u64);

impl Drop for Watched {
    fn drop(&mut self) {
        (self.0).0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Stream for Watched {
    type Item = Result<JsonRpcFrame, Unknown>;

    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.1 += 1;
        Poll::Ready(Some(Ok(JsonRpcFrame::Notification {
            method: "progress".into(),
            params: Some(json!({ "step": self.1 })),
        })))
    }
}

struct Watching(Producing);

#[async_trait]
impl StreamingJsonRpcHandler for Watching {
    type Error = Unknown;

    async fn handle_streaming(
        &self,
        _method: &str,
        _params: Option<RequestParams>,
        _session: Option<SessionContext>,
        _id: RpcRequestId,
    ) -> Pin<Box<dyn Stream<Item = Result<JsonRpcFrame, Unknown>> + Send>> {
        (self.0).0.fetch_add(1, Ordering::SeqCst);
        Box::pin(Watched(self.0.clone(), 0))
    }
}

fn methods(producing: &Producing) -> StreamingJsonRpcDispatcher<Unknown> {
    let mut methods = streams();
    methods.register_streaming_method("watched".into(), Watching(producing.clone()));
    methods
}

async fn call(client: &impl HttpClient, url: &str, method: &str) -> Result<Response<Body>, Error> {
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method });
    let request = Request::builder()
        .method(Method::POST)
        .uri(url)
        .body(Body::from(message.to_string()))?;
    Ok(client.send(request, SendOptions::default()).await?)
}

async fn next(events: &mut EventReader) -> Result<Option<Value>, Error> {
    match events.next().await {
        Some(event) => Ok(Some(serde_json::from_str(&event?.data)?)),
        None => Ok(None),
    }
}

fn progress(step: u64) -> Value {
    json!({ "jsonrpc": "2.0", "method": "progress", "params": { "step": step } })
}

fn done() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "result": "done" })
}

async fn stopped(producing: &Producing) {
    let runtime = RuntimeHandle::current();
    while producing.0.load(Ordering::SeqCst) != 0 {
        runtime
            .sleep_until(runtime.now() + Duration::from_millis(5))
            .await;
    }
}

/// Runs a test on the backend `TURUL_BACKEND` names, and bounds its waits, so that a fault fails it instead of
/// hanging it.
fn run(test: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
    let runtime = Runtime::builder().build()?;
    let handle = runtime.handle();
    runtime.block_on(async move { handle.timeout(Duration::from_secs(60), test).await? })
}

#[test]
fn a_stream_ends_by_itself_or_when_its_client_leaves() -> Result<(), Error> {
    run(async {
        let producing = Producing::default();
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
        let server = serve(
            listener,
            methods(&producing),
            Config::default(),
            StreamConfig::default(),
        )?;
        let client = Client::builder()
            .connector(TcpConnector::new(Net::current()?))
            .build()?;
        let url = format!("http://{}/rpc", server.local_addr());

        let response = call(&client, &url, "count").await?;
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let mut events = EventReader::new(response.into_body());
        for expected in [progress(1), progress(2), progress(3), done()] {
            assert_eq!(next(&mut events).await?, Some(expected));
        }
        assert_eq!(next(&mut events).await?, None);
        assert_eq!(
            client.idle_connections(),
            1,
            "a finished stream leaves its connection"
        );

        let response = call(&client, &url, "watched").await?;
        let mut events = EventReader::new(response.into_body());
        assert_eq!(next(&mut events).await?, Some(progress(1)));
        drop(events);
        stopped(&producing).await;

        // The application's own endless stream, left after its first event.
        let response = call(&client, &url, "watch").await?;
        let mut events = EventReader::new(response.into_body());
        assert_eq!(next(&mut events).await?, Some(progress(1)));
        drop(events);

        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}

/// A certificate for `localhost` made for this run, the server's configuration with it, and a client's that trusts it.
fn tls() -> Result<(Arc<rustls::ServerConfig>, Arc<rustls::ClientConfig>), Error> {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()])?;
    let certificate = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)?;
    let mut roots = RootCertStore::empty();
    roots.add(certificate)?;
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok((Arc::new(server), Arc::new(client)))
}

#[test]
fn over_tls_a_second_stream_is_refused_and_shutdown_ends_the_first() -> Result<(), Error> {
    run(async {
        let producing = Producing::default();
        let (server_tls, client_tls) = tls()?;
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
        let server = serve(
            TlsListener::new(listener, server_tls)?,
            methods(&producing),
            Config {
                max_streams: Some(1),
                ..Config::default()
            },
            StreamConfig {
                capacity: 4,
                keep_alive: Duration::from_secs(5),
                send_grace: Duration::from_secs(2),
                ..StreamConfig::default()
            },
        )?;
        let client = Client::builder()
            .connector(TlsConnector::new(Net::current()?, client_tls)?)
            .build()?;
        let url = format!("https://localhost:{}/rpc", server.local_addr().port());

        let response = call(&client, &url, "watched").await?;
        assert_eq!(response.status(), StatusCode::OK);
        let refused = call(&client, &url, "watched").await?;
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);

        let mut events = EventReader::new(response.into_body());
        assert_eq!(next(&mut events).await?, Some(progress(1)));
        let reading = RuntimeHandle::current().spawn(async move {
            while let Some(event) = events.next().await {
                event?;
            }
            Ok::<_, turul_sse::ReadError>(())
        });
        // A stream that watches for shutdown ends cleanly, well within the grace.
        server.shutdown(Duration::from_secs(5)).await;
        reading.await??;
        stopped(&producing).await;
        Ok(())
    })
}
