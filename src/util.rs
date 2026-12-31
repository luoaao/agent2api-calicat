//! 通用小工具：随机 ID 与 JWT 过期时间解析。

use agent2api_wasm_sdk::{self as sdk, json, Error, Result};
use base64::Engine;

pub fn random_hex(length: usize) -> Result<String> {
    let value = sdk::host("random.bytes", json!({ "length": length }))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value.as_str().unwrap_or(""))
        .map_err(|_| Error::new("随机数回应无效"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 解析 JWT 载荷里的 exp（秒）并换算成毫秒。
pub fn jwt_exp_ms(token: &str) -> Option<i64> {
    let payload = token.split('.').nth(1)?;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let data = engine
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&data).ok()?;
    value["exp"].as_i64().map(|exp| exp.saturating_mul(1000))
}

/// 解析 JWT 载荷里的 sub（用户 ID / 访客 ID）。
pub fn jwt_subject(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let data = engine
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&data).ok()?;
    value["sub"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jwt_subject() {
        // {"sub":"12345"} in url-safe base64 (no pad)
        let payload = "eyJzdWIiOiIxMjM0NSJ9";
        let token = format!("h.{payload}.s");
        assert_eq!(jwt_subject(&token).as_deref(), Some("12345"));
        assert_eq!(jwt_subject("bad"), None);
    }
}
