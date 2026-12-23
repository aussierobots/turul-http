//! HTTP from a browser, over `fetch`: [`FetchClient`] sends requests. The browser owns the connection and the protocol,
//! and decides which headers a page may set and which origins it may call.
//!
//! A response body is read as it arrives. A request body is collected before it is sent, since not every browser can
//! stream one.

use std::io;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Request, Response, StatusCode};
use js_sys::{Array, Promise, Reflect, Uint8Array};
use turul_rt_core::{BoxFuture, RuntimeHandle};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, ReadableStreamDefaultReader, RequestInit, WorkerGlobalScope};

use crate::race::unless;
use crate::{Body, BodyError, BodySender, HttpClient, HttpError, Limits, SendOptions};

/// Sends requests with the browser's `fetch`, from a page or a worker.
#[derive(Clone)]
pub struct FetchClient {
    runtime: RuntimeHandle,
    limits: Limits,
}

impl FetchClient {
    /// A client whose tasks and deadlines are `runtime`'s.
    pub fn new(runtime: RuntimeHandle) -> Self {
        Self {
            runtime,
            limits: Limits::default(),
        }
    }

    /// The most bytes of a request body, and of a response body frame.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

/// Aborts the request when dropped, unless it is let go: that covers a caller that stops waiting for the head, and a
/// consumer that drops the body.
struct Abort(Option<AbortController>);

impl Drop for Abort {
    fn drop(&mut self) {
        if let Some(controller) = self.0.take() {
            controller.abort();
        }
    }
}

impl HttpClient for FetchClient {
    fn send(
        &self,
        request: Request<Body>,
        options: SendOptions,
    ) -> BoxFuture<'static, Result<Response<Body>, HttpError>> {
        let client = self.clone();
        Box::pin(async move {
            let SendOptions { deadline, cancel } = options;
            let cancel = cancel.unwrap_or_default();
            if cancel.is_cancelled() {
                return Err(HttpError::Cancelled);
            }
            let exchange = client.exchange(request);
            let timed = async {
                match deadline {
                    None => Ok(exchange.await),
                    Some(deadline) => unless(client.runtime.sleep_until(deadline), exchange)
                        .await
                        .ok_or(HttpError::Timeout),
                }
            };
            let response = unless(cancel.cancelled(), timed)
                .await
                .ok_or(HttpError::Cancelled)???;
            Ok(response)
        })
    }
}

/// A JavaScript failure as text: the value does not outlive its thread, and errors must.
fn js_error(value: &JsValue) -> io::Error {
    io::Error::other(format!("{value:?}"))
}

fn protocol(value: JsValue) -> HttpError {
    HttpError::Protocol(Box::new(js_error(&value)))
}

/// `fetch` of whichever global scope this runs in.
fn fetch(request: &web_sys::Request) -> Promise {
    match web_sys::window() {
        Some(window) => window.fetch_with_request(request),
        None => js_sys::global()
            .unchecked_into::<WorkerGlobalScope>()
            .fetch_with_request(request),
    }
}

impl FetchClient {
    async fn exchange(&self, request: Request<Body>) -> Result<Response<Body>, HttpError> {
        let (parts, body) = request.into_parts();
        let body = body.collect(self.limits.max_body_bytes).await?;

        let controller = AbortController::new().map_err(protocol)?;
        let init = RequestInit::new();
        init.set_method(parts.method.as_str());
        init.set_signal(Some(&controller.signal()));
        if !body.is_empty() {
            init.set_body(&Uint8Array::from(body.as_ref()));
        }
        let abort = Abort(Some(controller));
        let outgoing = web_sys::Request::new_with_str_and_init(&parts.uri.to_string(), &init)
            .map_err(|_| HttpError::InvalidRequest("the browser refuses the method or address"))?;
        for (name, value) in &parts.headers {
            let value = value
                .to_str()
                .map_err(|_| HttpError::InvalidRequest("a header value that is not text"))?;
            outgoing
                .headers()
                .append(name.as_str(), value)
                .map_err(|_| HttpError::InvalidRequest("a header the browser refuses"))?;
        }

        // The browser does not say why it could not: refused, unreachable and forbidden by the origin look alike.
        let incoming: web_sys::Response = JsFuture::from(fetch(&outgoing))
            .await
            .map_err(|error| HttpError::Connect(js_error(&error)))?
            .unchecked_into();

        let status = StatusCode::from_u16(incoming.status())
            .map_err(|error| HttpError::Protocol(Box::new(error)))?;
        let mut response = Response::new(Body::empty());
        *response.status_mut() = status;
        for entry in js_sys::try_iter(&incoming.headers())
            .map_err(protocol)?
            .into_iter()
            .flatten()
        {
            let pair: Array = entry.map_err(protocol)?.unchecked_into();
            let (Some(name), Some(value)) = (pair.get(0).as_string(), pair.get(1).as_string())
            else {
                continue;
            };
            // The browser gives a header's bytes as one character each.
            let value: Vec<u8> = value.chars().map(|c| c as u8).collect();
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(&value),
            ) {
                response.headers_mut().append(name, value);
            }
        }
        if let Some(stream) = incoming.body() {
            let reader: ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
            let max = self.limits.max_frame_bytes;
            let (sender, body) = Body::channel(1, max);
            drop(self.runtime.spawn(read(reader, sender, abort)));
            *response.body_mut() = body;
        }
        Ok(response)
    }
}

/// Reads the browser's stream into `sender`, no faster than the consumer takes it, until it ends or the consumer drops
/// the body, which aborts the request.
async fn read(reader: ReadableStreamDefaultReader, sender: BodySender, mut abort: Abort) {
    match unless(sender.closed(), copy(&reader, &sender)).await {
        Some(Ok(())) => {
            // Read to its end: there is nothing to abort.
            abort.0 = None;
        }
        Some(Err(error)) => sender.fail(error),
        None => {}
    }
}

async fn copy(reader: &ReadableStreamDefaultReader, sender: &BodySender) -> Result<(), BodyError> {
    let failed = |value: JsValue| BodyError::Source(Box::new(js_error(&value)));
    loop {
        let chunk = JsFuture::from(reader.read()).await.map_err(failed)?;
        let done = Reflect::get(&chunk, &"done".into()).map_err(failed)?;
        if done.is_truthy() {
            return Ok(());
        }
        let value = Reflect::get(&chunk, &"value".into()).map_err(failed)?;
        let bytes = value.unchecked_into::<Uint8Array>().to_vec();
        sender.send(Bytes::from(bytes)).await?;
    }
}
