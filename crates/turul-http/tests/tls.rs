//! The server and client over TLS, over loopback on each backend.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_io::AsyncRead;
use turul_http::hyper::{Client, Config, Server};
use turul_http::tls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use turul_http::tls::rustls::server::WebPkiClientVerifier;
use turul_http::tls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};
use turul_http::tls::{TlsConnector, TlsListener};
use turul_http::{
    Body, HttpClient, HttpError, Request, RequestContext, Response, SendOptions, TcpConnector, Uri,
};
use turul_rt::net::{Net, TcpListener, TcpStream};
use turul_rt::{Runtime, RuntimeHandle};

/// Runs `check` on every backend.
fn run<F: std::future::Future>(check: impl Fn(RuntimeHandle) -> F) {
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .worker_threads(2)
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(async {
            handle
                .clone()
                .timeout(Duration::from_secs(30), check(handle))
                .await
                .expect("finished within its limit");
        })
    }
}

/// A server's configuration with a fresh certificate for `localhost`, and a client's that trusts it.
fn configs() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let certificate = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(certificate).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (Arc::new(server), Arc::new(client))
}

/// A certificate for one client, as `(certificate, key)`.
fn identity(name: &str) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let made = rcgen::generate_simple_self_signed([name.to_owned()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    (made.cert.der().clone(), PrivateKeyDer::from(key))
}

/// A server that asks for a certificate `trusted` signed, or also takes a client without one when `optional`, and a
/// client that trusts the server and presents `presented`.
fn mutual(
    trusted: CertificateDer<'static>,
    optional: bool,
    presented: Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>,
) -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let (certificate, key) = identity("localhost");
    let provider = Arc::new(crypto::aws_lc_rs::default_provider());
    let mut clients = RootCertStore::empty();
    clients.add(trusted).unwrap();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(clients), Arc::clone(&provider));
    let verifier = if optional {
        verifier.allow_unauthenticated()
    } else {
        verifier
    };
    let server = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier.build().unwrap())
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(certificate).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots);
    let client = match presented {
        Some((certificate, key)) => client
            .with_client_auth_cert(vec![certificate], key)
            .unwrap(),
        None => client.with_no_client_auth(),
    };
    (Arc::new(server), Arc::new(client))
}

/// Starts a server that answers with the client's certificate, or with nothing, and counts the requests it is given.
async fn start_naming(server: Arc<ServerConfig>, handled: Arc<AtomicUsize>) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    let name = move |_: Request<Body>, cx: RequestContext| {
        handled.fetch_add(1, Ordering::SeqCst);
        let own = cx.peer_certificates().first().cloned().unwrap_or_default();
        async move { Response::new(Body::from(own)) }
    };
    Server::builder()
        .listener(TlsListener::new(listener, server).unwrap())
        .handler(name)
        .build()
        .unwrap()
}

async fn named(config: Arc<ClientConfig>, address: SocketAddr) -> Result<Vec<u8>, HttpError> {
    let response = client(config)
        .send(post("https", address, Vec::new()), SendOptions::default())
        .await?;
    Ok(response
        .into_body()
        .collect(1 << 16)
        .await
        .unwrap()
        .to_vec())
}

#[test]
fn a_handler_sees_the_certificate_of_a_client_that_proved_it() {
    run(|_| async move {
        let (certificate, key) = identity("a-client");
        let der = certificate.to_vec();
        let (server_config, client_config) =
            mutual(certificate.clone(), false, Some((certificate, key)));
        let handled = Arc::default();
        let server = start_naming(server_config, Arc::clone(&handled)).await;
        let seen = named(client_config, server.local_addr()).await.unwrap();
        assert_eq!(seen, der);
    })
}

#[test]
fn a_client_without_a_trusted_certificate_never_reaches_the_handler() {
    run(|_| async move {
        let (trusted, _) = identity("a-client");
        for presented in [None, Some(identity("a-stranger"))] {
            let (server_config, client_config) = mutual(trusted.clone(), false, presented);
            let handled = Arc::new(AtomicUsize::new(0));
            let server = start_naming(server_config, Arc::clone(&handled)).await;
            // With TLS 1.3 a client may finish its handshake before the server has refused it, so the refusal is seen
            // while connecting or on the request.
            let refused = named(client_config, server.local_addr()).await;
            assert!(refused.is_err(), "{refused:?}");
            assert_eq!(handled.load(Ordering::SeqCst), 0);
        }
    })
}

#[test]
fn an_optional_certificate_may_be_left_out() {
    run(|_| async move {
        let (trusted, _) = identity("a-client");
        let (server_config, client_config) = mutual(trusted, true, None);
        let server = start_naming(server_config, Arc::default()).await;
        let seen = named(client_config, server.local_addr()).await.unwrap();
        assert!(seen.is_empty());
    })
}

