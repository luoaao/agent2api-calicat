//! Calicat 账号：网页登录令牌（JWT，约 15 天有效，无续期接口）。
//! 支持三种取得方式：手机验证码、账号密码、直接粘贴令牌。

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

use super::client;
use super::util;

pub fn text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| {
            value
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        })
        .unwrap_or("")
        .to_string()
}

fn token_from_payload(payload: &Value) -> String {
    let mut token = text(payload, &["token", "accessToken", "access_token"]);
    while token
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
    {
        token = token[7..].trim().to_string();
    }
    token.trim_matches('"').to_string()
}

pub fn token(secret: &Value) -> Result<String> {
    let token = token_from_payload(secret);
    if token.is_empty() {
        return Err(Error::http(401, "Calicat 账号缺少登录令牌，请重新登录"));
    }
    if token.len() > 8192
        || !token.is_ascii()
        || token
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return Err(Error::http(
            400,
            "Calicat 登录令牌格式无效，请粘贴网页登录令牌（eyJ 开头）",
        ));
    }
    Ok(token)
}

fn token_tail(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    chars[chars.len().saturating_sub(6)..].iter().collect()
}

fn build_secret(token: &str, user: &Value, fallback_name: &str) -> Value {
    let expires = util::jwt_exp_ms(token).unwrap_or(0);
    let user_id = text(user, &["userId", "uid", "id"]);
    let phone = text(user, &["phone"]);
    let name = text(user, &["name"]);
    let name = if !name.is_empty() {
        name
    } else if !fallback_name.is_empty() {
        fallback_name.to_string()
    } else {
        format!("Calicat {}", token_tail(token))
    };
    json!({
        "token": token,
        "userId": user_id,
        "name": name,
        "phone": phone,
        "expiresAt": expires
    })
}

fn account_result(secret: Value) -> Result<Value> {
    Ok(json!({
        "identity": identity(&secret)?,
        "public": view(&secret),
        "secret": secret,
        "desktop": false
    }))
}

pub fn view(secret: &Value) -> Value {
    let token = token_from_payload(secret);
    let user_id = text(secret, &["userId", "uid"]);
    let name = text(secret, &["name"]);
    let name = if name.is_empty() {
        format!("Calicat {}", token_tail(&token))
    } else {
        name
    };
    let mut view = json!({
        "name": name,
        "uid": user_id,
        "userId": user_id,
        "tokenTail": token_tail(&token),
        "hasAccessToken": !token.is_empty(),
        "hasSession": !token.is_empty(),
        "hasApiKey": false,
        "canRefresh": false
    });
    if let Some(phone) = secret.get("phone").and_then(Value::as_str).filter(|v| !v.is_empty()) {
        view["phone"] = json!(phone);
    }
    if let Some(expires) = secret["expiresAt"].as_i64().filter(|value| *value > 0) {
        view["expiresAt"] = json!(expires);
    }
    view
}

pub fn identity(secret: &Value) -> Result<String> {
    let id = {
        let user_id = text(secret, &["userId", "uid"]);
        if user_id.is_empty() {
            token_tail(&token(secret)?)
        } else {
            user_id
        }
    };
    Ok(format!("calicat-{id}"))
}

pub fn ensure() -> Result<String> {
    token(&sdk::account()?["secret"])
}

pub fn expiring(params: &Value) -> Result<bool> {
    let secret = sdk::account()?["secret"].clone();
    let token = token(&secret)?;
    let lead = sdk::expiring_lead(params, 0);
    Ok(util::jwt_exp_ms(&token).is_some_and(|exp| exp.saturating_sub(sdk::now()) <= lead))
}

fn auth_payload(path: &str, fields: &Value, operation: &str) -> Result<(String, Value)> {
    let payload = client::post_json(None, path, fields, operation, 20_000)?;
    let data = client::data(&payload);
    let token = data["token"]
        .as_str()
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| Error::http(502, "Calicat 登录响应缺少 token"))?
        .to_string();
    let user = data
        .get("userInfo")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    Ok((token, user))
}

pub fn login_with_code(account: &str, code: &str) -> Result<Value> {
    let (token, user) = auth_payload(
        "/api/v1/account/login",
        &json!({
            "phoneOrEmail": account,
            "code": code
        }),
        "登录",
    )?;
    account_result(build_secret(&token, &user, ""))
}

/// 新手机号注册，返回登录态。
pub fn signup_with_code(account: &str, code: &str) -> Result<Value> {
    let (token, user) = auth_payload(
        "/api/v1/account/signup",
        &json!({
            "phone": account,
            "code": code
        }),
        "注册",
    )?;
    account_result(build_secret(&token, &user, ""))
}

pub fn login_with_password(account: &str, password: &str) -> Result<Value> {
    let (token, user) = auth_payload(
        "/api/v1/account/login",
        &json!({
            "phoneOrEmail": account,
            "password": password
        }),
        "登录",
    )?;
    account_result(build_secret(&token, &user, ""))
}

pub fn from_token(raw: &str, name_hint: &str) -> Result<Value> {
    let cleaned = raw.trim().trim_matches('"');
    let token = token(&json!({ "token": cleaned })).map_err(|_| {
        Error::http(400, "Calicat 登录令牌格式无效，请粘贴网页登录令牌（eyJ 开头）")
    })?;
    let payload = client::get_json(Some(&token), "/api/v1/user/account", "读取账号资料")
        .map_err(|mut error| {
            if error.status == Some(401) {
                error.message = "Calicat 登录令牌无效或已过期，请重新登录获取".to_string();
            }
            error
        })?;
    let user = client::data(&payload).clone();
    account_result(build_secret(&token, &user, name_hint))
}

