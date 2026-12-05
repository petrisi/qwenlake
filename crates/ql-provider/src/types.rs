use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON arguments as produced by the model.
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Images (data URIs or URLs once prepared for the request; file paths before that).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl Message {
    pub fn system(t: impl Into<String>) -> Self {
        Self::plain(Role::System, t)
    }
    pub fn user(t: impl Into<String>) -> Self {
        Self::plain(Role::User, t)
    }
    pub fn plain(role: Role, t: impl Into<String>) -> Self {
        Self { role, content: t.into(), reasoning: None, tool_calls: vec![], tool_call_id: None, images: vec![] }
    }
    pub fn tool_result(call_id: impl Into<String>, t: impl Into<String>) -> Self {
        Self { role: Role::Tool, content: t.into(), reasoning: None, tool_calls: vec![], tool_call_id: Some(call_id.into()), images: vec![] }
    }

    /// OpenAI chat-completions wire format.
    pub fn to_wire(&self, replay_reasoning: bool) -> Value {
        let mut m = json!({ "role": self.role, "content": self.content });
        if !self.images.is_empty() {
            let mut parts = vec![json!({"type": "text", "text": self.content})];
            parts.extend(self.images.iter().map(|u| json!({"type": "image_url", "image_url": {"url": u}})));
            m["content"] = json!(parts);
        }
        if replay_reasoning {
            if let Some(r) = &self.reasoning {
                m["reasoning_content"] = json!(r);
            }
        }
        if !self.tool_calls.is_empty() {
            m["tool_calls"] = self
                .tool_calls
                .iter()
                .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}}))
                .collect();
        }
        if let Some(id) = &self.tool_call_id {
            m["tool_call_id"] = json!(id);
        }
        m
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// JSON schema for parameters.
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    /// Extra top-level request fields (model-specific: enable_thinking, reasoning_effort, ...).
    pub extra: serde_json::Map<String, Value>,
    pub replay_reasoning: bool,
}

impl ChatRequest {
    pub fn to_wire(&self) -> Value {
        let mut body = json!({
            "model": self.model,
            "stream": true,
            "stream_options": {"include_usage": true},
            "messages": self.messages.iter().map(|m| m.to_wire(self.replay_reasoning)).collect::<Vec<_>>(),
        });
        if !self.tools.is_empty() {
            body["tools"] = self
                .tools
                .iter()
                .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
                .collect();
        }
        for (k, v) in &self.extra {
            body[k] = v.clone();
        }
        body
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, o: &Usage) {
        self.prompt_tokens += o.prompt_tokens;
        self.completion_tokens += o.completion_tokens;
        self.cached_tokens += o.cached_tokens;
        self.reasoning_tokens += o.reasoning_tokens;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    ReasoningDelta(String),
    TextDelta(String),
    /// Tool call fragment. `index` identifies the call within the response.
    ToolCallDelta { index: usize, id: Option<String>, name: Option<String>, arguments: String },
    Usage(Usage),
    Finish(String),
}
