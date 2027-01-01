use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use vexo_protocol::EffortLevel;

use crate::providers::{ProviderProtocol, detect_protocol};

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
    #[serde(default)]
    pub extra_content: Option<Value>,
}

impl Serialize for ChatMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let len = 1
            + usize::from(self.content.is_some() || self.images.is_some())
            + usize::from(self.reasoning_content.is_some())
            + usize::from(self.tool_calls.is_some())
            + usize::from(self.tool_call_id.is_some())
            + usize::from(self.extra_content.is_some());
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
        if let Some(ec) = &self.extra_content {
            map.serialize_entry("extra_content", ec)?;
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
            extra_content: None,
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
            extra_content: None,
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
            extra_content: None,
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
            extra_content: None,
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
            extra_content: None,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_content: Option<Value>,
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
    pub extra_content: Option<Value>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum StreamChunk {
    Thinking(String),
    Content(String),
}

#[derive(Debug, Clone)]
pub struct RequestOptions<'a> {
    pub provider: &'a str,
    pub effort: EffortLevel,
}

fn gemini_supports_minimal(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    if lower.contains("gemini-4") {
        lower.contains("helium")
    } else if lower.contains("gemini-3") {
        !lower.contains("pro")
    } else {
        false
    }
}

fn gemini_supports_xhigh(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    lower.contains("gemini-4-neon")
        || lower.contains("gemini-4-hydrogen")
        || lower.contains("gemini-helium")
}

fn gemini_thinking_level(model: &str, effort: EffortLevel) -> &'static str {
    match effort {
        EffortLevel::Off => {
            if gemini_supports_minimal(model) {
                "minimal"
            } else {
                "low"
            }
        }
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::XHigh => {
            if gemini_supports_xhigh(model) {
                "xhigh"
            } else {
                "high"
            }
        }
    }
}

fn gemini_25_effort(model: &str, effort: EffortLevel) -> &'static str {
    let lower = model.to_ascii_lowercase();
    match effort {
        EffortLevel::Off => {
            if lower.contains("pro") {
                "low"
            } else {
                "none"
            }
        }
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High | EffortLevel::XHigh => "high",
    }
}

fn openai_compat_reasoning_effort(
    provider: &str,
    model: &str,
    effort: EffortLevel,
) -> Option<&'static str> {
    let provider = provider.to_ascii_lowercase();
    let model = model.to_ascii_lowercase();
    let reasoning = model_looks_reasoning_capable(&model);
    match provider.as_str() {
        "openai" => {
            if !reasoning && !model.starts_with('o') && !model.contains("gpt-5") {
                return None;
            }
            match effort {
                EffortLevel::Off => {
                    if model.contains("gpt-5") {
                        Some("minimal")
                    } else {
                        None
                    }
                }
                EffortLevel::Low => Some("low"),
                EffortLevel::Medium => Some("medium"),
                EffortLevel::High => Some("high"),
                EffortLevel::XHigh => {
                    if model.contains("gpt-5") && !model.contains("mini") {
                        Some("xhigh")
                    } else {
                        Some("high")
                    }
                }
            }
        }
        "xai" | "groq" => {
            if !reasoning {
                return None;
            }
            match effort {
                EffortLevel::Off => None,
                EffortLevel::Low => Some("low"),
                EffortLevel::Medium => Some("medium"),
                EffortLevel::High | EffortLevel::XHigh => Some("high"),
            }
        }
        _ => None,
    }
}

