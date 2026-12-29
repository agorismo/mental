//! App nativo do Mental (Tauri 2) para Windows, Linux e Android.
//!
//! A interface é a mesma do navegador (o bundle WASM em `crates/web/dist`).
//! Aqui ficam só os recursos que o navegador não dá: bandeja, atalhos globais
//! (apertar para falar mesmo com a janela atrás), notificações do sistema,
//! instância única e iniciar junto com o sistema.

use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager};

#[cfg(desktop)]
use std::str::FromStr;
#[cfg(desktop)]
use tauri::State;
#[cfg(desktop)]
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
#[cfg(desktop)]
use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
#[cfg(desktop)]
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut, ShortcutState};

/// Atalhos globais ativos no momento (escolhidos pelo usuário nas configurações).
#[derive(Default)]
struct Hotkeys {
    ptt: Option<String>,
    mute: Option<String>,
}

type HotkeysState = Mutex<Hotkeys>;

// ───────────────────────── Comandos chamados pela interface ─────────────────────────

#[tauri::command]
fn notify(app: AppHandle, title: String, body: String) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app.notification().builder().title(title).body(body).show();
}

#[tauri::command]
async fn request_notifications(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_notification::NotificationExt;
    // No desktop a permissão costuma já estar concedida; no Android abre o pedido.
    match app.notification().permission_state() {
        Ok(tauri_plugin_notification::PermissionState::Granted) => Ok(true),
        _ => app
            .notification()
            .request_permission()
            .map(|s| s == tauri_plugin_notification::PermissionState::Granted)
            .map_err(|e| e.to_string()),
    }
}

#[tauri::command]
fn set_badge(app: AppHandle, count: u32) {
    if let Some(win) = app.get_webview_window("main") {
        // Em alguns sistemas (Windows) o valor pode ser ignorado; tudo bem.
        let _ = win.set_badge_count(if count == 0 { None } else { Some(count as i64) });
    }
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Reconfigura os atalhos globais de apertar-para-falar e silenciar.
#[cfg(desktop)]
#[tauri::command]
fn set_shortcuts(app: AppHandle, ptt: String, mute: String, state: State<HotkeysState>) -> Result<(), String> {
    let gs = app.global_shortcut();
    let mut hk = state.lock().unwrap();
    // solta os anteriores
    for code in [hk.ptt.take(), hk.mute.take()].into_iter().flatten() {
        if let Some(sc) = parse_shortcut(&code) {
            let _ = gs.unregister(sc);
        }
    }
    hk.ptt = register(gs, &ptt);
    hk.mute = register(gs, &mute);
    Ok(())
}

#[cfg(not(desktop))]
#[tauri::command]
fn set_shortcuts(_ptt: String, _mute: String) -> Result<(), String> {
    Ok(())
}

#[cfg(desktop)]
fn register(gs: &tauri_plugin_global_shortcut::GlobalShortcut<tauri::Wry>, code: &str) -> Option<String> {
    let sc = parse_shortcut(code)?;
    match gs.register(sc) {
        Ok(()) => Some(code.to_owned()),
        Err(e) => {
            // Teclas modificadoras sozinhas (ex.: ControlRight) não dão para
            // registrar no sistema em todas as plataformas — segue sem elas.
            log::warn!("atalho global '{code}' não registrado: {e}");
            None
        }
    }
}

/// Converte um `KeyboardEvent.code` (ex.: "ControlRight", "KeyM", "F8") num atalho.
#[cfg(desktop)]
fn parse_shortcut(code: &str) -> Option<Shortcut> {
    if code.trim().is_empty() {
        return None;
    }
    Code::from_str(code).ok().map(|c| Shortcut::new(None, c))
}

// ───────────────────── Captura de tela nativa ─────────────────────
//
// No desktop o próprio WebView faz `getDisplayMedia`, então estes comandos
// nunca são chamados.
//
// TODO(Android): captura de tela nativa via MediaProjection + WebRTC nativo.
// Enquanto isso, no Android a tela não é transmitida (voz, vídeo e conversa
// funcionam normalmente pelo WebView).

#[tauri::command]
async fn screen_start(_height: u32, _fps: u32, _ice: String) -> Result<serde_json::Value, String> {
    Err("transmissão de tela ainda não disponível neste aparelho".into())
}

#[tauri::command]
async fn screen_answer(_sdp: String) -> Result<(), String> {
    Err("transmissão de tela ainda não disponível neste aparelho".into())
}

#[tauri::command]
async fn screen_stop() -> Result<(), String> {
    Ok(())
}

// ───────────────────────── Bandeja do sistema (desktop) ─────────────────────────

#[cfg(desktop)]
fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let mute = MenuItem::with_id(app, "mute", "Silenciar microfone", true, None::<&str>)?;
    let deafen = MenuItem::with_id(app, "deafen", "Ensurdecer", true, None::<&str>)?;
    let hangup = MenuItem::with_id(app, "hangup", "Sair da chamada", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "Abrir o Mental", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Sair", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&mute, &deafen, &hangup, &sep, &show, &quit])?;

    TrayIconBuilder::with_id("mental")
        .icon(app.default_window_icon().cloned().unwrap())
        .tooltip("Mental")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "mute" => {
                let _ = app.emit("toggle-mute", ());
            }
            "deafen" => {
                let _ = app.emit("toggle-deafen", ());
            }
            "hangup" => {
                let _ = app.emit("hang-up", ());
            }
            "show" => reveal(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, .. } = event {
                reveal(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Traz a janela de volta ao foco (do tray ou de uma segunda abertura do app).
#[cfg(desktop)]
fn reveal(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

// ───────────────────────── Ponto de entrada ─────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    // Instância única precisa ser o primeiro plugin registrado.
    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            reveal(app);
        }));
    }

    builder = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init());

    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                None,
            ))
            .plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(|app, shortcut, event| {
                        let state = app.state::<HotkeysState>();
                        let hk = state.lock().unwrap();
                        let is = |opt: &Option<String>| {
                            opt.as_deref().and_then(parse_shortcut).as_ref() == Some(shortcut)
                        };
                        if is(&hk.ptt) {
                            let _ = app.emit("ptt", event.state() == ShortcutState::Pressed);
                        } else if is(&hk.mute) && event.state() == ShortcutState::Pressed {
                            let _ = app.emit("toggle-mute", ());
                        }
                    })
                    .build(),
            );
    }

    builder
        .manage(HotkeysState::default())
        .invoke_handler(tauri::generate_handler![
            notify,
            request_notifications,
            set_badge,
            open_url,
            set_shortcuts,
            screen_start,
            screen_answer,
            screen_stop,
        ])
        .setup(|app| {
            #[cfg(desktop)]
            build_tray(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Fechar a janela só a esconde (fica na bandeja), como no Discord.
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            let _ = (window, event);
        })
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o Mental");
}
