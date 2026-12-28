//! AI assistant transport. API keys live in the system credential store (Windows Credential Manager, macOS Keychain, Secret
//! Service on Linux; never in the webview or in
//! settings files). Providers:
//! * `anthropic` — Claude Messages API over raw HTTP (Rust has no official SDK), streaming SSE.
//!   Default model `claude-opus-5-5`, adaptive thinking (implicit), refusal fallback enabled.
//! * `gemini` — Google Gemini API (`v1beta/models/{model}:streamGenerateContent?alt=sse`), streaming SSE.
//!   Models `gemini-4-hydrogen | -argon | -neon | -carbon`; the effort setting maps to `thinkingLevel`.
//! * `ollama` — a local model server (fully offline / private), OpenAI-style chat endpoint.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::sync::watch;

const KEYRING_SERVICE: &str = "VellTeX";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiConfig {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    /// "low" | "medium" | "high" | "xhigh" | "max" (Claude only)
    pub effort: String,
    pub max_tokens: u32,
}

impl Default for AiConfig {
    fn default() -> Self {
        AiConfig {
            provider: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: String::new(),
            effort: "medium".into(),
            max_tokens: 16000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AiDelta {
    request_id: String,
    text: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDone {
    pub request_id: String,
    pub text: String,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
    pub model: Option<String>,
}

/// Cloud providers whose API keys may be stored (the webview cannot create arbitrary credential entries).
const KEY_PROVIDERS: &[&str] = &["anthropic", "gemini"];

pub fn set_key(provider: &str, key: &str) -> anyhow::Result<()> {
    if !KEY_PROVIDERS.contains(&provider) {
        anyhow::bail!("unknown AI provider: {provider}");
    }
    let trimmed = key.trim();
    let e = keyring::Entry::new(KEYRING_SERVICE, provider)?;
    if trimmed.is_empty() {
        remove_key(&e)?;
    } else {
        if !trimmed.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
            anyhow::bail!("API key must contain only visible ASCII characters (no spaces or line breaks).");
        }
        e.set_password(trimmed)?;
    }
    Ok(())
}

fn remove_key(entry: &keyring::Entry) -> keyring::Result<()> {
    match entry.delete_credential() {
        Err(keyring::Error::NoEntry) => Ok(()),
        result => result,
    }
}

pub fn get_key(provider: &str) -> Option<String> {
    if !KEY_PROVIDERS.contains(&provider) {
        return None;
    }
    if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, provider) {
        if let Ok(k) = e.get_password() {
            if !k.is_empty() {
                return Some(k);
            }
        }
    }
    let env = match provider {
        "anthropic" => "ANTHROPIC_API_KEY",
        "gemini" => "GEMINI_API_KEY",
        _ => return None,
    };
    std::env::var(env).ok().filter(|k| !k.is_empty())
}

pub fn has_key(provider: &str) -> bool {
    get_key(provider).is_some()
}

fn client() -> &'static reqwest::Client {
    static CLIENT: once_cell::sync::Lazy<reqwest::Client> = once_cell::sync::Lazy::new(|| {
        reqwest::Client::builder()
            .user_agent("VellTeX/0.1 (LaTeX editor)")
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(240))
            .pool_idle_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_default()
    });
    &CLIENT
}

/// Send an HTTP request while watching the cancellation channel so Stop cancels immediately
/// even while waiting for response headers (e.g., during extended model thinking).
async fn send_cancellable(
    req: reqwest::RequestBuilder,
    cancel: &mut watch::Receiver<bool>,
) -> anyhow::Result<Option<reqwest::Response>> {
    if *cancel.borrow() {
        return Ok(None);
    }
    let send_fut = req.send();
    tokio::pin!(send_fut);
    loop {
        tokio::select! {
            res = &mut send_fut => return Ok(Some(res?)),
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    return Ok(None);
                }
            }
        }
    }
}

/// Drop empty turns, drop leading assistant turns, and merge consecutive same-role messages so
/// providers requiring alternating turns (Gemini, Anthropic) never reject conversation history.
fn sanitize_messages(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    for m in messages {
        let content = m.content.trim();
        if content.is_empty() {
            continue;
        }
        let role = if m.role == "assistant" { "assistant" } else { "user" };
        if out.is_empty() && role == "assistant" {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.role == role {
                last.content.push_str("\n\n");
                last.content.push_str(content);
                continue;
            }
        }
        out.push(ChatMessage { role: role.into(), content: content.into() });
    }
    out
}

