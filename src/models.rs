//! Calicat 模型目录：`GET /ai/v2/models`（需登录令牌）。
//! 同时把每个模型的 reasoning 档位缓存到会话，供对话请求把 `reasoning_effort` 映射成上游 `reasoningCode`。

use agent2api_wasm_sdk::{self as sdk, json, Error, Result, Value};

use super::{account, client};

const TTL_MS: i64 = 10 * 60 * 1000;
const OPTIONS_KEY: &str = "calicat-model-options";

fn empty() -> Value {
    json!({ "models": [], "meta": { "remote": false, "refreshed_at": 0 } })
}

fn cached() -> Result<Value> {
    let value = sdk::catalog::cached()?;
    Ok(if value["models"].is_array() && value["meta"].is_object() {
        value
    } else {
        empty()
    })
}

pub fn list(params: &Value) -> Result<Value> {
    if params["account"].as_str().unwrap_or("").is_empty() {
        return Ok(empty());
    }
    cached()
}

fn outcome(mut list: Value, refreshed: bool, message: Option<String>) -> Value {
    list["refreshed"] = json!(refreshed);
    list["count"] = json!(list["models"].as_array().map(Vec::len).unwrap_or(0));
    if let Some(message) = message {
        list["message"] = json!(message);
    }
    list
}

fn fetch_rows(token: &str) -> Result<Vec<Value>> {
    let payload = client::get_json(Some(token), "/ai/v2/models", "模型目录查询")?;
    client::data(&payload)["models"]
        .as_array()
        .cloned()
        .ok_or_else(|| Error::http(502, "Calicat 模型目录缺少 models"))
}

