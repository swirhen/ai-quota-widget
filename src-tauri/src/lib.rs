mod models;
mod providers;
mod state;

use models::{EnabledProviders, ProviderSnapshot, WidgetSettings};
use reqwest::Client;
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

const GEMINI_USAGE_URL: &str = "https://gemini.google.com/usage";
const GEMINI_WINDOW_LABEL: &str = "gemini-web";
const GEMINI_TITLE_PREFIX: &str = "__AIQUOTA_GEMINI__:";
const GEMINI_LOGIN_TITLE: &str = "__AIQUOTA_GEMINI_LOGIN__";

const GEMINI_EXTRACT_SCRIPT: &str = r#"
(function () {
  if (window.__aiQuotaGeminiHooked) return;
  window.__aiQuotaGeminiHooked = true;
  let sent = false;
  const scan = () => {
    try {
      if (sent) return;
      if (location.hostname === "accounts.google.com") {
        sent = true;
        document.title = "__AIQUOTA_GEMINI_LOGIN__";
        return;
      }
      if (location.hostname !== "gemini.google.com" || !location.pathname.startsWith("/usage")) {
        return;
      }
      const text = (document.body && document.body.innerText) || "";
      const hasSection =
        text.includes("現在の使用量") ||
        text.includes("1 週間の上限") ||
        text.includes("1週間の上限") ||
        text.includes("Current usage") ||
        text.includes("Weekly limit");
      if (hasSection && text.includes("%")) {
        sent = true;
        document.title = "__AIQUOTA_GEMINI__:" + text;
      }
    } catch (_) {}
  };
  window.setInterval(scan, 800);
  window.addEventListener("load", scan);
})();
"#;

struct AppState {
    client: Client,
    settings: Mutex<WidgetSettings>,
    gemini_web_cache: Mutex<ProviderSnapshot>,
}

/// ウィンドウ座標を作業領域（タスクバーを除いた範囲）内に収める
pub fn clamp_to_rect(
    x: i32,
    y: i32,
    win_w: i32,
    win_h: i32,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
) -> (i32, i32) {
    let max_x = (area_x + area_w - win_w).max(area_x);
    let max_y = (area_y + area_h - win_h).max(area_y);
    (x.clamp(area_x, max_x), y.clamp(area_y, max_y))
}

fn clamp_window_to_work_area(window: &WebviewWindow) -> Option<(i32, i32)> {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    let pos = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let (cx, cy) = clamp_to_rect(
        pos.x,
        pos.y,
        size.width as i32,
        size.height as i32,
        area.position.x,
        area.position.y,
        area.size.width as i32,
        area.size.height as i32,
    );
    if cx != pos.x || cy != pos.y {
        let _ = window.set_position(PhysicalPosition::new(cx, cy));
    }
    Some((cx, cy))
}

/// 起動時に保存済み位置から初期 Y 座標を算出する。
/// 画面下半分で保存された `bottom` がある場合は、現在のウィンドウ高さから逆算して下端を一致させる。
pub fn restore_initial_y(saved_y: Option<i32>, saved_bottom: Option<i32>, cur_h: i32) -> Option<i32> {
    if let Some(bottom) = saved_bottom {
        Some(bottom - cur_h)
    } else {
        saved_y
    }
}

fn compute_saved_bottom(window: &WebviewWindow, y: i32) -> Option<i32> {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    let size = window.outer_size().ok()?;
    let h = size.height as i32;
    let win_center_y = y + h / 2;
    let area_center_y = area.position.y + (area.size.height as i32) / 2;
    if win_center_y >= area_center_y {
        Some(y + h)
    } else {
        None
    }
}