pub fn normalize(params: &Value) -> Result<Value> {
    let source = &params["source"];
    let name_hint = text(params, &["name"]);
    match source["kind"].as_str() {
        Some("manual") => {
            let payload = &source["payload"];
            if let Some(index) = payload.get("methodIndex").and_then(Value::as_u64) {
                if index == 0 {
                    return Err(Error::http(400, "Calicat 短信登录请使用验证码登录方式"));
                }
                if index > 2 {
                    return Err(Error::http(400, "Calicat 登录方式已变化，请重新选择"));
                }
            }
            let inputs = payload
                .get("inputs")
                .filter(|value| value.is_object())
                .unwrap_or(payload);
            let raw_token = token_from_payload(inputs);
            if !raw_token.is_empty() {
                return from_token(&raw_token, &text(inputs, &["name"]));
            }
            let credential = text(inputs, &["credentialText", "credentialJson"]);
            if !credential.is_empty() {
                return from_credential_text(&credential, &text(inputs, &["name"]));
            }
            let account = text(inputs, &["phoneOrEmail", "account", "phone", "email"]);
            let password = inputs["password"].as_str().unwrap_or("");
            if !password.is_empty() {
                if account.is_empty() {
                    return Err(Error::http(400, "请填写 Calicat 账号（手机号或邮箱）"));
                }
                return login_with_password(&account, password);
            }
            let code = inputs["code"].as_str().unwrap_or("");
            if !code.is_empty() {
                if account.is_empty() {
                    return Err(Error::http(400, "请填写 Calicat 账号（手机号或邮箱）"));
                }
                return login_with_code(&account, code);
            }
            Err(Error::http(
                400,
                "请填写 Calicat 账号密码，或粘贴登录令牌",
            ))
        }
        Some("file_text") => {
            let raw = source["content"].as_str().unwrap_or("").trim();
            from_credential_text(raw, &name_hint)
        }
        Some("file_base64") => Err(Error::http(
            400,
            "Calicat 不支持二进制文件导入，请粘贴登录令牌",
        )),
        Some("desktop") => Err(Error::http(
            400,
            "Calicat 不支持导入桌面端登录态，请使用账号密码、验证码或登录令牌",
        )),
        _ => Err(Error::http(
            400,
            "Calicat 请填写账号密码、使用手机验证码登录，或粘贴登录令牌",
        )),
    }
}

fn from_credential_text(raw: &str, name_hint: &str) -> Result<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(Error::http(400, "Calicat 凭据为空"));
    }
    if raw.starts_with('{') {
        let value: Value = serde_json::from_str(raw)
            .map_err(|_| Error::http(400, "Calicat 凭据 JSON 解析失败"))?;
        let mut payload = value;
        for _ in 0..4 {
            let token = token_from_payload(&payload);
            if !token.is_empty() {
                return from_token(&token, name_hint);
            }
            let nested = ["secret", "pluginSecret", "auth", "authentication"]
                .iter()
                .find_map(|key| payload.get(*key).filter(|value| value.is_object()).cloned());
            match nested {
                Some(nested) => payload = nested,
                None => break,
            }
        }
        return Err(Error::http(400, "Calicat 凭据 JSON 缺少 token"));
    }
    from_token(raw, name_hint)
}

/// 用手机号请求短信验证码：先按注册场景发码（新手机号），
/// 若接口返回 200025「手机号已被注册」再改按登录场景发码。
/// 返回本次验证码的用途（"signup" 或 "login"），供验证时选择对应接口。
fn url_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

pub fn send_code(phone: &str, captcha: &Value) -> Result<&'static str> {
    let ticket = captcha.get("ticket").and_then(Value::as_str).unwrap_or("");
    let randstr = captcha.get("randstr").and_then(Value::as_str).unwrap_or("");
    if ticket.is_empty() || randstr.is_empty() {
        return Err(Error::http(400, "请先完成人机验证").with_code("calicat_captcha_required"));
    }
    let query_tail = format!(
        "&ticket={}&randStr={}",
        url_encode(ticket),
        url_encode(randstr)
    );
    let signup_path = format!("/api/v1/account/phoneCode?type=signup&phone={phone}{query_tail}");
    match client::get_json(None, &signup_path, "发送短信验证码") {
        Ok(_) => Ok("signup"),
        Err(error) if error.code.as_deref() == Some("calicat_phone_registered") => {
            let login_path = format!("/api/v1/account/phoneCode?type=login&phone={phone}{query_tail}");
            client::get_json(None, &login_path, "发送短信验证码")?;
            Ok("login")
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bearer_and_tail() {
        assert_eq!(token_from_payload(&json!({"token": "Bearer abc.def.ghi"})), "abc.def.ghi");
        assert_eq!(token_tail("abcdef123456"), "123456");
    }

    #[test]
    fn rejects_bad_token() {
        assert!(token(&json!({"token": "a b"})).is_err());
        assert!(token(&json!({})).is_err());
    }

    #[test]
    fn url_encodes_randstr_and_ticket() {
        assert_eq!(url_encode("@abc def"), "%40abc%20def");
        assert_eq!(url_encode("abc-DEF_123"), "abc-DEF_123");
    }
}
