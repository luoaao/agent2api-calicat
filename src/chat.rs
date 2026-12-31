//! Calicat 对话转发：`POST /ai/v2/core/conversation`（私有 SSE 协议）。
//! 插件把 `conversation.message.reasoning` / `conversation.message.delta` 翻译成
//! OpenAI `chat.completion.chunk`（含 `reasoning_content`），结束于 `conversation.turn.finished`。
//! 上游没有原生 function tools：用 SDK 的 ToolBridge 做文本工具模拟，历史整体序列化进提示词。

use agent2api_wasm_sdk::tool_bridge::ToolBridge;
use agent2api_wasm_sdk::{self as sdk, http, json, Error, Result, Value};

use super::{account, client, errors, models, util};

struct Output {
    id: String,
    created: i64,
    model: String,
    started: bool,
    bridge_active: bool,
    text: String,
    reasoning: String,
}

impl Output {
    fn start(&mut self) -> Result<()> {
        if !self.started {
            sdk::stream_head(200)?;
            self.started = true;
            let chunk = json!({
                "id": self.id,
                "object": "chat.completion.chunk",
                "created": self.created,
                "model": self.model,
                "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "" }, "finish_reason": null }]
            });
            sdk::stream_event(&chunk)?;
        }
        Ok(())
    }

    fn emit(&mut self, delta: Value, finish: Value) -> Result<()> {
        self.start()?;
        let chunk = json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": self.model,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }]
        });
        sdk::stream_event(&chunk)
    }
}

fn format_instruction(body: &Value) -> Result<String> {
    match body.get("response_format").filter(|value| !value.is_null()) {
        None => Ok(String::new()),
        Some(format) => match format["type"].as_str() {
            None | Some("text") => Ok(String::new()),
            Some("json_object") => {
                Ok("请仅输出一个合法的 JSON 对象，不要包含 Markdown 代码块或额外解释。\n\n".into())
            }
            Some("json_schema") => {
                let schema = format
                    .pointer("/json_schema/schema")
                    .or_else(|| format.get("json_schema"))
                    .unwrap_or(format);
                let serialized = schema.to_string();
                if serialized.len() > 32 * 1024 {
                    return Err(Error::http(400, "结构化输出 Schema 过大"));
                }
                Ok(format!(
                    "请严格按以下 JSON Schema 输出合法 JSON，不要包含 Markdown 代码块或额外解释：{serialized}\n\n"
                ))
            }
            _ => Ok(String::new()),
        },
    }
}

fn text_of(message: &Value) -> String {
    let mut text = match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        part.get("type").and_then(Value::as_str).and_then(|kind| {
                            matches!(kind, "image_url" | "input_image" | "image")
                                .then(|| "[图片]".to_string())
                        })
                    })
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let name = call["function"]["name"].as_str().unwrap_or("tool");
            let arguments = call["function"]["arguments"].as_str().unwrap_or("{}");
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("（调用工具 {name}：{arguments}）"));
        }
    }
    text
}

fn compose(messages: &[Value]) -> String {
    if messages.len() == 1 {
        if let Some(message) = messages.first() {
            if message["role"].as_str().unwrap_or("user") == "user" {
                return text_of(message);
            }
        }
    }
    let mut out = String::new();
    for message in messages {
        let role = message["role"].as_str().unwrap_or("user");
        let text = text_of(message);
        if text.trim().is_empty() {
            continue;
        }
        let label = match role {
            "system" | "developer" => "System",
            "assistant" => "Assistant",
            "tool" | "function" => "Tool",
            _ => "User",
        };
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(label);
        out.push_str(": ");
        out.push_str(&text);
    }
    out
}

