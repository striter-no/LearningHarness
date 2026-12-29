//! Minimal OpenAI-compatible chat client (`POST {base_url}/chat/completions`) with tool
//! calling and streaming, one client per provider (so each provider keeps its own key and proxy).

use crate::config::{LlmSettings, Provider};
use crate::store::ApiMessage;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistantResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
}

#[derive(thiserror::Error, Debug)]
pub enum LlmError {
    #[error("provider returned HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("malformed response from provider: {0}")]
    Protocol(String),
}

/// Pull a human-readable message out of an OpenAI-compatible error payload.
/// Handles `{"error": {"message": "..."}}`, `{"error": "..."}` and plain text.
pub fn error_body_text(body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if let Some(message) = value_error_message(&value) {
            return message;
        }
    }
    trimmed.chars().take(600).collect()
}

fn value_error_message(value: &Value) -> Option<String> {
    let error = value.get("error").unwrap_or(value);
    if let Some(message) = error.get("message").and_then(|v| v.as_str()) {
        let message = message.trim();
        if !message.is_empty() {
            return Some(message.to_string());
        }
    }
    if let Some(message) = error.as_str() {
        let message = message.trim();
        if !message.is_empty() {
            return Some(message.to_string());
        }
    }
    if let Some(message) = value.get("message").and_then(|v| v.as_str()) {
        let message = message.trim();
        if !message.is_empty() {
            return Some(message.to_string());
        }
    }
    None
}

#[derive(Clone)]
pub struct LlmClient {
    http: reqwest::Client,
    endpoint: String,
    api_key: String,
    model: String,
    llm: LlmSettings,
}

#[derive(Deserialize)]
struct Chunk {
    choices: Option<Vec<Choice>>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    delta: Option<Delta>,
    message: Option<Delta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolDelta>>,
}

#[derive(Deserialize)]
struct ToolDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: FunctionDelta,
}

#[derive(Deserialize, Default)]
struct FunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Serialize)]
struct ToolDef<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    function: &'a Value,
}

impl LlmClient {
    pub fn new(provider: &Provider, model: &str) -> Result<Self, LlmError> {
        Self::with_settings(provider, model, LlmSettings::default())
    }

