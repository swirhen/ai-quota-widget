use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    Ok,
    Error,
    Unconfigured,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaMetric {
    pub id: String,
    pub label: String,
    pub remaining_percent: f64,
    pub reset_at: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSnapshot {
    pub id: String,
    pub name: String,
    pub subtitle: Option<String>,
    pub status: ProviderStatus,
    pub metrics: Vec<QuotaMetric>,
    pub error: Option<String>,
    pub updated_at: String,
}

fn default_opacity() -> f64 {
    0.78
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSettings {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub always_on_top: bool,
    pub refresh_interval_sec: u64,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
}

impl Default for WidgetSettings {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            always_on_top: true,
            refresh_interval_sec: 300,
            opacity: default_opacity(),
        }
    }
}
