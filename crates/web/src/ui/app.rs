//! Raiz da aplicação: sessão, layout, janelas, menus, avisos e atalhos.

use leptos::html;
use leptos::prelude::*;
use mental_protocol::*;
use wasm_bindgen::JsCast;

use super::auth::AuthScreen;
use super::chat::MainView;
use super::common::*;
use super::modals::ModalHost;
use super::panels::RightPanel;
use super::settings::sync_global_keys;
use super::sidebar::{ServerRail, Sidebar};
use crate::store::{Modal, Route, Session, Store, store};
use crate::{audio, gateway, js, platform, voice};

#[component]
pub fn App() -> impl IntoView {
    let s = Store::new();
    provide_context(s);
    voice::init(s);
    if s.session.get_untracked() != Session::LoggedOut {
        gateway::start(s);
    }
    install_shortcuts(s);
    {
        let p = s.prefs.get_untracked();
        sync_global_keys(if p.input_mode == "ptt" { p.ptt_key } else { String::new() }, p.mute_key);
    }
    // tema e tamanho do texto valem para a página inteira
    Effect::new(move |_| {
        let (theme, compact, scale) = s.prefs.with(|p| (p.theme.clone(), p.compact, p.font_scale));
        if let Some(root) = js::document().document_element() {
            let _ = root.set_attribute("data-theme", &theme);
            let _ = root.set_attribute("data-compact", if compact { "1" } else { "0" });
            let _ = root.set_attribute("style", &format!("font-size:{}%", scale.clamp(80, 140)));
        }
    });
    // link de convite: /invite/CODIGO
    let path = js::window().location().pathname().unwrap_or_default();
    let invite = path.strip_prefix("/invite/").map(str::to_owned).filter(|c| !c.is_empty());
    let pending = StoredValue::new(invite);
    Effect::new(move |_| {
        if s.session.get() == Session::Ready
            && let Some(code) = pending.try_update_value(Option::take).flatten()
        {
            s.modal.set(Some(Modal::JoinInvite(code)));
            if let Ok(history) = js::window().history() {
                let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"));
            }
        }
    });
    // conversas privadas não lidas seguem a rota ativa
    Effect::new(move |_| {
        if s.session.get() == Session::Ready
            && let Some(c) = s.current_channel()
        {
            untrack(|| {
                s.load_latest(c);
                s.ack(c);
            });
        }
    });

    let session = Memo::new(move |_| s.session.get());
    view! {
        {move || match session.get() {
            Session::LoggedOut => view! { <AuthScreen/> }.into_any(),
            Session::Connecting => view! { <Splash/> }.into_any(),
            Session::Ready => view! { <Shell/> }.into_any(),
        }}
        <Toasts/>
    }
}

#[component]
fn Splash() -> impl IntoView {
    let s = store();
    let server = crate::api::base();
    view! {
        <div class="splash">
            <img src="/logo.svg" alt=""/>
            <p>"Conectando a " {server} "…"</p>
            <button class="link" on:click=move |_| s.session_expired()>"Voltar ao login"</button>
        </div>
    }
}

#[component]
fn Shell() -> impl IntoView {
    let s = store();
    view! {
        <div class="app" class:drawer-open=move || s.drawer.get()>
            <Show when=move || !s.connected.get()>
                <div class="reconnect" role="status">"Sem conexão — reconectando…"</div>
            </Show>
            <div class="nav">
                <ServerRail/>
                <Sidebar/>
            </div>
            <div class="scrim" on:click=move |_| s.drawer.set(false)></div>
            <MainView/>
            <RightPanel/>
            <ModalHost/>
            <ContextMenu/>
            <IncomingCall/>
        </div>
    }
}

#[component]
fn ContextMenu() -> impl IntoView {
    let s = store();
    let node: NodeRef<html::Div> = NodeRef::new();
    // mantém o menu dentro da janela
    Effect::new(move |_| {
        let Some(menu) = s.menu.get() else { return };
        let Some(el) = node.get() else { return };
        request_animation_frame(move || {
            let w = js::window().inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1024.0);
            let h = js::window().inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(768.0);
            let rect = el.get_bounding_client_rect();
            let x = menu.x.min(w - rect.width() - 8.0).max(8.0);
            let y = menu.y.min(h - rect.height() - 8.0).max(8.0);
            let html: &web_sys::HtmlElement = &el;
            let style = html.style();
            let _ = style.set_property("left", &format!("{x}px"));
            let _ = style.set_property("top", &format!("{y}px"));
            let _ = style.set_property("visibility", "visible");
        });
    });
    move || {
        s.menu.get().map(|m| {
            let volume = m.volume_for.filter(|u| *u != s.my_id()).map(|user| {
                let value = s.prefs.with_untracked(|p| p.user_volumes.get(&user).copied().unwrap_or(1.0));
                let shown = RwSignal::new(value);
                view! {
                    <label class="volume">
                        {move || format!("Volume — {:.0}%", shown.get() * 100.0)}
                        <input type="range" min="0" max="200" value=(value * 100.0).to_string() on:input=move |e| {
                            let v: f64 = event_target_value(&e).parse().unwrap_or(100.0);
                            shown.set(v / 100.0);
                            s.set_prefs(|p| { p.user_volumes.insert(user, v / 100.0); });
                            voice::apply_volumes();
                        }/>
                    </label>
                }
            });
            view! {
                <div class="menu-scrim" on:mousedown=move |_| s.menu.set(None)
                     on:contextmenu=move |e| { e.prevent_default(); s.menu.set(None) }></div>
                <div class="menu" node_ref=node role="menu" style:visibility="hidden">
                    {volume}
                    {m.items.into_iter().map(|item| {
                        let action = item.action;
                        view! {
                            <button role="menuitem" class:danger=item.danger on:click=move |e| {
                                e.stop_propagation();
                                s.menu.set(None);
                                action.run(());
                            }>
                                <span>{item.label}</span>
                                {item.checked.map(|c| view! { <i class="check" class:on=c></i> })}
                            </button>
                        }
                    }).collect_view()}
                </div>
            }
        })
    }
}

