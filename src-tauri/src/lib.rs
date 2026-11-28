mod models;
mod providers;
mod state;

use models::{ProviderSnapshot, WidgetSettings};
use reqwest::Client;
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, State, WebviewWindow, WindowEvent,
};

struct AppState {
    client: Client,
    settings: Mutex<WidgetSettings>,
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

#[cfg(windows)]
fn allow_foreground_for_running_instance() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

#[cfg(not(windows))]
fn allow_foreground_for_running_instance() {}

#[tauri::command]
async fn fetch_quotas(app_state: State<'_, AppState>) -> Result<Vec<ProviderSnapshot>, String> {
    Ok(providers::fetch_all(&app_state.client).await)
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

    tauri::Builder::default()
        // 実行ファイルが再度開かれたら、既存のウィジェットを再表示して前面へ出す
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .manage(AppState {
            client,
            settings: Mutex::new(initial_settings.clone()),
        })
        .invoke_handler(tauri::generate_handler![
            fetch_quotas,
            get_settings,
            set_always_on_top,
            set_opacity,
            hide_to_tray,
            resize_and_clamp,
            clamp_window,
        ])
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_always_on_top(initial_settings.always_on_top);
                if let (Some(x), Some(y)) = (initial_settings.x, initial_settings.y) {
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
                            if let Some(st) = app_handle.try_state::<AppState>() {
                                if let Ok(mut guard) = st.settings.lock() {
                                    if guard.x != Some(final_x) || guard.y != Some(final_y) {
                                        guard.x = Some(final_x);
                                        guard.y = Some(final_y);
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
    fn anchors_bottom_when_resizing_in_lower_half_of_screen() {
        // 画面下端（タスクバー上 y=772, h=260, bottom=1032）に配置
        // スライダー展開で h=300 (+40) → y=732（下端 1032 を維持）
        let expanded_y = anchored_resize_y(772, 260, 300, 0, 1032);
        assert_eq!(expanded_y, 732);
        // スライダー格納で h=260 (-40) → y=772（元の位置にピッタリ戻る）
        let collapsed_y = anchored_resize_y(expanded_y, 300, 260, 0, 1032);
        assert_eq!(collapsed_y, 772);
        // 画面上端（y=20, h=260）では上端固定のまま
        assert_eq!(anchored_resize_y(20, 260, 300, 0, 1032), 20);
    }

    #[test]
    fn clamps_window_inside_work_area_above_taskbar() {
        // 1920x1080 画面、タスクバー高さ 48px → 作業領域 1920x1032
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
