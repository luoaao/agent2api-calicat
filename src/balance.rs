//! Calicat 积分额度：`GET /api/commerce/wallet`（每周免费积分、付费积分）与
//! `GET /ai/core/useCount`（免费对话次数）。

use agent2api_wasm_sdk::{self as sdk, json, Result, Value};

use super::{account, client};

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|value| value as f64))
        .filter(|value| value.is_finite())
}

pub fn query() -> Result<Value> {
    let record = sdk::account()?;
    let secret = record["secret"].clone();
    let token = account::token(&secret)?;
    let payload = client::get_json(Some(&token), "/api/commerce/wallet", "积分额度查询")?;
    let data = client::data(&payload);
    let total = number(&data["totalCreditBalance"]).unwrap_or(0.0).max(0.0);
    let free = number(&data["freeCreditBalance"]).unwrap_or(0.0).max(0.0);
    let paid = number(&data["paidCreditBalance"]).unwrap_or(0.0).max(0.0);
    let gray = number(&data["grayCreditBalance"]).unwrap_or(0.0).max(0.0);
    let granted = number(&data["weeklyFreeCreditGranted"]).unwrap_or(0.0).max(0.0);
    let mut windows = Vec::new();
    let mut credits = vec![json!({
        "key": "balance", "name": "总积分余额", "balance": total, "unit": "积分", "snapshot": true
    })];
    let mut quota_sources = Vec::new();
    let wallets = vec![json!({
        "type": "credits", "displayName": "积分", "balance": total, "unit": "积分", "snapshot": true
    })];
    let mut warnings = Vec::new();

    if granted > 0.0 {
        let used = (granted - free).max(0.0);
        let percent = ((free / granted) * 100.0).clamp(0.0, 100.0);
        let label = "每周免费积分";
        let mut window = json!({
            "key": "free-weekly", "name": label, "label": label, "window": "weekly",
            "group": "每周免费", "remaining": free, "limit": granted, "used": used,
            "remainingPercent": percent, "unit": "积分", "unlimited": false,
            "view": format!("剩余 {percent:.0}%")
        });
        if let Some(day) = data["currentFreeCreditResetDay"]
            .as_str()
            .filter(|value| !value.is_empty())
        {
            window["since"] = json!(day);
        }
        windows.push(window);
        credits.push(json!({
            "key": "free", "name": "每周免费积分", "balance": free,
            "limit": granted, "unit": "积分", "snapshot": true
        }));
        quota_sources.push(json!({
            "id": "free-weekly", "label": label, "provider": "calicat",
            "unit": "积分", "remaining": free, "total": granted, "used": used,
            "remainingPercent": percent, "unlimited": false
        }));
    }
    if paid > 0.0 || gray > 0.0 {
        let extra = paid + gray;
        credits.push(json!({
            "key": "paid", "name": "付费积分", "balance": extra, "unit": "积分", "snapshot": true
        }));
        quota_sources.push(json!({
            "id": "paid", "label": "付费积分", "provider": "calicat",
            "unit": "积分", "remaining": extra, "total": null, "used": null,
            "remainingPercent": null, "unlimited": false
        }));
    }
    if quota_sources.is_empty() {
        quota_sources.push(json!({
            "id": "balance", "label": "Calicat 积分余额", "provider": "calicat",
            "unit": "积分", "remaining": total, "total": null, "used": null, "unlimited": false
        }));
    }

    match client::get_json(Some(&token), "/ai/core/useCount", "免费对话次数查询") {
        Ok(use_payload) => {
            let use_data = client::data(&use_payload);
            let limit = number(&use_data["limit"]).unwrap_or(0.0).max(0.0);
            let used = number(&use_data["use"]).unwrap_or(0.0).max(0.0);
            if limit > 0.0 {
                let remaining = (limit - used).max(0.0);
                credits.push(json!({
                    "key": "use-count", "name": "免费对话次数", "balance": remaining,
                    "limit": limit, "unit": "次", "snapshot": true
                }));
            }
        }
        Err(error) if error.status == Some(401) => return Err(error),
        Err(error) => warnings.push(error.message),
    }

    Ok(json!({
        "available": total,
        "unit": "积分",
        "windows": windows,
        "credits": credits,
        "quotaSources": quota_sources,
        "wallets": wallets,
        "warnings": warnings,
        "raw": payload
    }))
}
