use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OpenAiToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn assistant(
        content: Option<String>,
        reasoning_content: Option<String>,
        tool_calls: Option<Vec<OpenAiToolCall>>,
    ) -> Self {
        Self {
            role: "assistant".to_string(),
            content,
            reasoning_content,
            tool_calls,
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: OpenAiFunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiFunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Default)]
pub struct StreamOutcome {
    pub content: String,
    pub reasoning_content: String,
    pub tool_calls: Vec<OpenAiToolCall>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum StreamChunk {
    Thinking(String),
    Content(String),
}

pub async fn stream_chat_completion(
    client: &reqwest::Client,
    api_base: &str,
    api_key: Option<&str>,
    model: &str,
    messages: &[ChatMessage],
    tools: &Value,
    mut on_chunk: impl FnMut(StreamChunk),
) -> Result<StreamOutcome> {
    let url = format!("{}/chat/completions", api_base.trim_end_matches('/'));
    let body = json!({
        "model": model,
        "messages": messages,
        "tools": tools,
        "tool_choice": "auto",
        "temperature": 0.2,
        "stream": true,
        "stream_options": { "include_usage": true },
    });

    let mut resp = None;
    for attempt in 0..3 {
        let mut r = client.post(&url).json(&body);
        if let Some(key) = api_key {
            r = r.bearer_auth(key);
        }
        if url.contains("openrouter.ai") {
            r = r
                .header("HTTP-Referer", "https://github.com/maxy618/vexo")
                .header("X-Title", "vexo");
        }
        match r.send().await {
            Ok(res) => {
                let st = res.status().as_u16();
                let transient = matches!(st, 429 | 500 | 502 | 503 | 504);
                if transient && attempt < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        750 * (attempt as u64 + 1),
                    ))
                    .await;
                    continue;
                }
                resp = Some(res);
                break;
            }
            Err(e) if attempt < 2 => {
                let _ = e;
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
            }
            Err(e) => {
                return Err(anyhow!(e)).with_context(|| format!("request to {url} failed"));
            }
        }
    }
    let resp = resp.ok_or_else(|| anyhow!("request to {url} failed after retries"))?;

    let status = resp.status();
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        return Err(anyhow!(extract_api_error(status.as_u16(), &raw)));
    }

    let mut outcome = StreamOutcome::default();
    let mut tool_acc: Vec<(String, String, String)> = Vec::new();
    let mut buf = String::new();
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.context("stream read error")?;
        buf.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim().to_string();
            buf.drain(..=pos);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                buf.clear();
                break;
            }
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                continue;
            };

            if let Some(usage) = val.get("usage") {
                if let Some(pt) = usage.get("prompt_tokens").and_then(Value::as_u64) {
                    outcome.prompt_tokens = Some(pt);
                }
                if let Some(ct) = usage.get("completion_tokens").and_then(Value::as_u64) {
                    outcome.completion_tokens = Some(ct);
                }
            }

            let Some(delta) = val.pointer("/choices/0/delta") else {
                continue;
            };

            if let Some(reason) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
                && !reason.is_empty()
            {
                outcome.reasoning_content.push_str(reason);
                on_chunk(StreamChunk::Thinking(reason.to_string()));
            }

            if let Some(content) = delta.get("content").and_then(Value::as_str)
                && !content.is_empty()
            {
                outcome.content.push_str(content);
                on_chunk(StreamChunk::Content(content.to_string()));
            }

            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let idx = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    while tool_acc.len() <= idx {
                        tool_acc.push((String::new(), String::new(), String::new()));
                    }
                    if let Some(id) = call.get("id").and_then(Value::as_str)
                        && !id.is_empty()
                    {
                        tool_acc[idx].0 = id.to_string();
                    }
                    if let Some(func) = call.get("function") {
                        if let Some(name) = func.get("name").and_then(Value::as_str)
                            && !name.is_empty()
                        {
                            tool_acc[idx].1.push_str(name);
                        }
                        if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                            tool_acc[idx].2.push_str(args);
                        }
                    }
                }
            }
        }
    }

    for (i, (id, name, args)) in tool_acc.into_iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        let id = if id.is_empty() {
            format!("call_{i}")
        } else {
            id
        };
        outcome.tool_calls.push(OpenAiToolCall {
            id,
            kind: "function".to_string(),
            function: OpenAiFunctionCall {
                name,
                arguments: args,
            },
        });
    }

    Ok(outcome)
}

pub fn extract_api_error(status: u16, body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body)
        && let Some(msg) = val
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| val.get("message").and_then(Value::as_str))
    {
        return format!("API error {status}: {msg}");
    }
    let snippet = body.trim();
    let short: String = snippet.chars().take(180).collect();
    if short.is_empty() {
        format!("API error {status}")
    } else {
        format!("API error {status}: {short}")
    }
}

pub fn create_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(90))
        .build()
        .context("failed to build HTTP client")
}

pub fn notify_thinking(tx: &mpsc::UnboundedSender<vexo_protocol::AgentEvent>, chunk: StreamChunk) {
    use vexo_protocol::AgentEvent;
    match chunk {
        StreamChunk::Thinking(s) => {
            let _ = tx.send(AgentEvent::ThinkingDelta(s));
        }
        StreamChunk::Content(s) => {
            let _ = tx.send(AgentEvent::TextDelta(s));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_openai_error_message() {
        let raw = r#"{"error":{"message":"rate limit exceeded"}}"#;
        assert_eq!(
            extract_api_error(429, raw),
            "API error 429: rate limit exceeded"
        );
    }

    #[test]
    fn falls_back_to_body_snippet_when_not_json() {
        let msg = extract_api_error(502, "bad gateway");
        assert_eq!(msg, "API error 502: bad gateway");
    }
}
