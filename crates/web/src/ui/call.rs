//! Grade da chamada: pessoas, câmeras e telas transmitidas.

use leptos::html;
use leptos::prelude::*;
use mental_protocol::*;
use wasm_bindgen::JsCast;

use super::common::*;
use super::menus;
use crate::store::{Modal, store};
use crate::{js, platform, voice};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Tile {
    user: Id,
    screen: bool,
}

/// `<video>` ligado a uma faixa do registro de mídia.
#[component]
fn Video(user: Id, source: TrackSource, #[prop(optional)] mirror: bool) -> impl IntoView {
    let u = voice::ui();
    let node: NodeRef<html::Video> = NodeRef::new();
    let key = voice::stream_key(user, source);
    Effect::new(move |_| {
        u.videos.get();
        let Some(video) = node.get() else { return };
        let video: web_sys::HtmlVideoElement = video;
        let media = voice::stream(&key);
        if video.src_object() != media {
            video.set_src_object(media.as_ref());
        }
        video.set_muted(true);
        js::fire(&video, "play", &[]);
    });
    view! { <video node_ref=node autoplay playsinline muted class:mirror=mirror></video> }
}

#[component]
pub fn CallView(channel: Id, #[prop(into)] compact: Signal<bool>) -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let focused = RwSignal::new(None::<Tile>);
    let joined = move || u.channel.get() == Some(channel);

    let tiles = Memo::new(move |_| {
        let mut states: Vec<VoiceState> =
            s.voice_states.with(|v| v.values().filter(|v| v.channel_id == channel).cloned().collect());
        states.sort_by_key(|v| v.user_id);
        let mut out = Vec::new();
        for v in states {
            if v.streaming {
                out.push(Tile { user: v.user_id, screen: true });
            }
            out.push(Tile { user: v.user_id, screen: false });
        }
        out
    });
    // quando alguém transmite e nada está em foco, a primeira tela assistida vai para o destaque
    let spotlight = move || {
        let list = tiles.get();
        focused
            .get()
            .filter(|f| list.contains(f))
            .or_else(|| {
                list.iter().copied().find(|t| {
                    t.screen && u.watching.with(|w| w.contains(&(t.user, TrackSource::Screen)))
                })
            })
    };

    view! {
        <section class="call" class:compact=move || compact.get() class:has-focus=move || spotlight().is_some()>
            <Show when=move || tiles.with(Vec::is_empty)>
                <div class="call-empty">"Ninguém na chamada ainda."</div>
            </Show>
            {move || spotlight().map(|t| view! { <div class="spotlight"><TileView tile=t focused=focused/></div> })}
            <div class="tiles">
                <For each=move || { let f = spotlight(); tiles.get().into_iter().filter(|t| Some(*t) != f).collect::<Vec<_>>() }
                     key=|t| *t children=move |t| view! { <TileView tile=t focused=focused/> }/>
            </div>
            <div class="call-controls">
                <Show when=joined fallback=move || view! {
                    <button class="btn primary" on:click=move |_| voice::join(channel)>
                        <Icon name="phone"/> " Entrar na chamada"
                    </button>
                }>
                    <Show when=move || s.prefs.with(|p| p.input_mode == "ptt") && platform::is_mobile()>
                        <button class="round ptt" class:on=move || u.ptt_down.get()
                                on:pointerdown=move |_| voice::set_ptt(true)
                                on:pointerup=move |_| voice::set_ptt(false)
                                on:pointerleave=move |_| voice::set_ptt(false)
                                on:pointercancel=move |_| voice::set_ptt(false)
                                on:contextmenu=|e| e.prevent_default()>
                            "Falar"
                        </button>
                    </Show>
                    {move || {
                        let muted = u.muted.get();
                        let deaf = u.deafened.get();
                        view! {
                            <IconButton name=if muted { "mic-off" } else { "mic" } title="Microfone"
                                class=if muted { "round off" } else { "round" } size=24 on_click=move |_| voice::toggle_mute()/>
                            <IconButton name=if deaf { "headphones-off" } else { "headphones" } title="Áudio"
                                class=if deaf { "round off" } else { "round" } size=24 on_click=move |_| voice::toggle_deafen()/>
                        }
                    }}
                    <IconButton name="video" title="Câmera" class="round" size=24 active=u.camera
                                on_click=move |_| voice::toggle_camera()/>
                    <Show when=platform::can_share_screen>
                        <IconButton name="screen" title="Transmitir tela" class="round" size=24 active=u.screen
                            on_click=move |_| if u.screen.get_untracked() { voice::stop_screen() }
                                              else { s.modal.set(Some(Modal::ScreenShare)) }/>
                    </Show>
                    <IconButton name="hangup" title="Sair da chamada" class="round hang" size=24
                                on_click=move |_| voice::leave()/>
                </Show>
            </div>
        </section>
    }
}

