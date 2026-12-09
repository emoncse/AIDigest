//! Reassembles a streamed completion into a single response for the audit log.

use serde_json::Value;

use super::chat::{
    ChatChunk, ChatResponse, Choice, DeltaContent, Extra, FunctionCall, MessageContent, REASONING_KEY, ResponseMessage,
    ToolCall, Usage,
};

/// More choices than any real request asks for; bounds memory if an upstream
/// sends nonsense indexes.
const MAX_CHOICES: usize = 8;
const MAX_TOOL_CALLS: usize = 64;

/// Accumulates stream chunks as they pass through the gateway.
///
/// Retained text is capped: the log stores a bounded body anyway, and a
/// runaway generation must not be able to grow gateway memory without limit.
#[derive(Debug, Clone)]
pub struct StreamAggregate {
    id: String,
    model: String,
    created: i64,
    choices: Vec<ChoiceAggregate>,
    usage: Option<Usage>,
    chunks: u32,
    remaining: usize,
    truncated: bool,
}

#[derive(Debug, Clone, Default)]
struct ChoiceAggregate {
    role: Option<String>,
    content: String,
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    finish_reason: Option<String>,
}

impl StreamAggregate {
    pub fn new(max_text_bytes: usize) -> Self {
        Self {
            id: String::new(),
            model: String::new(),
            created: 0,
            choices: Vec::new(),
            usage: None,
            chunks: 0,
            remaining: max_text_bytes,
            truncated: false,
        }
    }

    /// Folds one chunk in. Returns `true` if it carried model output, which is
    /// what the caller uses to stamp time-to-first-token.
    pub fn observe(&mut self, chunk: &ChatChunk) -> bool {
        self.chunks = self.chunks.saturating_add(1);
        if self.id.is_empty() && !chunk.id.is_empty() {
            self.id.clone_from(&chunk.id);
        }
        if self.model.is_empty() && !chunk.model.is_empty() {
            self.model.clone_from(&chunk.model);
        }
        if self.created == 0 {
            self.created = chunk.created;
        }

        let mut carried_output = false;
        for choice in &chunk.choices {
            let index = choice.index as usize;
            if index >= MAX_CHOICES {
                continue;
            }
            if self.choices.len() <= index {
                self.choices.resize_with(index + 1, ChoiceAggregate::default);
            }
            carried_output |= choice.delta.has_output();

            let mut budget = self.remaining;
            let Some(slot) = self.choices.get_mut(index) else { continue };

            if slot.role.is_none() {
                slot.role.clone_from(&choice.delta.role);
            }
            if let Some(DeltaContent::Text(text)) = &choice.delta.content {
                push_capped(&mut slot.content, text, &mut budget, &mut self.truncated);
            }
            if let Some(text) = choice.delta.reasoning_text() {
                push_capped(&mut slot.reasoning, text, &mut budget, &mut self.truncated);
            }
            if let Some(calls) = &choice.delta.tool_calls {
                for (position, call) in calls.iter().enumerate() {
                    merge_tool_call(&mut slot.tool_calls, position, call, &mut budget, &mut self.truncated);
                }
            }
            if choice.finish_reason.is_some() {
                slot.finish_reason.clone_from(&choice.finish_reason);
            }
            self.remaining = budget;
        }
        carried_output
    }

    pub fn set_usage(&mut self, usage: Usage) {
        self.usage = Some(usage);
    }

    pub fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn created(&self) -> i64 {
        self.created
    }

    /// Whether any choice reached a finish reason, i.e. the generation ended
    /// rather than the connection.
    pub fn is_finished(&self) -> bool {
        self.choices.iter().any(|c| c.finish_reason.is_some())
    }

    pub fn finish_reason(&self) -> Option<&str> {
        self.choices.first().and_then(|c| c.finish_reason.as_deref())
    }

    /// Text of the first choice so far.
    pub fn text(&self) -> &str {
        self.choices.first().map_or("", |c| c.content.as_str())
    }

    pub fn chunk_count(&self) -> u32 {
        self.chunks
    }

    /// The equivalent non-streaming response.
    pub fn into_response(self) -> ChatResponse {
        let truncated = self.truncated;
        let choices = self
            .choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| {
                let mut extra = Extra::new();
                if !choice.reasoning.is_empty() {
                    extra.insert(REASONING_KEY.to_owned(), Value::String(choice.reasoning));
                }
                let has_tools = !choice.tool_calls.is_empty();
                let content = if choice.content.is_empty() && has_tools {
                    None
                } else {
                    Some(MessageContent::Text(choice.content))
                };
                Choice {
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    message: ResponseMessage {
                        role: choice.role.unwrap_or_else(|| "assistant".to_owned()),
                        content,
                        tool_calls: has_tools.then_some(choice.tool_calls),
                        extra,
                    },
                    finish_reason: choice.finish_reason,
                    extra: Extra::new(),
                }
            })
            .collect();

        let mut extra = Extra::new();
        if truncated {
            extra.insert("_aidigest_truncated".to_owned(), Value::Bool(true));
        }
        ChatResponse {
            id: self.id,
            object: "chat.completion".to_owned(),
            created: self.created,
            model: self.model,
            choices,
            usage: self.usage,
            extra,
        }
    }
}

fn push_capped(target: &mut String, text: &str, budget: &mut usize, truncated: &mut bool) {
    if text.len() <= *budget {
        target.push_str(text);
        *budget -= text.len();
        return;
    }
    *truncated = true;
    // Cut on a character boundary at or below the remaining budget.
    let mut cut = *budget;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    if let Some(head) = text.get(..cut) {
        target.push_str(head);
    }
    *budget = 0;
}

