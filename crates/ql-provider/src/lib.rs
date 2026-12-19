//! QwenCloud provider: OpenAI-compatible chat completions (streaming), plus a mock provider.

pub mod limit;
pub mod mock;
pub mod models;
pub mod openai;
pub mod sse;
pub mod types;

pub use types::*;

use tokio::sync::mpsc;

/// A chat provider. `stream_chat` spawns the request and returns a channel of events.
/// Dropping the receiver aborts the request.
/// A complete response has exactly one `Finish`. A channel that closes without one, and without an
/// error, carried an incomplete response: don't use it, and don't run its tool calls.
pub trait Provider: Send + Sync {
    fn stream_chat(&self, req: ChatRequest) -> mpsc::Receiver<Result<StreamEvent, ProviderError>>;
    fn name(&self) -> &str;
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("quota exhausted: {0}")]
    Quota(String),
    #[error("rate limited: {0}")]
    RateLimited(String),
    #[error("HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("network: {0}")]
    Network(String),
    #[error("bad response: {0}")]
    Protocol(String),
    #[error("configuration: {0}")]
    Config(String),
}

impl ProviderError {
    /// The response ended without its finish signal. Worth a retry, like a dropped connection.
    pub fn incomplete() -> Self {
        ProviderError::Network("the response ended before it was complete".into())
    }

    pub fn is_retryable(&self) -> bool {
        matches!(self, ProviderError::RateLimited(_) | ProviderError::Network(_))
            || matches!(self, ProviderError::Http { status, .. } if *status >= 500)
    }
}
