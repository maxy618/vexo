use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const MAX_VISION_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub reasoning_content: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<OpenAiToolCall>>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub images: Option<Vec<String>>,
}

impl Serialize for ChatMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let len = 1
            + usize::from(self.content.is_some() || self.images.is_some())
            + usize::from(self.reasoning_content.is_some())
            + usize::from(self.tool_calls.is_some())
            + usize::from(self.tool_call_id.is_some());
        let mut map = serializer.serialize_map(Some(len))?;
        map.serialize_entry("role", &self.role)?;
        if let Some(images) = self.images.as_ref().filter(|v| !v.is_empty()) {
            let mut parts = Vec::with_capacity(images.len() + 1);
            if let Some(text) = self.content.as_deref()
                && !text.is_empty()
            {
                parts.push(json!({"type": "text", "text": text}));
            }
            for url in images {
                parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
            }
            map.serialize_entry("content", &parts)?;
        } else if let Some(content) = &self.content {
            map.serialize_entry("content", content)?;
        }
        if let Some(rc) = &self.reasoning_content {
            map.serialize_entry("reasoning_content", rc)?;
        }
        if let Some(tc) = &self.tool_calls {
            map.serialize_entry("tool_calls", tc)?;
        }
        if let Some(tcid) = &self.tool_call_id {
            map.serialize_entry("tool_call_id", tcid)?;
        }
        map.end()
    }
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
            images: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
            images: None,
        }
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
            images: if images.is_empty() {
                None
            } else {
                Some(images)
            },
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            images: None,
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
            images: None,
        }
    }
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, rem) = bytes.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match rem {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

pub fn encode_image_data_uri(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path)
        .with_context(|| format!("failed to stat image {}", path.display()))?;
    if meta.len() > MAX_VISION_IMAGE_BYTES {
        bail!(
            "image {} exceeds {} MiB vision limit",
            path.display(),
            MAX_VISION_IMAGE_BYTES / (1024 * 1024)
        );
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        other => bail!("unsupported image extension '{other}' (use png, jpg, jpeg, or webp)"),
    };
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read image {}", path.display()))?;
    Ok(format!("data:{mime};base64,{}", encode_base64(&bytes)))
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

    let mut last_err: Option<anyhow::Error> = None;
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
        let resp = match r.send().await {
            Ok(res) => res,
            Err(e) if attempt < 2 => {
                let _ = e;
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
                continue;
            }
            Err(e) => {
                return Err(anyhow!(e)).with_context(|| format!("request to {url} failed"));
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let raw = resp.text().await.unwrap_or_default();
            let msg = extract_api_error(status.as_u16(), &raw);
            let transient = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
            if transient && attempt < 2 {
                last_err = Some(anyhow!(msg));
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
                continue;
            }
            return Err(anyhow!(msg));
        }

        let mut outcome = StreamOutcome::default();
        let mut tool_acc: Vec<(String, String, String)> = Vec::new();
        let mut buf = String::new();
        let mut stream = resp.bytes_stream();
        let mut stream_err: Option<anyhow::Error> = None;

        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(e) => {
                    stream_err = Some(anyhow!(e).context("stream read error"));
                    break;
                }
            };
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

        if let Some(err) = stream_err {
            if attempt < 2 {
                last_err = Some(err);
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
                continue;
            }
            return Err(err);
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

        return Ok(outcome);
    }

    Err(last_err.unwrap_or_else(|| anyhow!("request to {url} failed after retries")))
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

    #[test]
    fn text_only_message_serializes_plain_string_content() {
        let msg = ChatMessage::user("hello");
        let val = serde_json::to_value(&msg).unwrap();
        assert_eq!(val["content"], "hello");
        assert!(val.get("images").is_none());
    }

    #[test]
    fn multimodal_message_serializes_image_url_parts() {
        let msg = ChatMessage::user_with_images(
            "inspect layout",
            vec!["data:image/png;base64,AAAA".to_string()],
        );
        let val = serde_json::to_value(&msg).unwrap();
        let parts = val["content"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[0]["text"], "inspect layout");
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }
}
