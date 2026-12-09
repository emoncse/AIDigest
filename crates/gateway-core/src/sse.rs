//! Incremental Server-Sent-Events decoder.
//!
//! Upstream bodies arrive as arbitrary byte chunks: an event may span several
//! chunks and a chunk may hold several events. The decoder buffers until a
//! line is complete, so multi-byte UTF-8 sequences split across chunks are
//! never decoded half-way (a newline byte cannot occur inside one).
//!
//! Lines may end in `\n` or `\r\n`. Bare `\r` line endings are permitted by
//! the SSE specification but are not produced by any LLM API and are not
//! handled.

use memchr::memchr;

/// Upper bound on bytes buffered while waiting for a line to complete.
pub const DEFAULT_MAX_BUFFER: usize = 8 * 1024 * 1024;
/// Consumed bytes are dropped from the front of the buffer once they exceed this.
const COMPACT_THRESHOLD: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event:` field, if the server sent one.
    pub event: Option<String>,
    /// All `data:` lines of the event, joined with `\n`.
    pub data: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SseError {
    #[error("server-sent event exceeded the {limit}-byte buffer limit without a line break")]
    BufferOverflow { limit: usize },
}

#[derive(Debug)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    /// Offset of the first byte not yet parsed.
    cursor: usize,
    event: Option<String>,
    data: String,
    has_data: bool,
    max_buffer: usize,
}

impl Default for SseDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::with_max_buffer(DEFAULT_MAX_BUFFER)
    }

    pub fn with_max_buffer(max_buffer: usize) -> Self {
        Self { buffer: Vec::new(), cursor: 0, event: None, data: String::new(), has_data: false, max_buffer }
    }

    /// Adds bytes from the wire. Call [`next_event`](Self::next_event) until
    /// it returns `None` afterwards.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), SseError> {
        if self.cursor == self.buffer.len() {
            self.buffer.clear();
            self.cursor = 0;
        } else if self.cursor >= COMPACT_THRESHOLD {
            self.buffer.drain(..self.cursor);
            self.cursor = 0;
        }

        if self.buffer.len() - self.cursor + chunk.len() > self.max_buffer {
            return Err(SseError::BufferOverflow { limit: self.max_buffer });
        }
        self.buffer.extend_from_slice(chunk);
        Ok(())
    }

    /// Returns the next complete event, or `None` when more bytes are needed.
    pub fn next_event(&mut self) -> Option<SseEvent> {
        loop {
            let pending = self.buffer.get(self.cursor..)?;
            let newline = memchr(b'\n', pending)?;
            let line_end = self.cursor + newline;
            let line_start = self.cursor;
            self.cursor = line_end + 1;

            let mut line = self.buffer.get(line_start..line_end)?;
            if let Some(stripped) = line.strip_suffix(b"\r") {
                line = stripped;
            }

            if line.is_empty() {
                if let Some(event) = self.take_event() {
                    return Some(event);
                }
                continue;
            }
            // Disjoint borrows: the line lives in `buffer`, the fields elsewhere.
            parse_line(line, &mut self.event, &mut self.data, &mut self.has_data);
        }
    }

    /// Call when the connection closes. Yields an event that was complete
    /// except for its terminating blank line, which some servers omit.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if let Some(event) = self.next_event() {
            return Some(event);
        }
        let tail = self.buffer.get(self.cursor..).unwrap_or_default().to_vec();
        self.cursor = self.buffer.len();
        let tail = tail.strip_suffix(b"\r").unwrap_or(&tail);
        if !tail.is_empty() {
            parse_line(tail, &mut self.event, &mut self.data, &mut self.has_data);
        }
        self.take_event()
    }

    fn take_event(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        if !self.has_data {
            // Per the specification, an event without data is not dispatched.
            self.data.clear();
            return None;
        }
        self.has_data = false;
        let mut data = std::mem::take(&mut self.data);
        if data.ends_with('\n') {
            data.pop();
        }
        Some(SseEvent { event, data })
    }
}

fn parse_line(line: &[u8], event: &mut Option<String>, data: &mut String, has_data: &mut bool) {
    let line = line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line);
    let Some(&first) = line.first() else { return };
    if first == b':' {
        return; // comment / keep-alive
    }

    let (field, value) = match memchr(b':', line) {
        Some(colon) => {
            let value = line.get(colon + 1..).unwrap_or_default();
            (line.get(..colon).unwrap_or_default(), value.strip_prefix(b" ").unwrap_or(value))
        }
        None => (line, &[][..]),
    };

    match field {
        b"data" => {
            data.push_str(&String::from_utf8_lossy(value));
            data.push('\n');
            *has_data = true;
        }
        b"event" => *event = Some(String::from_utf8_lossy(value).into_owned()),
        _ => {} // `id`, `retry` and unknown fields are irrelevant here
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(decoder: &mut SseDecoder) -> Vec<SseEvent> {
        std::iter::from_fn(|| decoder.next_event()).collect()
    }

    fn data(text: &str) -> SseEvent {
        SseEvent { event: None, data: text.to_owned() }
    }

    #[test]
    fn decodes_events_delivered_whole() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: one\n\ndata: two\n\n").unwrap();
        assert_eq!(drain(&mut decoder), [data("one"), data("two")]);
    }

    #[test]
    fn yields_identical_events_however_the_bytes_are_split() {
        let wire = "event: message_start\r\ndata: {\"a\":\"h\u{e9}llo \u{1F600}\"}\r\n\r\n: ping\n\ndata: [DONE]\n\n";
        let expected = [
            SseEvent { event: Some("message_start".into()), data: "{\"a\":\"h\u{e9}llo \u{1F600}\"}".into() },
            data("[DONE]"),
        ];

        for size in 1..=wire.len() {
            let mut decoder = SseDecoder::new();
            let mut events = Vec::new();
            for piece in wire.as_bytes().chunks(size) {
                decoder.feed(piece).unwrap();
                events.extend(drain(&mut decoder));
            }
            assert_eq!(events, expected, "chunk size {size}");
        }
    }

    #[test]
    fn joins_multiple_data_lines_with_newlines() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: line one\ndata: line two\n\n").unwrap();
        assert_eq!(drain(&mut decoder), [data("line one\nline two")]);
    }

    #[test]
    fn strips_exactly_one_leading_space_from_a_value() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data:no-space\n\ndata:  two-spaces\n\n").unwrap();
        assert_eq!(drain(&mut decoder), [data("no-space"), data(" two-spaces")]);
    }

    #[test]
    fn ignores_comments_and_events_without_data() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b": keep-alive\n\nevent: ping\n\nretry: 3000\nid: 7\ndata: real\n\n").unwrap();
        assert_eq!(drain(&mut decoder), [data("real")]);
    }

    #[test]
    fn an_event_name_does_not_leak_into_the_next_event() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"event: named\ndata: a\n\ndata: b\n\n").unwrap();
        let events = drain(&mut decoder);
        assert_eq!(events[0].event.as_deref(), Some("named"));
        assert_eq!(events[1].event, None);
    }

    #[test]
    fn waits_for_the_blank_line_before_dispatching() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: partial").unwrap();
        assert_eq!(decoder.next_event(), None);
        decoder.feed(b" line\n").unwrap();
        assert_eq!(decoder.next_event(), None, "no blank line yet");
        decoder.feed(b"\n").unwrap();
        assert_eq!(decoder.next_event(), Some(data("partial line")));
    }

    #[test]
    fn finish_flushes_an_event_missing_its_terminator() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: first\n\ndata: unterminated").unwrap();
        assert_eq!(decoder.next_event(), Some(data("first")));
        assert_eq!(decoder.next_event(), None);
        assert_eq!(decoder.finish(), Some(data("unterminated")));
        assert_eq!(decoder.finish(), None);
    }

    #[test]
    fn finish_on_a_clean_stream_yields_nothing() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: only\n\n").unwrap();
        assert_eq!(drain(&mut decoder), [data("only")]);
        assert_eq!(decoder.finish(), None);
    }

    #[test]
    fn refuses_to_buffer_without_bound() {
        let mut decoder = SseDecoder::with_max_buffer(16);
        decoder.feed(b"data: 0123456").unwrap();
        assert_eq!(decoder.feed(b"789abcdef"), Err(SseError::BufferOverflow { limit: 16 }));
    }

    #[test]
    fn consumed_bytes_do_not_count_against_the_limit() {
        let mut decoder = SseDecoder::with_max_buffer(16);
        for _ in 0..1000 {
            decoder.feed(b"data: 12345\n\n").unwrap();
            assert_eq!(drain(&mut decoder), [data("12345")]);
        }
    }

    #[test]
    fn invalid_utf8_is_replaced_rather_than_fatal() {
        let mut decoder = SseDecoder::new();
        decoder.feed(b"data: ok \xFF\xFE end\n\n").unwrap();
        let events = drain(&mut decoder);
        assert_eq!(events.len(), 1);
        assert!(events[0].data.starts_with("ok ") && events[0].data.ends_with(" end"));
    }
}
