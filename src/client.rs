//! 所有 HTTP 都经宿主发出（插件无网络能力）；只访问白名单里的 https://www.calicat.cn。

use agent2api_wasm_sdk::{http, json, Result, Value};

use super::errors;

pub const BASE: &str = "https://www.calicat.cn";
pub const VERSION: &str = "2.4.4";

pub fn headers(token: Option<&str>, accept: &str) -> Value {
    let mut headers = json!({
        "Accept": accept,
        "Origin": BASE,
        "Referer": format!("{BASE}/"),
        "version": VERSION
    });
    if let Some(token) = token.filter(|value| !value.trim().is_empty()) {
        headers["Authorization"] = json!(format!("Bearer {}", token.trim()));
    }
    headers
}

pub fn get_json(token: Option<&str>, path: &str, operation: &str) -> Result<Value> {
    let response = http::open_timeout(
        "GET",
        &format!("{BASE}{path}"),
        headers(token, "application/json"),
        None,
        20_000,
    )?;
    read_json(response, operation, 8 * 1024 * 1024)
}

pub fn post_json(
    token: Option<&str>,
    path: &str,
    body: &Value,
    operation: &str,
    timeout_ms: u64,
) -> Result<Value> {
    let mut headers = headers(token, "application/json");
    headers["Content-Type"] = json!("application/json");
    let response = http::open_timeout(
        "POST",
        &format!("{BASE}{path}"),
        headers,
        Some(body),
        timeout_ms,
    )?;
    read_json(response, operation, 8 * 1024 * 1024)
}

pub fn read_json(response: http::Response, operation: &str, limit: usize) -> Result<Value> {
    let status = response.status;
    let bytes = response.bytes(limit)?;
    let payload: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "message": String::from_utf8_lossy(&bytes).to_string() }));
    if !(200..300).contains(&status) {
        let mut error = errors::http_error(status, &payload);
        error.message = format!("{operation}失败：{}", error.message);
        return Err(error);
    }
    if let Some(code) = errors::code_of(&payload) {
        if code != 0 {
            return Err(errors::api_error(&payload, operation));
        }
    }
    Ok(payload)
}

pub fn data(payload: &Value) -> &Value {
    payload.get("data").unwrap_or(payload)
}
