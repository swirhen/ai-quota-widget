use crate::models::{ProviderSnapshot, ProviderStatus, QuotaMetric};
use chrono::Utc;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::process::Command;
use std::time::{Duration, SystemTime};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const GET_USER_STATUS_PATH: &str =
    "/exa.language_server_pb.LanguageServerService/GetUserStatus";
const RETRIEVE_QUOTA_SUMMARY_PATH: &str =
    "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary";

#[derive(Debug, Clone)]
struct LocalServerInfo {
    name: String,
    ports: Vec<u16>,
    csrf_token: Option<String>,
}

pub fn parse_csrf_token(cmdline: &str) -> Option<String> {
    let tokens: Vec<&str> = cmdline.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let trimmed = tok.trim_matches('"');
        if let Some(val) = trimmed.strip_prefix("--csrf_token=") {
            let v = val.trim_matches('"');
            if !v.is_empty() {
                return Some(v.to_string());
            }
        } else if trimmed == "--csrf_token" {
            if let Some(next) = tokens.get(i + 1) {
                let v = next.trim_matches('"');
                if !v.is_empty() && !v.starts_with("--") {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn parse_daemon_json(name: &str, val: &Value) -> Option<LocalServerInfo> {
    let mut ports = Vec::new();
    for key in ["httpsPort", "httpPort", "https_port", "http_port", "port"] {
        if let Some(n) = val.get(key).and_then(|v| v.as_u64()) {
            if let Ok(p) = u16::try_from(n) {
                if p > 0 && !ports.contains(&p) {
                    ports.push(p);
                }
            }
        }
    }
    if ports.is_empty() {
        return None;
    }
    let csrf_token = val
        .get("csrfToken")
        .or_else(|| val.get("csrf_token"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Some(LocalServerInfo {
        name: name.to_string(),
        ports,
        csrf_token,
    })
}

fn discover_from_daemon_files() -> Vec<LocalServerInfo> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let daemon_dir = home.join(".gemini").join("antigravity").join("daemon");
    let Ok(entries) = fs::read_dir(&daemon_dir) else {
        return Vec::new();
    };

    let mut files: Vec<(SystemTime, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();

    // 更新日時が新しいファイル（現在アクティブなインスタンス）を優先
    files.sort_by(|a, b| b.0.cmp(&a.0));

    let mut servers = Vec::new();
    for (_, path) in files {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("daemon.json");
        if let Some(info) = parse_daemon_json(fname, &val) {
            servers.push(info);
        }
    }
    servers
}

#[cfg(windows)]
fn discover_local_servers() -> Result<Vec<LocalServerInfo>, (ProviderStatus, String)> {
    let mut servers = discover_from_daemon_files();

    // daemon JSON が見つからない場合のみプロセス探索へフォールバック
    if !servers.is_empty() {
        return Ok(servers);
    }

    // language_server*（および --csrf_token を持つ Antigravity プロセス）の全候補と待受ポートを取得
    let ps_script = r#"
$procs = Get-CimInstance Win32_Process | Where-Object {
    $_.Name -like 'language_server*' -or ($_.CommandLine -match '--csrf_token')
}
$results = @()
foreach ($p in $procs) {
    $ports = @(Get-NetTCPConnection -OwningProcess $p.ProcessId -State Listen -ErrorAction SilentlyContinue |
        Where-Object { $_.LocalAddress -eq '127.0.0.1' -or $_.LocalAddress -eq '::1' -or $_.LocalAddress -eq '0.0.0.0' } |
        Select-Object -ExpandProperty LocalPort -Unique)
    if ($ports.Count -gt 0) {
        $results += [PSCustomObject]@{
            name = $p.Name
            cmd = $p.CommandLine
            ports = $ports
        }
    }
}
if ($results.Count -gt 0) {
    ConvertTo-Json -InputObject @($results) -Compress
}
"#;

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| {
            (
                ProviderStatus::Error,
                format!("プロセス検出コマンドの実行失敗: {e}"),
            )
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        return Err((
            ProviderStatus::Unconfigured,
            "Antigravity Language Server が起動していません（Antigravity 起動時に自動取得します）"
                .to_string(),
        ));
    }

    let parsed: Value = serde_json::from_str(&stdout).map_err(|e| {
        (
            ProviderStatus::Error,
            format!("プロセス情報の解析失敗: {e}"),
        )
    })?;

    let items: Vec<&Value> = match &parsed {
        Value::Array(arr) => arr.iter().collect(),
        obj @ Value::Object(_) => vec![obj],
        _ => Vec::new(),
    };

    let mut found = Vec::new();
    for item in items {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let cmd = item.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        let csrf_token = parse_csrf_token(cmd);

        let mut ports = Vec::new();
        if let Some(arr) = item.get("ports").and_then(|v| v.as_array()) {
            for p in arr {
                if let Some(n) = p.as_u64() {
                    if let Ok(port) = u16::try_from(n) {
                        ports.push(port);
                    }
                }
            }
        } else if let Some(n) = item.get("ports").and_then(|v| v.as_u64()) {
            if let Ok(port) = u16::try_from(n) {
                ports.push(port);
            }
        }

        if !ports.is_empty() {
            found.push(LocalServerInfo {
                name,
                ports,
                csrf_token,
            });
        }
    }

    servers.extend(found);

    if servers.is_empty() {
        return Err((
            ProviderStatus::Unconfigured,
            "Antigravity Language Server の待受ポートが見つかりませんでした".to_string(),
        ));
    }

    // language_server かつ csrf_token ありを最優先にソート
    servers.sort_by_key(|s| {
        (
            !s.name.to_lowercase().starts_with("language_server"),
            s.csrf_token.is_none(),
        )
    });

    Ok(servers)
}

#[cfg(not(windows))]
fn discover_local_servers() -> Result<Vec<LocalServerInfo>, (ProviderStatus, String)> {
    Err((
        ProviderStatus::Unconfigured,
        "Windows 環境でのみ対応しています".to_string(),
    ))
}

/// モデル表示名・IDを Antigravity のクォータプール名へ分類する
pub fn pool_group_key(label: &str, model_id: &str) -> (&'static str, String) {
    let lower_label = label.to_lowercase();
    let lower_id = model_id.to_lowercase();
    if lower_label.contains("gemini") || lower_id.contains("gemini") {
        ("gemini", "Gemini".to_string())
    } else if lower_label.contains("claude")
        || lower_label.contains("gpt")
        || lower_id.contains("claude")
        || lower_id.contains("gpt")
    {
        ("claude_gpt", "Claude + GPT".to_string())
    } else {
        ("other", base_model_label(label))
    }
}

/// モデル表示名から末尾の強度バリアント（例: "(High)", "(xHigh)", "(Medium)", "(Low)"）を取り除く
pub fn base_model_label(label: &str) -> String {
    let trimmed = label.trim();
    if let Some(open) = trimmed.rfind('(') {
        if trimmed.ends_with(')') {
            let inside = trimmed[open + 1..trimmed.len() - 1].trim().to_lowercase();
            let is_effort_variant = matches!(
                inside.as_str(),
                "xhigh"
                    | "high"
                    | "medium"
                    | "med"
                    | "low"
                    | "minimal"
                    | "max"
                    | "fast"
                    | "thinking"
                    | "standard"
            );
            if is_effort_variant {
                let base = trimmed[..open].trim();
                if !base.is_empty() {
                    return base.to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

fn extract_quota_window(obj: &Value) -> Option<(f64, Option<String>)> {
    let reset_at = obj
        .get("resetTime")
        .or_else(|| obj.get("reset_time"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // protobuf の仕様で 0.0 のとき remainingFraction が省略される場合があるため、resetTime があれば 0% とみなす
    let remaining_frac = match obj
        .get("remainingFraction")
        .or_else(|| obj.get("remaining_fraction"))
        .or_else(|| obj.get("fractionRemaining"))
        .and_then(|v| v.as_f64())
    {
        Some(f) => f,
        None if reset_at.is_some() => 0.0,
        None => return None,
    };

    let pct = (remaining_frac * 100.0).clamp(0.0, 100.0);
    Some(((pct * 10.0).round() / 10.0, reset_at))
}

fn extract_weekly_window(cfg: &Value, quota_info: &Value) -> Option<(f64, Option<String>)> {
    for candidate in [
        cfg.get("weeklyQuotaInfo"),
        quota_info.get("weeklyQuotaInfo"),
        cfg.get("weeklyQuota"),
        quota_info.get("weeklyQuota"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(win) = extract_quota_window(candidate) {
            return Some(win);
        }
    }

    let weekly_reset = quota_info
        .get("weeklyResetTime")
        .or_else(|| cfg.get("weeklyResetTime"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let weekly_frac = quota_info
        .get("weeklyRemainingFraction")
        .or_else(|| cfg.get("weeklyRemainingFraction"))
        .and_then(|v| v.as_f64());

    match (weekly_frac, weekly_reset) {
        (Some(f), r) => Some((((f * 100.0).clamp(0.0, 100.0) * 10.0).round() / 10.0, r)),
        (None, Some(r)) => Some((0.0, Some(r))),
        (None, None) => None,
    }
}

pub fn parse_antigravity_status(val: &Value) -> (Option<String>, Vec<QuotaMetric>) {
    let user_status = val.get("userStatus").unwrap_or(val);

    let plan_name = user_status
        .pointer("/planStatus/planInfo/planName")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let Some(configs) = user_status
        .pointer("/cascadeModelConfigData/clientModelConfigs")
        .and_then(|v| v.as_array())
    else {
        return (plan_name, Vec::new());
    };

    // Gemini 系は "Gemini"、Claude / GPT 系は "Claude + GPT" へ集約（5時間枠・週間枠を別々に保持）
    struct Group {
        id: String,
        label: String,
        priority: u8,
        short_pct: f64,
        short_reset: Option<String>,
        weekly: Option<(f64, Option<String>)>,
        models: Vec<String>,
    }

    let mut groups: HashMap<String, Group> = HashMap::new();

    for cfg in configs {
        let Some(quota_info) = cfg.get("quotaInfo") else {
            continue;
        };
        let Some((pct_rounded, reset_at)) = extract_quota_window(quota_info) else {
            continue;
        };
        let weekly = extract_weekly_window(cfg, quota_info);

        let raw_label = cfg
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Model");

        let model_id = cfg
            .get("modelId")
            .and_then(|v| v.as_str())
            .or_else(|| cfg.pointer("/modelOrAlias/model").and_then(|v| v.as_str()))
            .unwrap_or(raw_label);

        let (kind, pool_label) = pool_group_key(raw_label, model_id);
        let (group_id, priority) = match kind {
            "gemini" => ("gemini".to_string(), 0),
            "claude_gpt" => ("claude_gpt".to_string(), 1),
            _ => (pool_label.clone(), 2),
        };
        let short_name = base_model_label(raw_label);

        if let Some(group) = groups.get_mut(&group_id) {
            if pct_rounded < group.short_pct {
                group.short_pct = pct_rounded;
                if reset_at.is_some() {
                    group.short_reset = reset_at;
                }
            }
            if let Some((w_pct, w_reset)) = weekly {
                match &mut group.weekly {
                    Some((cur_pct, cur_reset)) => {
                        if w_pct < *cur_pct {
                            *cur_pct = w_pct;
                            if w_reset.is_some() {
                                *cur_reset = w_reset;
                            }
                        }
                    }
                    None => group.weekly = Some((w_pct, w_reset)),
                }
            }
            if !group.models.iter().any(|m| m == &short_name) {
                group.models.push(short_name);
            }
        } else {
            groups.insert(
                group_id.clone(),
                Group {
                    id: group_id,
                    label: pool_label,
                    priority,
                    short_pct: pct_rounded,
                    short_reset: reset_at,
                    weekly,
                    models: vec![short_name],
                },
            );
        }
    }

    let mut list: Vec<Group> = groups.into_values().collect();
    list.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.label.cmp(&b.label)));

    let mut metrics = Vec::new();
    for g in list {
        metrics.push(QuotaMetric {
            id: format!("{}_5h", g.id),
            label: format!("{} (5時間)", g.label),
            remaining_percent: g.short_pct,
            reset_at: g.short_reset,
            detail: None,
        });
        if let Some((w_pct, w_reset)) = g.weekly {
            metrics.push(QuotaMetric {
                id: format!("{}_weekly", g.id),
                label: format!("{} (週間)", g.label),
                remaining_percent: w_pct,
                reset_at: w_reset,
                detail: None,
            });
        }
    }

    (plan_name, metrics)
}

fn classify_pool_hint(hint: &str) -> Option<&'static str> {
    let lower = hint.to_lowercase();
    if lower.contains("gemini") || lower.contains("1p") || lower.contains("first_party") {
        Some("gemini")
    } else if lower.contains("claude")
        || lower.contains("gpt")
        || lower.contains("3p")
        || lower.contains("third_party")
        || lower.contains("thirdparty")
        || lower.contains("oss")
    {
        Some("claude_gpt")
    } else {
        None
    }
}

fn collect_weekly_recursive(
    val: &Value,
    context_hint: &str,
    out: &mut HashMap<String, (f64, Option<String>)>,
) {
    match val {
        Value::Array(arr) => {
            for item in arr {
                collect_weekly_recursive(item, context_hint, out);
            }
        }
        Value::Object(map) => {
            // このオブジェクト自身の文字列フィールドからコンテキスト（プール名・期間種別）を集める
            let mut local_hint = context_hint.to_string();
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    if !k.to_lowercase().contains("time") && s.len() < 120 {
                        local_hint.push(' ');
                        local_hint.push_str(k);
                        local_hint.push('=');
                        local_hint.push_str(s);
                    }
                }
            }

            let lower_hint = local_hint.to_lowercase();
            let is_weekly = lower_hint.contains("week")
                || lower_hint.contains("7d")
                || lower_hint.contains("168h");

            if is_weekly {
                if let Some(pool) = classify_pool_hint(&lower_hint) {
                    if let Some(win) = extract_quota_window(val) {
                        out.entry(pool.to_string()).or_insert(win);
                    }
                }
            }

            for (k, v) in map {
                if v.is_object() || v.is_array() {
                    let next_hint = format!("{local_hint} {k}");
                    collect_weekly_recursive(v, &next_hint, out);
                }
            }
        }
        _ => {}
    }
}

/// RetrieveUserQuotaSummary（`response` ラッパー対応）や userStatus.groups 等から週間枠を抽出する
pub fn extract_weekly_from_summary(val: &Value) -> HashMap<String, (f64, Option<String>)> {
    let root = val.get("response").unwrap_or(val);
    let mut out: HashMap<String, (f64, Option<String>)> = HashMap::new();
    collect_weekly_recursive(root, "", &mut out);
    out
}

fn summarize_keys(val: &Value) -> String {
    let root = val.get("response").unwrap_or(val);
    let mut parts = Vec::new();
    if let Some(obj) = root.as_object() {
        for (k, v) in obj {
            if let Some(sub) = v.as_object() {
                let sub_keys: Vec<&str> = sub.keys().map(|s| s.as_str()).take(6).collect();
                parts.push(format!("{k}{{{}}}", sub_keys.join(",")));
            } else if let Some(arr) = v.as_array() {
                if let Some(first_obj) = arr.first().and_then(|x| x.as_object()) {
                    let sub_keys: Vec<&str> =
                        first_obj.keys().map(|s| s.as_str()).take(6).collect();
                    parts.push(format!("{k}[{{{}}}]", sub_keys.join(",")));
                } else {
                    parts.push(format!("{k}[{}]", arr.len()));
                }
            } else {
                parts.push(k.clone());
            }
        }
    }
    parts.sort_unstable();
    parts.join(" ")
}

fn merge_weekly_metrics(
    metrics: &mut Vec<QuotaMetric>,
    weekly_map: &HashMap<String, (f64, Option<String>)>,
) {
    for (pool_id, label_prefix) in [("gemini", "Gemini"), ("claude_gpt", "Claude + GPT")] {
        let weekly_id = format!("{pool_id}_weekly");
        if metrics.iter().any(|m| m.id == weekly_id) {
            continue;
        }
        let Some((w_pct, w_reset)) = weekly_map.get(pool_id) else {
            continue;
        };
        let short_id = format!("{pool_id}_5h");
        let new_metric = QuotaMetric {
            id: weekly_id,
            label: format!("{label_prefix} (週間)"),
            remaining_percent: *w_pct,
            reset_at: w_reset.clone(),
            detail: None,
        };
        if let Some(pos) = metrics.iter().position(|m| m.id == short_id) {
            metrics.insert(pos + 1, new_metric);
        } else {
            metrics.push(new_metric);
        }
    }
}

pub async fn fetch(_shared_client: &Client) -> ProviderSnapshot {
    let now = Utc::now().to_rfc3339();

    let servers = match tokio::task::spawn_blocking(discover_local_servers).await {
        Ok(Ok(list)) => list,
        Ok(Err((status, msg))) => {
            return ProviderSnapshot {
                id: "antigravity".to_string(),
                name: "Antigravity".to_string(),
                subtitle: None,
                status,
                metrics: Vec::new(),
                error: Some(msg),
                updated_at: now,
            };
        }
        Err(e) => {
            return ProviderSnapshot {
                id: "antigravity".to_string(),
                name: "Antigravity".to_string(),
                subtitle: None,
                status: ProviderStatus::Error,
                metrics: Vec::new(),
                error: Some(format!("内部タスクエラー: {e}")),
                updated_at: now,
            };
        }
    };

    // ローカル Language Server は自己署名 HTTPS を使用するため、127.0.0.1 専用クライアントを構築
    let local_client = match Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return ProviderSnapshot {
                id: "antigravity".to_string(),
                name: "Antigravity".to_string(),
                subtitle: None,
                status: ProviderStatus::Error,
                metrics: Vec::new(),
                error: Some(format!("ローカルHTTPクライアント初期化失敗: {e}")),
                updated_at: now,
            };
        }
    };

    let body = json!({
        "metadata": {
            "ideName": "antigravity",
            "extensionName": "antigravity",
            "locale": "en"
        }
    });

    let mut last_err = "有効な GetUserStatus ポートが見つかりませんでした".to_string();

    for server in &servers {
        let csrf_tag = if server.csrf_token.is_some() {
            "csrf=ok"
        } else {
            "csrf=none"
        };
        for port in &server.ports {
            let mut https_err: Option<String> = None;
            for scheme in ["https", "http"] {
                let url = format!("{scheme}://127.0.0.1:{port}{GET_USER_STATUS_PATH}");
                let mut req = local_client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json")
                    .header("Connect-Protocol-Version", "1")
                    .json(&body);

                if let Some(token) = &server.csrf_token {
                    req = req.header("X-Codeium-Csrf-Token", token);
                }

                match req.send().await {
                    Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                        Ok(val) => {
                            let (subtitle, mut metrics) = parse_antigravity_status(&val);
                            if !metrics.is_empty() {
                                // まず GetUserStatus 内の groups 等から週間枠を補完
                                let mut weekly_map = extract_weekly_from_summary(&val);

                                // 週間枠がまだ無ければ同ポートで RetrieveUserQuotaSummary も試行
                                let has_weekly =
                                    metrics.iter().any(|m| m.id.ends_with("_weekly"))
                                        || !weekly_map.is_empty();
                                let mut summary_hint: Option<String> = None;
                                if !has_weekly {
                                    let sum_url = format!(
                                        "{scheme}://127.0.0.1:{port}{RETRIEVE_QUOTA_SUMMARY_PATH}"
                                    );
                                    let mut sum_req = local_client
                                        .post(&sum_url)
                                        .header("Content-Type", "application/json")
                                        .header("Accept", "application/json")
                                        .header("Connect-Protocol-Version", "1")
                                        .json(&body);
                                    if let Some(token) = &server.csrf_token {
                                        sum_req = sum_req.header("X-Codeium-Csrf-Token", token);
                                    }
                                    if let Ok(sum_resp) = sum_req.send().await {
                                        if sum_resp.status().is_success() {
                                            if let Ok(sum_val) = sum_resp.json::<Value>().await {
                                                weekly_map.extend(extract_weekly_from_summary(
                                                    &sum_val,
                                                ));
                                                if weekly_map.is_empty() {
                                                    summary_hint = Some(format!(
                                                        "summary keys: {}",
                                                        summarize_keys(&sum_val)
                                                    ));
                                                }
                                            }
                                        } else {
                                            summary_hint = Some(format!(
                                                "summary HTTP {} / status keys: {}",
                                                sum_resp.status().as_u16(),
                                                summarize_keys(&val)
                                            ));
                                        }
                                    }
                                }

                                merge_weekly_metrics(&mut metrics, &weekly_map);

                                if !metrics.iter().any(|m| m.id.ends_with("_weekly")) {
                                    if let (Some(hint), Some(first)) =
                                        (summary_hint, metrics.first_mut())
                                    {
                                        let cur = first.detail.clone().unwrap_or_default();
                                        first.detail = Some(if cur.is_empty() {
                                            hint
                                        } else {
                                            format!("{cur} | {hint}")
                                        });
                                    }
                                }

                                return ProviderSnapshot {
                                    id: "antigravity".to_string(),
                                    name: "Antigravity".to_string(),
                                    subtitle,
                                    status: ProviderStatus::Ok,
                                    metrics,
                                    error: None,
                                    updated_at: now,
                                };
                            }
                            last_err = format!(
                                "クォータ情報なし ({scheme}:{port} {csrf_tag})"
                            );
                        }
                        Err(e) => {
                            last_err = format!(
                                "レスポンス解析失敗 ({scheme}:{port} {csrf_tag}): {e}"
                            );
                        }
                    },
                    Ok(resp) => {
                        let code = resp.status().as_u16();
                        let text = resp.text().await.unwrap_or_default();
                        let snippet: String = text.trim().chars().take(100).collect();
                        let msg = if snippet.is_empty() {
                            format!("HTTP {code} ({scheme}:{port} {csrf_tag})")
                        } else {
                            format!("HTTP {code} ({scheme}:{port} {csrf_tag}): {snippet}")
                        };
                        if scheme == "https" {
                            https_err = Some(msg.clone());
                            last_err = msg;
                        } else if !(code == 400 && snippet.contains("HTTPS") && https_err.is_some())
                        {
                            last_err = msg;
                        }
                    }
                    Err(e) => {
                        let msg = format!("接続エラー ({scheme}:{port} {csrf_tag}): {e}");
                        if scheme == "https" {
                            https_err = Some(msg.clone());
                            last_err = msg;
                        } else if https_err.is_none() {
                            last_err = msg;
                        }
                    }
                }
            }
        }
    }

    ProviderSnapshot {
        id: "antigravity".to_string(),
        name: "Antigravity".to_string(),
        subtitle: None,
        status: ProviderStatus::Error,
        metrics: Vec::new(),
        error: Some(last_err),
        updated_at: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_daemon_discovery_json() {
        let payload = json!({
            "pid": 12345,
            "httpsPort": 54321,
            "httpPort": 54322,
            "csrfToken": "tok-abc-123"
        });
        let info = parse_daemon_json("ls_test.json", &payload).expect("should parse");
        assert_eq!(info.ports, vec![54321, 54322]);
        assert_eq!(info.csrf_token.as_deref(), Some("tok-abc-123"));
    }

    #[test]
    fn extracts_csrf_token_from_cmdline_formats() {
        assert_eq!(
            parse_csrf_token(r#"language_server_windows_x64.exe --csrf_token=abc-123 --port 42"#),
            Some("abc-123".to_string())
        );
        assert_eq!(
            parse_csrf_token(r#"language_server_windows_x64.exe --csrf_token "xyz-789" --port 42"#),
            Some("xyz-789".to_string())
        );
        assert_eq!(parse_csrf_token(r#"language_server_windows_x64.exe --port 42"#), None);
    }

    #[test]
    fn groups_into_gemini_and_claude_gpt_pools_with_weekly() {
        let payload = json!({
            "userStatus": {
                "planStatus": {
                    "planInfo": { "planName": "Pro" }
                },
                "cascadeModelConfigData": {
                    "clientModelConfigs": [
                        {
                            "label": "Gemini 4 Neon (High)",
                            "modelId": "gemini-4-neon-high",
                            "quotaInfo": {
                                "remainingFraction": 0.8,
                                "resetTime": "2026-11-29T05:00:00Z"
                            },
                            "weeklyQuotaInfo": {
                                "remainingFraction": 0.65,
                                "resetTime": "2026-12-04T00:00:00Z"
                            }
                        },
                        {
                            "label": "Gemini 3.1 Flash (Medium)",
                            "modelId": "gemini-3.1-flash",
                            "quotaInfo": {
                                "remainingFraction": 0.75,
                                "resetTime": "2026-11-29T05:00:00Z"
                            }
                        },
                        {
                            "label": "GPT-OSS 120B",
                            "modelId": "gpt-oss-120b",
                            "quotaInfo": {
                                "remainingFraction": 0.6,
                                "resetTime": "2026-11-29T06:00:00Z"
                            },
                            "weeklyQuotaInfo": {
                                "remainingFraction": 0.9,
                                "resetTime": "2026-12-04T00:00:00Z"
                            }
                        },
                        {
                            "label": "Claude Sonnet 4.6 (Thinking)",
                            "modelOrAlias": { "model": "MODEL_PLACEHOLDER_M35" },
                            "quotaInfo": {
                                "resetTime": "2026-11-29T06:00:00Z"
                            }
                        }
                    ]
                }
            }
        });
        let (plan, metrics) = parse_antigravity_status(&payload);
        assert_eq!(plan.as_deref(), Some("Pro"));
        assert_eq!(metrics.len(), 4);
        assert_eq!(metrics[0].id, "gemini_5h");
        assert_eq!(metrics[0].label, "Gemini (5時間)");
        assert_eq!(metrics[0].remaining_percent, 75.0);
        assert_eq!(metrics[1].id, "gemini_weekly");
        assert_eq!(metrics[1].label, "Gemini (週間)");
        assert_eq!(metrics[1].remaining_percent, 65.0);
        assert_eq!(metrics[2].id, "claude_gpt_5h");
        assert_eq!(metrics[2].label, "Claude + GPT (5時間)");
        assert_eq!(metrics[2].remaining_percent, 0.0);
        assert_eq!(metrics[3].id, "claude_gpt_weekly");
        assert_eq!(metrics[3].label, "Claude + GPT (週間)");
        assert_eq!(metrics[3].remaining_percent, 90.0);
    }
}
