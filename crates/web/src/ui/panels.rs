//! Coluna da direita: membros, fixadas, busca e tópicos.

use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;

use super::common::*;
use super::menus;
use crate::store::{Panel, Route, Store, store};
use crate::{api, markdown, util};

#[component]
pub fn RightPanel() -> impl IntoView {
    let s = store();
    let which = Memo::new(move |_| {
        let channel = s.current_channel()?;
        match s.panel.get() {
            Some(p) => Some((Some(p), channel)),
            None => {
                let show = s.prefs.with(|p| p.show_members)
                    && match s.route.get() {
                        Route::Guild(..) => true,
                        Route::Dm(c) => s.channel(c).is_some_and(|c| c.kind == ChannelKind::Group),
                        Route::Friends(_) => false,
                    };
                show.then_some((None, channel))
            }
        }
    });
    move || {
        which.get().map(|(panel, channel)| {
            let body = match panel {
                None => view! { <Members channel=channel/> }.into_any(),
                Some(Panel::Pins) => view! { <Pins channel=channel/> }.into_any(),
                Some(Panel::Search) => view! { <Search channel=channel/> }.into_any(),
                Some(Panel::Threads) => view! { <Threads channel=channel/> }.into_any(),
            };
            view! { <aside class="rightpanel" class:members=panel.is_none()>{body}</aside> }
        })
    }
}

#[derive(Clone, PartialEq)]
struct Group {
    title: String,
    members: Vec<(User, String, String, bool)>,
}

fn member_groups(s: Store, channel: Id) -> Vec<Group> {
    let Some(c) = s.channel(channel) else { return Vec::new() };
    let Some(g) = c.guild_id.and_then(|g| s.guild(g)) else {
        let members = c
            .recipients
            .iter()
            .map(|u| (u.clone(), u.display_name.clone(), String::new(), c.owner_id == Some(u.id)))
            .collect::<Vec<_>>();
        return vec![Group { title: "Membros".into(), members }];
    };
    // quem pode ver o canal
    let source = match (c.kind, c.parent_id) {
        (ChannelKind::Thread, Some(p)) => g.channels.iter().find(|x| x.id == p).map(|x| x.overwrites.clone()).unwrap_or_default(),
        _ => c.overwrites.clone(),
    };
    let everyone = g.roles.iter().find(|r| r.id == g.id).map(|r| r.permissions).unwrap_or_default();
    let visible = g.members.iter().filter(|m| {
        let base = perms::base_perms(
            g.owner_id == m.user.id,
            everyone,
            g.roles.iter().filter(|r| m.roles.contains(&r.id)).map(|r| r.permissions),
        );
        perms::channel_perms(base, g.id, m.user.id, &m.roles, &source).has(Perms::VIEW_CHANNEL)
    });

    let mut hoisted: Vec<&Role> = g.roles.iter().filter(|r| r.hoist && r.id != g.id).collect();
    hoisted.sort_by_key(|r| std::cmp::Reverse(r.position));
    let mut groups: Vec<Group> = hoisted.iter().map(|r| Group { title: r.name.clone(), members: Vec::new() }).collect();
    let mut online = Group { title: "Disponível".into(), members: Vec::new() };
    let mut offline = Group { title: "Offline".into(), members: Vec::new() };
    for m in visible {
        let color = s.color_in(Some(g.id), m.user.id);
        let entry = (m.user.clone(), m.name().to_owned(), color, g.owner_id == m.user.id);
        if m.user.status == Status::Offline {
            offline.members.push(entry);
        } else if let Some(i) = hoisted.iter().position(|r| m.roles.contains(&r.id)) {
            groups[i].members.push(entry);
        } else {
            online.members.push(entry);
        }
    }
    groups.push(online);
    groups.push(offline);
    for g in &mut groups {
        g.members.sort_by_key(|m| m.1.to_lowercase());
    }
    groups.retain(|g| !g.members.is_empty());
    groups
}