#[test]
fn a_certificate_for_another_name_is_a_connect_error() {
    run(|_| async move {
        // The certificate is for `localhost`, and the address asked for is not.
        let (server_config, client_config) = configs();
        let server = start(server_config, Config::default()).await;
        let uri: Uri = format!("https://{}/", server.local_addr()).parse().unwrap();
        let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let refused = client(client_config)
            .send(request, SendOptions::default())
            .await;
        assert!(matches!(refused, Err(HttpError::Connect(_))), "{refused:?}");
    })
}

#[test]
fn a_configuration_offering_another_protocol_is_refused() {
    run(|_| async move {
        let (server_config, client_config) = configs();
        for offered in [
            vec![b"h2".to_vec()],
            vec![b"h2".to_vec(), b"http/1.1".to_vec()],
        ] {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
            let mut server = (*server_config).clone();
            server.alpn_protocols.clone_from(&offered);
            assert!(TlsListener::new(listener, Arc::new(server)).is_err());
            let mut client = (*client_config).clone();
            client.alpn_protocols = offered;
            assert!(TlsConnector::new(Net::current().unwrap(), Arc::new(client)).is_err());
        }
        let mut http1 = (*client_config).clone();
        http1.alpn_protocols = vec![b"http/1.1".to_vec()];
        assert!(TlsConnector::new(Net::current().unwrap(), Arc::new(http1)).is_ok());
    })
}

async fn echo(request: Request<Body>, _: RequestContext) -> Response<Body> {
    Response::new(request.into_body())
}

async fn start(server: Arc<ServerConfig>, config: Config) -> Server {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
    Server::builder()
        .listener(TlsListener::new(listener, server).unwrap())
        .handler(echo)
        .config(config)
        .build()
        .unwrap()
}

fn client(config: Arc<ClientConfig>) -> Client<TlsConnector<Net>> {
    let net = Net::current().expect("inside a runtime");
    Client::builder()
        .connector(TlsConnector::new(net, config).unwrap())
        .build()
        .unwrap()
}

fn post(scheme: &str, address: SocketAddr, body: Vec<u8>) -> Request<Body> {
    let uri: Uri = format!("{scheme}://localhost:{}/", address.port())
        .parse()
        .unwrap();
    Request::builder()
        .method("POST")
        .uri(uri)
        .body(Body::from(body))
        .unwrap()
}

async fn echoed(client: &impl HttpClient, address: SocketAddr, body: Vec<u8>) {
    let response = client
        .send(post("https", address, body.clone()), SendOptions::default())
        .await
        .unwrap();
    let back = response.into_body().collect(2 << 20).await.unwrap();
    assert!(back[..] == body[..], "{} of {}", back.len(), body.len());
}

#[test]
fn a_body_of_many_records_goes_both_ways_and_the_connection_is_reused() {
    run(|_| async move {
        let (server_config, client_config) = configs();
        let server = start(server_config, Config::default()).await;
        let client = client(client_config);
        let body: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8).collect();
        echoed(&client, server.local_addr(), body).await;
        echoed(&client, server.local_addr(), b"again".to_vec()).await;
        assert_eq!(client.idle_connections(), 1);
    })
}

#[test]
fn a_certificate_the_client_does_not_trust_is_a_connect_error() {
    run(|_| async move {
        let (server_config, _) = configs();
        let (_, other_trust) = configs();
        let server = start(server_config, Config::default()).await;
        let refused = client(other_trust)
            .send(
                post("https", server.local_addr(), Vec::new()),
                SendOptions::default(),
            )
            .await;
        assert!(matches!(refused, Err(HttpError::Connect(_))), "{refused:?}");
    })
}

#[test]
fn a_connector_without_tls_refuses_https_and_sends_nothing() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let address = listener.local_addr().unwrap();
        let plain = Client::builder()
            .connector(TcpConnector::new(Net::current().unwrap()))
            .build()
            .unwrap();
        let refused = plain
            .send(
                post("https", address, b"secret".to_vec()),
                SendOptions::default(),
            )
            .await;
        assert!(
            matches!(refused, Err(HttpError::InvalidRequest(_))),
            "{refused:?}"
        );
    })
}

#[test]
fn a_tls_connector_sends_http_in_the_clear() {
    run(|_| async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await.unwrap();
        let server = Server::builder()
            .listener(listener)
            .handler(echo)
            .build()
            .unwrap();
        let (_, client_config) = configs();
        let response = client(client_config)
            .send(
                post("http", server.local_addr(), b"plain".to_vec()),
                SendOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            &response.into_body().collect(16).await.unwrap()[..],
            b"plain"
        );
    })
}

#[test]
fn a_peer_that_never_handshakes_holds_up_no_one_and_is_closed() {
    run(|_| async move {
        let (server_config, client_config) = configs();
        let config = Config {
            header_read_timeout: Some(Duration::from_millis(300)),
            ..Config::default()
        };
        let server = start(server_config, config).await;
        let address = server.local_addr();
        let mut silent: TcpStream = TcpStream::connect("127.0.0.1", address.port())
            .await
            .unwrap();
        echoed(&client(client_config), address, b"served".to_vec()).await;
        let mut byte = [0];
        let read =
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut silent).poll_read(cx, &mut byte))
                .await;
        assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    })
}
