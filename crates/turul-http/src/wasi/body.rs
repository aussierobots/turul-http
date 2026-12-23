use std::future::poll_fn;
use std::io;
use std::pin::Pin;

use bytes::Bytes;
use http_body::Body as _;
use wasip2::http::types::{IncomingBody, OutgoingBody};
use wstd::io::{AsyncInputStream, AsyncOutputStream};
use wstd::runtime::AsyncPollable;

use super::{from_fields, to_fields};
use crate::race::unless;
use crate::{Body, BodyError, BodySender};

fn source(error: impl std::error::Error + Send + Sync + 'static) -> BodyError {
    BodyError::Source(Box::new(error))
}

/// Reads the host's body into `sender`, a frame at a time and no faster than the consumer takes them, until it ends or
/// the consumer drops the body.
pub(super) async fn read(incoming: IncomingBody, sender: BodySender, max_frame_bytes: usize) {
    if unless(sender.closed(), copy(incoming, &sender, max_frame_bytes))
        .await
        .is_some_and(|result| result.is_err())
    {
        sender.fail(source(io::Error::other("the host's body failed")));
    }
}

async fn copy(incoming: IncomingBody, sender: &BodySender, max: usize) -> Result<(), BodyError> {
    {
        // The stream is a child of the body and has to go first.
        let stream = incoming
            .stream()
            .map_err(|()| source(io::Error::other("the body was already read")))?;
        let stream = AsyncInputStream::new(stream);
        let mut buffer = vec![0; max];
        loop {
            let read = stream.read(&mut buffer).await.map_err(source)?;
            if read == 0 {
                break;
            }
            sender.send(Bytes::copy_from_slice(&buffer[..read])).await?;
        }
    }
    let trailers = IncomingBody::finish(incoming);
    AsyncPollable::new(trailers.subscribe()).wait_for().await;
    match trailers.get() {
        Some(Ok(Ok(Some(fields)))) => {
            let headers = from_fields(&fields)
                .ok_or_else(|| source(io::Error::other("trailers that cannot be held")))?;
            sender.send_trailers(headers).await
        }
        Some(Ok(Ok(None))) => Ok(()),
        _ => Err(source(io::Error::other("the trailers failed"))),
    }
}

/// Writes `body` to the host, flushing each frame so that a stream reaches its reader as it is produced. A failure
/// leaves the outgoing body unfinished, which the host reports as an incomplete message.
pub(super) async fn write(mut body: Body, outgoing: OutgoingBody) -> Result<(), BodyError> {
    let mut trailers = None;
    {
        let stream = outgoing
            .write()
            .map_err(|()| source(io::Error::other("the body was already written")))?;
        let stream = AsyncOutputStream::new(stream);
        while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
            match frame?.into_data() {
                Ok(data) if data.is_empty() => {}
                Ok(data) => {
                    stream.write_all(&data).await.map_err(source)?;
                    stream.flush().await.map_err(source)?;
                }
                Err(frame) => {
                    if let Ok(headers) = frame.into_trailers() {
                        trailers = Some(to_fields(&headers).ok_or_else(|| {
                            source(io::Error::other("trailers the host refuses"))
                        })?);
                    }
                }
            }
        }
    }
    OutgoingBody::finish(outgoing, trailers).map_err(|error| source(io::Error::other(error)))
}