/// リサイズ時の新しい Y 座標を計算する。
/// ウィンドウが作業領域の下半分にある場合は下端を固定し、上半分にある場合は上端を固定する。
pub fn anchored_resize_y(
    cur_y: i32,
    old_h: i32,
    new_h: i32,
    area_y: i32,
    area_h: i32,
) -> i32 {
    let win_center_y = cur_y + old_h / 2;
    let area_center_y = area_y + area_h / 2;
    let raw_y = if win_center_y >= area_center_y {
        cur_y + (old_h - new_h)
    } else {
        cur_y
    };
    let max_y = (area_y + area_h - new_h).max(area_y);
    raw_y.clamp(area_y, max_y)
}

#[cfg(windows)]
fn allow_foreground_for_running_instance() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

#[cfg(not(windows))]
fn allow_foreground_for_running_instance() {}

fn spawn_gemini_webview(app: &AppHandle, visible: bool) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(GEMINI_WINDOW_LABEL) {
        if visible {
            let _ = existing.show();
            let _ = existing.set_focus();
            return Ok(());
        } else {
            // すでに取得中なら二重起動しない
            return Ok(());
        }
    }

    let url = tauri::Url::parse(GEMINI_USAGE_URL)
        .map_err(|e| format!("Gemini URL パース失敗: {e}"))?;

    let app_handle = app.clone();
    let builder = WebviewWindowBuilder::new(app, GEMINI_WINDOW_LABEL, WebviewUrl::External(url))
        .title("Gemini ログイン")
        .inner_size(960.0, 720.0)
        .visible(visible)
        .skip_taskbar(!visible)
        .initialization_script(GEMINI_EXTRACT_SCRIPT)
        .on_document_title_changed(move |win, title| {
            if let Some(body) = title.strip_prefix(GEMINI_TITLE_PREFIX) {
                if let Some(snap) = providers::gemini_web::parse_gemini_web_text(body) {
                    if let Some(st) = app_handle.try_state::<AppState>() {
                        if let Ok(mut cache) = st.gemini_web_cache.lock() {
                            *cache = snap.clone();
                        }
                        if let Ok(mut guard) = st.settings.lock() {
                            if !guard.gemini_web_enabled {
                                guard.gemini_web_enabled = true;
                                let _ = state::save_settings(&guard);
                            }
                        }
                    }
                    let _ = app_handle.emit("gemini-updated", &snap);
                    let _ = win.close();
                }
            } else if title == GEMINI_LOGIN_TITLE && !visible {
                let snap = providers::gemini_web::session_expired_snapshot();
                if let Some(st) = app_handle.try_state::<AppState>() {
                    if let Ok(mut cache) = st.gemini_web_cache.lock() {
                        *cache = snap.clone();
                    }
                }
                let _ = app_handle.emit("gemini-updated", &snap);
                let _ = win.close();
            }
        });

    builder
        .build()
        .map_err(|e| format!("Gemini ウィンドウ起動失敗: {e}"))?;

    // バックグラウンド取得時はタイムアウトで必ず閉じる
    if !visible {
        let app_timeout = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(25)).await;
            if let Some(w) = app_timeout.get_webview_window(GEMINI_WINDOW_LABEL) {
                let _ = w.close();
            }
        });
    }

    Ok(())
}

#[tauri::command]
async fn fetch_quotas(
    app: AppHandle,
    app_state: State<'_, AppState>,
) -> Result<Vec<ProviderSnapshot>, String> {
    let (gemini_logged_in, enabled) = app_state
        .settings
        .lock()
        .map(|s| (s.gemini_web_enabled, s.enabled_providers.clone()))
        .unwrap_or_else(|_| (false, EnabledProviders::default()));

    if enabled.gemini_web && gemini_logged_in {
        let _ = spawn_gemini_webview(&app, false);
    }

    let gemini_snap = app_state
        .gemini_web_cache
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|_| providers::gemini_web::unconfigured_snapshot());

    Ok(providers::fetch_all(&app_state.client, &enabled, gemini_snap).await)
}