pub fn build_openai_compat_body(
    url: &str,
    provider: &str,
    model: &str,
    effort: EffortLevel,
    messages: &[ChatMessage],
    tools: &Value,
) -> Value {
    let protocol = detect_protocol(provider, url);
    let mut body = json!({
        "model": model,
        "messages": messages,
        "tools": tools,
        "tool_choice": "auto",
        "temperature": 0.2,
        "stream": true,
        "stream_options": { "include_usage": true },
    });

    match protocol {
        ProviderProtocol::GeminiOpenAi => {
            let lower_model = model.to_ascii_lowercase();
            if lower_model.contains("2.5") {
                body["reasoning_effort"] = json!(gemini_25_effort(model, effort));
                body["extra_body"] = json!({
                    "google": {
                        "thinking_config": {
                            "include_thoughts": true
                        }
                    }
                });
            } else {
                let level = gemini_thinking_level(model, effort);
                body["extra_body"] = json!({
                    "google": {
                        "thinking_config": {
                            "thinking_level": level,
                            "include_thoughts": true
                        }
                    }
                });
            }
        }
        ProviderProtocol::OpenAiCompat => {
            if url.contains("openrouter.ai") {
                if effort == EffortLevel::Off {
                    body["reasoning"] = json!({ "enabled": false });
                } else {
                    body["reasoning"] = json!({ "effort": effort.as_str() });
                }
            } else if let Some(eff) = openai_compat_reasoning_effort(provider, model, effort) {
                body["reasoning_effort"] = json!(eff);
            }
        }
        ProviderProtocol::AnthropicNative => {}
    }
    body
}

fn model_looks_reasoning_capable(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    [
        "o1",
        "o3",
        "o4",
        "gpt-5",
        "qwen3",
        "deepseek-reasoner",
        "deepseek-r1",
        "grok-3-mini",
        "grok-4",
        "nemotron",
        "gemini",
        "claude-3-7",
        "claude-sonnet-4",
        "claude-opus-4",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
}

#[derive(Debug, Default)]
struct OptionalRetryState {
    downgrades: u8,
    stripped: bool,
}

fn downgrade_effort(effort: EffortLevel) -> EffortLevel {
    match effort {
        EffortLevel::XHigh => EffortLevel::High,
        EffortLevel::High => EffortLevel::Medium,
        EffortLevel::Medium => EffortLevel::Low,
        EffortLevel::Low | EffortLevel::Off => EffortLevel::Off,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_optional_retry(
    body: &mut Value,
    effort: &mut EffortLevel,
    url: &str,
    provider: &str,
    model: &str,
    messages: &[ChatMessage],
    tools: &Value,
    raw_error: &str,
    state: &mut OptionalRetryState,
) -> bool {
    let lower = raw_error.to_ascii_lowercase();
    let mentions_optional = [
        "reasoning",
        "thinking",
        "effort",
        "extra_body",
        "stream_options",
        "include_usage",
        "unsupported",
        "unrecognized",
        "unknown field",
        "extra fields",
        "not supported",
        "invalid",
    ]
    .iter()
    .any(|k| lower.contains(k));
    if !mentions_optional {
        return false;
    }

    if (lower.contains("stream_options") || lower.contains("include_usage"))
        && let Some(m) = body.as_object_mut()
        && m.remove("stream_options").is_some()
    {
        return true;
    }
    if lower.contains("extra_body")
        && let Some(m) = body.as_object_mut()
        && m.remove("extra_body").is_some()
    {
        return true;
    }

    let has_reasoning = body.get("reasoning").is_some()
        || body.get("reasoning_effort").is_some()
        || body.get("extra_body").is_some();
    if !has_reasoning {
        return false;
    }

    let field_error = lower.contains("unknown field")
        || lower.contains("unrecognized")
        || lower.contains("extra field")
        || lower.contains("extra fields");
    if !field_error && state.downgrades < 2 && *effort != EffortLevel::Off {
        let lowered = downgrade_effort(*effort);
        if lowered != *effort {
            *effort = lowered;
            *body = build_openai_compat_body(url, provider, model, *effort, messages, tools);
            state.downgrades += 1;
            return true;
        }
    }

    if !state.stripped {
        if let Some(m) = body.as_object_mut() {
            m.remove("reasoning");
            m.remove("reasoning_effort");
            m.remove("extra_body");
            m.remove("stream_options");
        }
        state.stripped = true;
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub async fn stream_chat_completion(
    client: &reqwest::Client,
    api_base: &str,
    api_key: Option<&str>,
    model: &str,
    messages: &[ChatMessage],
    tools: &Value,
    opts: RequestOptions<'_>,
    mut on_chunk: impl FnMut(StreamChunk),
) -> Result<StreamOutcome> {
    let protocol = detect_protocol(opts.provider, api_base);
    if protocol == ProviderProtocol::AnthropicNative {
        return stream_anthropic_messages(
            client,
            api_base,
            api_key,
            model,
            messages,
            tools,
            opts.effort,
            on_chunk,
        )
        .await;
    }

    let url = format!("{}/chat/completions", api_base.trim_end_matches('/'));
    let mut current_effort = opts.effort;
    let mut body =
        build_openai_compat_body(&url, opts.provider, model, current_effort, messages, tools);

    let mut last_err: Option<anyhow::Error> = None;
    let mut optional_state = OptionalRetryState::default();
    let mut optional_retries = 0usize;
    let mut attempt = 0usize;
    while attempt < 3 {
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
                attempt += 1;
                continue;
            }
            Err(e) => {
                return Err(anyhow!(e)).with_context(|| format!("request to {url} failed"));
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let raw = resp.text().await.unwrap_or_default();
            if optional_retries < 3
                && matches!(status.as_u16(), 400 | 422)
                && apply_optional_retry(
                    &mut body,
                    &mut current_effort,
                    &url,
                    opts.provider,
                    model,
                    messages,
                    tools,
                    &raw,
                    &mut optional_state,
                )
            {
                optional_retries += 1;
                continue;
            }
            let msg = extract_api_error(status.as_u16(), &raw);
            let transient = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
            if transient && attempt < 2 {
                last_err = Some(anyhow!(msg));
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
                attempt += 1;
                continue;
            }
            return Err(anyhow!(msg));
        }

        let mut outcome = StreamOutcome::default();
        let mut tool_acc: Vec<(String, String, String, Option<Value>)> = Vec::new();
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

                if let Some(ec) = delta.get("extra_content").filter(|v| !v.is_null()) {
                    outcome.extra_content = Some(ec.clone());
                }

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
                            tool_acc.push((String::new(), String::new(), String::new(), None));
                        }
                        if let Some(id) = call.get("id").and_then(Value::as_str)
                            && !id.is_empty()
                        {
                            tool_acc[idx].0 = id.to_string();
                        }
                        if let Some(ec) = call.get("extra_content").filter(|v| !v.is_null()) {
                            tool_acc[idx].3 = Some(ec.clone());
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
                attempt += 1;
                continue;
            }
            return Err(err);
        }

        for (i, (id, name, args, extra)) in tool_acc.into_iter().enumerate() {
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
                extra_content: extra,
            });
        }

        return Ok(outcome);
    }

    Err(last_err.unwrap_or_else(|| anyhow!("request to {url} failed after retries")))
}