/// Stream a chat completion; emits `ai-delta` events and returns the final text.
pub async fn chat(
    app: tauri::AppHandle,
    request_id: String,
    cfg: AiConfig,
    system: String,
    messages: Vec<ChatMessage>,
    mut cancel: watch::Receiver<bool>,
) -> AiDone {
    let res = match cfg.provider.as_str() {
        "ollama" => chat_ollama(&app, &request_id, &cfg, &system, &messages, &mut cancel).await,
        "gemini" => chat_gemini(&app, &request_id, &cfg, &system, &messages, &mut cancel).await,
        _ => chat_anthropic(&app, &request_id, &cfg, &system, &messages, &mut cancel).await,
    };
    match res {
        Ok((text, stop, model)) => AiDone { request_id, text, stop_reason: stop, error: None, model },
        Err(e) => AiDone { request_id, text: String::new(), stop_reason: None, error: Some(format!("{e:#}")), model: None },
    }
}

/// Find the earliest SSE event boundary (`\n\n` or `\r\n\r\n`) in raw bytes.
/// Returns `(event_end, separator_len)`.
pub(crate) fn find_sse_boundary(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == b'\n' && buf[i + 1] == b'\n' {
            return Some((i, 2));
        }
        if buf[i] == b'\r' && i + 3 < buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, 4));
        }
        i += 1;
    }
    None
}

fn dispatch_sse_event<F>(raw: &[u8], on_event: &mut F) -> anyhow::Result<()>
where
    F: FnMut(&str) -> anyhow::Result<()>,
{
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.lines().filter_map(|line| {
        if line == "data" { return Some(""); }
        let value = line.strip_prefix("data:")?;
        Some(value.strip_prefix(' ').unwrap_or(value))
    });
    if let Some(first) = fields.next() {
        let Some(second) = fields.next() else {
            return on_event(first);
        };
        let mut data = first.to_owned();
        for field in std::iter::once(second).chain(fields) {
            data.push('\n');
            data.push_str(field);
        }
        on_event(&data)?;
    }
    Ok(())
}

/// The buffer contains only an incomplete event between chunks. A separator
/// spanning the boundary can start at most three bytes before the new data.
fn push_sse_chunk<F>(buf: &mut Vec<u8>, chunk: &[u8], on_event: &mut F) -> anyhow::Result<()>
where
    F: FnMut(&str) -> anyhow::Result<()>,
{
    let mut scan = buf.len().saturating_sub(3);
    buf.extend_from_slice(chunk);
    let mut consumed = 0;
    while let Some((pos, len)) = find_sse_boundary(&buf[scan..]) {
        let end = scan + pos;
        dispatch_sse_event(&buf[consumed..end], on_event)?;
        consumed = end + len;
        scan = consumed;
    }
    // Move the incomplete tail at most once, even if a chunk carried many events.
    if consumed != 0 {
        buf.drain(..consumed);
    }
    Ok(())
}

/// Parse an SSE byte stream into event payloads without splitting multi-byte UTF-8 across TCP chunks.
async fn read_sse<F>(
    resp: reqwest::Response,
    cancel: &mut watch::Receiver<bool>,
    mut on_event: F,
) -> anyhow::Result<bool>
where
    F: FnMut(&str) -> anyhow::Result<()>,
{
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    loop {
        tokio::select! {
            chunk = stream.next() => {
                let Some(chunk) = chunk else { break };
                let chunk = chunk?;
                push_sse_chunk(&mut buf, &chunk, &mut on_event)?;
            }
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    return Ok(true);
                }
            }
        }
    }
    if !buf.is_empty() {
        dispatch_sse_event(&buf, &mut on_event)?;
    }
    Ok(false)
}

