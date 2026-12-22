//! One process runs a tokio runtime and a native runtime together: each task sees its own runtime as current, handles
//! cross between them, a task of one joins a task of the other, a channel carries values from one to the other, and a
//! server on one serves a client on the other. A socket stays with the runtime that made it.

use std::io::ErrorKind;
use std::time::Duration;

use turul_http::hyper::{Client, Server};
use turul_http::{Body, HttpClient, Request, RequestContext, Response, SendOptions, TcpConnector};
use turul_rt::net::{Net, TcpListener};
use turul_rt::sync::mpsc;
use turul_rt::{Runtime, RuntimeHandle};

fn runtime(backend: &str) -> Runtime {
    Runtime::builder()
        .backend(backend)
        .worker_threads(2)
        .build()
        .expect("the runtime builds")
}

async fn hello(_: Request<Body>, _: RequestContext) -> Response<Body> {
    Response::new(Body::from("hello"))
}

async fn listener() -> TcpListener {
    TcpListener::bind(([127, 0, 0, 1], 0).into())
        .await
        .expect("a listener")
}

#[test]
fn each_task_sees_its_own_runtime_and_tasks_join_across_runtimes() {
    let tokio = runtime("tokio");
    let native = runtime("native");
    let (tokio_handle, native_handle) = (tokio.handle(), native.handle());
    assert_ne!(tokio_handle, native_handle);

    let seen = tokio.block_on({
        let (tokio_handle, native_handle) = (tokio_handle.clone(), native_handle.clone());
        async move {
            let here = RuntimeHandle::current() == tokio_handle;
            // A task of the native runtime, joined from a tokio task, sees the native runtime, and the tokio task is
            // current again afterwards.
            let there = native_handle
                .spawn({
                    let native_handle = native_handle.clone();
                    async move { RuntimeHandle::current() == native_handle }
                })
                .await
                .expect("the native task ends");
            (here, there, RuntimeHandle::current() == tokio_handle)
        }
    });
    assert_eq!(seen, (true, true, true));

    // The same from the native side.
    let seen = native.block_on({
        let (tokio_handle, native_handle) = (tokio_handle.clone(), native_handle.clone());
        async move {
            let here = RuntimeHandle::current() == native_handle;
            let there = tokio_handle
                .spawn({
                    let tokio_handle = tokio_handle.clone();
                    async move { RuntimeHandle::current() == tokio_handle }
                })
                .await
                .expect("the tokio task ends");
            (here, there, RuntimeHandle::current() == native_handle)
        }
    });
    assert_eq!(seen, (true, true, true));
}

#[test]
fn a_channel_carries_values_between_the_runtimes() {
    let tokio = runtime("tokio");
    let native = runtime("native");
    let (sender, receiver) = mpsc::channel::<u32>(8);
    let producer = native.handle().spawn(async move {
        for value in 0..100 {
            sender.send(value).await.expect("the receiver is open");
        }
    });
    let total = tokio.block_on(async move {
        let mut total = 0;
        while let Some(value) = receiver.recv().await {
            total += value;
        }
        total
    });
    native.block_on(producer).expect("the producer ends");
    assert_eq!(total, (0..100).sum());
}

#[test]
fn a_server_on_one_backend_serves_a_client_on_another() {
    let (native, tokio) = (runtime("native"), runtime("tokio"));
    let server = native.block_on(async {
        Server::builder()
            .listener(listener().await)
            .handler(hello)
            .build()
            .expect("a server")
    });
    let uri: turul_http::Uri = format!("http://{}/", server.local_addr())
        .parse()
        .expect("a uri");
    let text = tokio.block_on(async {
        let net = Net::current().expect("inside a runtime");
        let client = Client::builder()
            .connector(TcpConnector::new(net))
            .build()
            .expect("a client");
        let request = Request::builder()
            .uri(uri)
            .body(Body::empty())
            .expect("a request");
        let response = client
            .send(request, SendOptions::default())
            .await
            .expect("an answer");
        response.into_body().collect(64).await.expect("a body")
    });
    assert_eq!(&text[..], b"hello");
    native.block_on(server.shutdown(Duration::from_secs(1)));
}

#[test]
fn a_socket_is_refused_on_another_runtime_than_its_own() {
    for (own, other) in [
        ("native", "tokio"),
        ("tokio", "native"),
        ("tokio", "tokio"),
        ("native", "native"),
    ] {
        let (own, other) = (runtime(own), runtime(other));
        let refused = Server::builder()
            .listener(own.block_on(listener()))
            .handler(hello)
            .runtime(&other.handle())
            .build();
        assert_eq!(
            refused.err().expect("refused").kind(),
            ErrorKind::InvalidInput
        );
        let refused = Client::builder()
            .connector(TcpConnector::new(own.net()))
            .runtime(&other.handle())
            .build();
        assert_eq!(
            refused.err().expect("refused").kind(),
            ErrorKind::InvalidInput
        );
    }
}

/// A server whose runtime has gone answers nobody, and a client of another runtime is told so rather than left waiting.
#[test]
fn a_client_of_a_server_whose_runtime_has_gone_is_told() {
    for (of_server, of_client) in [("native", "tokio"), ("tokio", "native")] {
        let server_runtime = runtime(of_server);
        let server = server_runtime.block_on(async {
            Server::builder()
                .listener(listener().await)
                .handler(hello)
                .build()
                .expect("a server")
        });
        let uri: turul_http::Uri = format!("http://{}/", server.local_addr())
            .parse()
            .expect("a uri");
        drop(server_runtime);
        let client_runtime = runtime(of_client);
        let answer = client_runtime.block_on(async {
            let client = Client::builder()
                .connector(TcpConnector::new(Net::current().expect("inside a runtime")))
                .build()
                .expect("a client");
            let request = Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("a request");
            let options = SendOptions {
                deadline: Some(RuntimeHandle::current().now() + Duration::from_secs(5)),
                cancel: None,
            };
            client.send(request, options).await
        });
        assert!(
            matches!(&answer, Err(error) if !matches!(error, turul_http::HttpError::Timeout)),
            "{of_server} server: {:?}",
            answer.map(|response| response.status())
        );
    }
}
