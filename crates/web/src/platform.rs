//! Diferenças entre navegador, app de desktop e app Android (via Tauri).

use wasm_bindgen::prelude::*;

use crate::js;

fn tauri() -> JsValue {
    js::get(&js::window(), "__TAURI__")
}

pub fn is_app() -> bool {
    !tauri().is_undefined()
}

pub fn user_agent() -> String {
    js::window().navigator().user_agent().unwrap_or_default()
}

pub fn is_android() -> bool {
    user_agent().contains("Android")
}

pub fn is_mobile() -> bool {
    is_android() || user_agent().contains("iPhone") || user_agent().contains("Mobile")
}

/// Executa um comando do app (Rust nativo).
pub async fn invoke(cmd: &str, args: &[(&str, JsValue)]) -> Result<JsValue, String> {
    let core = js::get(&tauri(), "core");
    if core.is_undefined() {
        return Err("disponível apenas no aplicativo".into());
    }
    js::call_async(&core, "invoke", &[JsValue::from_str(cmd), js::object(args)])
        .await
        .map_err(|e| js::error_text(&e))
}

/// Ouve um evento enviado pelo app nativo.
pub fn on_native_event(name: &str, f: impl Fn(JsValue) + 'static) {
    let event = js::get(&tauri(), "event");
    if event.is_undefined() {
        return;
    }
    let c = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| f(js::get(&e, "payload")));
    let _ = js::call(&event, "listen", &[JsValue::from_str(name), c.as_ref().clone()]);
    c.forget();
}

pub fn can_share_screen() -> bool {
    let media = js::path(&js::window(), "navigator.mediaDevices");
    (is_app() && is_android()) || js::has(&media, "getDisplayMedia")
}

pub fn has_webrtc() -> bool {
    js::has(&js::window(), "RTCPeerConnection")
}

pub fn request_notifications() {
    wasm_bindgen_futures::spawn_local(async {
        if is_app() {
            let _ = invoke("request_notifications", &[]).await;
        } else if web_sys::Notification::permission() == web_sys::NotificationPermission::Default
            && let Ok(p) = web_sys::Notification::request_permission()
        {
            let _ = wasm_bindgen_futures::JsFuture::from(p).await;
        }
    });
}

/// Notificação do sistema (só quando a janela não está em foco).
pub fn notify(title: &str, body: &str, icon: Option<&str>, on_click: impl Fn() + 'static) {
    if js::document().has_focus().unwrap_or(false) && !js::document().hidden() {
        return;
    }
    if is_app() {
        let (t, b) = (title.to_owned(), body.to_owned());
        wasm_bindgen_futures::spawn_local(async move {
            let _ = invoke("notify", &[("title", t.into()), ("body", b.into())]).await;
        });
        return;
    }
    if web_sys::Notification::permission() != web_sys::NotificationPermission::Granted {
        return;
    }
    let opts = web_sys::NotificationOptions::new();
    opts.set_body(body);
    if let Some(i) = icon {
        opts.set_icon(i);
    }
    if let Ok(n) = web_sys::Notification::new_with_options(title, &opts) {
        let c = Closure::<dyn FnMut()>::new(move || {
            let _ = js::window().focus();
            on_click();
        });
        n.set_onclick(Some(c.as_ref().unchecked_ref()));
        c.forget();
    }
}

/// Número de menções não lidas no título da janela e no ícone do app.
pub fn set_badge(count: u32) {
    js::document().set_title(&if count > 0 { format!("({count}) Mental") } else { "Mental".into() });
    if is_app() {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = invoke("set_badge", &[("count", count.into())]).await;
        });
    }
}

pub fn copy(text: &str) {
    let clip = js::window().navigator().clipboard();
    let _ = clip.write_text(text);
}

pub fn install_global_handlers() {
    // arquivos soltos fora do campo de mensagem não devem abrir no lugar do app
    let doc: web_sys::EventTarget = js::document().into();
    js::listen(&doc, "dragover", |e: web_sys::Event| e.prevent_default());
    js::listen(&doc, "drop", |e: web_sys::Event| e.prevent_default());
    let sw = js::path(&js::window(), "navigator.serviceWorker");
    if !is_app() && !sw.is_undefined() {
        let _ = js::call(&sw, "register", &["/sw.js".into()]);
    }
}
