//! Trilho de servidores, lista de canais/conversas, painel de voz e de usuário.

use leptos::prelude::*;
use mental_protocol::*;

use super::common::*;
use super::menus;
use crate::store::{FriendsTab, Modal, Route, Store, store};
use crate::{api, util, voice};

#[component]
pub fn ServerRail() -> impl IntoView {
    let s = store();
    let home_active = move || matches!(s.route.get(), Route::Friends(_) | Route::Dm(_));
    let home_badge = move || {
        let dms = s.dms.with(|d| d.iter().map(|c| c.id).collect::<Vec<_>>());
        let unread: u32 = dms.into_iter().map(|c| s.mentions(c)).sum();
        let pending = s
            .relationships
            .with(|r| r.iter().filter(|r| r.state == FriendState::Incoming).count() as u32);
        unread + pending
    };
    let ids = move || s.guilds.with(|g| g.iter().map(|g| g.id).collect::<Vec<_>>());

    view! {
        <nav class="rail" aria-label="Servidores">
            <button class="rail-item home" class:active=home_active title="Conversas e amigos"
                    on:click=move |_| { s.route.set(Route::Friends(FriendsTab::Online)); s.panel.set(None) }>
                <img src="/logo.svg" alt="Mental"/>
                {move || (home_badge() > 0).then(|| view! { <b class="badge">{home_badge()}</b> })}
            </button>
            <hr/>
            <For each=ids key=|id| *id children=move |id| view! { <GuildIcon id=id/> }/>
            <button class="rail-item add" title="Criar ou entrar em um servidor"
                    on:click=move |_| s.modal.set(Some(Modal::CreateGuild))>
                <Icon name="plus" size=22/>
            </button>
        </nav>
    }
}

#[component]
fn GuildIcon(id: Id) -> impl IntoView {
    let s = store();
    let guild = Memo::new(move |_| s.guild(id).map(|g| (g.name, g.icon)));
    let status = move || s.guild(id).map(|g| s.guild_unread(&g)).unwrap_or_default();
    let in_voice = move || {
        s.voice_states.with(|v| v.values().any(|v| v.guild_id == Some(id)))
    };
    view! {
        <button class="rail-item" class:active=move || s.current_guild() == Some(id)
                class:unread=move || status().0
                title=move || guild.get().map(|g| g.0).unwrap_or_default()
                on:click=move |_| s.go_guild(id)
                on:contextmenu=move |e| {
                    if let Some(g) = s.guilds.get_untracked().into_iter().find(|g| g.id == id) {
                        s.open_menu(&e, menus::guild_menu(s, g), None)
                    }
                }>
            {move || guild.get().map(|(name, icon)| match icon {
                Some(url) => view! { <img src=api::file(&url) alt=name/> }.into_any(),
                None => view! { <span>{util::initials(&name)}</span> }.into_any(),
            })}
            {move || (status().1 > 0).then(|| view! { <b class="badge">{status().1}</b> })}
            {move || in_voice().then(|| view! { <i class="live-dot" title="Há gente em voz"></i> })}
        </button>
    }
}

#[component]
pub fn Sidebar() -> impl IntoView {
    let s = store();
    let guild = Memo::new(move |_| s.current_guild());
    view! {
        <aside class="sidebar">
            {move || match guild.get() {
                Some(g) => view! { <GuildSidebar guild=g/> }.into_any(),
                None => view! { <DmSidebar/> }.into_any(),
            }}
            <VoicePanel/>
            <UserPanel/>
        </aside>
    }
}

/// Canais em ordem: sem categoria, depois cada categoria com os seus.
fn grouped(g: &Guild) -> Vec<Channel> {
    let mut top: Vec<&Channel> = g.channels.iter().filter(|c| c.kind != ChannelKind::Thread).collect();
    top.sort_by_key(|c| (c.position, c.id));
    let mut out: Vec<Channel> = Vec::new();
    let is_cat = |c: &&&Channel| c.kind == ChannelKind::Category;
    let orphan = |c: &&Channel| {
        c.kind != ChannelKind::Category && c.parent_id.is_none_or(|p| !top.iter().any(|x| x.id == p))
    };
    // texto antes de voz dentro de cada grupo, como é o costume
    let order = |list: &mut Vec<&Channel>| list.sort_by_key(|c| (c.kind == ChannelKind::Voice, c.position, c.id));
    let mut loose: Vec<&Channel> = top.iter().copied().filter(orphan).collect();
    order(&mut loose);
    out.extend(loose.into_iter().cloned());
    for cat in top.iter().filter(is_cat) {
        out.push((*cat).clone());
        let mut children: Vec<&Channel> = top.iter().copied().filter(|c| c.parent_id == Some(cat.id)).collect();
        order(&mut children);
        out.extend(children.into_iter().cloned());
    }
    out
}