fn options_map(rows: &[Value]) -> Value {
    let mut models = serde_json::Map::new();
    for row in rows {
        let Some(id) = row["model"].as_str().map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        let options = row["reasoningEffortOptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let default = row["defaultReasoningCode"]
            .as_str()
            .unwrap_or("")
            .to_string();
        models.insert(
            id.to_string(),
            json!({ "options": options, "default": default }),
        );
    }
    json!({ "models": Value::Object(models) })
}

fn cache_options(rows: &[Value]) -> Result<()> {
    sdk::session_put(OPTIONS_KEY, options_map(rows), TTL_MS)
}

fn option_levels(options: &[Value]) -> Vec<String> {
    let mut levels: Vec<String> = Vec::new();
    for value in options {
        let raw = value.as_str().unwrap_or("").trim();
        let mapped = match raw {
            "" | "default" => continue,
            "disabled" | "no_think" => "none",
            other => other,
        };
        if !levels.iter().any(|level| level == mapped) {
            levels.push(mapped.to_string());
        }
    }
    levels
}

fn to_models(rows: &[Value]) -> Vec<Value> {
    let mut models: Vec<Value> = Vec::new();
    for row in rows {
        let Some(id) = row["model"].as_str().map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        if models
            .iter()
            .any(|model: &Value| model["id"].as_str() == Some(id))
        {
            continue;
        }
        let name = row["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let options = row["reasoningEffortOptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let levels = option_levels(&options);
        let supports_reasoning = !levels.is_empty()
            || row["thinkingType"].as_str().is_some_and(|kind| !kind.is_empty() && kind != "disabled")
            || row["defaultReasoningCode"]
                .as_str()
                .is_some_and(|code| !code.is_empty() && code != "disabled");
        let mut model = json!({
            "id": id,
            "name": name,
            "kind": "chat",
            "supportsToolCall": true,
            "toolCallEmulated": true,
            "supportsReasoning": supports_reasoning,
            "supportsImages": false,
            "isDefault": row["defaultText"] == true,
            "catalogSource": "calicat_models"
        });
        if let Some(context) = row["contextLength"].as_u64().filter(|value| *value > 0) {
            model["maxInputTokens"] = json!(context);
        }
        if let Some(output) = row["maxTokens"].as_u64().filter(|value| *value > 0) {
            model["maxOutputTokens"] = json!(output);
        }
        if !levels.is_empty() {
            model["reasoningEffortLevels"] = json!(levels);
            model["reasoningSource"] = json!("upstream_declared");
        }
        models.push(model);
    }
    models
}

pub fn refresh(params: &Value) -> Result<Value> {
    if params["account"].as_str().unwrap_or("").is_empty() {
        return Ok(outcome(empty(), false, None));
    }
    let previous = cached()?;
    let record = sdk::account()?;
    let secret = record["secret"].clone();
    let token = account::token(&secret)?;
    if params["force"].as_bool() != Some(true) {
        let age = sdk::now().saturating_sub(previous["meta"]["refreshed_at"].as_i64().unwrap_or(0));
        if previous["meta"]["remote"] == true && (0..TTL_MS).contains(&age) {
            return Ok(outcome(previous, false, None));
        }
    }
    let rows = match fetch_rows(&token) {
        Ok(rows) => rows,
        Err(error) => return Ok(outcome(previous, false, Some(error.message))),
    };
    let _ = cache_options(&rows);
    let models = to_models(&rows);
    if models.is_empty() {
        return Ok(outcome(
            previous,
            false,
            Some("Calicat 模型目录为空，保留现有清单".to_string()),
        ));
    }
    let refreshed = sdk::catalog::refreshed(models);
    if refreshed.to_string().len() > 256 * 1024 {
        return Ok(outcome(
            previous,
            false,
            Some("Calicat 模型目录超过宿主限额，保留现有清单".to_string()),
        ));
    }
    Ok(outcome(refreshed, true, None))
}

fn choose(options: &[String], default: &str, requested: &str) -> String {
    let req = requested.trim().to_ascii_lowercase();
    let has = |name: &str| options.iter().any(|option| option == name);
    let candidates: &[&str] = match req.as_str() {
        "none" | "off" | "disabled" | "no_think" => &["disabled", "no_think", "default", "low"],
        "minimal" => &["minimal", "low", "default"],
        "low" => &["low", "minimal", "default"],
        "medium" => &["medium", "high", "default", "low"],
        "high" => &["high", "medium", "max", "default"],
        "xhigh" => &["xhigh", "high", "max", "default"],
        "max" => &["max", "high", "default"],
        _ => &[],
    };
    if !req.is_empty() && has(&req) {
        return req;
    }
    for candidate in candidates {
        if has(candidate) {
            return (*candidate).to_string();
        }
    }
    if !default.is_empty() {
        return default.to_string();
    }
    options
        .first()
        .cloned()
        .unwrap_or_else(|| "default".to_string())
}

/// 把请求的 reasoning_effort 映射成某个模型支持的 reasoningCode。
pub fn reasoning_code(model: &str, requested: &str) -> String {
    let mut map = sdk::session_get(OPTIONS_KEY)
        .ok()
        .filter(|value| value["models"].is_object());
    if map
        .as_ref()
        .is_none_or(|value| value["models"][model].is_null())
    {
        if let Ok(record) = sdk::account() {
            if let Ok(token) = account::token(&record["secret"]) {
                if let Ok(rows) = fetch_rows(&token) {
                    let _ = cache_options(&rows);
                    map = Some(options_map(&rows));
                }
            }
        }
    }
    let row = map
        .as_ref()
        .map(|value| &value["models"][model])
        .filter(|value| value.is_object());
    let options: Vec<String> = row
        .and_then(|value| value["options"].as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let default = row
        .and_then(|value| value["default"].as_str())
        .unwrap_or("");
    choose(&options, default, requested)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_effort_to_model_option() {
        let opts = vec!["low".to_string(), "high".to_string(), "max".to_string()];
        assert_eq!(choose(&opts, "high", "low"), "low");
        assert_eq!(choose(&opts, "high", "medium"), "high");
        assert_eq!(choose(&opts, "high", "max"), "max");
        assert_eq!(choose(&opts, "high", "xhigh"), "high");
        assert_eq!(choose(&opts, "high", ""), "high");
        let none_opts = vec!["high".to_string(), "no_think".to_string()];
        assert_eq!(choose(&none_opts, "high", "none"), "no_think");
    }

    #[test]
    fn maps_catalog_fields() {
        let rows = vec![json!({
            "model": "glm-5.4", "displayName": "GLM-5.4", "contextLength": 1024000,
            "maxTokens": 128000, "thinkingType": "enabled",
            "reasoningEffortOptions": ["low", "high", "max"], "defaultReasoningCode": "max"
        })];
        let models = to_models(&rows);
        assert_eq!(models[0]["id"], "glm-5.4");
        assert_eq!(models[0]["supportsToolCall"], true);
        assert_eq!(models[0]["supportsReasoning"], true);
        assert_eq!(models[0]["reasoningEffortLevels"], json!(["low", "high", "max"]));
    }
}
