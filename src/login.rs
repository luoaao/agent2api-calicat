//! Calicat 登录方式：
//! 0) 手机号 + 短信验证码（宿主原生短信登录；新手机号自动注册）；
//! 1) 账号密码（单步表单，密码不保存）；
//! 2) 粘贴网页登录令牌（eyJ 开头，约 15 天有效，无续期）。

use agent2api_wasm_sdk::{json, login::sms as contract, Value};

pub const TCAPTCHA_APP_ID: &str = "195353552";

pub fn tcaptcha_challenge() -> Value {
    json!({ "type": "tcaptcha", "appId": TCAPTCHA_APP_ID, "region": "cn" })
}

pub fn methods(locale: &str) -> Value {
    let english = locale.starts_with("en");
    let sms_label = if english { "SMS sign-in / sign-up" } else { "手机验证码登录 / 注册" };
    let phone_label = if english { "Phone number" } else { "手机号" };
    let phone_hint = if english { "11-digit mainland China mobile number" } else { "11 位中国大陆手机号" };
    let mut sms = contract::method(
        0,
        sms_label,
        contract::Config {
            phone_label: phone_label.into(),
            phone_placeholder: phone_hint.into(),
            country_codes: vec![contract::CountryCode {
                value: "86".into(),
                label: "+86".into(),
            }],
            phone_min_length: 11,
            phone_max_length: 11,
            code_min_length: 6,
            code_max_length: 6,
            resend_after_seconds: 60,
            expires_after_seconds: 300,
        },
    );
    if let Some(sms_config) = sms.get_mut("sms").and_then(Value::as_object_mut) {
        sms_config.insert("challenge".into(), tcaptcha_challenge());
    }
    let password_method = if english {
        json!({
            "methodIndex": 1,
            "type": "api",
            "label": "Password sign-in",
            "prompts": [
                { "key": "phoneOrEmail", "type": "text", "label": "Phone or email", "placeholder": "Phone number or email" },
                { "key": "password", "type": "text", "label": "Password", "secret": true, "placeholder": "Calicat password" }
            ],
            "instructions": "Enter your Calicat account (phone or email) and password. The password is only used for this sign-in and is not saved."
        })
    } else {
        json!({
            "methodIndex": 1,
            "type": "api",
            "label": "账号密码登录",
            "prompts": [
                { "key": "phoneOrEmail", "type": "text", "label": "手机号或邮箱", "placeholder": "手机号或邮箱" },
                { "key": "password", "type": "text", "label": "密码", "secret": true, "placeholder": "Calicat 登录密码" }
            ],
            "instructions": "输入 Calicat 账号（手机号或邮箱）和密码；密码只用于本次登录，不会保存。"
        })
    };
    let token_method = if english {
        json!({
            "methodIndex": 2,
            "type": "api",
            "label": "Paste login token",
            "prompts": [
                { "key": "token", "type": "text", "label": "Login token", "secret": true, "placeholder": "eyJ..." }
            ],
            "instructions": "On a signed-in calicat.cn page press F12 and run document.cookie in the console; copy the value of token=... and paste it here (valid for about 15 days, no auto-renewal)."
        })
    } else {
        json!({
            "methodIndex": 2,
            "type": "api",
            "label": "粘贴登录令牌",
            "prompts": [
                { "key": "token", "type": "text", "label": "登录令牌", "secret": true, "placeholder": "eyJ..." }
            ],
            "instructions": "在已登录 calicat.cn 的页面按 F12 打开控制台，执行 document.cookie 找到 token=... 的值，复制粘贴到这里（令牌约 15 天有效，无自动续期）。"
        })
    };
    json!({ "methods": [sms, password_method, token_method] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sms_method_declares_tcaptcha_initial_challenge() {
        let methods = methods("zh-CN");
        let challenge = &methods["methods"][0]["sms"]["challenge"];
        assert_eq!(challenge["type"], "tcaptcha");
        assert_eq!(challenge["appId"], TCAPTCHA_APP_ID);
        assert_eq!(challenge["region"], "cn");
    }
}