#[component]
fn TileView(tile: Tile, focused: RwSignal<Option<Tile>>) -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let user = tile.user;
    let me = s.my_id();
    let state = Memo::new(move |_| s.voice_states.with(|v| v.get(&user).cloned()));
    let guild = move || state.get().and_then(|v| v.guild_id);
    let joined = move || state.get().is_some_and(|v| u.channel.get() == Some(v.channel_id));
    let watching = move || u.watching.with(|w| w.contains(&(user, TrackSource::Screen)));
    let camera = move || state.get().is_some_and(|v| v.camera);
    let node: NodeRef<html::Div> = NodeRef::new();

    let fullscreen = move |e: web_sys::MouseEvent| {
        e.stop_propagation();
        let doc: wasm_bindgen::JsValue = js::document().into();
        if !js::get(&doc, "fullscreenElement").is_null() {
            let _ = js::call(&doc, "exitFullscreen", &[]);
        } else if let Some(el) = node.get_untracked() {
            let _ = js::call(el.unchecked_ref(), "requestFullscreen", &[]);
        }
    };
    let pip = move |e: web_sys::MouseEvent| {
        e.stop_propagation();
        if let Some(el) = node.get_untracked()
            && let Ok(Some(video)) = el.query_selector("video")
        {
            let _ = js::call(&video, "requestPictureInPicture", &[]);
        }
    };
    let toggle_focus = move |_| focused.update(|f| *f = if *f == Some(tile) { None } else { Some(tile) });
    let has_video = move || {
        if tile.screen { user == me || watching() } else { camera() && (joined() || user == me) }
    };

    view! {
        <div class="tile" node_ref=node
             class:screen=tile.screen
             class:speaking=move || !tile.screen && s.speaking.with(|x| x.contains(&user))
             on:click=toggle_focus
             on:contextmenu=move |e| s.open_menu(&e, menus::user_menu(s, user, untrack(guild)),
                                                 (user != me).then_some(user))>
            {move || if tile.screen {
                if user == me {
                    view! { <Video user=user source=TrackSource::Screen/> }.into_any()
                } else if watching() {
                    view! { <Video user=user source=TrackSource::Screen/> }.into_any()
                } else {
                    view! {
                        <div class="watch">
                            <Icon name="screen" size=40/>
                            <button class="btn primary" disabled=move || !joined() on:click=move |e| {
                                e.stop_propagation();
                                voice::watch(user, TrackSource::Screen, true);
                                focused.set(Some(tile));
                            }>{move || if joined() { "Assistir transmissão" } else { "Entre para assistir" }}</button>
                        </div>
                    }.into_any()
                }
            } else if camera() && (joined() || user == me) {
                view! { <Video user=user source=TrackSource::Camera mirror=user == me/> }.into_any()
            } else {
                view! {
                    <div class="face">{move || s.find_user(user).map(|u| avatar(&u, 80, false))}</div>
                }.into_any()
            }}
            <div class="tile-label">
                {tile.screen.then(|| view! { <em class="live">"AO VIVO"</em> })}
                <span>{move || s.name_in(guild(), user)}</span>
                {move || (!tile.screen && state.get().is_some_and(|v| v.self_mute || v.server_mute))
                    .then(|| view! { <Icon name="mic-off" size=14/> })}
                {move || (!tile.screen && state.get().is_some_and(|v| v.self_deaf || v.server_deaf))
                    .then(|| view! { <Icon name="headphones-off" size=14/> })}
            </div>
            <Show when=has_video>
                <div class="tile-tools">
                    <Show when=move || tile.screen && user != me>
                        <IconButton name="x" title="Parar de assistir" size=16 on_click=move |e: web_sys::MouseEvent| {
                            e.stop_propagation();
                            voice::watch(user, TrackSource::Screen, false);
                            focused.set(None);
                        }/>
                    </Show>
                    <IconButton name="pip" title="Janela flutuante" size=16 on_click=pip/>
                    <IconButton name="expand" title="Tela cheia" size=16 on_click=fullscreen/>
                </div>
            </Show>
        </div>
    }
}
