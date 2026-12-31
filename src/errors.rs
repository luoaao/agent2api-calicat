//! Calicat 错误分类：业务码 100015/100018 视为登录令牌失效，积分不足视为 quota_limited。

use agent2api_wasm_sdk::{json, Error, Value};

pub fn message(body: &Value) -> String {
    if let Some(raw) = body
        .as_str()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
    {
        return raw.chars().take(3000).collect();
    }
    if let Some(error) = body.get("error") {
        if let Some(raw) = error.as_str().map(str::trim).filter(|raw| !raw.is_empty()) {
            return raw.chars().take(3000).collect();
        }
        for key in ["message", "msg", "Message"] {
            if let Some(raw) = error[key]
                .as_str()
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
            {
                return raw.chars().take(3000).collect();
            }
        }
    }
    for key in ["msg", "message", "Message"] {
        if let Some(raw) = body[key]
            .as_str()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
        {
            return raw.chars().take(3000).collect();
        }
    }
    "上游错误".to_string()
}

pub fn code_of(body: &Value) -> Option<i64> {
    body.get("code")
        .or_else(|| body.get("error").and_then(|error| error.get("code")))
        .and_then(|code| {
            code.as_i64()
                .or_else(|| code.as_str().and_then(|text| text.trim().parse().ok()))
        })
}

/// Calicat 业务接口常见 HTTP 200 + `{code, msg}` 的失败响应，这里统一转成插件错误。
pub fn api_error(payload: &Value, operation: &str) -> Error {
    let code = code_of(payload);
    let raw = message(payload);
    match code {
        Some(100015 | 100018) => Error::http(
            401,
            format!("{operation}失败：{raw}（Calicat 登录令牌已失效，请重新登录）"),
        )
        .with_code("calicat_token_expired"),
        Some(200025) => Error::http(400, "Calicat 该手机号已注册，请直接登录")
            .with_code("calicat_phone_registered"),
        Some(200029) => Error::http(400, "Calicat 验证码错误或已过期，请重新获取")
            .with_code("calicat_invalid_code"),
        Some(200050) => {
            Error::http(400, "Calicat 账号或密码错误").with_code("calicat_invalid_credentials")
        }
        Some(400010) => {
            Error::http(400, format!("{operation}失败：{raw}")).with_code("calicat_captcha_required")
        }
        _ => Error::http(
            400,
            format!("{operation}失败：{raw}"),
        )
        .with_code(format!("calicat_{}", code.unwrap_or(0))),
    }
}

fn looks_quota(lower: &str) -> bool {
    [
        "积分不足",
        "额度不足",
        "余额不足",
        "积分已用完",
        "quota",
        "insufficient",
        "credit",
        "limit exceeded",
        "usage limit",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub fn classify(status: u16, body: &Value) -> Value {
    let raw = message(body);
    let lower = raw.to_ascii_lowercase();
    let code = code_of(body);
    let message = format!("上游返回 {status}: {raw}");
    let reset_at: Option<i64> = None;
    let (kind, message) = if status == 401
        || matches!(code, Some(100015 | 100018))
        || lower.contains("用户token过期")
        || lower.contains("未获取到登录信息")
        || lower.contains("invalid token")
        || lower.contains("unauthorized")
    {
        (
            "token_expired",
            format!("{message}；Calicat 登录令牌已失效，请重新登录"),
        )
    } else if looks_quota(&lower) {
        (
            "quota_limited",
            format!("{message}；Calicat 积分可能已用完，等待每周免费积分重置或充值后恢复"),
        )
    } else if ["content policy", "content filter", "content blocked", "safety", "violat", "违规", "内容安全", "敏感"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        (
            "content_blocked",
            format!("{message}；内容被上游策略拒绝，不是账号问题"),
        )
    } else if status == 429 {
        ("quota_limited", message)
    } else {
        ("fatal", message)
    };
    json!({ "kind": kind, "status": status, "message": message,
        "upstream_code": code, "reset_at": reset_at })
}

pub fn http_error(status: u16, body: &Value) -> Error {
    let status = if (400..600).contains(&status) {
        status
    } else {
        502
    };
    let class = classify(status, body);
    let code = class["upstream_code"].as_i64();
    let mut error = Error::http(
        status,
        class["message"].as_str().unwrap_or("Calicat 上游错误"),
    )
    .with_code("calicat_upstream")
    .with_reset(class["reset_at"].as_i64());
    if class["kind"] == "token_expired" {
        error.status = Some(401);
        error.code = Some("calicat_token_expired".to_string());
    }
    if class["upstream_code"].as_i64() == Some(400010)
        || message(body).contains("人机验证")
    {
        error.code = Some("calicat_captcha_required".to_string());
    }
    let _ = code;
    error
}

pub fn from_bytes(status: u16, bytes: &[u8]) -> Error {
    let body = serde_json::from_slice(bytes)
        .unwrap_or_else(|_| json!({ "message": String::from_utf8_lossy(bytes) }));
    http_error(status, &body)
}

pub fn event(error: &Error) -> Value {
    json!({ "error": { "message": error.message, "status": error.status.unwrap_or(502),
        "type": "upstream_error", "code": error.code, "reset_at": error.reset_at } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_phone_registered_code() {
        let error = api_error(
            &json!({ "code": 200025, "msg": "手机号已被注册" }),
            "发送短信验证码",
        );
        assert_eq!(error.code.as_deref(), Some("calicat_phone_registered"));
    }
}
