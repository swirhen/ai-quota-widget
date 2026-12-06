use crate::models::{ProviderSnapshot, ProviderStatus, QuotaMetric};
use chrono::Utc;
use reqwest::Client;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Mutex;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_CODE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const USER_AGENT: &str = "claude-code/2.1.0";
// 有効期限の 60 秒前から事前リフレッシュ対象とする
const EXPIRY_SKEW_MS: i64 = 60_000;
// 連続リフレッシュによる HTTP 429 を防ぐための最小間隔（5分）
const REFRESH_COOLDOWN_MS: i64 = 300_000;

static REFRESH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static LAST_REFRESH_ATTEMPT_MS: AtomicI64 = AtomicI64::new(0);

fn refresh_lock() -> &'static Mutex<()> {
    REFRESH_LOCK.get_or_init(|| Mutex::new(()))
}

fn credentials_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".claude").join(".credentials.json"))
}

#[derive(Debug, Clone)]
struct ClaudeCreds {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: Option<i64>,
    subscription_type: Option<String>,
}

impl ClaudeCreds {
    fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms
            .map(|ms| now_ms + EXPIRY_SKEW_MS >= ms)
            .unwrap_or(false)
    }

    fn subtitle(&self) -> Option<String> {
        self.subscription_type
            .as_deref()
            .map(|s| match s.to_lowercase().as_str() {
                "pro" => "Pro".to_string(),
                "max" => "Max".to_string(),
                other => other.to_string(),
            })
    }
}

fn read_credentials_from(path: &Path) -> Result<(Value, ClaudeCreds), (ProviderStatus, String)> {
    if !path.exists() {
        return Err((
            ProviderStatus::Unconfigured,
            "Claude Code の認証ファイルが見つかりません（`claude` でログインしてください）"
                .to_string(),
        ));
    }
    let raw = fs::read_to_string(path)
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

    let refresh_token = oauth
        .get("refreshToken")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let expires_at_ms = oauth.get("expiresAt").and_then(|v| v.as_i64());
    let subscription_type = oauth
        .get("subscriptionType")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let creds = ClaudeCreds {
        access_token,
        refresh_token,
        expires_at_ms,
        subscription_type,
    };
    Ok((json, creds))
}

fn read_credentials() -> Result<(PathBuf, Value, ClaudeCreds), (ProviderStatus, String)> {
    let Some(path) = credentials_path() else {
        return Err((
            ProviderStatus::Unconfigured,
            "ホームディレクトリを特定できません".to_string(),
        ));
    };
    let (json, creds) = read_credentials_from(&path)?;
    Ok((path, json, creds))
}

/// 既存の `.credentials.json` 構造を保ったまま、更新された OAuth トークンだけを反映する
pub fn apply_refreshed_tokens(
    root: &mut Value,
    token_resp: &Value,
    now_ms: i64,
) -> Result<(String, Option<i64>), String> {
    let new_access = token_resp
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "リフレッシュレスポンスに access_token がありません".to_string())?
        .to_string();

    let new_refresh = token_resp
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let new_expires_at = token_resp
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .filter(|&secs| secs > 0)
        .map(|secs| now_ms + secs * 1000);

    let oauth = root
        .get_mut("claudeAiOauth")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| "claudeAiOauth オブジェクトが見つかりません".to_string())?;

    oauth.insert("accessToken".to_string(), Value::String(new_access.clone()));
    if let Some(rt) = new_refresh {
        oauth.insert("refreshToken".to_string(), Value::String(rt));
    }
    if let Some(exp) = new_expires_at {
        oauth.insert("expiresAt".to_string(), Value::Number(exp.into()));
    }

    Ok((new_access, new_expires_at))
}

async fn refresh_oauth_token(
    client: &Client,
    path: &Path,
    previous_access_token: &str,
) -> Result<ClaudeCreds, String> {
    let _guard = refresh_lock().lock().await;

    // ロック取得後に再読込し、他プロセス（Claude Code 等）が既に更新済みならそれを採用
    let (mut json, latest) = read_credentials_from(path).map_err(|(_, msg)| msg)?;
    let now_ms = Utc::now().timestamp_millis();
    if latest.access_token != previous_access_token && !latest.is_expired(now_ms) {
        return Ok(latest);
    }

    // 短時間の連続リフレッシュによる HTTP 429 を防止
    let last_attempt = LAST_REFRESH_ATTEMPT_MS.load(Ordering::Relaxed);
    if last_attempt > 0 && now_ms - last_attempt < REFRESH_COOLDOWN_MS {
        return Err("トークン更新のクールダウン中です（しばらく待って再試行します）".to_string());
    }
    LAST_REFRESH_ATTEMPT_MS.store(now_ms, Ordering::Relaxed);

    let Some(refresh_token) = latest.refresh_token.clone() else {
        return Err("refreshToken が見つかりません（`claude` で再ログインしてください）".to_string());
    };

    let resp = client
        .post(OAUTH_TOKEN_URL)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": CLAUDE_CODE_CLIENT_ID,
        }))
        .send()
        .await;

    let resp = match resp {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let status = r.status().as_u16();
            // Claude Code 本体と同時リフレッシュが競合した場合、少し待って再読込を試みる
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Ok((_, reloaded)) = read_credentials_from(path) {
                if reloaded.access_token != previous_access_token
                    && !reloaded.is_expired(Utc::now().timestamp_millis())
                {
                    return Ok(reloaded);
                }
            }
            return Err(if status == 429 {
                "トークン更新のレート制限中です（しばらく待って再試行します）".to_string()
            } else {
                format!(
                    "トークン自動更新に失敗しました (HTTP {status} / `claude` で再ログインしてください)"
                )
            });
        }
        Err(e) => return Err(format!("トークン自動更新の通信エラー: {e}")),
    };

    let token_val: Value = resp
        .json()
        .await
        .map_err(|e| format!("トークン自動更新の解析失敗: {e}"))?;

    let (new_access, new_expires_at) =
        apply_refreshed_tokens(&mut json, &token_val, Utc::now().timestamp_millis())?;

    // ローテーションされた refreshToken を失わないよう `.credentials.json` へ書き戻す
    let serialized = serde_json::to_string(&json)
        .map_err(|e| format!("認証JSONのシリアライズ失敗: {e}"))?;
    fs::write(path, serialized).map_err(|e| format!("認証ファイルの保存失敗: {e}"))?;

    Ok(ClaudeCreds {
        access_token: new_access,
        refresh_token: token_val
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or(latest.refresh_token),
        expires_at_ms: new_expires_at.or(latest.expires_at_ms),
        subscription_type: latest.subscription_type,
    })
}