#[tauri::command]
fn set_enabled_providers(
    app_state: State<'_, AppState>,
    enabled: EnabledProviders,
) -> Result<(), String> {
    let mut guard = app_state
        .settings
        .lock()
        .map_err(|_| "設定ロック取得失敗".to_string())?;
    guard.enabled_providers = enabled;
    state::save_settings(&guard)
}

#[tauri::command]
async fn open_gemini_login(app: AppHandle) -> Result<(), String> {
    spawn_gemini_webview(&app, true)
}

#[tauri::command]
fn get_settings(app_state: State<'_, AppState>) -> WidgetSettings {
    app_state
        .settings
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

#[tauri::command]
fn set_always_on_top(
    app: AppHandle,
    app_state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window
            .set_always_on_top(enabled)
            .map_err(|e| format!("最前面設定失敗: {e}"))?;
    }
    let mut guard = app_state
        .settings
        .lock()
        .map_err(|_| "設定ロック取得失敗".to_string())?;
    guard.always_on_top = enabled;
    state::save_settings(&guard)
}

#[tauri::command]
fn set_opacity(app_state: State<'_, AppState>, opacity: f64) -> Result<(), String> {
    let clamped = opacity.clamp(0.25, 1.0);
    let mut guard = app_state
        .settings
        .lock()
        .map_err(|_| "設定ロック取得失敗".to_string())?;
    guard.opacity = (clamped * 100.0).round() / 100.0;
    state::save_settings(&guard)
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window.hide().map_err(|e| format!("非表示失敗: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
fn resize_and_clamp(app: AppHandle, width: f64, height: f64) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let old_pos = window.outer_position().ok();
    let old_size = window.outer_size().ok();
    let scale = window.scale_factor().unwrap_or(1.0);
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());

    let new_phys_w = (width * scale).round() as i32;
    let new_phys_h = (height * scale).round() as i32;

    if let (Some(pos), Some(old_sz), Some(mon)) = (old_pos, old_size, monitor) {
        let area = mon.work_area();
        let target_y = anchored_resize_y(
            pos.y,
            old_sz.height as i32,
            new_phys_h,
            area.position.y,
            area.size.height as i32,
        );
        let (target_x, _) = clamp_to_rect(
            pos.x,
            target_y,
            new_phys_w,
            new_phys_h,
            area.position.x,
            area.position.y,
            area.size.width as i32,
            area.size.height as i32,
        );
        let _ = window.set_size(LogicalSize::new(width, height));
        if target_x != pos.x || target_y != pos.y {
            let _ = window.set_position(PhysicalPosition::new(target_x, target_y));
        }
    } else {
        let _ = window.set_size(LogicalSize::new(width, height));
        let _ = clamp_window_to_work_area(&window);
    }
}

#[tauri::command]
fn clamp_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = clamp_window_to_work_area(&window);
    }
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = clamp_window_to_work_area(&window);
        let _ = window.set_focus();
    }
}

