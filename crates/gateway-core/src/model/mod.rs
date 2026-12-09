//! Domain models.

mod aggregate;
mod channel;
mod chat;
mod log;
mod provider;

pub use aggregate::StreamAggregate;
pub use channel::{InjectionMode, RoutingMode};
pub use chat::{
    ChatChunk, ChatMessage, ChatRequest, ChatResponse, Choice, ChunkChoice, ContentPart, Delta, DeltaContent, Extra,
    FunctionCall, FunctionDefinition, ImageRef, ImageUrl, MessageContent, REASONING_KEY, ResponseMessage, Role,
    StopSequences, StreamOptions, ToolCall, ToolDefinition, Usage,
};
pub use log::{AttemptOutcome, AttemptRecord, GatewayLog, LogSource, ResponseCapture};
pub use provider::ProviderKind;

/// Returned when a stored or submitted enum value is not one we know.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {what}: `{value}`")]
pub struct UnknownVariant {
    pub what: &'static str,
    pub value: String,
}