    pub fn with_settings(provider: &Provider, model: &str, llm: LlmSettings) -> Result<Self, LlmError> {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(180))
            .timeout(Duration::from_secs(900))
            .user_agent("learningharness/0.1");
        if !provider.proxy.trim().is_empty() {
            builder = builder.proxy(reqwest::Proxy::all(provider.proxy.trim())?);
        }
        Ok(Self {
            http: builder.build()?,
            endpoint: provider.endpoint("chat/completions"),
            api_key: provider.api_key.clone(),
            model: model.to_string(),
            llm,
        })
    }

    /// Keep the conversation within the configured context window. The system message
    /// always stays; older messages are dropped at user-message boundaries (so an
    /// assistant message with tool calls is never separated from its tool results),
    /// and any tool results left dangling at the cut are dropped too.
    fn fit_messages(&self, messages: &[ApiMessage]) -> Vec<ApiMessage> {
        let budget = self.llm.context_window.saturating_sub(self.llm.output_window).saturating_sub(512) as usize;
        if budget == 0 || messages.is_empty() {
            return messages.to_vec();
        }
        let est = |m: &ApiMessage| {
            let mut chars = m.content.as_deref().map(|c| c.len()).unwrap_or(0);
            for call in &m.tool_calls {
                chars += call.function.name.len() + call.function.arguments.len();
            }
            // Images cost a fixed share of the window regardless of file size.
            chars += m.images.len() * 3_600;
            chars / 3 + 16
        };
        if messages.iter().map(est).sum::<usize>() <= budget {
            return messages.to_vec();
        }
        let system_kept = messages[0].role == "system";
        let body = &messages[if system_kept { 1 } else { 0 }..];
        // Try the longest suffix that starts at a user message and fits; then trim any
        // leading tool results whose assistant message was cut away.
        let mut best_start = 0usize;
        for start in 0..body.len() {
            if body[start].role != "user" {
                continue;
            }
            let tokens: usize = body[start..].iter().map(est).sum();
            if tokens <= budget {
                best_start = start;
                break;
            }
        }
        let mut kept: Vec<ApiMessage> = body[best_start..].to_vec();
        while kept.first().is_some_and(|m| m.role == "tool") {
            kept.remove(0);
        }
        let mut out = Vec::with_capacity(kept.len() + 1);
        if system_kept {
            out.push(messages[0].clone());
        }
        out.extend(kept);
        out
    }

    fn request_body(&self, messages: &[ApiMessage], tools: &[Value], stream: bool) -> Vec<Value> {
        let messages = self.fit_messages(messages);
        let tool_defs: Vec<ToolDef> = tools
            .iter()
            .map(|t| ToolDef { kind: "function", function: t })
            .collect();
        // Messages are mapped by hand: a message with images needs an array content
        // (text part + image_url parts), and the transient helper fields must not leak.
        let api_messages: Vec<Value> = messages
            .iter()
            .map(|m| {
                let mut out = json!({ "role": m.role });
                if m.images.is_empty() {
                    out["content"] = json!(m.content.clone().unwrap_or_default());
                } else {
                    let mut parts = vec![json!({ "type": "text", "text": m.content.clone().unwrap_or_default() })];
                    for url in &m.images {
                        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
                    }
                    out["content"] = json!(parts);
                }
                if !m.tool_calls.is_empty() {
                    out["tool_calls"] = json!(m.tool_calls.iter().map(|c| json!({
                        "id": c.id,
                        "type": "function",
                        "function": { "name": c.function.name, "arguments": c.function.arguments }
                    })).collect::<Vec<_>>());
                }
                if let Some(id) = &m.tool_call_id {
                    out["tool_call_id"] = json!(id);
                }
                out
            })
            .collect();
        let mut body = json!({
            "model": self.model,
            "messages": api_messages,
            "stream": stream,
        });
        if self.llm.output_window > 0 {
            body["max_tokens"] = json!(self.llm.output_window);
        }
        if let Some(effort) = self.llm.reasoning() {
            body["reasoning_effort"] = json!(effort);
        }
        if !tool_defs.is_empty() {
            body["tools"] = json!(tool_defs);
            body["tool_choice"] = json!("auto");
        }
        vec![body]
    }

    /// Run one completion, streaming text deltas to `on_delta` as they arrive.
    pub async fn chat_stream(
        &self,
        messages: &[ApiMessage],
        tools: &[Value],
        mut on_delta: impl FnMut(String),
    ) -> Result<AssistantResponse, LlmError> {
        let body = self.request_body(messages, tools, true).remove(0);
        let mut request = self.http.post(&self.endpoint).json(&body);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let body = error_body_text(&text);
            // Some OpenAI-compatible servers do not implement streaming: retry once without it.
            if status.as_u16() == 400 && body.contains("stream") {
                let result = self.chat(messages, tools).await?;
                if !result.text.is_empty() {
                    on_delta(result.text.clone());
                }
                return Ok(result);
            }
            return Err(LlmError::Http { status: status.as_u16(), body });
        }

        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut text = String::new();
        let mut calls: Vec<(Option<String>, String, String)> = Vec::new(); // (id, name, args)
        let mut finish_reason = None;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].trim().to_string();
                buffer.drain(..=pos);
                let Some(data) = line.strip_prefix("data:") else { continue };
                let data = data.trim();
                if data == "[DONE]" {
                    return Ok(finish(text, calls, finish_reason));
                }
                let chunk: Chunk = match serde_json::from_str(data) {
                    Ok(c) => c,
                    Err(e) => return Err(LlmError::Protocol(format!("bad SSE chunk: {e}"))),
                };
                if let Some(err) = chunk.error {
                    let message = value_error_message(&err).unwrap_or_else(|| err.to_string());
                    return Err(LlmError::Protocol(message));
                }
                for choice in chunk.choices.unwrap_or_default() {
                    if let Some(reason) = choice.finish_reason {
                        finish_reason = Some(reason);
                    }
                    let delta = choice.delta.or(choice.message).unwrap_or_default();
                    if let Some(piece) = delta.content {
                        if !piece.is_empty() {
                            text.push_str(&piece);
                            on_delta(piece);
                        }
                    }
                    for tc in delta.tool_calls.unwrap_or_default() {
                        while calls.len() <= tc.index {
                            calls.push((None, String::new(), String::new()));
                        }
                        let slot = &mut calls[tc.index];
                        if let Some(id) = tc.id {
                            slot.0 = Some(id);
                        }
                        if let Some(name) = tc.function.name {
                            slot.1.push_str(&name);
                        }
                        if let Some(args) = tc.function.arguments {
                            slot.2.push_str(&args);
                        }
                    }
                }
            }
        }
        Ok(finish(text, calls, finish_reason))
    }

    /// Non-streaming completion (fallback).
    pub async fn chat(&self, messages: &[ApiMessage], tools: &[Value]) -> Result<AssistantResponse, LlmError> {
        let body = self.request_body(messages, tools, false).remove(0);
        let mut request = self.http.post(&self.endpoint).json(&body);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }
        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            let body = error_body_text(&text);
            return Err(LlmError::Http { status: status.as_u16(), body });
        }
        #[derive(Deserialize)]
        struct Completion {
            #[serde(default)]
            choices: Vec<Choice>,
        }
        let completion: Completion = serde_json::from_str(&text).map_err(|e| LlmError::Protocol(e.to_string()))?;
        let choice = completion.choices.into_iter().next().ok_or_else(|| LlmError::Protocol("no choices".into()))?;
        let delta = choice.message.unwrap_or_default();
        let calls = delta
            .tool_calls
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, tc)| (tc.id.or(Some(format!("call_{index}"))), tc.function.name.unwrap_or_default(), tc.function.arguments.unwrap_or_default()))
            .collect();
        Ok(finish(delta.content.unwrap_or_default(), calls, choice.finish_reason))
    }
}