#[component]
fn IncomingCall() -> impl IntoView {
    let s = store();
    let answer = move |channel: Id, video: bool| {
        s.ring.set(None);
        audio::stop_ringing();
        s.go_channel(channel);
        voice::join(channel);
        if video {
            gloo_timers::callback::Timeout::new(900, voice::toggle_camera).forget();
        }
    };
    move || {
        s.ring.get().map(|(channel, from)| {
            view! {
                <div class="ringing" role="alertdialog">
                    {avatar(&from, 64, false)}
                    <b>{from.display_name.clone()}</b>
                    <small>"está ligando…"</small>
                    <div class="row">
                        <IconButton name="phone" title="Atender" class="round ok" size=24 on_click=move |_| answer(channel, false)/>
                        <IconButton name="video" title="Atender com vídeo" class="round ok" size=24 on_click=move |_| answer(channel, true)/>
                        <IconButton name="hangup" title="Recusar" class="round hang" size=24 on_click=move |_| {
                            gateway::send(ClientEvent::RingDecline { channel_id: channel });
                            s.ring.set(None);
                            audio::stop_ringing();
                        }/>
                    </div>
                </div>
            }
        })
    }
}

#[component]
fn Toasts() -> impl IntoView {
    let s = store();
    view! {
        <div class="toasts" aria-live="polite">
            <For each=move || s.toasts.get() key=|t| t.id children=move |t| {
                let id = t.id;
                view! {
                    <div class="toast" class:error=t.error on:click=move |_| s.toasts.update(|x| x.retain(|t| t.id != id))>
                        {t.text}
                    </div>
                }
            }/>
        </div>
    }
}

/// Vai para o canal de texto anterior ou seguinte.
fn step_channel(s: Store, delta: i64) {
    let Route::Guild(g, current) = s.route.get_untracked() else { return };
    let Some(guild) = s.guilds.with_untracked(|gs| gs.iter().find(|x| x.id == g).cloned()) else { return };
    let list: Vec<Id> = guild.channels.iter().filter(|c| c.kind == ChannelKind::Text).map(|c| c.id).collect();
    if list.is_empty() {
        return;
    }
    let i = current.and_then(|c| list.iter().position(|x| *x == c)).unwrap_or(0) as i64;
    s.go_channel(list[(i + delta).rem_euclid(list.len() as i64) as usize]);
}

fn install_shortcuts(s: Store) {
    let target: web_sys::EventTarget = js::window().into();
    js::listen(&target, "keydown", move |e: web_sys::KeyboardEvent| {
        if s.session.get_untracked() != Session::Ready {
            return;
        }
        let ctrl = e.ctrl_key() || e.meta_key();
        match e.key().as_str() {
            "k" | "K" if ctrl => {
                e.prevent_default();
                s.modal.set(Some(Modal::QuickSwitcher));
            }
            "m" | "M" if ctrl && e.shift_key() => {
                e.prevent_default();
                voice::toggle_mute();
            }
            "d" | "D" if ctrl && e.shift_key() => {
                e.prevent_default();
                voice::toggle_deafen();
            }
            "ArrowUp" if e.alt_key() => {
                e.prevent_default();
                step_channel(s, -1);
            }
            "ArrowDown" if e.alt_key() => {
                e.prevent_default();
                step_channel(s, 1);
            }
            "Escape" => {
                if s.menu.with_untracked(Option::is_some) {
                    s.menu.set(None);
                } else if s.modal.with_untracked(Option::is_some) {
                    s.modal.set(None);
                } else if s.editing.with_untracked(Option::is_some) {
                    s.editing.set(None);
                } else if s.panel.with_untracked(Option::is_some) {
                    s.panel.set(None);
                } else if let Some(c) = untrack(|| s.current_channel()) {
                    s.ack(c);
                }
            }
            _ => {}
        }
    });
    // no app, links externos abrem no navegador do sistema
    if platform::is_app() {
        let doc: web_sys::EventTarget = js::document().into();
        js::listen(&doc, "click", |e: web_sys::MouseEvent| {
            let Some(el) = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
            let Ok(Some(a)) = el.closest("a[target=_blank]") else { return };
            if let Some(href) = a.get_attribute("href") {
                e.prevent_default();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = platform::invoke("open_url", &[("url", href.into())]).await;
                });
            }
        });
    }
}
