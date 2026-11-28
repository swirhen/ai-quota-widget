use crate::models::{ProviderSnapshot, ProviderStatus, QuotaMetric};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};

fn parse_first_percent(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%' {
            let mut start = i;
            while start > 0 {
                let c = bytes[start - 1];
                if c.is_ascii_digit() || c == b'.' {
                    start -= 1;
                } else {
                    break;
                }
            }
            if start < i {
                if let Ok(val) = text[start..i].parse::<f64>() {
                    return Some(val.clamp(0.0, 100.0));
                }
            }
        }
    }
    None
}

fn parse_hm(text: &str) -> Option<(u32, u32)> {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let mut s = i;
            while s > 0 && bytes[s - 1].is_ascii_digit() {
                s -= 1;
            }
            let mut e = i + 1;
            while e < bytes.len() && bytes[e].is_ascii_digit() {
                e += 1;
            }
            if s < i && e > i + 1 {
                let h: u32 = text[s..i].parse().ok()?;
                let m: u32 = text[i + 1..e].parse().ok()?;
                if h < 24 && m < 60 {
                    return Some((h, m));
                }
            }
        }
    }
    None
}

fn parse_jp_month_day(text: &str) -> Option<(u32, u32)> {
    let month_pos = text.find('月')?;
    let mut ms = month_pos;
    let bytes = text.as_bytes();
    while ms > 0 && bytes[ms - 1].is_ascii_digit() {
        ms -= 1;
    }
    let after_month = &text[month_pos + '月'.len_utf8()..];
    let day_pos = after_month.find('日')?;
    let day_str = after_month[..day_pos].trim();
    let month: u32 = text[ms..month_pos].parse().ok()?;
    let day: u32 = day_str.parse().ok()?;
    if (1..=12).contains(&month) && (1..=31).contains(&day) {
        Some((month, day))
    } else {
        None
    }
}

fn resolve_local_time_iso(
    now_local: DateTime<Local>,
    month_day: Option<(u32, u32)>,
    hm: (u32, u32),
) -> Option<String> {
    let time = NaiveTime::from_hms_opt(hm.0, hm.1, 0)?;
    let date = if let Some((m, d)) = month_day {
        let mut year = now_local.year();
        let mut candidate = NaiveDate::from_ymd_opt(year, m, d)?;
        if candidate < now_local.date_naive() - Duration::days(1) {
            year += 1;
            candidate = NaiveDate::from_ymd_opt(year, m, d)?;
        }
        candidate
    } else {
        let today = now_local.date_naive();
        if time <= now_local.time() {
            today + Duration::days(1)
        } else {
            today
        }
    };
    let naive_dt = date.and_time(time);
    let local_dt = Local
        .from_local_datetime(&naive_dt)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive_dt).latest())?;
    Some(local_dt.with_timezone(&Utc).to_rfc3339())
}