#[component]
fn Members(channel: Id) -> impl IntoView {
    let s = store();
    let groups = Memo::new(move |_| member_groups(s, channel));
    let guild = move || s.channel(channel).and_then(|c| c.guild_id);
    move || {
        let guild = untrack(guild);
        groups
            .get()
            .into_iter()
            .map(|g| {
                view! {
                    <h4>{format!("{} — {}", g.title, g.members.len())}</h4>
                    {g.members.into_iter().map(|(user, name, color, owner)| {
                        let id = user.id;
                        view! {
                            <button class="member" class:offline=user.status == Status::Offline
                                on:click=move |e| s.open_menu(&e, menus::user_menu(s, id, guild), None)
                                on:contextmenu=move |e| s.open_menu(&e, menus::user_menu(s, id, guild), None)>
                                {avatar(&user, 32, true)}
                                <span class="two">
                                    <span class="name" style:color=color>
                                        {name}
                                        {owner.then(|| view! { <span class="crown" title="Dono"><Icon name="crown" size=13/></span> })}
                                    </span>
                                    {(!user.custom_status.is_empty()).then(|| view! { <small>{user.custom_status.clone()}</small> })}
                                </span>
                            </button>
                        }
                    }).collect_view()}
                }
            })
            .collect_view()
    }
}

#[component]
fn PanelHead(#[prop(into)] title: String) -> impl IntoView {
    let s = store();
    view! {
        <header>
            <h3>{title}</h3>
            <IconButton name="x" title="Fechar" on_click=move |_| s.panel.set(None)/>
        </header>
    }
}

/// Resultado de busca ou mensagem fixada, clicável.
fn preview(s: Store, m: Message) -> impl IntoView {
    let (channel, id, guild) = (m.channel_id, m.id, m.guild_id);
    let text = markdown::plain(s, &m);
    let channel_name = s.channel_untracked(channel).map(|c| s.channel_title(&c)).unwrap_or_default();
    view! {
        <button class="preview" on:click=move |_| { s.panel.set(None); s.jump(channel, id) }>
            <div class="meta">
                <b style:color=s.color_in(guild, m.author.id)>{s.name_in(guild, m.author.id)}</b>
                <time>{util::stamp(id_timestamp(id))}</time>
            </div>
            <p>{if text.is_empty() {
                m.attachments.first().map(|a| format!("📎 {}", a.name))
                    .or_else(|| m.poll.as_ref().map(|p| format!("📊 {}", p.question))).unwrap_or_default()
            } else { text }}</p>
            <small>"# " {channel_name}</small>
        </button>
    }
}

#[component]
fn Pins(channel: Id) -> impl IntoView {
    let s = store();
    let pins = RwSignal::new(None::<Vec<Message>>);
    Effect::new(move |_| {
        // recarrega quando alguma mensagem do canal é fixada ou desafixada
        s.logs.with(|l| l.get(&channel).map(|l| l.list.iter().filter(|m| m.pinned).count()));
        spawn_local(async move {
            match api::get::<Vec<Message>>(&format!("/channels/{channel}/pins")).await {
                Ok(v) => {
                    let _ = pins.try_set(Some(v));
                }
                Err(e) => s.fail(e),
            }
        });
    });
    view! {
        <PanelHead title="Mensagens fixadas"/>
        <div class="panel-list">
            {move || pins.get().map(|list| if list.is_empty() {
                view! { <div class="empty">"Nada fixado ainda."</div> }.into_any()
            } else {
                list.into_iter().map(|m| preview(s, m)).collect_view().into_any()
            })}
        </div>
    }
}