#[component]
fn GuildSidebar(guild: Id) -> impl IntoView {
    let s = store();
    let name = move || s.guild(guild).map(|g| g.name).unwrap_or_default();
    let ids = move || s.guild(guild).map(|g| grouped(&g).iter().map(|c| c.id).collect::<Vec<_>>()).unwrap_or_default();
    let open_menu = move |e: web_sys::MouseEvent| {
        if let Some(g) = s.guilds.get_untracked().into_iter().find(|g| g.id == guild) {
            s.open_menu(&e, menus::guild_menu(s, g), None)
        }
    };
    view! {
        <button class="side-head" on:click=open_menu on:contextmenu=open_menu>
            <span>{name}</span><Icon name="down" size=16/>
        </button>
        <div class="side-scroll">
            <For each=ids key=|id| *id children=move |id| view! { <ChannelRow id=id/> }/>
        </div>
    }
}

#[component]
fn ChannelRow(id: Id) -> impl IntoView {
    let s = store();
    let channel = Memo::new(move |_| s.channel(id));
    move || {
        let c = channel.get()?;
        if c.kind == ChannelKind::Category {
            return Some(category_row(s, c).into_any());
        }
        // canais de categorias recolhidas só aparecem se tiverem algo importante
        let collapsed = c.parent_id.is_some_and(|p| s.prefs.with(|x| x.collapsed.contains(&p)));
        Some(
            view! { <TextOrVoiceRow id=id kind=c.kind name=c.name.clone() private=is_private(&c) collapsed=collapsed/> }
                .into_any(),
        )
    }
}

fn is_private(c: &Channel) -> bool {
    c.overwrites.iter().any(|o| Some(o.target) == c.guild_id && o.deny.has(Perms::VIEW_CHANNEL))
}

fn category_row(s: Store, c: Channel) -> impl IntoView {
    let id = c.id;
    let guild = c.guild_id.unwrap_or(0);
    let can_create = c.my_perms.has(Perms::MANAGE_CHANNELS);
    let collapsed = move || s.prefs.with(|p| p.collapsed.contains(&id));
    let menu_channel = c.clone();
    view! {
        <div class="category" on:contextmenu=move |e| s.open_menu(&e, menus::channel_menu(s, menu_channel.clone()), None)>
            <button on:click=move |_| s.set_prefs(|p| if !p.collapsed.remove(&id) { p.collapsed.insert(id); })>
                <span class="chev" class:closed=collapsed><Icon name="down" size=12/></span>
                {c.name}
            </button>
            {can_create.then(|| view! {
                <button class="iconbtn" title="Criar canal" on:click=move |_| s.modal.set(Some(
                    Modal::CreateChannel { guild, parent: Some(id), kind: ChannelKind::Text }))>
                    <Icon name="plus" size=16/>
                </button>
            })}
        </div>
    }
}

