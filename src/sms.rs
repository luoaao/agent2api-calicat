//! Calicat 手机号 + 短信验证码登录（走宿主 login.sms.v1 流程）。
//! 发码先按注册场景 `GET /api/v1/account/phoneCode?type=signup&phone=…`：
//! - 新手机号：发注册验证码，验证时走 `POST /api/v1/account/signup`；
//! - 已注册手机号（接口返回 200025）：改发 `type=login` 验证码，验证时走 `POST /api/v1/account/login`。
//! 流程状态按 flow 分开存，支持同时发起多个登录。

use agent2api_wasm_sdk::{
    self as sdk, json,
    login::sms as contract,
    state::{self, Scope, Snapshot},
    Error, Result, Value,
};

use super::{account, util};

const KEY: &str = "calicat-sms";
const TTL_MS: i64 = 600_000;
const RESEND_MS: i64 = 60_000;
const CODE_TTL_MS: i64 = 300_000;

fn flow_of(params: &Value) -> Result<String> {
    let flow = params["flow"].as_str().unwrap_or("");
    if flow.starts_with("sms_") && flow.len() <= 256 && !flow.chars().any(char::is_control) {
        return Ok(flow.to_string());
    }
    Err(
        Error::http(400, "主程序未提供可信的 Calicat 短信登录流程")
            .with_code("login_flow_required"),
    )
}

fn load() -> Result<Snapshot> {
    let snapshot = state::get(Scope::Login, KEY, 1)?;
    if !snapshot.compatible {
        return Err(Error::http(409, "Calicat 短信登录状态格式已变化，请重新发起"));
    }
    Ok(snapshot)
}

fn flows_of(snapshot: &Snapshot) -> serde_json::Map<String, Value> {
    snapshot.value["flows"]
        .as_object()
        .cloned()
        .unwrap_or_default()
}

fn save_flows(flows: serde_json::Map<String, Value>) -> Result<()> {
    let value = if flows.is_empty() {
        Value::Null
    } else {
        json!({ "flows": Value::Object(flows) })
    };
    for _ in 0..3 {
        let latest = load()?;
        if state::compare_exchange(
            Scope::Login,
            KEY,
            1,
            latest.revision,
            value.clone(),
            TTL_MS,
        )? {
            return Ok(());
        }
    }
    Err(Error::http(409, "Calicat 短信登录状态仍在变化，请重试"))
}

fn parse(params: &Value) -> Result<contract::Request> {
    let request: contract::Request = serde_json::from_value(params["payload"].clone())
        .map_err(|_| Error::http(400, "Calicat 短信登录输入格式无效"))?;
    if request.method_index != 0 {
        return Err(Error::http(400, "Calicat 短信登录方式不正确"));
    }
    if request.country_code != "86" {
        return Err(Error::http(400, "Calicat 仅支持中国大陆手机号"));
    }
    Ok(request)
}

fn phone(raw: &str) -> Result<String> {
    let trimmed: String = raw
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .collect();
    let phone = trimmed.strip_prefix("+86").unwrap_or(&trimmed);
    let phone = phone
        .strip_prefix("86")
        .filter(|value| value.len() == 11)
        .unwrap_or(phone);
    if phone.len() == 11
        && phone.starts_with('1')
        && phone
            .as_bytes()
            .get(1)
            .is_some_and(|byte| (b'3'..=b'9').contains(byte))
        && phone.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Ok(phone.to_string());
    }
    Err(Error::http(400, "请填写 11 位中国大陆手机号"))
}

fn code(raw: &str) -> Result<String> {
    let code = raw.trim();
    if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(code.to_string());
    }
    Err(Error::http(400, "请填写短信收到的 6 位数字验证码"))
}

fn same_ticket(value: &Value, ticket: &Value) -> bool {
    ticket.as_object().is_some_and(|object| object.len() == 1)
        && value["ticket"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && ticket["id"] == id)
}

