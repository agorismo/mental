use leptos::prelude::*;
use mental_protocol::{Status, User};

use crate::store::store;
use crate::{api, util};

#[component]
pub fn Icon(name: &'static str, #[prop(default = 20)] size: u32) -> impl IntoView {
    let d = match name {
        "hash" => "M9 4 7 20M17 4l-2 16M4 9h17M3 15h17",
        "speaker" => "M4 9v6h4l5 4V5L8 9H4zM16 9c1.500 1.500 1.500 4.500 0 6M19 6c3 3 3 9 0 12",
        "mic" => "M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM6 11a6 6 0 0 0 12 0M12 17v4M9 21h6",
        "mic-off" => "M9 9v2a3 3 0 0 0 4.500 2.600M15 10V6a3 3 0 0 0-6-.500M6 11a6 6 0 0 0 9.500 4.900M18 11c0 .700-.100 1.400-.400 2M12 17v4M9 21h6M3 3l18 18",
        "headphones" => "M4 15v-3a8 8 0 0 1 16 0v3M4 15h3v5H5a1 1 0 0 1-1-1v-4zM20 15h-3v5h2a1 1 0 0 0 1-1v-4z",
        "headphones-off" => "M4 15v-3a8 8 0 0 1 2.300-5.700M9 4.600A8 8 0 0 1 20 12v3M4 15h3v5H5a1 1 0 0 1-1-1v-4zM17 17v3h2M3 3l18 18",
        "phone" => "M5 4h4l2 5-2.500 1.500a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z",
        "hangup" => "M3 14c5-5 13-5 18 0l-2.500 3-3.500-2v-3c-2-.700-4-.700-6 0v3l-3.500 2L3 14z",
        "video" => "M3 7a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7zM15 10l6-3v10l-6-3",
        "video-off" => "M15 13V7a2 2 0 0 0-2-2H9M5 5a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2M15 10l6-3v10l-3-1.500M3 3l18 18",
        "screen" => "M3 5a1 1 0 0 1 1-1h16a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5zM8 21h8M12 17v4M9 10l3-3 3 3M12 7v7",
        "gear" => "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM10.500 3h3l.500 2.500 1.700.700 2.100-1.400 2.100 2.100-1.400 2.100.700 1.700 2.500.500v3l-2.500.500-.700 1.700 1.400 2.100-2.100 2.100-2.100-1.400-1.700.700-.500 2.500h-3l-.500-2.500-1.700-.700-2.100 1.400-2.100-2.100 1.400-2.100-.700-1.700L2.300 13.500v-3l2.500-.500.700-1.700-1.400-2.100 2.100-2.100 2.100 1.400 1.700-.700z",
        "plus" => "M12 5v14M5 12h14",
        "x" => "M6 6l12 12M18 6 6 18",
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4",
        "pin" => "M9 3h6l-1 6 3 3v2H7v-2l3-3-1-6zM12 14v7",
        "thread" => "M4 5h16v10H9l-5 4V5zM8 9h8M8 12h5",
        "users" => "M9 4a3.500 3.500 0 1 0 0 7 3.500 3.500 0 0 0 0-7zM3 20c0-3.500 2.700-6 6-6s6 2.500 6 6M16 4.500a3.500 3.500 0 0 1 0 6.500M17 14c2.500.500 4 2.800 4 6",
        "send" => "M4 12 20 4l-4 16-4-6-8-2zM12 14l8-10",
        "clip" => "M20 11l-8 8a5 5 0 0 1-7-7l9-9a3.500 3.500 0 0 1 5 5l-9 9a2 2 0 0 1-3-3l8-8",
        "smile" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM8 14c1 1.500 2.500 2 4 2s3-.500 4-2M9 9h.010M15 9h.010",
        "reply" => "M10 8V4l-7 7 7 7v-4c5 0 8 1.500 11 6 0-7-4-12-11-12z",
        "edit" => "M4 20h4L19 9l-4-4L4 16v4zM14 6l4 4",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
        "more" => "M5 12h.010M12 12h.010M19 12h.010",
        "down" => "M6 9l6 6 6-6",
        "right" => "M9 6l6 6-6 6",
        "left" => "M15 6l-6 6 6 6",
        "user-plus" => "M10 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM3 21c0-4 3-6.500 7-6.500 1.500 0 2.800.300 4 1M18 14v6M15 17h6",
        "menu" => "M4 6h16M4 12h16M4 18h16",
        "compass" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM16 8l-2.500 5.500L8 16l2.500-5.500L16 8z",
        "poll" => "M5 20V10M12 20V4M19 20v-7",
        "bell-off" => "M9 4.500A6 6 0 0 1 18 10c0 3 .500 4.500 1.200 5.500M6.300 7.300C6.100 8 6 9 6 10c0 5-2 7-2 7h13M10 21h4M3 3l18 18",
        "crown" => "M4 17 3 7l5 4 4-6 4 6 5-4-1 10H4zM5 20h14",
        "lock" => "M6 11h12v10H6V11zM8 11V8a4 4 0 0 1 8 0v3",
        "expand" => "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
        "pip" => "M3 5h18v14H3V5zM12 12h6v4h-6v-4z",
        "download" => "M12 4v12M7 11l5 5 5-5M4 20h16",
        "copy" => "M9 9h11v11H9V9zM5 15H4V4h11v1",
        "link" => "M10 14a4 4 0 0 0 6 .500l3-3a4 4 0 0 0-5.700-5.700L12 7M14 10a4 4 0 0 0-6-.500l-3 3a4 4 0 0 0 5.700 5.700L12 17",
        "check" => "M5 12l5 5 9-10",
        "message" => "M4 5h16v11H9l-5 4V5z",
        "logout" => "M10 4H5v16h5M14 8l4 4-4 4M9 12h9",
        _ => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z",
    };
    view! {
        <svg class="icon" width=size height=size viewBox="0 0 24 24" fill="none" stroke="currentColor"
             stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d=d></path>
        </svg>
    }
}