async fn chat_anthropic(
    app: &tauri::AppHandle,
    request_id: &str,
    cfg: &AiConfig,
    system: &str,
    messages: &[ChatMessage],
    cancel: &mut watch::Receiver<bool>,
) -> anyhow::Result<(String, Option<String>, Option<String>)> {
    let key = tokio::task::spawn_blocking(|| get_key("anthropic"))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow::anyhow!("No Anthropic API key. Add one in Settings → AI assistant."))?;
    let clean = sanitize_messages(messages);
    if clean.is_empty() {
        anyhow::bail!("Message cannot be empty.");
    }
    // Always post Anthropic API keys exclusively to the official HTTPS endpoint (never to cfg.base_url).
    const ANTHROPIC_BASE: &str = "https://api.anthropic.com";
    let model = if cfg.model.trim().is_empty() { "claude-opus-5-5".to_string() } else { cfg.model.clone() };
    let mut body = serde_json::json!({
        "model": model,
        "max_tokens": cfg.max_tokens.max(1024),
        "stream": true,
        "system": system,
        "messages": clean.iter().map(|m| serde_json::json!({"role": m.role, "content": m.content})).collect::<Vec<_>>(),
    });
    if !cfg.effort.is_empty() {
        body["output_config"] = serde_json::json!({ "effort": cfg.effort });
    }
    // Refusal fallback (server-side): only on models that support it.
    let supports_fallback = matches!(model.as_str(), "claude-opus-5-5" | "claude-opus-5" | "claude-fable-5-2" | "claude-fable-5-1" | "claude-sonnet-5-5");
    if supports_fallback {
        body["fallbacks"] = serde_json::json!("default");
    }
    let mut req = client()
        .post(format!("{ANTHROPIC_BASE}/v1/messages"))
        .header("x-api-key", key)
        .header("anthropic-version", "2026-10-21")
        .header("content-type", "application/json");
    if supports_fallback {
        req = req.header("anthropic-beta", "server-side-fallback-2026-07-01");
    }
    let Some(resp) = send_cancellable(req.json(&body), cancel).await? else {
        return Ok((String::new(), Some("cancelled".into()), None));
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(|s| s.to_string()))
            .unwrap_or(text);
        anyhow::bail!("Claude API error {status}: {msg}");
    }
    let mut full = String::new();
    let mut stop: Option<String> = None;
    let mut served_by: Option<String> = None;
    let rid = request_id.to_string();
    let cancelled = read_sse(resp, cancel, |data| {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else { return Ok(()) };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("message_start") => {
                served_by = v.pointer("/message/model").and_then(|m| m.as_str()).map(|s| s.to_string());
            }
            Some("content_block_delta") => {
                if v.pointer("/delta/type").and_then(|t| t.as_str()) == Some("text_delta") {
                    if let Some(t) = v.pointer("/delta/text").and_then(|t| t.as_str()) {
                        full.push_str(t);
                        let _ = app.emit("ai-delta", AiDelta { request_id: rid.clone(), text: t.to_string() });
                    }
                }
            }
            Some("message_delta") => {
                if let Some(s) = v.pointer("/delta/stop_reason").and_then(|s| s.as_str()) {
                    stop = Some(s.to_string());
                }
            }
            Some("error") => {
                let msg = v.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("stream error");
                anyhow::bail!("Claude API error: {msg}");
            }
            _ => {}
        }
        Ok(())
    })
    .await?;
    if cancelled {
        stop = Some("cancelled".into());
    }
    if stop.as_deref() == Some("refusal") && full.is_empty() {
        full = "The model declined this request.".into();
        let _ = app.emit("ai-delta", AiDelta { request_id: rid, text: full.clone() });
    }
    Ok((full, stop, served_by))
}

// ---------------------------------------------------------------------------------------------
// Google Gemini

const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com";
pub const GEMINI_DEFAULT_MODEL: &str = "gemini-4-neon";
pub const GEMINI_MODELS: &[&str] = &["gemini-4-neon", "gemini-4-carbon", "gemini-4-argon", "gemini-4-hydrogen"];

/// Only supported Gemini 4 model ids are accepted (also guards the URL path).
fn gemini_model(m: &str) -> anyhow::Result<String> {
    let m = m.trim();
    let m = m.strip_prefix("models/").unwrap_or(m);
    if m.is_empty() {
        return Ok(GEMINI_DEFAULT_MODEL.into());
    }
    if !GEMINI_MODELS.contains(&m) {
        anyhow::bail!(
            "Unsupported Gemini model: {m}. Only Gemini 4 models (gemini-4-neon, gemini-4-carbon, gemini-4-argon, gemini-4-hydrogen) are supported."
        );
    }
    Ok(m.to_string())
}

/// Map the effort setting to Gemini's `thinkingLevel`. Gemini 4 Carbon and Argon accept LOW, MEDIUM and
/// HIGH; Neon and Hydrogen also accept XHIGH.
fn gemini_thinking_level(model: &str, effort: &str) -> Option<&'static str> {
    if !GEMINI_MODELS.contains(&model) {
        return None;
    }
    let xhigh_ok = matches!(model, "gemini-4-neon" | "gemini-4-hydrogen");
    Some(match effort {
        "low" => "LOW",
        "medium" => "MEDIUM",
        "high" => "HIGH",
        "xhigh" | "max" => {
            if xhigh_ok {
                "XHIGH"
            } else {
                "HIGH"
            }
        }
        _ => return None,
    })
}

fn gemini_body(system: &str, messages: &[ChatMessage], model: &str, effort: &str, max_tokens: u32) -> serde_json::Value {
    let clean = sanitize_messages(messages);
    let contents: Vec<_> = clean
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "model" } else { "user" };
            serde_json::json!({ "role": role, "parts": [{ "text": m.content }] })
        })
        .collect();
    // maxOutputTokens includes thinking tokens on Gemini 4; honour cfg.max_tokens within valid bounds.
    let max_out = if max_tokens == 0 { 32768 } else { max_tokens.clamp(1024, 65536) };
    let mut generation = serde_json::json!({ "maxOutputTokens": max_out });
    if let Some(level) = gemini_thinking_level(model, effort) {
        generation["thinkingConfig"] = serde_json::json!({ "thinkingLevel": level });
    }
    let mut body = serde_json::json!({ "contents": contents, "generationConfig": generation });
    if !system.trim().is_empty() {
        body["systemInstruction"] = serde_json::json!({ "parts": [{ "text": system }] });
    }
    body
}