async fn send_usage_request(
    client: &Client,
    access_token: &str,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .get(USAGE_URL)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .send()
        .await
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
    let (path, _, mut creds) = match read_credentials() {
        Ok(v) => v,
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

    let subtitle = creds.subtitle();
    let mut refreshed = false;

    // 期限切れ（または期限間近）なら先に自動リフレッシュを試みる
    if creds.is_expired(Utc::now().timestamp_millis()) {
        if let Ok(updated) = refresh_oauth_token(client, &path, &creds.access_token).await {
            creds = updated;
            refreshed = true;
        }
    }

    let mut resp = match send_usage_request(client, &creds.access_token).await {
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

    // 401 が返った場合は未リフレッシュなら1回だけ自動リフレッシュして再試行
    if resp.status().as_u16() == 401 && !refreshed {
        match refresh_oauth_token(client, &path, &creds.access_token).await {
            Ok(updated) => {
                creds = updated;
                match send_usage_request(client, &creds.access_token).await {
                    Ok(r) => resp = r,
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
                }
            }
            Err(refresh_err) => {
                return ProviderSnapshot {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    subtitle,
                    status: ProviderStatus::Error,
                    metrics: Vec::new(),
                    error: Some(refresh_err),
                    updated_at: now,
                };
            }
        }
    }

    let status_code = resp.status();
    if !status_code.is_success() {
        let hint = if status_code.as_u16() == 401 {
            "認証トークンの期限切れです（`claude` で再ログインしてください）".to_string()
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

    #[test]
    fn detects_expired_token_with_skew() {
        let creds = ClaudeCreds {
            access_token: "tok".to_string(),
            refresh_token: Some("ref".to_string()),
            expires_at_ms: Some(100_000),
            subscription_type: Some("pro".to_string()),
        };
        assert!(!creds.is_expired(30_000));
        assert!(creds.is_expired(40_000));
        assert!(creds.is_expired(200_000));
    }

    #[test]
    fn applies_refreshed_tokens_while_preserving_other_fields() {
        let mut root = json!({
            "claudeAiOauth": {
                "accessToken": "old-access",
                "refreshToken": "old-refresh",
                "expiresAt": 1000,
                "scopes": ["user:profile"],
                "subscriptionType": "pro"
            },
            "otherKey": true
        });
        let resp = json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_in": 28800
        });
        let (access, exp) = apply_refreshed_tokens(&mut root, &resp, 1_700_000_000_000).unwrap();
        assert_eq!(access, "new-access");
        assert_eq!(exp, Some(1_700_028_800_000));
        assert_eq!(root["claudeAiOauth"]["accessToken"], "new-access");
        assert_eq!(root["claudeAiOauth"]["refreshToken"], "new-refresh");
        assert_eq!(root["claudeAiOauth"]["expiresAt"], 1_700_028_800_000i64);
        assert_eq!(root["claudeAiOauth"]["subscriptionType"], "pro");
        assert_eq!(root["claudeAiOauth"]["scopes"][0], "user:profile");
        assert_eq!(root["otherKey"], true);
    }

    #[test]
    fn keeps_existing_refresh_token_when_omitted_in_response() {
        let mut root = json!({
            "claudeAiOauth": {
                "accessToken": "old-access",
                "refreshToken": "keep-refresh",
                "expiresAt": 1000
            }
        });
        let resp = json!({
            "access_token": "new-access",
            "expires_in": 3600
        });
        apply_refreshed_tokens(&mut root, &resp, 5_000).unwrap();
        assert_eq!(root["claudeAiOauth"]["refreshToken"], "keep-refresh");
        assert_eq!(root["claudeAiOauth"]["expiresAt"], 3_605_000);
    }
}
