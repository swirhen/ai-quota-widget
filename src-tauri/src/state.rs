use crate::models::WidgetSettings;
use std::fs;
use std::path::PathBuf;

fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("ai-quota-widget").join("settings.json"))
}

pub fn load_settings() -> WidgetSettings {
    let Some(path) = settings_path() else {
        return WidgetSettings::default();
    };
    let Ok(content) = fs::read_to_string(&path) else {
        return WidgetSettings::default();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn save_settings(settings: &WidgetSettings) -> Result<(), String> {
    let Some(path) = settings_path() else {
        return Err("設定ディレクトリを特定できません".to_string());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("設定ディレクトリ作成失敗: {e}"))?;
    }
    let body = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("設定のシリアライズ失敗: {e}"))?;
    fs::write(&path, body).map_err(|e| format!("設定ファイル書き込み失敗: {e}"))
}