/// One streamed `GenerateContentResponse`: visible text (thought parts skipped) and stream metadata.
#[derive(Default, Debug, PartialEq)]
struct GeminiChunk {
    text: String,
    finish: Option<String>,
    blocked: Option<String>,
    model: Option<String>,
    error: Option<String>,
}

fn parse_gemini_chunk(data: &str) -> Option<GeminiChunk> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let s = |p: &str| v.pointer(p).and_then(|x| x.as_str()).map(|x| x.to_string());
    let mut c = GeminiChunk { error: s("/error/message"), ..Default::default() };
    if c.error.is_some() {
        return Some(c);
    }
    if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(|p| p.as_array()) {
        for p in parts {
            if p.get("thought").and_then(|t| t.as_bool()) == Some(true) {
                continue;
            }
            if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                c.text.push_str(t);
            }
        }
    }
    c.finish = s("/candidates/0/finishReason");
    c.blocked = s("/promptFeedback/blockReason");
    c.model = s("/modelVersion");
    Some(c)
}

/// Normalize Gemini finish reasons to the stop reasons the UI already knows.
fn gemini_stop(finish: &str) -> String {
    match finish {
        "STOP" => "end_turn".into(),
        "MAX_TOKENS" => "max_tokens".into(),
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => "refusal".into(),
        other => other.to_ascii_lowercase(),
    }
}

async fn chat_gemini(
    app: &tauri::AppHandle,
    request_id: &str,
    cfg: &AiConfig,
    system: &str,
    messages: &[ChatMessage],
    cancel: &mut watch::Receiver<bool>,
) -> anyhow::Result<(String, Option<String>, Option<String>)> {
    let key = tokio::task::spawn_blocking(|| get_key("gemini"))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow::anyhow!("No Gemini API key. Add one in Settings → AI assistant."))?;
    let clean = sanitize_messages(messages);
    if clean.is_empty() {
        anyhow::bail!("Message cannot be empty.");
    }
    // The key is only ever sent to Google's official HTTPS endpoint (never to cfg.base_url), in a header.
    let model = gemini_model(&cfg.model)?;
    let body = gemini_body(system, &clean, &model, &cfg.effort, cfg.max_tokens);
    let req = client()
        .post(format!("{GEMINI_BASE}/v1beta/models/{model}:streamGenerateContent"))
        .query(&[("alt", "sse")])
        .header("x-goog-api-key", key)
        .json(&body);
    let Some(resp) = send_cancellable(req, cancel).await? else {
        return Ok((String::new(), Some("cancelled".into()), Some(model)));
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.pointer("/error/message").and_then(|m| m.as_str()).map(|s| s.to_string()))
            .unwrap_or(text);
        anyhow::bail!("Gemini API error {status}: {msg}");
    }
    let mut full = String::new();
    let mut stop: Option<String> = None;
    let mut served_by: Option<String> = None;
    let mut blocked: Option<String> = None;
    let rid = request_id.to_string();
    let cancelled = read_sse(resp, cancel, |data| {
        let Some(c) = parse_gemini_chunk(data) else { return Ok(()) };
        if let Some(e) = c.error {
            anyhow::bail!("Gemini API error: {e}");
        }
        if !c.text.is_empty() {
            full.push_str(&c.text);
            let _ = app.emit("ai-delta", AiDelta { request_id: rid.clone(), text: c.text });
        }
        if let Some(f) = c.finish {
            stop = Some(gemini_stop(&f));
        }
        if c.blocked.is_some() {
            blocked = c.blocked;
        }
        if c.model.is_some() {
            served_by = c.model;
        }
        Ok(())
    })
    .await?;
    if cancelled {
        stop = Some("cancelled".into());
    }
    if full.is_empty() {
        if let Some(b) = blocked {
            full = format!("Gemini blocked this request ({b}).");
            stop = Some("refusal".into());
            let _ = app.emit("ai-delta", AiDelta { request_id: rid, text: full.clone() });
        } else if stop.as_deref() == Some("refusal") {
            full = "The model declined this request.".into();
            let _ = app.emit("ai-delta", AiDelta { request_id: rid, text: full.clone() });
        }
    }
    Ok((full, stop, served_by.or(Some(model))))
}