fn finish(text: String, calls: Vec<(Option<String>, String, String)>, finish_reason: Option<String>) -> AssistantResponse {
    let tool_calls = calls
        .into_iter()
        .enumerate()
        .filter(|(_, (_, name, _))| !name.is_empty())
        .map(|(index, (id, name, args))| {
            let arguments = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
            ToolCall { id: id.unwrap_or_else(|| format!("call_{index}")), name, arguments }
        })
        .collect();
    AssistantResponse { text, tool_calls, finish_reason }
}

/// Parse a model-produced JSON possibly wrapped in a Markdown code fence.
pub fn parse_json_lenient(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    serde_json::from_str::<Value>(&trimmed[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_body_shape() {
        let provider = Provider { name: "p".into(), base_url: "https://x.example/v1".into(), api_key: "k".into(), proxy: String::new(), models: vec![] };
        let client = LlmClient::new(&provider, "m").unwrap();
        let messages = vec![ApiMessage::user("hi")];
        let tools = vec![json!({"name": "t", "parameters": {}})];
        let body = client.request_body(&messages, &tools, true).remove(0);
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["tools"][0]["type"], json!("function"));
        assert_eq!(body["tool_choice"], json!("auto"));
        assert_eq!(body["max_tokens"], json!(8_192));
        assert!(body.get("reasoning_effort").is_none(), "off by default");
        let plain = client.request_body(&messages, &[], false).remove(0);
        assert!(plain.get("tools").is_none());
    }

    #[test]
    fn image_attachments_become_content_parts() {
        let provider = Provider { name: "p".into(), base_url: "https://x.example/v1".into(), api_key: "k".into(), proxy: String::new(), models: vec![] };
        let client = LlmClient::new(&provider, "m").unwrap();
        let mut message = ApiMessage::user("вот скриншот");
        message.images = vec!["data:image/png;base64,AAAA".into()];
        let body = client.request_body(&[message], &[], false).remove(0);
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], json!("text"));
        assert_eq!(content[0]["text"], json!("вот скриншот"));
        assert_eq!(content[1]["type"], json!("image_url"));
        assert_eq!(content[1]["image_url"]["url"], json!("data:image/png;base64,AAAA"));
        // Plain messages keep string content, and helper fields never leak.
        let plain = client.request_body(&[ApiMessage::user("hi")], &[], false).remove(0);
        assert_eq!(plain["messages"][0]["content"], json!("hi"));
        assert!(plain["messages"][0].get("images").is_none());
        assert!(plain["messages"][0].get("attachments").is_none());
    }

    #[test]
    fn reasoning_effort_and_max_tokens_from_config() {
        let provider = Provider { name: "p".into(), base_url: "https://x.example/v1".into(), api_key: "k".into(), proxy: String::new(), models: vec![] };
        let llm = LlmSettings { output_window: 1_000, default_reasoning: "medium".into(), ..LlmSettings::default() };
        let client = LlmClient::with_settings(&provider, "m", llm).unwrap();
        let body = client.request_body(&[ApiMessage::user("hi")], &[], false).remove(0);
        assert_eq!(body["max_tokens"], json!(1_000));
        assert_eq!(body["reasoning_effort"], json!("medium"));
    }

    #[test]
    fn long_history_is_trimmed_at_user_boundaries() {
        let provider = Provider { name: "p".into(), base_url: "https://x.example/v1".into(), api_key: "k".into(), proxy: String::new(), models: vec![] };
        let llm = LlmSettings { context_window: 900, output_window: 100, ..LlmSettings::default() };
        let client = LlmClient::with_settings(&provider, "m", llm).unwrap();
        let big = "x".repeat(3000); // ~1000 estimated tokens each
        let mut messages = vec![ApiMessage { role: "system".into(), content: Some("sys".into()), tool_calls: vec![], tool_call_id: None, name: None, attachments: vec![], images: vec![] }];
        let call = crate::store::ApiToolCall {
            id: "c1".into(),
            kind: "function".into(),
            function: crate::store::ApiFunction { name: "ask_question".into(), arguments: "{}".into() },
        };
        messages.push(ApiMessage::user(big.clone()));
        messages.push(ApiMessage { role: "assistant".into(), content: None, tool_calls: vec![call], tool_call_id: None, name: None, attachments: vec![], images: vec![] });
        messages.push(ApiMessage { role: "tool".into(), content: Some("{\"answer\":1}".into()), tool_calls: vec![], tool_call_id: Some("c1".into()), name: None, attachments: vec![], images: vec![] });
        messages.push(ApiMessage::user("final question"));
        let fitted = client.fit_messages(&messages);
        assert_eq!(fitted[0].role, "system", "system message is always kept");
        assert_eq!(fitted.len(), 2, "the huge first turn is dropped");
        assert_eq!(fitted[1].content.as_deref(), Some("final question"));
        // The tool result that belonged to the dropped assistant must not dangle.
        assert!(fitted.iter().all(|m| m.role != "tool"));
    }

    #[test]
    fn lenient_json() {
        assert_eq!(parse_json_lenient("```json\n{\"a\":1}\n```").unwrap()["a"], json!(1));
        assert_eq!(parse_json_lenient("x {\"a\":2} y").unwrap()["a"], json!(2));
        assert!(parse_json_lenient("nothing").is_none());
    }

    #[test]
    fn error_body_prefers_nested_message() {
        assert_eq!(
            error_body_text(r#"{"error":{"message":"The last message must have role=user"}}"#),
            "The last message must have role=user"
        );
        assert_eq!(error_body_text(r#"{"error":"bad key"}"#), "bad key");
        assert_eq!(error_body_text("plain failure"), "plain failure");
    }
}
