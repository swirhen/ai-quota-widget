use crate::models::{ProviderSnapshot, ProviderStatus, QuotaMetric};
use chrono::Utc;
use reqwest::Client;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

fn credentials_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".claude").join(".credentials.json"))
}

struct ClaudeCreds {
    access_token: String,
    expires_at_ms: Option<i64>,
    subscription_type: Option<String>,
}

fn read_credentials() -> Result<ClaudeCreds, (ProviderStatus, String)> {
    let Some(path) = credentials_path() else {
        return Err((
            ProviderStatus::Unconfigured,
            "ホームディレクトリを特定できません".to_string(),
        ));
    };
    if !path.exists() {
        return Err((
            ProviderStatus::Unconfigured,
            "Claude Code の認証ファイルが見つかりません（`claude` でログインしてください）"
                .to_string(),
        ));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| (ProviderStatus::Error, format!("認証ファイル読込失敗: {e}")))?;
    let json: Value = serde_json::from_str(&raw)
        .map_err(|e| (ProviderStatus::Error, format!("認証JSONの解析失敗: {e}")))?;

    let oauth = json.get("claudeAiOauth").ok_or_else(|| {
        (
            ProviderStatus::Unconfigured,
            "OAuth 認証情報が見つかりません（Claude Pro でログインしてください）".to_string(),
        )
    })?;

    let access_token = oauth
        .get("accessToken")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                ProviderStatus::Unconfigured,
                "accessToken が空です".to_string(),
            )
        })?
        .to_string();

    let expires_at_ms = oauth.get("expiresAt").and_then(|v| v.as_i64());
    let subscription_type = oauth
        .get("subscriptionType")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ClaudeCreds {
        access_token,
        expires_at_ms,
        subscription_type,
    })
}

pub fn parse_claude_usage(val: &Value) -> Vec<QuotaMetric> {
    let candidates = [
        ("five_hour", "5時間枠"),
        ("seven_day", "週間枠"),
        ("seven_day_opus", "週間枠 (Opus)"),
        ("seven_day_sonnet", "週間枠 (Sonnet)"),
    ];
    let mut metrics = Vec::new();
    for (key, label) in candidates {
        let Some(entry) = val.get(key) else {
            continue;
        };
        let Some(util) = entry.get("utilization").and_then(|v| v.as_f64()) else {
            continue;
        };
        let remaining = (100.0 - util).clamp(0.0, 100.0);
        let reset_at = entry
            .get("resets_at")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        metrics.push(QuotaMetric {
            id: key.to_string(),
            label: label.to_string(),
            remaining_percent: (remaining * 10.0).round() / 10.0,
            reset_at,
            detail: Some(format!("使用率 {:.0}%", util)),
        });
    }
    metrics
}

pub async fn fetch(client: &Client) -> ProviderSnapshot {
    let now = Utc::now().to_rfc3339();
    let creds = match read_credentials() {
        Ok(c) => c,
        Err((status, msg)) => {
            return ProviderSnapshot {
                id: "claude".to_string(),
                name: "Claude".to_string(),
                subtitle: None,
                status,
                metrics: Vec::new(),
                error: Some(msg),
                updated_at: now,
            };
        }
    };

    let subtitle = creds
        .subscription_type
        .as_deref()
        .map(|s| match s.to_lowercase().as_str() {
            "pro" => "Pro".to_string(),
            "max" => "Max".to_string(),
            other => other.to_string(),
        });

    // shortcut: refresh_token での自動更新は Phase 3 で対応、それまでは Claude Code 側の自動更新を利用
    let is_expired = creds
        .expires_at_ms
        .map(|ms| Utc::now().timestamp_millis() >= ms)
        .unwrap_or(false);

    let resp = client
        .get(USAGE_URL)
        .header("Authorization", format!("Bearer {}", creds.access_token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "claude-code/2.1.0")
        .header("Accept", "application/json")
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            return ProviderSnapshot {
                id: "claude".to_string(),
                name: "Claude".to_string(),
                subtitle,
                status: ProviderStatus::Error,
                metrics: Vec::new(),
                error: Some(format!("通信エラー: {e}")),
                updated_at: now,
            };
        }
    };

    let status_code = resp.status();
    if !status_code.is_success() {
        let hint = if status_code.as_u16() == 401 || is_expired {
            "認証トークンの期限切れです（`claude` を一度起動して更新してください）".to_string()
        } else if status_code.as_u16() == 429 {
            "レート制限中です（しばらく待って再取得します）".to_string()
        } else {
            format!("HTTP {} エラー", status_code.as_u16())
        };
        return ProviderSnapshot {
            id: "claude".to_string(),
            name: "Claude".to_string(),
            subtitle,
            status: ProviderStatus::Error,
            metrics: Vec::new(),
            error: Some(hint),
            updated_at: now,
        };
    }

    match resp.json::<Value>().await {
        Ok(val) => {
            let metrics = parse_claude_usage(&val);
            if metrics.is_empty() {
                ProviderSnapshot {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    subtitle,
                    status: ProviderStatus::Error,
                    metrics,
                    error: Some("クォータ項目を取得できませんでした".to_string()),
                    updated_at: now,
                }
            } else {
                ProviderSnapshot {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    subtitle,
                    status: ProviderStatus::Ok,
                    metrics,
                    error: None,
                    updated_at: now,
                }
            }
        }
        Err(e) => ProviderSnapshot {
            id: "claude".to_string(),
            name: "Claude".to_string(),
            subtitle,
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
    fn parses_five_hour_and_seven_day_usage() {
        let payload = json!({
            "five_hour": { "utilization": 21.4, "resets_at": "2026-11-29T05:00:00Z" },
            "seven_day": { "utilization": 74.0, "resets_at": "2026-12-03T00:00:00Z" }
        });
        let metrics = parse_claude_usage(&payload);
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].id, "five_hour");
        assert_eq!(metrics[0].remaining_percent, 78.6);
        assert_eq!(metrics[1].id, "seven_day");
        assert_eq!(metrics[1].remaining_percent, 26.0);
    }
}
