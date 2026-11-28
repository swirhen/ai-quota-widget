use crate::models::{ProviderSnapshot, ProviderStatus, QuotaMetric};
use chrono::{TimeZone, Utc};
use reqwest::Client;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

fn auth_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".codex").join("auth.json"))
}

struct CodexCreds {
    access_token: String,
    account_id: Option<String>,
}

fn read_credentials() -> Result<CodexCreds, (ProviderStatus, String)> {
    let Some(path) = auth_path() else {
        return Err((
            ProviderStatus::Unconfigured,
            "ホームディレクトリを特定できません".to_string(),
        ));
    };
    if !path.exists() {
        return Err((
            ProviderStatus::Unconfigured,
            "Codex の認証ファイルが見つかりません（`codex login` でログインしてください）"
                .to_string(),
        ));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| (ProviderStatus::Error, format!("認証ファイル読込失敗: {e}")))?;
    let json: Value = serde_json::from_str(&raw)
        .map_err(|e| (ProviderStatus::Error, format!("認証JSONの解析失敗: {e}")))?;

    let tokens = json.get("tokens").unwrap_or(&json);
    let access_token = tokens
        .get("access_token")
        .or_else(|| tokens.get("accessToken"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                ProviderStatus::Unconfigured,
                "ChatGPT OAuth トークンが見つかりません（`codex login` でログインしてください）"
                    .to_string(),
            )
        })?
        .to_string();

    let account_id = tokens
        .get("account_id")
        .or_else(|| tokens.get("accountId"))
        .or_else(|| json.get("account_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Ok(CodexCreds {
        access_token,
        account_id,
    })
}

fn window_label(default_label: &str, secs: Option<i64>) -> String {
    match secs {
        Some(s) if s >= 5 * 86400 => "週間枠".to_string(),
        Some(s) if s >= 3600 => format!("{}時間枠", s / 3600),
        _ => default_label.to_string(),
    }
}

fn parse_reset_iso(win: &Value) -> Option<String> {
    if let Some(ts) = win.get("reset_at").and_then(|v| v.as_i64()) {
        if let Some(dt) = Utc.timestamp_opt(ts, 0).single() {
            return Some(dt.to_rfc3339());
        }
    }
    if let Some(s) = win.get("reset_at").and_then(|v| v.as_str()) {
        if !s.is_empty() {
            return Some(s.to_string());
        }
    }
    if let Some(after) = win.get("reset_after_seconds").and_then(|v| v.as_i64()) {
        if after > 0 {
            return Some((Utc::now() + chrono::Duration::seconds(after)).to_rfc3339());
        }
    }
    None
}

pub fn parse_codex_usage(val: &Value) -> (Option<String>, Vec<QuotaMetric>) {
    let plan = val
        .get("plan_type")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| match s.to_lowercase().as_str() {
            "plus" => "Plus".to_string(),
            "pro" => "Pro".to_string(),
            "team" => "Team".to_string(),
            "enterprise" => "Enterprise".to_string(),
            "free" => "Free".to_string(),
            other => other.to_string(),
        });

    let Some(rate_limit) = val.get("rate_limit") else {
        return (plan, Vec::new());
    };

    let mut metrics = Vec::new();
    for (key, fallback_label) in [
        ("primary_window", "5時間枠"),
        ("secondary_window", "週間枠"),
    ] {
        let Some(win) = rate_limit.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let used = win
            .get("used_percent")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let remaining = ((100.0 - used).clamp(0.0, 100.0) * 10.0).round() / 10.0;
        let window_secs = win.get("limit_window_seconds").and_then(|v| v.as_i64());
        let label = window_label(fallback_label, window_secs);
        let reset_at = parse_reset_iso(win);

        metrics.push(QuotaMetric {
            id: format!("codex_{key}"),
            label,
            remaining_percent: remaining,
            reset_at,
            detail: Some(format!("使用率 {:.0}%", used)),
        });
    }

    (plan, metrics)
}

pub async fn fetch(client: &Client) -> ProviderSnapshot {
    let now = Utc::now().to_rfc3339();
    let creds = match read_credentials() {
        Ok(c) => c,
        Err((status, msg)) => {
            return ProviderSnapshot {
                id: "codex".to_string(),
                name: "Codex".to_string(),
                subtitle: None,
                status,
                metrics: Vec::new(),
                error: Some(msg),
                updated_at: now,
            };
        }
    };

    let mut req = client
        .get(USAGE_URL)
        .header("Authorization", format!("Bearer {}", creds.access_token))
        .header("Accept", "application/json")
        .header("User-Agent", "codex-cli/1.0");

    if let Some(acc) = &creds.account_id {
        req = req.header("ChatGPT-Account-Id", acc);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return ProviderSnapshot {
                id: "codex".to_string(),
                name: "Codex".to_string(),
                subtitle: None,
                status: ProviderStatus::Error,
                metrics: Vec::new(),
                error: Some(format!("通信エラー: {e}")),
                updated_at: now,
            };
        }
    };

    let code = resp.status();
    if !code.is_success() {
        let hint = if code.as_u16() == 401 || code.as_u16() == 403 {
            "認証トークンの期限切れです（`codex login` で再ログインしてください）".to_string()
        } else if code.as_u16() == 429 {
            "レート制限中です（しばらく待って再取得します）".to_string()
        } else {
            format!("HTTP {} エラー", code.as_u16())
        };
        return ProviderSnapshot {
            id: "codex".to_string(),
            name: "Codex".to_string(),
            subtitle: None,
            status: ProviderStatus::Error,
            metrics: Vec::new(),
            error: Some(hint),
            updated_at: now,
        };
    }

    match resp.json::<Value>().await {
        Ok(val) => {
            let (subtitle, metrics) = parse_codex_usage(&val);
            if metrics.is_empty() {
                ProviderSnapshot {
                    id: "codex".to_string(),
                    name: "Codex".to_string(),
                    subtitle,
                    status: ProviderStatus::Error,
                    metrics,
                    error: Some("クォータ項目を取得できませんでした".to_string()),
                    updated_at: now,
                }
            } else {
                ProviderSnapshot {
                    id: "codex".to_string(),
                    name: "Codex".to_string(),
                    subtitle,
                    status: ProviderStatus::Ok,
                    metrics,
                    error: None,
                    updated_at: now,
                }
            }
        }
        Err(e) => ProviderSnapshot {
            id: "codex".to_string(),
            name: "Codex".to_string(),
            subtitle: None,
            status: ProviderStatus::Error,
            metrics: Vec::new(),
            error: Some(format!("レスポンス解析失敗: {e}")),
            updated_at: now,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_codex_primary_and_secondary_windows() {
        let payload = json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {
                    "used_percent": 15,
                    "limit_window_seconds": 18000,
                    "reset_at": 1796000000
                },
                "secondary_window": {
                    "used_percent": 40,
                    "limit_window_seconds": 604800,
                    "reset_at": 1796500000
                }
            }
        });
        let (plan, metrics) = parse_codex_usage(&payload);
        assert_eq!(plan.as_deref(), Some("Plus"));
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].label, "5時間枠");
        assert_eq!(metrics[0].remaining_percent, 85.0);
        assert_eq!(metrics[1].label, "週間枠");
        assert_eq!(metrics[1].remaining_percent, 60.0);
    }
}
