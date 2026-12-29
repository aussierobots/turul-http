use std::fmt::Write;

use bytes::{BufMut, Bytes, BytesMut};
use thiserror::Error;

/// One server-sent event. `data` may hold line breaks; each becomes its own `data:` line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Event {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
    /// Milliseconds the client should wait before reconnecting.
    pub retry: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EncodeError {
    #[error("the encoded event is larger than the limit of {limit} bytes")]
    TooLarge { limit: usize },
    #[error("the `{field}` field holds a character that cannot appear in it")]
    InvalidField { field: &'static str },
}

impl Event {
    /// The wire form: fields, then a blank line. Fails when it exceeds `limit` bytes, or when `id` holds NUL, CR or
    /// LF, or `event` holds CR or LF, which would end or corrupt the field.
    pub fn encode(&self, limit: usize) -> Result<Bytes, EncodeError> {
        if let Some(id) = &self.id
            && id.contains(['\0', '\r', '\n'])
        {
            return Err(EncodeError::InvalidField { field: "id" });
        }
        if let Some(event) = &self.event
            && event.contains(['\r', '\n'])
        {
            return Err(EncodeError::InvalidField { field: "event" });
        }
        // Sized before it is written, so that an event costs one allocation.
        let mut size = 1;
        if let Some(id) = &self.id {
            size += field_len("id", id);
        }
        if let Some(event) = &self.event {
            size += field_len("event", event);
        }
        if let Some(retry) = self.retry {
            size += "retry: \n".len() + retry.checked_ilog10().unwrap_or(0) as usize + 1;
        }
        for line in lines(&self.data) {
            size += field_len("data", line);
        }
        let mut out = BytesMut::with_capacity(size);
        if let Some(id) = &self.id {
            put_field(&mut out, "id", id);
        }
        if let Some(event) = &self.event {
            put_field(&mut out, "event", event);
        }
        if let Some(retry) = self.retry {
            // Writing to a `BytesMut` with room does not fail.
            let _ = writeln!(out, "retry: {retry}");
        }
        for line in lines(&self.data) {
            put_field(&mut out, "data", line);
        }
        out.put_u8(b'\n');
        within(out, limit)
    }
}

/// The lines of `data`. A line break is CRLF, CR or LF; each starts a new `data:` line, so a lone CR comes back as LF.
fn lines(data: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(data);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(at) = text.find(['\r', '\n']) else {
            rest = None;
            return Some(text);
        };
        let width = if text[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[at + width..]);
        Some(&text[..at])
    })
}

/// The bytes [`put_field`] writes.
fn field_len(name: &str, value: &str) -> usize {
    name.len() + ": \n".len() + value.len()
}

fn put_field(out: &mut BytesMut, name: &str, value: &str) {
    out.put_slice(name.as_bytes());
    out.put_slice(b": ");
    out.put_slice(value.as_bytes());
    out.put_u8(b'\n');
}

fn within(out: BytesMut, limit: usize) -> Result<Bytes, EncodeError> {
    if out.len() > limit {
        Err(EncodeError::TooLarge { limit })
    } else {
        Ok(out.freeze())
    }
}

/// A comment line, which clients ignore: the usual keep-alive. Line breaks in `text` become spaces.
pub fn encode_comment(text: &str) -> Bytes {
    let mut out = BytesMut::new();
    out.put_slice(b": ");
    out.put_slice(text.replace(['\r', '\n'], " ").as_bytes());
    out.put_slice(b"\n\n");
    out.freeze()
}