#[component]
fn TextOrVoiceRow(id: Id, kind: ChannelKind, name: String, private: bool, collapsed: bool) -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let active = move || s.current_channel() == Some(id);
    let unread = move || s.channel(id).is_some_and(|c| c.kind != ChannelKind::Voice && s.is_unread(&c));
    let mentions = move || s.mentions(id);
    let voice_users = move || {
        let mut v: Vec<Id> = s
            .voice_states
            .with(|m| m.values().filter(|x| x.channel_id == id).map(|x| x.user_id).collect());
        v.sort_unstable();
        v
    };
    let is_voice = kind == ChannelKind::Voice;
    let hidden = move || collapsed && !active() && !unread() && u.channel.get() != Some(id) && voice_users().is_empty();
    let click = move |_| {
        if is_voice {
            voice::join(id);
        }
        s.go_channel(id);
    };
    let menu = move |e: web_sys::MouseEvent| {
        if let Some(c) = s.channel_untracked(id) {
            s.open_menu(&e, menus::channel_menu(s, c), None)
        }
    };
    let threads = move || {
        s.current_guild()
            .and_then(|g| s.guild(g))
            .map(|g| {
                g.channels
                    .iter()
                    .filter(|c| c.kind == ChannelKind::Thread && c.parent_id == Some(id))
                    .filter(|c| s.is_unread(c) || s.current_channel() == Some(c.id))
                    .map(|c| (c.id, c.name.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let icon = if is_voice { "speaker" } else { "hash" };
    view! {
        <Show when=move || !hidden()>
            <div class="channel" class:active=active class:unread=unread class:muted=move || s.is_muted(id)
                 on:contextmenu=menu>
                <button class="channel-main" on:click=click>
                    <Icon name=icon size=18/>
                    <span class="name">{name.clone()}</span>
                    {private.then(|| view! { <Icon name="lock" size=12/> })}
                </button>
                {move || (mentions() > 0).then(|| view! { <b class="badge">{mentions()}</b> })}
                <button class="iconbtn channel-cog" title="Opções" on:click=menu><Icon name="more" size=16/></button>
            </div>
            {move || threads().into_iter().map(|(tid, tname)| view! {
                <button class="thread-row" class:active=move || s.current_channel() == Some(tid)
                        on:click=move |_| s.go_channel(tid)>
                    <Icon name="thread" size=14/><span>{tname}</span>
                </button>
            }).collect_view()}
            <Show when=move || is_voice>
                <ul class="voice-users">
                    <For each=voice_users key=|u| *u children=move |user| view! { <VoiceUserRow user=user/> }/>
                </ul>
            </Show>
        </Show>
    }
}

#[component]
pub fn VoiceUserRow(user: Id) -> impl IntoView {
    let s = store();
    let state = Memo::new(move |_| s.voice_states.with(|v| v.get(&user).cloned()));
    let guild = move || state.get().and_then(|v| v.guild_id);
    let speaking = move || s.speaking.with(|x| x.contains(&user));
    view! {
        <li class="voice-user" class:speaking=speaking
            on:click=move |e| s.open_menu(&e, menus::user_menu(s, user, untrack(guild)), Some(user))
            on:contextmenu=move |e| s.open_menu(&e, menus::user_menu(s, user, untrack(guild)), Some(user))>
            {move || s.find_user(user).map(|u| avatar(&u, 24, false))}
            <span class="name">{move || s.name_in(guild(), user)}</span>
            {move || state.get().map(|v| view! {
                {v.streaming.then(|| view! { <em class="live">"AO VIVO"</em> })}
                {v.camera.then(|| view! { <Icon name="video" size=14/> })}
                {v.server_mute.then(|| view! { <span class="forced"><Icon name="mic-off" size=14/></span> })}
                {(v.self_mute && !v.server_mute).then(|| view! { <Icon name="mic-off" size=14/> })}
                {v.server_deaf.then(|| view! { <span class="forced"><Icon name="headphones-off" size=14/></span> })}
                {(v.self_deaf && !v.server_deaf).then(|| view! { <Icon name="headphones-off" size=14/> })}
            })}
        </li>
    }
}

#[component]
fn DmSidebar() -> impl IntoView {
    let s = store();
    let ids = move || s.dms.with(|d| d.iter().map(|c| c.id).collect::<Vec<_>>());
    let pending = move || s.relationships.with(|r| r.iter().filter(|r| r.state == FriendState::Incoming).count());
    view! {
        <button class="side-head" on:click=move |_| s.modal.set(Some(Modal::QuickSwitcher))>
            <span class="muted">"Encontrar conversa  (Ctrl+K)"</span><Icon name="search" size=16/>
        </button>
        <div class="side-scroll">
            <button class="channel nav" class:active=move || matches!(s.route.get(), Route::Friends(_))
                    on:click=move |_| s.go(Route::Friends(FriendsTab::Online))>
                <Icon name="users" size=18/><span class="name">"Amigos"</span>
                {move || (pending() > 0).then(|| view! { <b class="badge">{pending()}</b> })}
            </button>
            <div class="category">
                <span>"Mensagens diretas"</span>
                <button class="iconbtn" title="Nova conversa" on:click=move |_| s.modal.set(Some(Modal::NewDm { group: None }))>
                    <Icon name="plus" size=16/>
                </button>
            </div>
            <For each=ids key=|id| *id children=move |id| view! { <DmRow id=id/> }/>
        </div>
    }
}

#[component]
fn DmRow(id: Id) -> impl IntoView {
    let s = store();
    let channel = Memo::new(move |_| s.channel(id));
    let in_call = move || s.voice_states.with(|v| v.values().any(|v| v.channel_id == id));
    move || {
        let c = channel.get()?;
        let me = s.my_id();
        let other = c.recipients.iter().find(|u| u.id != me).cloned();
        let icon = match (&c.kind, &other) {
            (ChannelKind::Dm, Some(u)) => avatar(u, 32, true).into_any(),
            _ => view! { <span class="avatar group"><Icon name="users" size=18/></span> }.into_any(),
        };
        let sub = match (c.kind, &other) {
            (ChannelKind::Group, _) => format!("{} pessoas", c.recipients.len()),
            (_, Some(u)) => u.custom_status.clone(),
            _ => String::new(),
        };
        let title = s.dm_name(&c);
        let menu_channel = c.clone();
        Some(view! {
            <div class="channel dm" class:active=move || s.current_channel() == Some(id)
                 class:unread=move || s.channel(id).is_some_and(|c| s.is_unread(&c))
                 on:contextmenu=move |e| s.open_menu(&e, menus::channel_menu(s, menu_channel.clone()), None)>
                <button class="channel-main" on:click=move |_| s.go_channel(id)>
                    {icon}
                    <span class="two">
                        <span class="name">{title}</span>
                        {(!sub.is_empty()).then(|| view! { <small>{sub}</small> })}
                    </span>
                </button>
                {move || in_call().then(|| view! { <span class="forced ok"><Icon name="phone" size=14/></span> })}
                {move || (s.mentions(id) > 0).then(|| view! { <b class="badge">{s.mentions(id)}</b> })}
            </div>
        })
    }
}

#[component]
fn VoicePanel() -> impl IntoView {
    let s = store();
    let u = voice::ui();
    let title = move || {
        u.channel.get().and_then(|c| s.channel(c)).map(|c| {
            let guild = c.guild_id.and_then(|g| s.guild(g)).map(|g| g.name);
            match guild {
                Some(g) => format!("{} / {g}", c.name),
                None => s.dm_name(&c),
            }
        })
    };
    let quality = move || match u.quality.get() {
        Some((rtt, loss)) if rtt > 250 || loss > 8.0 => ("bad", format!("Conexão ruim · {rtt} ms · {loss:.0}% perda")),
        Some((rtt, loss)) if rtt > 120 || loss > 3.0 => ("mid", format!("Conexão instável · {rtt} ms")),
        Some((rtt, _)) => ("good", format!("Voz conectada · {rtt} ms")),
        None if u.connected.get() => ("good", "Voz conectada".to_owned()),
        None => ("mid", "Conectando…".to_owned()),
    };
    view! {
        <Show when=move || u.channel.get().is_some()>
            <div class="voice-panel">
                <div class="voice-top">
                    <button class="voice-info" title="Abrir a chamada"
                            on:click=move |_| if let Some(c) = u.channel.get_untracked() { s.go_channel(c) }>
                        <strong class=move || quality().0>{move || quality().1}</strong>
                        <small>{title}</small>
                    </button>
                    <IconButton name="hangup" title="Desconectar" class="danger" on_click=move |_| voice::leave()/>
                </div>
                <div class="voice-actions">
                    <IconButton name="video" title="Câmera" active=u.camera on_click=move |_| voice::toggle_camera()/>
                    <Show when=crate::platform::can_share_screen>
                        <IconButton name="screen" title="Transmitir tela" active=u.screen on_click=move |_| {
                            if u.screen.get_untracked() { voice::stop_screen() } else { s.modal.set(Some(Modal::ScreenShare)) }
                        }/>
                    </Show>
                </div>
            </div>
        </Show>
    }
}

#[component]
fn UserPanel() -> impl IntoView {
    let s = store();
    let u = voice::ui();
    view! {
        <div class="user-panel">
            <button class="me" title="Seu perfil" on:click=move |_| s.modal.set(Some(Modal::Profile(s.my_id())))>
                {move || s.me.get().map(|me| view! {
                    {avatar(&me.user, 32, true)}
                    <span class="two">
                        <span class="name">{me.user.display_name.clone()}</span>
                        <small>{if me.user.custom_status.is_empty() {
                            status_label(me.preferred_status).to_owned()
                        } else {
                            me.user.custom_status.clone()
                        }}</small>
                    </span>
                })}
            </button>
            {move || {
                let muted = u.muted.get();
                let deaf = u.deafened.get();
                view! {
                    <IconButton name=if muted { "mic-off" } else { "mic" } title="Microfone (mudo)"
                                class=if muted { "off" } else { "" } on_click=move |_| voice::toggle_mute()/>
                    <IconButton name=if deaf { "headphones-off" } else { "headphones" } title="Áudio (ensurdecer)"
                                class=if deaf { "off" } else { "" } on_click=move |_| voice::toggle_deafen()/>
                }
            }}
            <IconButton name="gear" title="Configurações" on_click=move |_| s.modal.set(Some(Modal::UserSettings))/>
        </div>
    }
}