fn merge_tool_call(
    calls: &mut Vec<ToolCall>,
    position: usize,
    delta: &ToolCall,
    budget: &mut usize,
    truncated: &mut bool,
) {
    // Deltas address a call by `index`; fall back to position for upstreams
    // that omit it.
    let index = delta.index.map_or(position, |i| i as usize);
    if index >= MAX_TOOL_CALLS {
        return;
    }
    if calls.len() <= index {
        calls.resize_with(index + 1, ToolCall::default);
    }
    let Some(slot) = calls.get_mut(index) else { return };

    if slot.id.is_none() {
        slot.id.clone_from(&delta.id);
    }
    if slot.kind.is_none() {
        slot.kind = delta.kind.clone().or_else(|| Some("function".to_owned()));
    }
    for (key, value) in &delta.extra {
        slot.extra.entry(key.clone()).or_insert_with(|| value.clone());
    }
    if let Some(function) = &delta.function {
        let target = slot.function.get_or_insert_with(FunctionCall::default);
        if let Some(name) = &function.name
            && !name.is_empty()
        {
            target.name.get_or_insert_with(String::new).push_str(name);
        }
        if let Some(arguments) = &function.arguments {
            push_capped(target.arguments.get_or_insert_with(String::new), arguments, budget, truncated);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::Delta;

    fn chunk(value: serde_json::Value) -> ChatChunk {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn text_deltas_are_concatenated_in_order() {
        let mut agg = StreamAggregate::new(1024);
        assert!(!agg.observe(&ChatChunk::single("c1", "m1", 10, Delta::role("assistant"), None)));
        assert!(agg.observe(&ChatChunk::single("c1", "m1", 10, Delta::text("Hel"), None)));
        assert!(agg.observe(&ChatChunk::single("c1", "m1", 10, Delta::text("lo"), None)));
        assert!(!agg.observe(&ChatChunk::single("c1", "m1", 10, Delta::default(), Some("stop".into()))));
        agg.set_usage(Usage::new(5, 2));

        assert!(agg.is_finished());
        assert_eq!(agg.text(), "Hello");

        let response = agg.into_response();
        assert_eq!(response.id, "c1");
        assert_eq!(response.model, "m1");
        assert_eq!(response.first_text(), "Hello");
        assert_eq!(response.first_finish_reason(), Some("stop"));
        assert_eq!(response.usage.unwrap().total_tokens, 7);
    }

    #[test]
    fn tool_call_fragments_merge_by_index() {
        let mut agg = StreamAggregate::new(1024);
        agg.observe(&chunk(json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 0, "id": "call_a", "type": "function", "function": {"name": "get_weather", "arguments": ""}}
        ]}}]})));
        agg.observe(&chunk(json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 0, "function": {"arguments": "{\"city\":"}}
        ]}}]})));
        agg.observe(&chunk(json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 1, "id": "call_b", "function": {"name": "get_time", "arguments": "{}"}},
            {"index": 0, "function": {"arguments": "\"Oslo\"}"}}
        ]}}]})));
        agg.observe(&chunk(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})));

        let response = agg.into_response();
        let message = &response.choices[0].message;
        assert_eq!(message.content, None, "tool-only turns have null content");
        let calls = message.tool_calls.as_ref().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id.as_deref(), Some("call_a"));
        assert_eq!(calls[0].function.as_ref().unwrap().name.as_deref(), Some("get_weather"));
        assert_eq!(calls[0].function.as_ref().unwrap().arguments.as_deref(), Some("{\"city\":\"Oslo\"}"));
        assert_eq!(calls[1].kind.as_deref(), Some("function"));
        assert_eq!(calls[1].function.as_ref().unwrap().arguments.as_deref(), Some("{}"));
    }

    #[test]
    fn retained_text_is_capped_on_a_character_boundary() {
        let mut agg = StreamAggregate::new(5);
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::text("abc"), None));
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::text("dé-more"), None));
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::text("ignored"), None));

        // "abc" + "d" fits; "é" is two bytes and would cross the 5-byte cap.
        assert_eq!(agg.text(), "abcd");
        let response = agg.into_response();
        assert_eq!(response.extra.get("_aidigest_truncated"), Some(&json!(true)));
    }

    #[test]
    fn a_stream_cut_before_a_finish_reason_is_not_finished() {
        let mut agg = StreamAggregate::new(64);
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::text("partial"), None));
        assert!(!agg.is_finished());
        assert_eq!(agg.finish_reason(), None);
    }

    #[test]
    fn reasoning_is_kept_apart_from_the_answer() {
        let mut agg = StreamAggregate::new(64);
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::reasoning("let me think"), None));
        agg.observe(&ChatChunk::single("c", "m", 1, Delta::text("42"), Some("stop".into())));
        let response = agg.into_response();
        assert_eq!(response.first_text(), "42");
        assert_eq!(response.choices[0].message.extra.get(REASONING_KEY), Some(&json!("let me think")));
    }

    #[test]
    fn absurd_indexes_do_not_allocate() {
        let mut agg = StreamAggregate::new(64);
        agg.observe(&chunk(json!({"choices": [{"index": 4000000, "delta": {"content": "x"}}]})));
        assert_eq!(agg.into_response().choices.len(), 0);
    }
}
