//! Calicat（卡里猫）提供商插件。
//!
//! 凭证是网页登录令牌（JWT，约 15 天有效，无续期），支持手机验证码、账号密码与令牌粘贴三种方式。
//! 对话走私有 SSE 协议 `POST /ai/v2/core/conversation`，插件翻译成 OpenAI chunk（含推理），
//! 无原生 tools 时用文本工具模拟；额度读 `/api/commerce/wallet` 与 `/ai/core/useCount`。

mod account;
mod balance;
mod chat;
mod client;
mod errors;
mod login;
mod models;
mod sms;
mod util;

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

sdk::export_provider!(handle);

fn metadata() -> Value {
    use sdk::error_rules::attach;
    let meta = json!({
        "id": "calicat",
        "label": "Calicat",
        "order": 235,
        "capabilities": {
            "chat": true,
            "stateful": false,
            "refresh": false,
            "model_refresh": true,
            "usage": true,
            "checkin": false,
            "claims": false,
            "web_login": false,
            "sse_model_rewrite": false,
            "sse_strip_newline_chunks": false,
            "anonymous_default_session": false,
            "system_proxy_when_unset": false,
            "refresh_uses_account": true,
            "supports_default_model": true,
            "env_credentials": false
        },
        "login_methods": [
            { "kind": "sms", "hint": "手机号验证码登录（新手机号自动注册并携带内置邀请码）" },
            {
                "kind": "token",
                "label": "粘贴登录令牌",
                "placeholder": "eyJ...",
                "extra_fields": []
            }
        ],
        "account_features": {
            "usage": true,
            "credit_detail": true,
            "identifier": ["userId"],
            "expiry": ["expiresAt"],
            "long_lived": false
        }
    });
    attach(meta, vec![], vec![])
}

fn handle(method: &str, params: Value) -> Result<Value> {
    match method {
        "init" => Ok(json!([metadata()])),
        "ping" => Ok(json!(true)),
        "provider.info" => Ok(metadata()),
        "settings.schema" => Ok(Value::Null),
        "admin.action" if params["action"] == "auth.methods" => Ok(login::methods(
            params["payload"]["locale"].as_str().unwrap_or("zh-CN"),
        )),
        "login.sms.send" => sms::send(&params),
        "login.sms.verify" => sms::verify(&params),
        "login.cancel" => sms::cancel(&params),
        "admin.action" if params["action"] == "login.sms.send" => sms::send(&params),
        "admin.action" if params["action"] == "login.sms.verify" => sms::verify(&params),
        "account.normalize" => account::normalize(&params),
        "account.view" => Ok(account::view(&params["secret"])),
        "account.identity" => Ok(json!(account::identity(&params["secret"])?)),
        "token.ensure" => Ok(json!(account::ensure()?)),
        "token.refresh" => Err(Error::http(
            400,
            "Calicat 登录令牌没有续期接口（约 15 天有效），请重新登录",
        )
        .with_code("refresh_unsupported")),
        "token.expiring" => Ok(json!(account::expiring(&params)?)),
        "models.list" => models::list(&params),
        "models.refresh" => models::refresh(&params),
        "usage.query" => balance::query(),
        "conversation" => {
            chat::forward(params)?;
            Ok(Value::Null)
        }
        "images.capabilities" => Ok(json!({ "generation": false, "editing": false })),
        "classify" => Ok(errors::classify(
            params["status"]
                .as_u64()
                .and_then(|value| u16::try_from(value).ok())
                .unwrap_or(502),
            &params["body"],
        )),
        "is_error_response" => Ok(json!(
            params["status"].as_u64().unwrap_or(502) >= 400
                || params["body"]
                    .get("error")
                    .is_some_and(|value| !value.is_null())
                || params["body"]
                    .get("code")
                    .and_then(|value| value.as_i64())
                    .is_some_and(|code| code != 0)
        )),
        "error.policy" => Ok(Value::Null),
        "retry.decision" => Ok(json!({ "action": "default" })),
        "retry_advice" => Ok(Value::Null),
        "cooldown_models" => Ok(json!({ "models": [] })),
        "refusal_markers" => Ok(json!({ "finishes": [], "markers": [] })),
        "reasoning_patch" => Ok(json!({
            "action": "skip",
            "reason": "Calicat 插件在请求体里把 reasoning_effort 映射为上游 reasoningCode"
        })),
        _ => Err(Error::unsupported()),
    }
}