async fn chat_ollama(
    app: &tauri::AppHandle,
    request_id: &str,
    cfg: &AiConfig,
    system: &str,
    messages: &[ChatMessage],
    cancel: &mut watch::Receiver<bool>,
) -> anyhow::Result<(String, Option<String>, Option<String>)> {
    let base = if cfg.base_url.trim().is_empty() { "http://localhost:11434" } else { cfg.base_url.trim_end_matches('/') };
    let url = url_host_is_local(base);
    if !url {
        anyhow::bail!("The local model provider only connects to localhost.");
    }
    let clean = sanitize_messages(messages);
    if clean.is_empty() {
        anyhow::bail!("Message cannot be empty.");
    }
    let mut msgs = vec![serde_json::json!({"role": "system", "content": system})];
    msgs.extend(clean.iter().map(|m| serde_json::json!({"role": m.role, "content": m.content})));
    let body = serde_json::json!({ "model": cfg.model, "messages": msgs, "stream": true });
    let Some(resp) = send_cancellable(client().post(format!("{base}/v1/chat/completions")).json(&body), cancel).await? else {
        return Ok((String::new(), Some("cancelled".into()), Some(cfg.model.clone())));
    };
    if !resp.status().is_success() {
        let status = resp.status();
        anyhow::bail!("Local model error {status}: {}", resp.text().await.unwrap_or_default());
    }
    let mut full = String::new();
    let rid = request_id.to_string();
    let cancelled = read_sse(resp, cancel, |data| {
        if data == "[DONE]" {
            return Ok(());
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
            if let Some(t) = v.pointer("/choices/0/delta/content").and_then(|t| t.as_str()) {
                full.push_str(t);
                let _ = app.emit("ai-delta", AiDelta { request_id: rid.clone(), text: t.to_string() });
            }
        }
        Ok(())
    })
    .await?;
    Ok((full, Some(if cancelled { "cancelled".into() } else { "end_turn".into() }), Some(cfg.model.clone())))
}

pub fn url_host_is_local(base: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base) else { return false };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower == "localhost.localdomain" || lower.ends_with(".localhost") {
        return true;
    }
    let ip_str = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
    if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
        return ip.is_loopback();
    }
    false
}

// ---------------------------------------------------------------------------------------------
// Citation search (Crossref + arXiv). Only the user's query is sent.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paper {
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<String>,
    pub venue: String,
    pub doi: Option<String>,
    pub arxiv: Option<String>,
    pub url: Option<String>,
    pub source: String,
}

