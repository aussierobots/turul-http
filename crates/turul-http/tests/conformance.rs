//! The transport conformance checks over the sockets of each backend, on both runtime flavours, in the clear and,
//! with the `tls` feature, over TLS.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

use turul_http::conformance::{CHECKS, SocketTransport, Transport, within};
#[cfg(feature = "tls")]
use turul_http::tls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
#[cfg(feature = "tls")]
use turul_http::tls::rustls::{ClientConfig, RootCertStore, ServerConfig, crypto};
use turul_rt::net::TcpListener;
use turul_rt::{BoxFuture, Runtime};

fn listen() -> BoxFuture<'static, io::Result<TcpListener>> {
    Box::pin(TcpListener::bind(([127, 0, 0, 1], 0).into()))
}

/// Runs every check on every backend and flavour, over the transport `make` gives for each runtime.
fn run_checks(make: impl Fn(&Runtime) -> Box<dyn Transport>) {
    let mut failed = Vec::new();
    for backend in ["native", "tokio"] {
        for (flavour, workers) in [("multi-thread", Some(4)), ("current-thread", None)] {
            let builder = || Runtime::builder().backend(backend);
            let runtime = match workers {
                // With a computing worker, so that native has a class to tell apart. Some of native's candidate
                // schedulers, chosen by the variable, keep none.
                Some(workers) => builder()
                    .worker_threads(workers)
                    .compute_workers(1)
                    .build()
                    .or_else(
                        |refused| match std::env::var_os("TURUL_RT_NATIVE_CANDIDATE") {
                            Some(_) => builder().worker_threads(workers).build(),
                            None => Err(refused),
                        },
                    ),
                None => builder().current_thread().build(),
            }
            .expect("the runtime builds");
            let transport = make(&runtime);
            let transport = transport.as_ref();
            for check in CHECKS {
                let run = AssertUnwindSafe(|| {
                    runtime.block_on(within(transport, (check.run)(transport)))
                });
                if catch_unwind(run).is_err() {
                    failed.push(format!("{} on {backend} {flavour}", check.name));
                }
            }
        }
    }
    assert!(failed.is_empty(), "transport checks failed: {failed:?}");
}

#[test]
fn every_check_passes_on_every_backend_and_flavour() {
    run_checks(|runtime| {
        Box::new(SocketTransport::new(
            runtime.handle(),
            runtime.net(),
            listen as fn() -> BoxFuture<'static, io::Result<TcpListener>>,
        ))
    });
}

#[cfg(feature = "tls")]
#[test]
fn every_check_passes_over_tls() {
    run_checks(|runtime| {
        let (server, client) = loopback_tls();
        Box::new(turul_http::conformance::TlsSocketTransport::new(
            runtime.handle(),
            runtime.net(),
            listen as fn() -> BoxFuture<'static, io::Result<TcpListener>>,
            server,
            client,
        ))
    });
}

#[cfg(feature = "tls")]
/// A server's configuration with a fresh certificate for the loopback address, and a client's that trusts it.
fn loopback_tls() -> (std::sync::Arc<ServerConfig>, std::sync::Arc<ClientConfig>) {
    let made = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
    let certificate = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let provider = std::sync::Arc::new(crypto::aws_lc_rs::default_provider());
    let server = ServerConfig::builder_with_provider(std::sync::Arc::clone(&provider))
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
    (std::sync::Arc::new(server), std::sync::Arc::new(client))
}
