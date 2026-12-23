use std::io;

use http::{Method, Request, Response, StatusCode};
use turul_rt_core::{BoxFuture, RuntimeHandle};
use wasip2::http::outgoing_handler;
use wasip2::http::types::{Method as WasiMethod, OutgoingBody, OutgoingRequest, Scheme};
use wstd::runtime::AsyncPollable;

use super::{body, from_fields, to_fields};
use crate::race::unless;
use crate::{Body, HttpClient, HttpError, Limits, SendOptions};

/// Sends requests through the host's `wasi:http` handler.
#[derive(Clone)]
pub struct WasiClient {
    runtime: RuntimeHandle,
    limits: Limits,
}

impl WasiClient {
    /// A client whose tasks and deadlines are `runtime`'s.
    pub fn new(runtime: RuntimeHandle) -> Self {
        Self {
            runtime,
            limits: Limits::default(),
        }
    }

    /// The most bytes of a response body frame.
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

impl HttpClient for WasiClient {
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
            // Dropping the scope cancels what writes the request, unless the response is returned.
            let scope = client.runtime.scope();
            let exchange = client.exchange(request, &scope);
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

fn protocol(what: impl Into<String>) -> HttpError {
    HttpError::Protocol(Box::new(io::Error::other(what.into())))
}

impl WasiClient {
    async fn exchange(
        &self,
        request: Request<Body>,
        scope: &turul_rt_core::TaskScope,
    ) -> Result<Response<Body>, HttpError> {
        let (parts, request_body) = request.into_parts();
        let (outgoing, outgoing_body) = head(&parts)?;
        // The pollable is a child of the response and is dropped before it, as a temporary of the statement.
        let response = outgoing_handler::handle(outgoing, None)
            .map_err(|error| HttpError::Connect(io::Error::other(error)))?;
        // The request body and the response head move together: a server may answer before it has read the body.
        let writing = scope.spawn(body::write(request_body, outgoing_body));
        AsyncPollable::new(response.subscribe()).wait_for().await;
        let incoming = match response.get() {
            Some(Ok(Ok(incoming))) => incoming,
            Some(Ok(Err(error))) => return Err(HttpError::Connect(io::Error::other(error))),
            _ => return Err(protocol("the response was taken or is not ready")),
        };
        // Left to finish by itself: it ends with its body, or when the host stops taking it.
        drop(writing);

        let status = StatusCode::from_u16(incoming.status())
            .map_err(|error| HttpError::Protocol(Box::new(error)))?;
        let headers = from_fields(&incoming.headers())
            .ok_or_else(|| protocol("headers that cannot be held"))?;
        let incoming_body = incoming
            .consume()
            .map_err(|()| protocol("the body was already taken"))?;
        let max = self.limits.max_frame_bytes;
        let (sender, response_body) = Body::channel(1, max);
        drop(self.runtime.spawn(body::read(incoming_body, sender, max)));
        let mut result = Response::new(response_body);
        *result.status_mut() = status;
        *result.headers_mut() = headers;
        Ok(result)
    }
}

/// The request's head as the host takes it, and where its body goes.
fn head(parts: &http::request::Parts) -> Result<(OutgoingRequest, OutgoingBody), HttpError> {
    let invalid = HttpError::InvalidRequest;
    let authority = parts
        .uri
        .authority()
        .ok_or(invalid("the request has no authority"))?;
    let headers = to_fields(&parts.headers).ok_or(invalid("a header the host refuses"))?;
    let request = OutgoingRequest::new(headers);
    let method = match parts.method {
        Method::GET => WasiMethod::Get,
        Method::HEAD => WasiMethod::Head,
        Method::POST => WasiMethod::Post,
        Method::PUT => WasiMethod::Put,
        Method::DELETE => WasiMethod::Delete,
        Method::CONNECT => WasiMethod::Connect,
        Method::OPTIONS => WasiMethod::Options,
        Method::TRACE => WasiMethod::Trace,
        Method::PATCH => WasiMethod::Patch,
        ref other => WasiMethod::Other(other.as_str().to_owned()),
    };
    let scheme = match parts.uri.scheme_str() {
        Some("https") => Scheme::Https,
        Some("http") | None => Scheme::Http,
        Some(other) => Scheme::Other(other.to_owned()),
    };
    request
        .set_method(&method)
        .and_then(|()| request.set_scheme(Some(&scheme)))
        .and_then(|()| request.set_authority(Some(authority.as_str())))
        .and_then(|()| {
            request.set_path_with_query(parts.uri.path_and_query().map(|path| path.as_str()))
        })
        .map_err(|()| invalid("the host refuses the method or the address"))?;
    let body = request
        .body()
        .map_err(|()| invalid("the request body was already taken"))?;
    Ok((request, body))
}