pub async fn search_papers(query: &str) -> anyhow::Result<Vec<Paper>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let c = client();
    let crossref = c
        .get("https://api.crossref.org/works")
        .query(&[("query.bibliographic", q), ("rows", "12"), ("select", "DOI,title,author,issued,container-title,URL,type")])
        .send();
    let arxiv = c
        .get("https://export.arxiv.org/api/query")
        .query(&[("search_query", format!("all:{q}")), ("max_results", "8".into())])
        .send();
    let (cr, ax) = tokio::join!(crossref, arxiv);
    let mut out = Vec::new();
    if let Ok(r) = cr {
        if let Ok(v) = r.json::<serde_json::Value>().await {
            for it in v.pointer("/message/items").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                // Skip supplementary files, peer reviews, datasets etc. — keep citable works.
                let kind = it.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if matches!(kind, "component" | "peer-review" | "dataset" | "grant" | "standard" | "database") {
                    continue;
                }
                let title = it.pointer("/title/0").and_then(|t| t.as_str()).unwrap_or("").to_string();
                if title.is_empty() {
                    continue;
                }
                let authors = it
                    .get("author")
                    .and_then(|a| a.as_array())
                    .map(|a| {
                        a.iter()
                            .map(|p| {
                                format!(
                                    "{} {}",
                                    p.get("given").and_then(|x| x.as_str()).unwrap_or(""),
                                    p.get("family").and_then(|x| x.as_str()).unwrap_or("")
                                )
                                .trim()
                                .to_string()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                out.push(Paper {
                    title,
                    authors,
                    year: it.pointer("/issued/date-parts/0/0").and_then(|y| y.as_i64()).map(|y| y.to_string()),
                    venue: it.pointer("/container-title/0").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                    doi: it.get("DOI").and_then(|d| d.as_str()).map(|s| s.to_string()),
                    arxiv: None,
                    url: it.get("URL").and_then(|d| d.as_str()).map(|s| s.to_string()),
                    source: "Crossref".into(),
                });
            }
        }
    }
    if let Ok(r) = ax {
        if let Ok(xml) = r.text().await {
            for entry in xml.split("<entry>").skip(1) {
                let id = xml_tag(entry, "id");
                let arxiv_id = id.rsplit("/abs/").next().map(|s| s.to_string());
                let authors = entry
                    .split("<name>")
                    .skip(1)
                    .filter_map(|s| s.split("</name>").next())
                    .map(|s| unescape_xml(s.trim()))
                    .collect();
                out.push(Paper {
                    title: xml_tag(entry, "title"),
                    authors,
                    year: xml_tag(entry, "published").get(..4).map(|s| s.to_string()),
                    venue: "arXiv".into(),
                    doi: entry
                        .split("<arxiv:doi")
                        .nth(1)
                        .and_then(|s| s.split('>').nth(1))
                        .and_then(|s| s.split('<').next())
                        .map(|s| unescape_xml(s.trim()))
                        .filter(|s| !s.is_empty()),
                    arxiv: arxiv_id,
                    url: Some(id),
                    source: "arXiv".into(),
                });
            }
        }
    }
    Ok(out)
}

fn xml_tag(entry: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let raw = entry
        .split(&open)
        .skip(1)
        .find_map(|s| {
            let b = s.as_bytes().first().copied();
            if matches!(b, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
                s.split_once('>').map(|(_, rest)| rest)
            } else {
                None
            }
        })
        .and_then(|s| s.split(&close).next())
        .unwrap_or("");
    unescape_xml(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// BibTeX for a DOI (via doi.org content negotiation) or an arXiv id (via arXiv's BibTeX export).
pub async fn bibtex_for(doi: Option<String>, arxiv: Option<String>) -> anyhow::Result<String> {
    let c = client();
    if let Some(d) = doi.filter(|d| !d.trim().is_empty()) {
        let d = d.trim();
        if d.contains("://") || d.contains('@') || d.contains('#') || d.contains('?') || d.contains("..") {
            anyhow::bail!("Invalid DOI format.");
        }
        let mut url = reqwest::Url::parse("https://doi.org/")?;
        {
            let mut segs = url.path_segments_mut().map_err(|_| anyhow::anyhow!("bad url"))?;
            for part in d.split('/') {
                if !part.is_empty() {
                    segs.push(part);
                }
            }
        }
        let r = c.get(url).header("Accept", "application/x-bibtex; charset=utf-8").send().await?;
        if r.status().is_success() {
            let t = r.text().await?;
            if t.trim_start().starts_with('@') {
                return Ok(tidy_bibtex(&t));
            }
        }
    }
    if let Some(a) = arxiv.filter(|a| !a.trim().is_empty()) {
        let id = strip_arxiv_version(a.trim());
        if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'/')) || id.contains("..") {
            anyhow::bail!("Invalid arXiv identifier.");
        }
        let mut url = reqwest::Url::parse("https://arxiv.org/bibtex/")?;
        {
            let mut segs = url.path_segments_mut().map_err(|_| anyhow::anyhow!("bad url"))?;
            for part in id.split('/') {
                if !part.is_empty() {
                    segs.push(part);
                }
            }
        }
        let r = c.get(url).send().await?;
        if r.status().is_success() {
            let t = r.text().await?;
            if t.trim_start().starts_with('@') {
                return Ok(tidy_bibtex(&t));
            }
        }
    }
    anyhow::bail!("No BibTeX record found for this paper.")
}

/// Strip only a trailing arXiv version suffix (`v1`, `v2`, ...) without corrupting
/// old-style archive identifiers containing `'v'` (e.g. `solv-int/9801001v1` -> `solv-int/9801001`).
fn strip_arxiv_version(s: &str) -> &str {
    if let Some((head, tail)) = s.rsplit_once('v') {
        if !head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            return head;
        }
    }
    s
}

/// One field per line, two-space indent.
fn tidy_bibtex(s: &str) -> String {
    let s = s.trim();
    if s.contains('\n') {
        return s.to_string() + "\n";
    }
    let mut out = String::new();
    let mut depth = 0i32;
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in s.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            out.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' && depth == 1 {
            in_quotes = !in_quotes;
            out.push(ch);
            continue;
        }
        match ch {
            '{' => {
                depth += 1;
                out.push(ch);
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    out.push('\n');
                }
                out.push(ch);
            }
            ',' if depth == 1 && !in_quotes => {
                out.push_str(",\n  ");
            }
            _ => out.push(ch),
        }
    }
    out.replace(",\n   ", ",\n  ") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_key_is_idempotent_but_reports_store_failures() {
        use keyring::mock::MockCredential;
        let entry = keyring::Entry::new_with_credential(Box::new(MockCredential::default()));
        entry.set_password("test-only").unwrap();
        let mock = entry.get_credential().downcast_ref::<MockCredential>().unwrap();
        mock.set_error(keyring::Error::PlatformFailure(std::io::Error::other("store unavailable").into()));
        assert!(remove_key(&entry).is_err());
        assert_eq!(entry.get_password().unwrap(), "test-only");
        remove_key(&entry).unwrap();
        remove_key(&entry).unwrap();
    }

    #[test]
    fn gemini_model_ids_are_validated() {
        assert_eq!(gemini_model("gemini-4-neon").unwrap(), "gemini-4-neon");
        assert_eq!(gemini_model("gemini-4-carbon").unwrap(), "gemini-4-carbon");
        assert_eq!(gemini_model("models/gemini-4-argon").unwrap(), "gemini-4-argon");
        assert_eq!(gemini_model("gemini-4-hydrogen").unwrap(), "gemini-4-hydrogen");
        assert_eq!(gemini_model(" ").unwrap(), GEMINI_DEFAULT_MODEL);
        for bad in [
            "gemini-3.8-flash",
            "gemini-2.5-flash",
            "gemini-1.5-pro",
            "gemini-4/../x",
            "gemini-4?key=x",
            "claude-opus-5-5",
            "GEMINI-4-NEON",
            "gemini..x",
        ] {
            assert!(gemini_model(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn gemini_thinking_levels_and_body_follow_model_support() {
        assert_eq!(gemini_thinking_level("gemini-4-neon", "xhigh"), Some("XHIGH"));
        assert_eq!(gemini_thinking_level("gemini-4-hydrogen", "max"), Some("XHIGH"));
        assert_eq!(gemini_thinking_level("gemini-4-carbon", "xhigh"), Some("HIGH"));
        assert_eq!(gemini_thinking_level("gemini-4-argon", "xhigh"), Some("HIGH"));
        assert_eq!(gemini_thinking_level("gemini-4-argon", "low"), Some("LOW"));
        assert_eq!(gemini_thinking_level("gemini-2.5-flash", "high"), None);
        let body = gemini_body(
            "sys",
            &[
                ChatMessage { role: "assistant".into(), content: "dropped leading".into() },
                ChatMessage { role: "user".into(), content: "hi".into() },
                ChatMessage { role: "assistant".into(), content: "   ".into() },
                ChatMessage { role: "user".into(), content: "again".into() },
                ChatMessage { role: "assistant".into(), content: "yo".into() },
            ],
            "gemini-4-argon",
            "medium",
            24000,
        );
        assert_eq!(body.pointer("/contents/0/role").and_then(|r| r.as_str()), Some("user"));
        assert_eq!(body.pointer("/contents/0/parts/0/text").and_then(|r| r.as_str()), Some("hi\n\nagain"));
        assert_eq!(body.pointer("/contents/1/role").and_then(|r| r.as_str()), Some("model"));
        assert_eq!(body.pointer("/generationConfig/maxOutputTokens").and_then(|n| n.as_u64()), Some(24000));
        assert_eq!(body.pointer("/generationConfig/thinkingConfig/thinkingLevel").and_then(|r| r.as_str()), Some("MEDIUM"));
        assert_eq!(body.pointer("/systemInstruction/parts/0/text").and_then(|r| r.as_str()), Some("sys"));
    }

    #[test]
    fn gemini_stream_chunks_skip_thoughts() {
        let c = parse_gemini_chunk(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"plan","thought":true},{"text":"Hello "},{"text":"world"}]},"finishReason":"STOP"}],"modelVersion":"gemini-4-neon"}"#).unwrap();
        assert_eq!(c.text, "Hello world");
        assert_eq!(c.finish.as_deref(), Some("STOP"));
        assert_eq!(c.model.as_deref(), Some("gemini-4-neon"));
        let blocked = parse_gemini_chunk(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#).unwrap();
        assert_eq!(blocked.blocked.as_deref(), Some("SAFETY"));
        let err = parse_gemini_chunk(r#"{"error":{"code":400,"message":"API key not valid","status":"INVALID_ARGUMENT"}}"#).unwrap();
        assert_eq!(err.error.as_deref(), Some("API key not valid"));
        assert_eq!(gemini_stop("MAX_TOKENS"), "max_tokens");
        assert!(set_key("../evil", "x").is_err());
        assert!(set_key("gemini", "bad\nkey").is_err());
        assert!(set_key("gemini", "bad key").is_err());
        assert!(set_key("gemini", "bad🔑key").is_err());
    }

    #[test]
    fn url_host_is_local_prevents_ssrf() {
        assert!(url_host_is_local("http://localhost:11434"));
        assert!(url_host_is_local("http://127.0.0.1:11434"));
        assert!(url_host_is_local("http://127.0.0.42:8080/api"));
        assert!(url_host_is_local("http://[::1]:11434"));
        assert!(url_host_is_local("https://sub.localhost:8443"));

        // SSRF tricks & non-local hosts must be rejected
        assert!(!url_host_is_local("http://127.0.0.1:80@evil.com/v1"));
        assert!(!url_host_is_local("http://localhost@evil.com"));
        assert!(!url_host_is_local("http://localhost.evil.com:11434"));
        assert!(!url_host_is_local("http://169.254.169.254/latest/meta-data/"));
        assert!(!url_host_is_local("http://0.0.0.0:11434"));
        assert!(!url_host_is_local("file://localhost/etc/passwd"));
        assert!(!url_host_is_local("https://api.openai.com"));
    }

    #[test]
    fn sse_boundary_handles_lf_and_crlf() {
        assert_eq!(find_sse_boundary(b"data: a\n\ndata: b"), Some((7, 2)));
        assert_eq!(find_sse_boundary(b"data: a\r\n\r\ndata: b"), Some((7, 4)));
        assert_eq!(find_sse_boundary(b"data: a\r\n"), None);
    }

    #[test]
    fn sse_preserves_payloads_across_every_pair_of_chunk_boundaries() {
        let mut stream = ": comment\n\ndata: α🦀\r\n\r\nevent: item\ndata\n\ndata: first\r\ndata:  second\r\n\r\n".as_bytes().to_vec();
        stream.extend_from_slice(b"data:\xff\n\ndata: tail");
        for i in 0..=stream.len() {
            for j in i..=stream.len() {
                let mut events = Vec::new();
                let mut buf = Vec::new();
                let mut emit = |s: &str| {
                    events.push(s.to_owned());
                    Ok(())
                };
                for chunk in [&stream[..i], &stream[i..j], &stream[j..]] {
                    push_sse_chunk(&mut buf, chunk, &mut emit).unwrap();
                }
                assert_eq!(buf, b"data: tail");
                dispatch_sse_event(&buf, &mut emit).unwrap();
                assert_eq!(events, ["α🦀", "", "first\n second", "�", "tail"], "split at {i} and {j}");
            }
        }
    }

    #[test]
    fn sse_stops_delivery_at_the_first_callback_error() {
        let mut count = 0;
        let result = push_sse_chunk(&mut Vec::new(), b"data: one\n\ndata: two\n\ndata: three\n\n", &mut |_| {
            count += 1;
            anyhow::ensure!(count < 2, "stop");
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "stop");
        assert_eq!(count, 2);
    }

    #[test]
    #[ignore]
    fn profile_sse_chunks() {
        let small = "data: abcdefghijklmnopqrstuvwxyz\n\n".repeat(2048);
        let large = format!("data: {}\r\n\r\n", "x".repeat(524288));
        for (name, input, width, expected) in [
            ("token-chunks", &small, 34, (2048, 2048 * 26)),
            ("batched-16k", &small, 16384, (2048, 2048 * 26)),
            ("batched-64k", &small, 65536, (2048, 2048 * 26)),
            ("partial-1k", &large, 1024, (1, 524288)),
            ("partial-16k", &large, 16384, (1, 524288)),
        ] {
            let mut times = Vec::new();
            for _ in 0..9 {
                let mut count = 0;
                let mut bytes = 0;
                let mut buf = Vec::new();
                let start = std::time::Instant::now();
                for part in input.as_bytes().chunks(width) {
                    push_sse_chunk(&mut buf, part, &mut |s| {
                        count += 1;
                        bytes += std::hint::black_box(s).len();
                        Ok(())
                    }).unwrap();
                }
                times.push(start.elapsed().as_secs_f64() * 1e3);
                assert_eq!((count, bytes), expected);
                assert!(buf.is_empty());
            }
            times.sort_by(f64::total_cmp);
            println!("{name} (ms): {times:?}");
        }
    }

    #[test]
    fn multiline_sse_delivers_one_complete_provider_payload() {
        let mut events = Vec::new();
        dispatch_sse_event(b": keepalive\r\ndata: {\r\ndata:  \"text\":\"latex\"}", &mut |data| {
            events.push(serde_json::from_str::<serde_json::Value>(data)?);
            Ok(())
        }).unwrap();
        assert_eq!(events, vec![serde_json::json!({"text": "latex"})]);
    }

    #[test]
    fn xml_tag_handles_attributes_and_entities() {
        let entry = r#"<id>http://arxiv.org/abs/2401.12345v1</id><title type="html">A &amp; B &lt;C&gt;</title>"#;
        assert_eq!(xml_tag(entry, "id"), "http://arxiv.org/abs/2401.12345v1");
        assert_eq!(xml_tag(entry, "title"), "A & B <C>");
    }

    #[test]
    fn strip_arxiv_version_preserves_old_style_categories_with_v() {
        assert_eq!(strip_arxiv_version("solv-int/9801001v2"), "solv-int/9801001");
        assert_eq!(strip_arxiv_version("solv-int/9801001"), "solv-int/9801001");
        assert_eq!(strip_arxiv_version("2401.12345v12"), "2401.12345");
    }

    #[test]
    fn tidy_bibtex_preserves_commas_inside_quoted_values() {
        let raw = r#"@article{smith2025, author = "Smith, Alice, and Jones, Bob", title = "A, B, \"C, D\""}"#;
        let out = tidy_bibtex(raw);
        assert!(out.contains(r#"author = "Smith, Alice, and Jones, Bob""#), "got:\n{out}");
        assert!(out.contains(r#"title = "A, B, \"C, D\"""#), "got:\n{out}");
    }
}