/// `https://gemini.google.com/usage` のページ本文テキストからクォータ情報を抽出する
pub fn parse_gemini_web_text_at(text: &str, now_local: DateTime<Local>) -> Option<ProviderSnapshot> {
    let subtitle = text
        .lines()
        .map(|l| l.trim())
        .find(|l| matches!(*l, "PRO" | "ULTRA" | "AI Pro" | "AI Ultra" | "Pro" | "Ultra"))
        .map(|s| s.to_string());

    // 「現在の使用量」セクションと「1 週間の上限」セクションを切り分ける
    let weekly_marker_pos = text
        .find("1 週間の上限")
        .or_else(|| text.find("1週間の上限"))
        .or_else(|| text.find("Weekly limit"));

    let current_marker_pos = text
        .find("現在の使用量")
        .or_else(|| text.find("Current usage"));

    let mut metrics = Vec::new();

    if let Some(cur_start) = current_marker_pos {
        let cur_end = weekly_marker_pos
            .filter(|&w| w > cur_start)
            .unwrap_or(text.len());
        let cur_section = &text[cur_start..cur_end];
        if let Some(used_pct) = parse_first_percent(cur_section) {
            let remaining = ((100.0 - used_pct).clamp(0.0, 100.0) * 10.0).round() / 10.0;
            let reset_at = parse_hm(cur_section)
                .and_then(|hm| resolve_local_time_iso(now_local, parse_jp_month_day(cur_section), hm));
            metrics.push(QuotaMetric {
                id: "gemini_web_current".to_string(),
                label: "現在の使用量".to_string(),
                remaining_percent: remaining,
                reset_at,
                detail: Some(format!("使用率 {:.0}%", used_pct)),
            });
        }
    }

    if let Some(week_start) = weekly_marker_pos {
        let week_section = &text[week_start..];
        if let Some(used_pct) = parse_first_percent(week_section) {
            let remaining = ((100.0 - used_pct).clamp(0.0, 100.0) * 10.0).round() / 10.0;
            let reset_at = parse_hm(week_section).and_then(|hm| {
                resolve_local_time_iso(now_local, parse_jp_month_day(week_section), hm)
            });
            metrics.push(QuotaMetric {
                id: "gemini_web_weekly".to_string(),
                label: "週間枠".to_string(),
                remaining_percent: remaining,
                reset_at,
                detail: Some(format!("使用率 {:.0}%", used_pct)),
            });
        }
    }

    if metrics.is_empty() {
        return None;
    }

    Some(ProviderSnapshot {
        id: "gemini_web".to_string(),
        name: "Gemini".to_string(),
        subtitle,
        status: ProviderStatus::Ok,
        metrics,
        error: None,
        updated_at: Utc::now().to_rfc3339(),
    })
}

pub fn parse_gemini_web_text(text: &str) -> Option<ProviderSnapshot> {
    parse_gemini_web_text_at(text, Local::now())
}

pub fn unconfigured_snapshot() -> ProviderSnapshot {
    ProviderSnapshot {
        id: "gemini_web".to_string(),
        name: "Gemini".to_string(),
        subtitle: None,
        status: ProviderStatus::Unconfigured,
        metrics: Vec::new(),
        error: Some("クリックして Google ログインすると取得できます".to_string()),
        updated_at: Utc::now().to_rfc3339(),
    }
}

pub fn loading_snapshot() -> ProviderSnapshot {
    ProviderSnapshot {
        id: "gemini_web".to_string(),
        name: "Gemini".to_string(),
        subtitle: None,
        status: ProviderStatus::Unconfigured,
        metrics: Vec::new(),
        error: Some("Gemini 使用量を取得中…".to_string()),
        updated_at: Utc::now().to_rfc3339(),
    }
}

pub fn session_expired_snapshot() -> ProviderSnapshot {
    ProviderSnapshot {
        id: "gemini_web".to_string(),
        name: "Gemini".to_string(),
        subtitle: None,
        status: ProviderStatus::Error,
        metrics: Vec::new(),
        error: Some("ログインが必要です（クリックして Google ログイン）".to_string()),
        updated_at: Utc::now().to_rfc3339(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_japanese_gemini_usage_page_text() {
        let sample = r#"使用量上限
PRO
Gemini を使用できる時間は、プランの上限によって決まります。高度なモデルや機能を使用すると、さらに使用量が多くなる可能性があります。詳細
更新: たった今
現在の使用量
0% 使用中
2:50にリセット
1 週間の上限12月2日の14:50にリセットされます4% 使用中"#;

        let now = Local
            .with_ymd_and_hms(2026, 11, 29, 2, 0, 0)
            .single()
            .unwrap();
        let snap = parse_gemini_web_text_at(sample, now).expect("should parse");
        assert_eq!(snap.subtitle.as_deref(), Some("PRO"));
        assert_eq!(snap.metrics.len(), 2);
        assert_eq!(snap.metrics[0].label, "現在の使用量");
        assert_eq!(snap.metrics[0].remaining_percent, 100.0);
        assert!(snap.metrics[0].reset_at.is_some());
        assert_eq!(snap.metrics[1].label, "週間枠");
        assert_eq!(snap.metrics[1].remaining_percent, 96.0);
        assert!(snap.metrics[1].reset_at.is_some());
    }
}
