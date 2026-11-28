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

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnabledProviders {
    #[serde(default = "default_true")]
    pub claude: bool,
    #[serde(default = "default_true")]
    pub antigravity: bool,
    #[serde(default = "default_true")]
    pub gemini_web: bool,
    #[serde(default)]
    pub codex: bool,
}

impl Default for EnabledProviders {
    fn default() -> Self {
        Self {
            claude: true,
            antigravity: true,
            gemini_web: true,
            codex: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSettings {
    pub x: Option<i32>,
    pub y: Option<i32>,
    #[serde(default)]
    pub bottom: Option<i32>,
    pub always_on_top: bool,
    pub refresh_interval_sec: u64,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default)]
    pub gemini_web_enabled: bool,
    #[serde(default)]
    pub enabled_providers: EnabledProviders,
}

impl Default for WidgetSettings {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            bottom: None,
            always_on_top: true,
            refresh_interval_sec: 300,
            opacity: default_opacity(),
            gemini_web_enabled: false,
            enabled_providers: EnabledProviders::default(),
        }
    }
}