pub fn send(params: &Value) -> Result<Value> {
    let flow = flow_of(params)?;
    let request = parse(params)?;
    if !request.code.is_empty() {
        return Err(Error::http(400, "发送短信时不能同时提交验证码"));
    }
    let phone = phone(&request.phone)?;
    let snapshot = load()?;
    let now = sdk::now();
    let mut flows = flows_of(&snapshot);
    flows.retain(|_, value| value["expiresAt"].as_i64().unwrap_or(0) > now);
    if let Some(existing) = flows.get(&flow) {
        if existing["phone"] == phone
            && existing["retryAt"].as_i64().is_some_and(|at| at > now)
        {
            return Err(
                Error::http(429, "验证码发送过于频繁，请等待倒计时结束").with_code("sms_resend_wait"),
            );
        }
    }
    let purpose = match account::send_code(&phone, &request.captcha) {
        Ok(purpose) => purpose,
        Err(error) if error.code.as_deref() == Some("calicat_captcha_required") => {
            flows.remove(&flow);
            let _ = save_flows(flows);
            let ticket = util::random_hex(16)?;
            return Ok(json!({
                "status": "captcha",
                "ticket": { "id": ticket },
                "challenge": super::login::tcaptcha_challenge(),
            }));
        }
        Err(error) => {
            flows.insert(
                flow.clone(),
                json!({
                    "flow": flow, "phase": "send_failed", "phone": phone,
                    "retryAt": now.saturating_add(RESEND_MS),
                    "expiresAt": now.saturating_add(TTL_MS)
                }),
            );
            let _ = save_flows(flows);
            return Err(error);
        }
    };
    let ticket = util::random_hex(16)?;
    flows.insert(
        flow.clone(),
        json!({
            "flow": flow, "phase": "sent", "phone": phone, "purpose": purpose,
            "ticket": ticket,
            "retryAt": now.saturating_add(RESEND_MS),
            "expiresAt": now.saturating_add(CODE_TTL_MS), "attempts": 0
        }),
    );
    save_flows(flows)?;
    Ok(contract::sent(json!({ "id": ticket }), 60, 300))
}

pub fn verify(params: &Value) -> Result<Value> {
    let flow = flow_of(params)?;
    let request = parse(params)?;
    let phone = phone(&request.phone)?;
    let code = code(&request.code)?;
    let snapshot = load()?;
    let now = sdk::now();
    let mut flows = flows_of(&snapshot);
    let entry = flows
        .get(&flow)
        .cloned()
        .ok_or_else(|| Error::http(400, "验证码未发送或登录流程已过期，请重新获取"))?;
    if entry["phase"] != "sent"
        || entry["phone"] != phone
        || !same_ticket(&entry, &request.ticket)
        || entry["expiresAt"].as_i64().is_none_or(|at| at <= now)
    {
        return Err(Error::http(
            400,
            "验证码未发送、已过期或与本次流程不符，请重新获取",
        ));
    }
    let attempts = entry["attempts"].as_u64().unwrap_or(0);
    if attempts >= 5 {
        return Err(Error::http(429, "验证码尝试次数过多，请重新获取"));
    }
    let mut working = entry.clone();
    working["phase"] = json!("verifying");
    working["attempts"] = json!(attempts + 1);
    flows.insert(flow.clone(), working);
    save_flows(flows.clone())?;
    let result = if entry["purpose"] == "signup" {
        account::signup_with_code(&phone, &code)
    } else {
        account::login_with_code(&phone, &code)
    };
    match result {
        Ok(account) => {
            flows.remove(&flow);
            let _ = save_flows(flows);
            Ok(account)
        }
        Err(error) => {
            let mut retry = entry.clone();
            retry["attempts"] = json!(attempts + 1);
            flows.insert(flow, retry);
            let _ = save_flows(flows);
            Err(error)
        }
    }
}

pub fn cancel(params: &Value) -> Result<Value> {
    let flow = params["flow"].as_str().unwrap_or("");
    let snapshot = load()?;
    let mut flows = flows_of(&snapshot);
    if flow.starts_with("sms_") {
        flows.remove(flow);
    } else {
        flows.clear();
    }
    save_flows(flows)?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_phone_and_code() {
        assert_eq!(phone("138 0013 8000").unwrap(), "13800138000");
        assert_eq!(phone("+8613800138000").unwrap(), "13800138000");
        assert!(phone("123").is_err());
        assert!(phone("23800138000").is_err());
        assert_eq!(code("123456").unwrap(), "123456");
        assert!(code("12").is_err());
        assert!(code("12ab56").is_err());
    }
}