fn toggle_window_visibility(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            show_window(app);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    allow_foreground_for_running_instance();

    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("HTTPクライアント初期化失敗");
    let initial_settings = state::load_settings();
    let initial_gemini_cache = if initial_settings.gemini_web_enabled {
        providers::gemini_web::loading_snapshot()
    } else {
        providers::gemini_web::unconfigured_snapshot()
    };

    tauri::Builder::default()
        // 実行ファイルが再度開かれたら、既存のウィジェットを再表示して前面へ出す
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .manage(AppState {
            client,
            settings: Mutex::new(initial_settings.clone()),
            gemini_web_cache: Mutex::new(initial_gemini_cache),
        })
        .invoke_handler(tauri::generate_handler![
            fetch_quotas,
            open_gemini_login,
            get_settings,
            set_always_on_top,
            set_opacity,
            set_enabled_providers,
            hide_to_tray,
            resize_and_clamp,
            clamp_window,
        ])
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_always_on_top(initial_settings.always_on_top);
                let cur_h = window.outer_size().map(|s| s.height as i32).unwrap_or(0);
                let target_y = restore_initial_y(
                    initial_settings.y,
                    initial_settings.bottom,
                    cur_h,
                );
                if let (Some(x), Some(y)) = (initial_settings.x, target_y) {
                    let _ = window.set_position(PhysicalPosition::new(x, y));
                }
                let _ = clamp_window_to_work_area(&window);

                let app_handle = app.handle().clone();
                window.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = w.hide();
                        }
                    }
                    WindowEvent::Moved(pos) => {
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let (final_x, final_y) =
                                clamp_window_to_work_area(&w).unwrap_or((pos.x, pos.y));
                            let bottom = compute_saved_bottom(&w, final_y);
                            if let Some(st) = app_handle.try_state::<AppState>() {
                                if let Ok(mut guard) = st.settings.lock() {
                                    if guard.x != Some(final_x)
                                        || guard.y != Some(final_y)
                                        || guard.bottom != bottom
                                    {
                                        guard.x = Some(final_x);
                                        guard.y = Some(final_y);
                                        guard.bottom = bottom;
                                        let _ = state::save_settings(&guard);
                                    }
                                }
                            }
                        }
                    }
                    WindowEvent::Resized(_) => {
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = clamp_window_to_work_area(&w);
                        }
                    }
                    _ => {}
                });
            }

            let toggle_item =
                MenuItem::with_id(app, "toggle", "表示 / 非表示", true, None::<&str>)?;
            let pin_item = CheckMenuItem::with_id(
                app,
                "pin",
                "常に最前面",
                true,
                initial_settings.always_on_top,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "終了", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle_item, &pin_item, &quit_item])?;

            let pin_item_clone = pin_item.clone();
            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("AI Quota Widget")
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_window_visibility(tray.app_handle());
                    }
                })
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "toggle" => toggle_window_visibility(app),
                    "pin" => {
                        if let Ok(checked) = pin_item_clone.is_checked() {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.set_always_on_top(checked);
                            }
                            if let Some(st) = app.try_state::<AppState>() {
                                if let Ok(mut guard) = st.settings.lock() {
                                    guard.always_on_top = checked;
                                    let _ = state::save_settings(&guard);
                                }
                            }
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            tray_builder.build(app)?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Tauriアプリの起動に失敗しました");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_bottom_anchored_position_across_startup_resize() {
        // 3440x1440 (175% DPI, 作業領域下端 1368) に高さ 595 で配置して終了 → bottom=1368 を記憶
        // 次回起動時は初期高さ 455 で y=913 に配置され、データ読込後のリサイズ (455 -> 595) で y=773 (bottom=1368) に戻る
        let start_y = restore_initial_y(Some(773), Some(1368), 455).unwrap();
        assert_eq!(start_y, 913);
        let after_resize_y = anchored_resize_y(start_y, 455, 595, 0, 1368);
        assert_eq!(after_resize_y, 773);
        assert_eq!(after_resize_y + 595, 1368);
    }

    #[test]
    fn anchors_bottom_when_resizing_in_lower_half_of_screen() {
        let expanded_y = anchored_resize_y(772, 260, 300, 0, 1032);
        assert_eq!(expanded_y, 732);
        let collapsed_y = anchored_resize_y(expanded_y, 300, 260, 0, 1032);
        assert_eq!(collapsed_y, 772);
        assert_eq!(anchored_resize_y(20, 260, 300, 0, 1032), 20);
    }

    #[test]
    fn clamps_window_inside_work_area_above_taskbar() {
        assert_eq!(clamp_to_rect(-20, -10, 296, 260, 0, 0, 1920, 1032), (0, 0));
        assert_eq!(
            clamp_to_rect(1800, 900, 296, 260, 0, 0, 1920, 1032),
            (1624, 772)
        );
        assert_eq!(
            clamp_to_rect(500, 300, 296, 260, 0, 0, 1920, 1032),
            (500, 300)
        );
    }
}