fn parse_data_uri(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    Some((mime, data))
}

pub fn build_anthropic_body(
    model: &str,
    effort: EffortLevel,
    messages: &[ChatMessage],
    tools: &Value,
) -> Value {
    let mut system_parts: Vec<String> = Vec::new();
    let mut anth_msgs: Vec<Value> = Vec::new();

    for m in messages {
        match m.role.as_str() {
            "system" => {
                if let Some(c) = &m.content
                    && !c.trim().is_empty()
                {
                    system_parts.push(c.clone());
                }
            }
            "user" => {
                if let Some(imgs) = m.images.as_ref().filter(|v| !v.is_empty()) {
                    let mut blocks = Vec::new();
                    if let Some(c) = &m.content
                        && !c.is_empty()
                    {
                        blocks.push(json!({"type": "text", "text": c}));
                    }
                    for u in imgs {
                        if let Some((mime, b64)) = parse_data_uri(u) {
                            blocks.push(json!({
                                "type": "image",
                                "source": { "type": "base64", "media_type": mime, "data": b64 }
                            }));
                        }
                    }
                    anth_msgs.push(json!({"role": "user", "content": blocks}));
                } else {
                    anth_msgs.push(json!({
                        "role": "user",
                        "content": m.content.clone().unwrap_or_default()
                    }));
                }
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if let Some(c) = &m.content
                    && !c.is_empty()
                {
                    blocks.push(json!({"type": "text", "text": c}));
                }
                if let Some(tcs) = &m.tool_calls {
                    for tc in tcs {
                        let input: Value =
                            serde_json::from_str(&tc.function.arguments).unwrap_or(json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.function.name,
                            "input": input
                        }));
                    }
                }
                if blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": ""}));
                }
                anth_msgs.push(json!({"role": "assistant", "content": blocks}));
            }
            "tool" => {
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content.clone().unwrap_or_default()
                });
                if let Some(last) = anth_msgs.last_mut()
                    && last.get("role") == Some(&json!("user"))
                    && last.get("content").is_some_and(Value::is_array)
                    && let Some(arr) = last.get_mut("content").and_then(Value::as_array_mut)
                {
                    arr.push(block);
                    continue;
                }
                anth_msgs.push(json!({"role": "user", "content": [block]}));
            }
            _ => {}
        }
    }

    let anth_tools: Vec<Value> = tools
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let f = t.get("function")?;
                    Some(json!({
                        "name": f.get("name")?,
                        "description": f.get("description").and_then(Value::as_str).unwrap_or(""),
                        "input_schema": f.get("parameters").cloned().unwrap_or(json!({"type":"object"}))
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let budget = match effort {
        EffortLevel::Off => 0u64,
        EffortLevel::Low => 2048,
        EffortLevel::Medium => 6144,
        EffortLevel::High => 16384,
        EffortLevel::XHigh => 28672,
    };

    let mut body = json!({
        "model": model,
        "max_tokens": if budget > 0 { (budget + 4096).max(8192) } else { 4096 },
        "messages": anth_msgs,
        "stream": true,
    });
    if !system_parts.is_empty() {
        body["system"] = json!(system_parts.join("\n\n"));
    }
    if !anth_tools.is_empty() {
        body["tools"] = json!(anth_tools);
    }
    if budget > 0 {
        body["thinking"] = json!({ "type": "enabled", "budget_tokens": budget });
    } else {
        body["temperature"] = json!(0.2);
    }
    body
}

#[allow(clippy::too_many_arguments)]
async fn stream_anthropic_messages(
    client: &reqwest::Client,
    api_base: &str,
    api_key: Option<&str>,
    model: &str,
    messages: &[ChatMessage],
    tools: &Value,
    effort: EffortLevel,
    mut on_chunk: impl FnMut(StreamChunk),
) -> Result<StreamOutcome> {
    let url = format!("{}/messages", api_base.trim_end_matches('/'));
    let body = build_anthropic_body(model, effort, messages, tools);

    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..3 {
        let mut r = client
            .post(&url)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&body);
        if let Some(key) = api_key {
            r = r.header("x-api-key", key);
        }
        let resp = match r.send().await {
            Ok(res) => res,
            Err(e) if attempt < 2 => {
                let _ = e;
                tokio::time::sleep(std::time::Duration::from_millis(750 * (attempt as u64 + 1)))
                    .await;
                continue;
            }
            Err(e) => return Err(anyhow!(e)).with_context(|| format!("request to {url} failed")),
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
        let mut buf = String::new();
        let mut stream = resp.bytes_stream();
        let mut stream_err: Option<anyhow::Error> = None;
        let mut current_tool_idx: Option<usize> = None;
        let mut tool_json_acc: Vec<String> = Vec::new();
        let mut tool_started: Vec<(String, String)> = Vec::new();

        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(e) => {
                    stream_err = Some(anyhow!(e).context("anthropic stream read error"));
                    break;
                }
            };
            buf.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                if line.is_empty() || line.starts_with(':') || line.starts_with("event:") {
                    continue;
                }
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let Ok(val) = serde_json::from_str::<Value>(data.trim()) else {
                    continue;
                };
                match val.get("type").and_then(Value::as_str) {
                    Some("message_start") => {
                        if let Some(pt) = val
                            .pointer("/message/usage/input_tokens")
                            .and_then(Value::as_u64)
                        {
                            outcome.prompt_tokens = Some(pt);
                        }
                    }
                    Some("message_delta") => {
                        if let Some(ct) =
                            val.pointer("/usage/output_tokens").and_then(Value::as_u64)
                        {
                            outcome.completion_tokens = Some(ct);
                        }
                    }
                    Some("content_block_start") => {
                        let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if let Some(cb) = val.get("content_block")
                            && cb.get("type").and_then(Value::as_str) == Some("tool_use")
                        {
                            let id = cb
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("call_0")
                                .to_string();
                            let name = cb
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            while tool_started.len() <= idx {
                                tool_started.push((String::new(), String::new()));
                                tool_json_acc.push(String::new());
                            }
                            tool_started[idx] = (id, name);
                            if let Some(init) = cb.get("input")
                                && !init.is_null()
                                && init != &json!({})
                            {
                                tool_json_acc[idx] = init.to_string();
                            }
                            current_tool_idx = Some(idx);
                        }
                    }
                    Some("content_block_delta") => {
                        let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if let Some(delta) = val.get("delta") {
                            match delta.get("type").and_then(Value::as_str) {
                                Some("thinking_delta") => {
                                    if let Some(t) = delta.get("thinking").and_then(Value::as_str)
                                        && !t.is_empty()
                                    {
                                        outcome.reasoning_content.push_str(t);
                                        on_chunk(StreamChunk::Thinking(t.to_string()));
                                    }
                                }
                                Some("text_delta") => {
                                    if let Some(t) = delta.get("text").and_then(Value::as_str)
                                        && !t.is_empty()
                                    {
                                        outcome.content.push_str(t);
                                        on_chunk(StreamChunk::Content(t.to_string()));
                                    }
                                }
                                Some("input_json_delta") => {
                                    if let Some(part) =
                                        delta.get("partial_json").and_then(Value::as_str)
                                        && !part.is_empty()
                                    {
                                        let target = current_tool_idx.unwrap_or(idx);
                                        while tool_json_acc.len() <= target {
                                            tool_started.push((String::new(), String::new()));
                                            tool_json_acc.push(String::new());
                                        }
                                        tool_json_acc[target].push_str(part);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Some("content_block_stop") => {
                        current_tool_idx = None;
                    }
                    Some("error") => {
                        let msg = val
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("Anthropic stream error");
                        return Err(anyhow!("Anthropic API error: {msg}"));
                    }
                    _ => {}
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

        for (i, (id, name)) in tool_started.into_iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            let args = tool_json_acc.get(i).cloned().unwrap_or_default();
            let args = if args.trim().is_empty() {
                "{}".to_string()
            } else {
                args
            };
            outcome.tool_calls.push(OpenAiToolCall {
                id: if id.is_empty() {
                    format!("call_{i}")
                } else {
                    id
                },
                kind: "function".to_string(),
                function: OpenAiFunctionCall {
                    name,
                    arguments: args,
                },
                extra_content: None,
            });
        }
        return Ok(outcome);
    }

    Err(last_err.unwrap_or_else(|| anyhow!("Anthropic request to {url} failed after retries")))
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

    #[test]
    fn gemini_thought_signature_roundtrips_in_serialization() {
        let sig = json!({"google": {"thought_signature": "AY89a18IwQsQ8in/"}});
        let tc = OpenAiToolCall {
            id: "call_1".to_string(),
            kind: "function".to_string(),
            function: OpenAiFunctionCall {
                name: "run_shell".to_string(),
                arguments: "{\"command\":\"ls\"}".to_string(),
            },
            extra_content: Some(sig.clone()),
        };
        let mut msg = ChatMessage::assistant(None, None, Some(vec![tc]));
        msg.extra_content = Some(json!({"google": {"nested": 1}}));
        let val = serde_json::to_value(&msg).unwrap();
        assert_eq!(
            val["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "AY89a18IwQsQ8in/"
        );
        assert_eq!(val["extra_content"]["google"]["nested"], 1);
    }

    #[test]
    fn gemini_thinking_level_mapping_never_conflicts() {
        let msgs = vec![ChatMessage::user("hi")];
        let tools = json!([]);

        let b35 = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-3.5-flash",
            EffortLevel::High,
            &msgs,
            &tools,
        );
        assert!(b35.get("reasoning_effort").is_none());
        assert_eq!(
            b35["extra_body"]["google"]["thinking_config"]["thinking_level"],
            "high"
        );

        let b4 = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-4-hydrogen",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(
            b4["extra_body"]["google"]["thinking_config"]["thinking_level"],
            "xhigh"
        );

        let b38 = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-3.8-flash",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(
            b38["extra_body"]["google"]["thinking_config"]["thinking_level"],
            "minimal"
        );

        // Gemini 4 Carbon rejects minimal (only Helium accepts it) and rejects xhigh.
        let b4_off = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-4-carbon",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(
            b4_off["extra_body"]["google"]["thinking_config"]["thinking_level"],
            "low"
        );
        let b4_xhigh = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-4-carbon",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(
            b4_xhigh["extra_body"]["google"]["thinking_config"]["thinking_level"],
            "high"
        );
        assert_eq!(
            b4["extra_body"]["google"]["thinking_config"]["include_thoughts"],
            true
        );
        assert!(b4.get("reasoning_effort").is_none());

        let b25 = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-2.5-flash",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(b25["reasoning_effort"], "none");
        assert_eq!(
            b25["extra_body"]["google"]["thinking_config"]["include_thoughts"],
            true
        );
        let b25_pro_off = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-2.5-pro",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(b25_pro_off["reasoning_effort"], "low");
        let b25_xhigh = build_openai_compat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
            "gemini",
            "gemini-2.5-flash",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(b25_xhigh["reasoning_effort"], "high");
    }

    #[test]
    fn provider_effort_payloads_are_valid_and_clamped() {
        let msgs = vec![ChatMessage::user("hi")];
        let tools = json!([]);

        // OpenRouter forwards the full enum, including xhigh, and disables cleanly on Off.
        let or_high = build_openai_compat_body(
            "https://openrouter.ai/api/v1/chat/completions",
            "openrouter",
            "nvidia/nemotron-3.5-super-vl:free",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(or_high["reasoning"]["effort"], "xhigh");
        let or_off = build_openai_compat_body(
            "https://openrouter.ai/api/v1/chat/completions",
            "openrouter",
            "nvidia/nemotron-3.5-super-vl:free",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(or_off["reasoning"]["enabled"], false);
        assert!(or_off["reasoning"].get("effort").is_none());

        // Older OpenAI reasoning models accept up to high; xhigh must clamp, not 400.
        let o4_xhigh = build_openai_compat_body(
            "https://api.openai.com/v1/chat/completions",
            "openai",
            "o4-mini",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(o4_xhigh["reasoning_effort"], "high");
        let gpt5_off = build_openai_compat_body(
            "https://api.openai.com/v1/chat/completions",
            "openai",
            "gpt-5-mini",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(gpt5_off["reasoning_effort"], "minimal");
        let gpt5_xhigh = build_openai_compat_body(
            "https://api.openai.com/v1/chat/completions",
            "openai",
            "gpt-5",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(gpt5_xhigh["reasoning_effort"], "xhigh");
        let gpt41_high = build_openai_compat_body(
            "https://api.openai.com/v1/chat/completions",
            "openai",
            "gpt-4.1-mini",
            EffortLevel::High,
            &msgs,
            &tools,
        );
        assert!(gpt41_high.get("reasoning_effort").is_none());

        // Other OpenAI-compatible vendors only receive fields they actually support.
        let xai_xhigh = build_openai_compat_body(
            "https://api.x.ai/v1/chat/completions",
            "xai",
            "grok-3-mini",
            EffortLevel::XHigh,
            &msgs,
            &tools,
        );
        assert_eq!(xai_xhigh["reasoning_effort"], "high");
        let deepseek_high = build_openai_compat_body(
            "https://api.deepseek.com/v1/chat/completions",
            "deepseek",
            "deepseek-reasoner",
            EffortLevel::High,
            &msgs,
            &tools,
        );
        assert!(deepseek_high.get("reasoning_effort").is_none());
    }

    #[test]
    fn optional_payload_retry_downgrades_effort_before_stripping() {
        let msgs = vec![ChatMessage::user("hi")];
        let tools = json!([]);
        let url = "https://api.openai.com/v1/chat/completions";
        let mut body =
            build_openai_compat_body(url, "openai", "o4-mini", EffortLevel::High, &msgs, &tools);
        assert_eq!(body["reasoning_effort"], "high");
        let mut effort = EffortLevel::High;
        let mut state = OptionalRetryState::default();
        assert!(apply_optional_retry(
            &mut body,
            &mut effort,
            url,
            "openai",
            "o4-mini",
            &msgs,
            &tools,
            "API error 400: reasoning_effort high is not supported",
            &mut state,
        ));
        assert_eq!(effort, EffortLevel::Medium);
        assert_eq!(body["reasoning_effort"], "medium");
        assert!(apply_optional_retry(
            &mut body,
            &mut effort,
            url,
            "openai",
            "o4-mini",
            &msgs,
            &tools,
            "API error 400: reasoning_effort medium is not supported",
            &mut state,
        ));
        assert_eq!(effort, EffortLevel::Low);
        assert_eq!(body["reasoning_effort"], "low");
        assert!(apply_optional_retry(
            &mut body,
            &mut effort,
            url,
            "openai",
            "o4-mini",
            &msgs,
            &tools,
            "API error 400: reasoning_effort low is not supported",
            &mut state,
        ));
        assert!(
            body.get("reasoning_effort").is_none(),
            "when no lower effort remains, optional field is stripped"
        );
        // After a model clearly rejects reasoning, a second optional error strips instead of looping.
        let mut body2 = build_openai_compat_body(
            url,
            "openai",
            "gpt-5-mini",
            EffortLevel::Medium,
            &msgs,
            &tools,
        );
        let mut effort2 = EffortLevel::Medium;
        let mut state2 = OptionalRetryState::default();
        assert!(apply_optional_retry(
            &mut body2,
            &mut effort2,
            url,
            "openai",
            "gpt-5-mini",
            &msgs,
            &tools,
            "API error 400: unknown field reasoning_effort",
            &mut state2,
        ));
        assert!(body2.get("reasoning_effort").is_none());
    }

    #[test]
    fn openrouter_effort_and_anthropic_payload_translate_cleanly() {
        let msgs = vec![ChatMessage::system("sys"), ChatMessage::user("hello")];
        let tools = json!([{
            "type": "function",
            "function": {
                "name": "run_shell",
                "description": "Run command",
                "parameters": {"type": "object", "properties": {"command": {"type": "string"}}}
            }
        }]);
        let or_body = build_openai_compat_body(
            "https://openrouter.ai/api/v1/chat/completions",
            "openrouter",
            "nvidia/nemotron-3.5-super-vl:free",
            EffortLevel::Off,
            &msgs,
            &tools,
        );
        assert_eq!(or_body["reasoning"]["enabled"], false);

        let anth = build_anthropic_body("claude-sonnet-4-5", EffortLevel::High, &msgs, &tools);
        assert_eq!(anth["thinking"]["type"], "enabled");
        assert_eq!(anth["thinking"]["budget_tokens"], 16384);
        assert!(anth.get("temperature").is_none());
        assert_eq!(anth["system"], "sys");
        assert_eq!(anth["tools"][0]["name"], "run_shell");
    }
}