#[component]
fn Search(channel: Id) -> impl IntoView {
    let s = store();
    let term = RwSignal::new(String::new());
    let has = RwSignal::new(String::new());
    let author = RwSignal::new(String::new());
    let everywhere = RwSignal::new(true);
    let results = RwSignal::new(None::<Vec<Message>>);
    let guild = s.channel_untracked(channel).and_then(|c| c.guild_id);
    let members = guild
        .and_then(|g| s.guilds.with_untracked(|gs| gs.iter().find(|x| x.id == g).map(|g| g.members.clone())))
        .unwrap_or_default();

    let run = move || {
        let mut q = match guild {
            Some(g) if everywhere.get_untracked() => format!("guild_id={g}"),
            _ => format!("channel_id={channel}"),
        };
        let t = term.get_untracked();
        if !t.trim().is_empty() {
            q.push_str(&format!("&q={}", String::from(js_sys::encode_uri_component(&t))));
        }
        for (k, v) in [("has", has.get_untracked()), ("author_id", author.get_untracked())] {
            if !v.is_empty() {
                q.push_str(&format!("&{k}={v}"));
            }
        }
        spawn_local(async move {
            match api::get::<Vec<Message>>(&format!("/search?{q}")).await {
                Ok(v) => {
                    let _ = results.try_set(Some(v));
                }
                Err(e) => s.fail(e),
            }
        });
    };

    view! {
        <PanelHead title="Buscar"/>
        <form class="search-form" on:submit=move |e| { e.prevent_default(); run() }>
            <input placeholder="Buscar mensagens" autofocus prop:value=move || term.get()
                   on:input=move |e| term.set(event_target_value(&e))/>
            <div class="row">
                <select on:change=move |e| has.set(event_target_value(&e))>
                    <option value="">"Qualquer tipo"</option>
                    <option value="file">"Com arquivo"</option>
                    <option value="image">"Com imagem"</option>
                    <option value="link">"Com link"</option>
                </select>
                {guild.map(|_| view! {
                    <select on:change=move |e| author.set(event_target_value(&e))>
                        <option value="">"Qualquer autor"</option>
                        {members.into_iter().map(|m| view! {
                            <option value=m.user.id.to_string()>{m.name().to_owned()}</option>
                        }).collect_view()}
                    </select>
                })}
            </div>
            {guild.map(|_| view! {
                <Toggle label="No servidor inteiro" value=everywhere on_change=move |v| everywhere.set(v)/>
            })}
            <button class="btn primary">"Buscar"</button>
        </form>
        <div class="panel-list">
            {move || results.get().map(|list| if list.is_empty() {
                view! { <div class="empty">"Nenhum resultado."</div> }.into_any()
            } else {
                list.into_iter().map(|m| preview(s, m)).collect_view().into_any()
            })}
        </div>
    }
}

#[component]
fn Threads(channel: Id) -> impl IntoView {
    let s = store();
    let list = move || {
        s.current_guild()
            .and_then(|g| s.guild(g))
            .map(|g| {
                let parent = s.channel(channel).map(|c| {
                    if c.kind == ChannelKind::Thread { c.parent_id.unwrap_or(c.id) } else { c.id }
                });
                let mut v: Vec<Channel> = g
                    .channels
                    .into_iter()
                    .filter(|c| c.kind == ChannelKind::Thread && c.parent_id == parent)
                    .collect();
                v.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.unwrap_or(c.id)));
                v
            })
            .unwrap_or_default()
    };
    view! {
        <PanelHead title="Tópicos"/>
        <div class="panel-list">
            <Show when=move || list().is_empty()>
                <div class="empty">"Nenhum tópico. Crie um pelo menu de uma mensagem."</div>
            </Show>
            {move || list().into_iter().map(|c| {
                let id = c.id;
                view! {
                    <button class="preview" on:click=move |_| { s.panel.set(None); s.go_channel(id) }>
                        <div class="meta"><Icon name="thread" size=14/><b>{c.name.clone()}</b></div>
                        <small>{format!("Atividade: {}", util::stamp(id_timestamp(c.last_message_id.unwrap_or(c.id))))}</small>
                    </button>
                }
            }).collect_view()}
        </div>
    }
}