#[component]
pub fn IconButton(
    name: &'static str,
    title: &'static str,
    #[prop(into)] on_click: Callback<web_sys::MouseEvent>,
    #[prop(optional, into)] active: Signal<bool>,
    #[prop(default = "")] class: &'static str,
    #[prop(default = 20)] size: u32,
) -> impl IntoView {
    view! {
        <button type="button" class=format!("iconbtn {class}") class:active=move || active.get() title=title aria-label=title
                on:click=move |e| on_click.run(e)>
            <Icon name=name size=size/>
        </button>
    }
}

pub fn status_class(s: Status) -> &'static str {
    match s {
        Status::Online => "st-online",
        Status::Idle => "st-idle",
        Status::Dnd => "st-dnd",
        Status::Invisible | Status::Offline => "st-offline",
    }
}

pub fn status_label(s: Status) -> &'static str {
    match s {
        Status::Online => "Disponível",
        Status::Idle => "Ausente",
        Status::Dnd => "Não perturbe",
        Status::Invisible => "Invisível",
        Status::Offline => "Offline",
    }
}

/// Imagem ou iniciais, com o indicador de presença opcional.
pub fn avatar(user: &User, size: u32, show_status: bool) -> impl IntoView + use<> {
    let style = format!("width:{size}px;height:{size}px;font-size:{}px", size * 2 / 5);
    let status = status_class(user.status);
    let inner = match &user.avatar {
        Some(url) => view! { <img src=api::file(url) alt="" loading="lazy"/> }.into_any(),
        None => view! {
            <span style:background=util::color_for(user.id)>{util::initials(&user.display_name)}</span>
        }
        .into_any(),
    };
    view! {
        <span class="avatar" style=style>
            {inner}
            {show_status.then(|| view! { <i class=format!("status {status}")></i> })}
        </span>
    }
}

/// Janela modal com título e botão de fechar.
#[component]
pub fn Dialog(
    #[prop(into)] title: String,
    #[prop(default = "")] class: &'static str,
    children: Children,
) -> impl IntoView {
    let s = store();
    view! {
        <div class="overlay" on:mousedown=move |e| {
            // só fecha se o clique começou no fundo
            if e.target() == e.current_target() { s.modal.set(None) }
        }>
            <div class=format!("dialog {class}") role="dialog" aria-modal="true">
                <header>
                    <h2>{title}</h2>
                    <IconButton name="x" title="Fechar" on_click=move |_| s.modal.set(None)/>
                </header>
                <div class="dialog-body">{children()}</div>
            </div>
        </div>
    }
}

#[component]
pub fn Toggle(
    #[prop(into)] label: String,
    #[prop(into)] value: Signal<bool>,
    #[prop(into)] on_change: Callback<bool>,
    #[prop(default = "")] hint: &'static str,
) -> impl IntoView {
    view! {
        <label class="toggle">
            <span>
                {label}
                {(!hint.is_empty()).then(|| view! { <small>{hint}</small> })}
            </span>
            <input type="checkbox" prop:checked=move || value.get()
                   on:change=move |e| on_change.run(event_target_checked(&e))/>
            <i></i>
        </label>
    }
}