fn requested_effort(body: &Value) -> String {
    for value in [
        body.get("reasoning_effort"),
        body.get("reasoning").and_then(|value| value.get("effort")),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(text) = value.as_str() {
            let text = text.trim();
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn map_finish(reason: &str) -> String {
    match reason.trim().to_ascii_lowercase().as_str() {
        "" | "stop" => "stop".to_string(),
        "length" | "max_tokens" | "max_output_tokens" => "length".to_string(),
        "tool_calls" | "tool-calls" => "tool_calls".to_string(),
        other => other.to_string(),
    }
}

fn conversation_error(value: &Value) -> Error {
    let code = value["code"]
        .as_str()
        .or_else(|| value["errorCode"].as_str())
        .unwrap_or("")
        .to_string();
    let message = value["message"]
        .as_str()
        .or_else(|| value["msg"].as_str())
        .or_else(|| value["error"].as_str())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or("Calicat 上游返回错误")
        .to_string();
    let lower = message.to_ascii_lowercase();
    let status = if matches!(
        code.as_str(),
        "THREAD_ACCESS_DENIED" | "AUTH_REQUIRED" | "UNAUTHORIZED"
    ) {
        403
    } else if matches!(
        code.as_str(),
        "MODEL_DISABLED"
            | "MODEL_SELECTION_REQUIRED"
            | "INVALID_REQUEST"
            | "AI_FILE_UNAVAILABLE"
    ) {
        400
    } else if lower.contains("积分")
        || lower.contains("额度")
        || lower.contains("credit")
        || lower.contains("quota")
    {
        402
    } else {
        502
    };
    let text = if code.is_empty() {
        message
    } else {
        format!("Calicat 返回 {code}：{message}")
    };
    let mut error = Error::http(status, text);
    error.code = Some(if code.is_empty() {
        "calicat_conversation_error".to_string()
    } else {
        format!("calicat_{}", code.to_ascii_lowercase())
    });
    error
}

enum Flow {
    Continue,
    Finished,
}

fn handle_event(
    event: &str,
    data: &str,
    out: &mut Output,
    finish_reason: &mut String,
    saw_any: &mut bool,
) -> Result<Flow> {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return Ok(Flow::Continue);
    };
    match event {
        "conversation.message.reasoning" => {
            if let Some(text) = value["text"].as_str().filter(|text| !text.is_empty()) {
                *saw_any = true;
                if out.bridge_active {
                    out.reasoning.push_str(text);
                } else {
                    out.emit(json!({ "reasoning_content": text }), Value::Null)?;
                }
            }
        }
        "conversation.message.delta" => {
            if let Some(text) = value["text"].as_str().filter(|text| !text.is_empty()) {
                *saw_any = true;
                if out.bridge_active {
                    out.text.push_str(text);
                } else {
                    out.emit(json!({ "content": text }), Value::Null)?;
                }
            }
        }
        "conversation.turn.finished" => {
            let status = value["status"].as_str().unwrap_or("");
            if status.eq_ignore_ascii_case("COMPLETED") {
                *finish_reason = map_finish(value["terminalReason"].as_str().unwrap_or("stop"));
                return Ok(Flow::Finished);
            }
            return Err(Error::http(
                502,
                format!("Calicat 对话未完成（{status}）"),
            )
            .with_code("calicat_turn_incomplete"));
        }
        "conversation.error" | "conversation.chat.failed" | "conversation.turn.failed" => {
            return Err(conversation_error(&value));
        }
        _ if event.contains("error") || event.ends_with(".failed") => {
            return Err(conversation_error(&value));
        }
        _ => {}
    }
    Ok(Flow::Continue)
}

fn consume(response: &mut http::Response, out: &mut Output, bridge: &ToolBridge) -> Result<()> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut event = String::new();
    let mut data_lines: Vec<String> = Vec::new();
    let mut finished = false;
    let mut finish_reason = "stop".to_string();
    let mut saw_any = false;
    while let Some(chunk) = response.read()? {
        buffer.extend_from_slice(&chunk);
        if buffer.len() > 16 * 1024 * 1024 {
            return Err(Error::http(502, "Calicat 流式行过长"));
        }
        loop {
            let Some(pos) = buffer.iter().position(|byte| *byte == b'\n') else {
                break;
            };
            let raw: Vec<u8> = buffer.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            if line.is_empty() {
                if !data_lines.is_empty() {
                    let data = data_lines.join("\n");
                    data_lines.clear();
                    let current = std::mem::take(&mut event);
                    if matches!(
                        handle_event(
                            &current,
                            &data,
                            out,
                            &mut finish_reason,
                            &mut saw_any
                        )?,
                        Flow::Finished
                    ) {
                        finished = true;
                    }
                } else {
                    event.clear();
                }
                if finished {
                    break;
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                event = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.trim_start().to_string());
            }
        }
        if finished {
            break;
        }
    }
    if !finished && !data_lines.is_empty() {
        let data = data_lines.join("\n");
        let current = std::mem::take(&mut event);
        if matches!(
            handle_event(
                &current,
                &data,
                out,
                &mut finish_reason,
                &mut saw_any
            )?,
            Flow::Finished
        ) {
            finished = true;
        }
    }
    if !finished {
        if !saw_any {
            return Err(Error::http(502, "Calicat 流中未出现有效内容"));
        }
        return Err(Error::http(502, "Calicat 上游流提前中断，未收到结束标记"));
    }
    if bridge.active() {
        let mut message = bridge.message(&out.text)?;
        if !out.reasoning.is_empty() {
            message["reasoning_content"] = json!(out.reasoning);
        }
        let has_calls = message["tool_calls"].is_array();
        if let Some(calls) = message["tool_calls"].as_array_mut() {
            for (index, call) in calls.iter_mut().enumerate() {
                call["index"] = json!(index);
            }
        }
        let reason = if has_calls {
            "tool_calls".to_string()
        } else {
            finish_reason
        };
        out.emit(message, Value::Null)?;
        out.emit(json!({}), json!(reason))?;
    } else {
        out.emit(json!({}), json!(finish_reason))?;
    }
    sdk::stream_bytes(b"data: [DONE]\n\n")?;
    Ok(())
}

pub fn forward(mut params: Value) -> Result<()> {
    let record = sdk::account()?;
    let secret = record["secret"].clone();
    let token = account::token(&secret)?;
    let body = sdk::take_body(&mut params).unwrap_or(Value::Null);
    drop(params);
    if !body.is_object() {
        return Err(Error::http(400, "请求体必须是 JSON 对象"));
    }
    if body
        .get("n")
        .is_some_and(|value| !value.is_null() && value.as_u64() != Some(1))
    {
        return Err(Error::http(400, "Calicat 一次只返回一个回答"));
    }
    let model = body["model"]
        .as_str()
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if model.is_empty() {
        return Err(Error::http(400, "请求缺少 model"));
    }
    let messages = body["messages"]
        .as_array()
        .filter(|messages| !messages.is_empty())
        .cloned()
        .ok_or_else(|| Error::http(400, "请求缺少 messages"))?;
    for message in &messages {
        if !message.is_object() {
            return Err(Error::http(400, "messages 项必须是对象"));
        }
        if !matches!(
            message["role"].as_str(),
            Some("system" | "developer" | "user" | "assistant" | "tool" | "function")
        ) {
            return Err(Error::http(400, "messages 包含不支持的角色"));
        }
    }
    let bridge = ToolBridge::new(&body)?;
    let format = format_instruction(&body)?;
    let prompt = if bridge.active() {
        format!("{format}{}{}", bridge.instruction(), Value::Array(messages))
    } else {
        format!("{format}{}", compose(&messages))
    };
    if prompt.trim().is_empty() {
        return Err(Error::http(400, "请求内容为空"));
    }
    if prompt.chars().count() > 1_000_000 {
        return Err(Error::http(400, "Calicat 单次输入最长约 100 万字符，当前对话过长"));
    }
    let reasoning = models::reasoning_code(&model, &requested_effort(&body));
    let created = sdk::now() / 1000;
    let selection = json!({
        "textSelection": { "modelCode": model, "reasoningCode": reasoning },
        "visionSelection": { "modelCode": model, "reasoningCode": reasoning }
    });

    let mut last_error: Option<Error> = None;
    for attempt in 0..2 {
        let file_id = resolve_file_id(&token, &secret, attempt > 0)?;
        let request = json!({
            "msgId": format!("m_{}", util::random_hex(16)?),
            "role": "user",
            "type": "text",
            "content": [{ "type": "text", "text": prompt }],
            "attachments": [],
            "streamRequestId": format!("sr_{}", util::random_hex(16)?),
            "sessionId": format!("s_{}", util::random_hex(16)?),
            "initialModelSelection": selection,
            "createTime": sdk::now()
        });
        let mut headers = client::headers(Some(&token), "text/event-stream");
        headers["Content-Type"] = json!("application/json");
        headers["fileId"] = json!(file_id);
        let mut response = http::open_timeout(
            "POST",
            &format!("{}/ai/v2/core/conversation", client::BASE),
            headers,
            Some(&request),
            300_000,
        )?;
        if !(200..300).contains(&response.status) {
            let status = response.status;
            let bytes = response.bytes(1024 * 1024)?;
            return Err(errors::from_bytes(status, &bytes));
        }
        let content_type = response.headers["content-type"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        if content_type.contains("application/json") {
            let bytes = response.bytes(1024 * 1024)?;
            let payload: Value = serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!({ "message": String::from_utf8_lossy(&bytes).to_string() }));
            if errors::code_of(&payload).is_some_and(|code| code != 0) {
                return Err(errors::api_error(&payload, "对话"));
            }
            return Err(Error::http(502, "Calicat 未返回流式响应"));
        }
        let mut out = Output {
            id: format!("chatcmpl-{}", util::random_hex(16)?),
            created,
            model: model.clone(),
            started: false,
            bridge_active: bridge.active(),
            text: String::new(),
            reasoning: String::new(),
        };
        match consume(&mut response, &mut out, &bridge) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if attempt == 0
                    && !out.started
                    && error.code.as_deref() == Some("calicat_ai_file_unavailable")
                {
                    last_error = Some(error);
                    continue;
                }
                if out.started {
                    let _ = sdk::stream_event(&errors::event(&error));
                }
                return Err(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| Error::http(502, "Calicat 会话文件不可用")))
}

// 上游 2.6.x 起 /ai/v2/core/conversation 强制校验真实 fileId（传 "0" 返回 AI_FILE_UNAVAILABLE）。
// 官网首页（含登录用户与访客）统一通过 GET /api/v1/account/guestInit 获取专属 fileId；
// 该接口非幂等（每次会新建文件），因此按账号缓存复用，失效时再强制刷新重试一次。
fn resolve_file_id(token: &str, secret: &Value, force_refresh: bool) -> Result<String> {
    let uid_key = secret["userId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| util::jwt_subject(token))
        .unwrap_or_else(|| token.chars().rev().take(24).collect());
    let key = format!("calicat-ai-file:{uid_key}");
    if !force_refresh {
        if let Ok(cached) = sdk::session_get(&key) {
            if let Some(fid) = cached["fileId"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Ok(fid.to_string());
            }
        }
    }
    let header_uid = secret["userId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| util::jwt_subject(token))
        .unwrap_or_else(|| "g_00000000000000000000".to_string());
    let mut headers = client::headers(Some(token), "application/json");
    headers["userId"] = json!(header_uid);
    let response = http::open_timeout(
        "GET",
        &format!("{}/api/v1/account/guestInit", client::BASE),
        headers,
        None,
        20_000,
    )?;
    let payload = client::read_json(response, "获取 AI 会话文件", 1024 * 1024)?;
    let file_id = client::data(&payload)["fileId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::http(502, "Calicat 会话文件接口响应缺少 fileId"))?;
    let _ = sdk::session_put(
        &key,
        json!({ "fileId": file_id }),
        7 * 24 * 60 * 60 * 1000,
    );
    Ok(file_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_file_unavailable_maps_to_dedicated_code_and_400() {
        let err = conversation_error(&json!({
            "code": "AI_FILE_UNAVAILABLE",
            "message": "请在 Calicat 文件中使用 AI"
        }));
        assert_eq!(err.code.as_deref(), Some("calicat_ai_file_unavailable"));
        assert_eq!(err.status, Some(400));
    }
}
