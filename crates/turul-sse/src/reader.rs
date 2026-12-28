use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::Pin;

use http_body::Body as _;
use thiserror::Error;
use turul_http::{Body, BodyError};

use crate::{DecodeError, Decoder, Event, Item};

/// Why a stream could not be read on. It is not the stream's end.
#[derive(Debug, Error)]
pub enum ReadError {
    /// The response body failed.
    #[error(transparent)]
    Body(#[from] BodyError),
    /// The stream held more than the decoder's limit.
    #[error(transparent)]
    Decode(#[from] DecodeError),
}

/// The events of a response body, read as they are asked for:
/// `while let Some(event) = events.next().await { let event = event?; }`.
pub struct EventReader {
    /// `None` once the body has ended or failed.
    body: Option<Body>,
    decoder: Decoder,
    decoded: VecDeque<Event>,
    /// What to resume from: never past an event that was not delivered.
    resume: Option<String>,
    retry: Option<u64>,
}

impl EventReader {
    /// Reads `body` with the decoder's default limit.
    pub fn new(body: Body) -> Self {
        Self::with_decoder(body, Decoder::new())
    }

    /// Reads `body` with `decoder`, as one made with [`Decoder::with_limit`].
    pub fn with_decoder(body: Body, decoder: Decoder) -> Self {
        Self {
            body: Some(body),
            decoder,
            decoded: VecDeque::new(),
            resume: None,
            retry: None,
        }
    }

    /// The next event, or `None` at the end of the stream. A failure is returned once and `None` follows it.
    ///
    /// The body is read only when nothing decoded is waiting, so a reader that is not asking holds its producer back.
    /// Dropping the returned future loses nothing.
    pub async fn next(&mut self) -> Option<Result<Event, ReadError>> {
        loop {
            if let Some(event) = self.decoded.pop_front() {
                self.resume.clone_from(&event.id);
                if self.decoded.is_empty() {
                    self.catch_up();
                }
                return Some(Ok(event));
            }
            let body = self.body.as_mut()?;
            let frame = poll_fn(|cx| Pin::new(&mut *body).poll_frame(cx)).await;
            let decoded = match frame {
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(data) => self.decoder.push(data).map_err(ReadError::from),
                    // Trailers hold no events.
                    Err(_) => continue,
                },
                Some(Err(error)) => Err(ReadError::from(error)),
                None => {
                    self.body = None;
                    return None;
                }
            };
            match decoded {
                Ok(items) => {
                    for item in items {
                        match item {
                            Item::Event(event) => self.decoded.push_back(event),
                            Item::Retry(millis) => self.retry = Some(millis),
                        }
                    }
                    // An `id` may have come with no data.
                    if self.decoded.is_empty() {
                        self.catch_up();
                    }
                }
                Err(error) => {
                    self.body = None;
                    return Some(Err(error));
                }
            }
        }
    }

    /// Takes the ids of blocks with no data, once every event before them has been delivered. It is not called after
    /// a decode error, which discards events whose ids the decoder has read.
    fn catch_up(&mut self) {
        match self.decoder.last_event_id() {
            Some(id) => id.clone_into(self.resume.get_or_insert_default()),
            None => self.resume = None,
        }
    }

    /// What to send as `Last-Event-ID` on reconnecting: the id of the events delivered so far, or one that came after
    /// them with no data. An event cut off, or lost to an error, is not counted.
    pub fn last_event_id(&self) -> Option<&str> {
        self.resume.as_deref()
    }

    /// The latest reconnection time read so far, in milliseconds.
    pub fn retry(&self) -> Option<u64> {
        self.retry
    }
}
