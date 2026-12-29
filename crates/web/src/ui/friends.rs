use gloo_net::http::Method;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;
use serde_json::{Value, json};

use super::chat::MenuButton;
use super::common::*;
use super::menus;
use crate::api;
use crate::store::{FriendsTab, Route, store};

#[component]
pub fn FriendsView() -> impl IntoView {
    let s = store();
    let tab = move || match s.route.get() {
        Route::Friends(t) => t,
        _ => FriendsTab::Online,
    };
    let filter = RwSignal::new(String::new());
    let tabs = [
        (FriendsTab::Online, "Disponível"),
        (FriendsTab::All, "Todos"),
        (FriendsTab::Pending, "Pendente"),
        (FriendsTab::Blocked, "Bloqueado"),
        (FriendsTab::Add, "Adicionar amigo"),
    ];
    let pending = move || s.relationships.with(|r| r.iter().filter(|r| r.state == FriendState::Incoming).count());
    let list = move || {
        let t = tab();
        let q = filter.get().to_lowercase();
        s.relationships.with(|r| {
            r.iter()
                .filter(|r| match t {
                    FriendsTab::Online => r.state == FriendState::Friend && r.user.status != Status::Offline,
                    FriendsTab::All => r.state == FriendState::Friend,
                    FriendsTab::Pending => matches!(r.state, FriendState::Incoming | FriendState::Outgoing),
                    FriendsTab::Blocked => r.state == FriendState::Blocked,
                    FriendsTab::Add => false,
                })
                .filter(|r| {
                    q.is_empty()
                        || r.user.username.to_lowercase().contains(&q)
                        || r.user.display_name.to_lowercase().contains(&q)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    };

    view! {
        <main class="main">
            <header class="topbar friends-bar">
                <MenuButton/>
                <Icon name="users"/>
                <h1>"Amigos"</h1>
                <div class="tabs">
                    {tabs.into_iter().map(|(t, label)| view! {
                        <button class:active=move || tab() == t class:add=t == FriendsTab::Add
                                on:click=move |_| s.go(Route::Friends(t))>
                            {label}
                            {move || (t == FriendsTab::Pending && pending() > 0).then(|| view! { <b class="badge">{pending()}</b> })}
                        </button>
                    }).collect_view()}
                </div>
            </header>
            <div class="friends">
                <Show when=move || tab() == FriendsTab::Add fallback=move || view! {
                    <input class="filter" placeholder="Filtrar" prop:value=move || filter.get()
                           on:input=move |e| filter.set(event_target_value(&e))/>
                    <Show when=move || list().is_empty()>
                        <div class="empty">"Ninguém por aqui."</div>
                    </Show>
                    <ul class="people">
                        <For each=list key=|r| (r.user.id, r.state as u8, r.user.status as u8, r.user.custom_status.clone())
                             children=move |r| view! { <FriendRow rel=r/> }/>
                    </ul>
                }>
                    <AddFriend/>
                </Show>
            </div>
        </main>
    }
}

#[component]
fn FriendRow(rel: Relationship) -> impl IntoView {
    let s = store();
    let user = rel.user.clone();
    let id = user.id;
    let sub = match rel.state {
        FriendState::Incoming => "Quer ser seu amigo".to_owned(),
        FriendState::Outgoing => "Pedido enviado".to_owned(),
        FriendState::Blocked => "Bloqueado".to_owned(),
        FriendState::Friend if !user.custom_status.is_empty() => user.custom_status.clone(),
        FriendState::Friend => status_label(user.status).to_owned(),
    };
    view! {
        <li on:contextmenu=move |e| s.open_menu(&e, menus::user_menu(s, id, None), None)>
            {avatar(&user, 36, true)}
            <span class="two">
                <span class="name">{user.display_name.clone()} <small>"@" {user.username.clone()}</small></span>
                <small>{sub}</small>
            </span>
            <span class="actions">
                {match rel.state {
                    FriendState::Friend => view! {
                        <IconButton name="message" title="Mensagem" on_click=move |_| s.open_dm(id)/>
                        <IconButton name="phone" title="Ligar" on_click=move |_| menus::call_user(s, id)/>
                        <IconButton name="more" title="Mais" on_click=move |e: web_sys::MouseEvent|
                            s.open_menu(&e, menus::user_menu(s, id, None), None)/>
                    }.into_any(),
                    FriendState::Incoming => view! {
                        <IconButton name="check" title="Aceitar" class="ok"
                            on_click=move |_| s.send(Method::PUT, format!("/friends/{id}"), None)/>
                        <IconButton name="x" title="Recusar" class="danger"
                            on_click=move |_| s.send(Method::DELETE, format!("/friends/{id}"), None)/>
                    }.into_any(),
                    FriendState::Outgoing => view! {
                        <IconButton name="x" title="Cancelar pedido" class="danger"
                            on_click=move |_| s.send(Method::DELETE, format!("/friends/{id}"), None)/>
                    }.into_any(),
                    FriendState::Blocked => view! {
                        <button class="btn" on:click=move |_| s.send(Method::DELETE, format!("/blocks/{id}"), None)>
                            "Desbloquear"
                        </button>
                    }.into_any(),
                }}
            </span>
        </li>
    }
}

#[component]
fn AddFriend() -> impl IntoView {
    let s = store();
    let name = RwSignal::new(String::new());
    let message = RwSignal::new((false, String::new()));
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let username = name.get_untracked();
        spawn_local(async move {
            match api::post::<Value>("/friends", json!({ "username": username })).await {
                Ok(_) => {
                    message.set((true, format!("Pedido enviado para {username}.")));
                    name.set(String::new());
                }
                Err(e) => message.set((false, e.message)),
            }
        });
    };
    let mine = move || s.me.get().map(|m| m.user.username).unwrap_or_default();
    view! {
        <div class="add-friend">
            <h2>"Adicionar amigo"</h2>
            <p class="muted">"Digite o nome de usuário. O seu é " <b>{mine}</b> "."</p>
            <form on:submit=submit>
                <input placeholder="nome_de_usuario" autocapitalize="none" spellcheck="false" required
                       prop:value=move || name.get() on:input=move |e| name.set(event_target_value(&e))/>
                <button class="btn primary">"Enviar pedido"</button>
            </form>
            <p class:success=move || message.get().0 class:form-error=move || !message.get().0>
                {move || message.get().1}
            </p>
        </div>
    }
}
