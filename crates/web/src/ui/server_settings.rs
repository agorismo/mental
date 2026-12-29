//! Configurações do servidor e dos canais.

use gloo_net::http::Method;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;
use serde_json::json;

use super::common::*;
use super::menus;
use super::settings::pick_image;
use crate::store::store;
use crate::{api, platform, util};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Overview,
    Roles,
    Members,
    Emojis,
    Invites,
    Bans,
    Audit,
}

#[component]
pub fn GuildSettings(guild: Id) -> impl IntoView {
    let s = store();
    let tab = RwSignal::new(Tab::Overview);
    let Some(g) = s.guilds.with_untracked(|x| x.iter().find(|x| x.id == guild).cloned()) else { return ().into_any() };
    let p = g.my_perms;
    let tabs = [
        (Tab::Overview, "Visão geral", p.has(Perms::MANAGE_GUILD)),
        (Tab::Roles, "Cargos", p.has(Perms::MANAGE_ROLES)),
        (Tab::Members, "Membros", true),
        (Tab::Emojis, "Emojis", p.has(Perms::MANAGE_EMOJIS)),
        (Tab::Invites, "Convites", p.has(Perms::MANAGE_GUILD)),
        (Tab::Bans, "Banimentos", p.has(Perms::BAN_MEMBERS)),
        (Tab::Audit, "Auditoria", p.has(Perms::VIEW_AUDIT_LOG)),
    ];
    if let Some(first) = tabs.iter().find(|t| t.2) {
        tab.set(first.0);
    }
    view! {
        <Dialog title=g.name.clone() class="settings">
            <nav>
                {tabs.into_iter().filter(|t| t.2).map(|(t, label, _)| view! {
                    <button class:active=move || tab.get() == t on:click=move |_| tab.set(t)>{label}</button>
                }).collect_view()}
            </nav>
            <div class="pane">
                {move || match tab.get() {
                    Tab::Overview => view! { <Overview guild=guild/> }.into_any(),
                    Tab::Roles => view! { <Roles guild=guild/> }.into_any(),
                    Tab::Members => view! { <MembersTab guild=guild/> }.into_any(),
                    Tab::Emojis => view! { <Emojis guild=guild/> }.into_any(),
                    Tab::Invites => view! { <Invites guild=guild/> }.into_any(),
                    Tab::Bans => view! { <Bans guild=guild/> }.into_any(),
                    Tab::Audit => view! { <Audit guild=guild/> }.into_any(),
                }}
            </div>
        </Dialog>
    }
    .into_any()
}

#[component]
fn Overview(guild: Id) -> impl IntoView {
    let s = store();
    let current = move || s.guild(guild);
    let name = RwSignal::new(untrack(current).map(|g| g.name).unwrap_or_default());
    let owner = move || current().is_some_and(|g| g.owner_id == s.my_id());
    view! {
        <h3>"Visão geral"</h3>
        <div class="avatar-edit">
            {move || current().map(|g| match g.icon {
                Some(u) => view! { <img class="guild-icon" src=api::file(&u) alt=""/> }.into_any(),
                None => view! { <span class="guild-icon">{util::initials(&g.name)}</span> }.into_any(),
            })}
            <label class="btn">"Trocar ícone"
                <input type="file" accept="image/*" hidden on:change=move |e| pick_image(&e, move |id| {
                    s.send(Method::PATCH, format!("/guilds/{guild}"), Some(json!({ "icon": id.to_string() })))
                })/>
            </label>
            <button class="link" on:click=move |_| s.send(Method::PATCH, format!("/guilds/{guild}"), Some(json!({ "icon": "" })))>
                "Remover"
            </button>
        </div>
        <form on:submit=move |e| {
            e.prevent_default();
            s.send_then(Method::PATCH, format!("/guilds/{guild}"), Some(json!({ "name": name.get_untracked() })),
                        move |_| s.toast("Servidor salvo.", false));
        }>
            <label>"Nome do servidor"
                <input required maxlength="80" prop:value=move || name.get()
                       on:input=move |e| name.set(event_target_value(&e))/>
            </label>
            <button class="btn primary">"Salvar"</button>
        </form>
        <Show when=owner>
            <h4>"Transferir posse"</h4>
            <select on:change=move |e| {
                let Ok(user) = event_target_value(&e).parse::<Id>() else { return };
                let name = untrack(|| s.name_in(Some(guild), user));
                s.confirm("Transferir posse", format!("{name} passará a ser o dono do servidor."), "Transferir", move || {
                    s.send(Method::PATCH, format!("/guilds/{guild}"), Some(json!({ "owner_id": user })))
                });
            }>
                <option value="">"Escolha um membro"</option>
                {move || current().map(|g| g.members.iter().filter(|m| m.user.id != s.my_id()).map(|m| view! {
                    <option value=m.user.id.to_string()>{m.name().to_owned()}</option>
                }).collect_view())}
            </select>
            <h4>"Zona de perigo"</h4>
            <button class="btn danger" on:click=move |_| {
                let expected = untrack(current).map(|g| g.name).unwrap_or_default();
                s.prompt("Excluir servidor", "Digite o nome do servidor para confirmar.", "", "Excluir", move |typed| {
                    if typed == expected {
                        s.send(Method::DELETE, format!("/guilds/{guild}"), None)
                    } else {
                        s.toast("O nome não confere.", true)
                    }
                })
            }>"Excluir servidor"</button>
        </Show>
    }
}

#[component]
fn Roles(guild: Id) -> impl IntoView {
    let s = store();
    let selected = RwSignal::new(guild);
    let roles = move || s.guild(guild).map(|g| g.roles).unwrap_or_default();
    let role = Memo::new(move |_| roles().into_iter().find(|r| r.id == selected.get()));
    let ids = Memo::new(move |_| roles().iter().map(|r| r.id).collect::<Vec<_>>());
    let patch = move |body: serde_json::Value| {
        s.send(Method::PATCH, format!("/guilds/{guild}/roles/{}", selected.get_untracked()), Some(body))
    };
    view! {
        <h3>"Cargos"</h3>
        <div class="split">
            <div class="list">
                <button class="btn primary" on:click=move |_| s.send_then(
                    Method::POST, format!("/guilds/{guild}/roles"), Some(json!({})), move |v| {
                        if let Some(id) = v["id"].as_i64() { selected.set(id) }
                    })>"Novo cargo"</button>
                <For each=move || ids.get() key=|id| *id children=move |id| {
                    let r = move || roles().into_iter().find(|r| r.id == id);
                    view! {
                        <button class="role-row" class:active=move || selected.get() == id on:click=move |_| selected.set(id)>
                            <i style:background=move || r().map(|r| r.color).unwrap_or_default()></i>
                            {move || r().map(|r| r.name)}
                        </button>
                    }
                }/>
            </div>
            <div class="detail">
                {move || {
                    let id = selected.get();
                    // recria o formulário só quando muda o cargo selecionado
                    untrack(|| role.get()).map(|r| {
                        let everyone = id == guild;
                        view! {
                            {(!everyone).then(|| view! {
                                <label>"Nome"
                                    <input maxlength="60" value=r.name.clone()
                                           on:change=move |e| patch(json!({ "name": event_target_value(&e) }))/>
                                </label>
                                <label class="inline">"Cor"
                                    <input type="color" value=if r.color.is_empty() { "#99aab5".into() } else { r.color.clone() }
                                           on:change=move |e| patch(json!({ "color": event_target_value(&e) }))/>
                                    <button class="link" on:click=move |_| patch(json!({ "color": "" }))>"sem cor"</button>
                                </label>
                                <Toggle label="Mostrar separado na lista de membros"
                                    value=Signal::derive(move || role.get().is_some_and(|r| r.hoist))
                                    on_change=move |v| patch(json!({ "hoist": v }))/>
                                <Toggle label="Permitir menção a este cargo"
                                    value=Signal::derive(move || role.get().is_some_and(|r| r.mentionable))
                                    on_change=move |v| patch(json!({ "mentionable": v }))/>
                                <div class="row">
                                    <button class="btn" on:click=move |_| {
                                        let p = role.get_untracked().map(|r| r.position).unwrap_or(1);
                                        patch(json!({ "position": p + 1 }))
                                    }>"Subir"</button>
                                    <button class="btn" on:click=move |_| {
                                        let p = role.get_untracked().map(|r| r.position).unwrap_or(1);
                                        patch(json!({ "position": p - 1 }))
                                    }>"Descer"</button>
                                </div>
                            })}
                            {everyone.then(|| view! { <p class="muted">"Permissões que todos os membros têm."</p> })}
                            <h4>"Permissões"</h4>
                            {Perms::ALL_NAMED.iter().map(|&(bit, label)| view! {
                                <Toggle label=label
                                    value=Signal::derive(move || role.get().is_some_and(|r| r.permissions.has(bit)))
                                    on_change=move |on: bool| {
                                        let Some(r) = role.get_untracked() else { return };
                                        let new = if on { r.permissions | bit } else { r.permissions.without(bit) };
                                        patch(json!({ "permissions": new }))
                                    }/>
                            }).collect_view()}
                            {(!everyone).then(|| view! {
                                <button class="btn danger" on:click=move |_| s.send_then(
                                    Method::DELETE, format!("/guilds/{guild}/roles/{id}"), None,
                                    move |_| selected.set(guild))>"Excluir cargo"</button>
                            })}
                        }
                    })
                }}
            </div>
        </div>
    }
}

#[component]
fn MembersTab(guild: Id) -> impl IntoView {
    let s = store();
    let filter = RwSignal::new(String::new());
    let members = move || {
        let q = filter.get().to_lowercase();
        s.guild(guild)
            .map(|g| {
                g.members
                    .into_iter()
                    .filter(|m| m.name().to_lowercase().contains(&q) || m.user.username.contains(&q))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    view! {
        <h3>{move || format!("Membros — {}", members().len())}</h3>
        <input placeholder="Buscar" prop:value=move || filter.get() on:input=move |e| filter.set(event_target_value(&e))/>
        <ul class="people">
            {move || members().into_iter().map(|m| {
                let id = m.user.id;
                view! {
                    <li>
                        {avatar(&m.user, 32, true)}
                        <span class="two">
                            <span class="name">{m.name().to_owned()} <small>"@" {m.user.username.clone()}</small></span>
                            <small>{format!("Entrou: {}", util::day_label(m.joined_at))}</small>
                        </span>
                        <IconButton name="more" title="Ações" on_click=move |e: web_sys::MouseEvent|
                            s.open_menu(&e, menus::user_menu(s, id, Some(guild)), None)/>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

#[component]
fn Emojis(guild: Id) -> impl IntoView {
    let s = store();
    let name = RwSignal::new(String::new());
    let emojis = move || s.guild(guild).map(|g| g.emojis).unwrap_or_default();
    view! {
        <h3>"Emojis do servidor"</h3>
        <p class="muted">"Imagens de até 512 KB. Use nas mensagens como :nome:"</p>
        <div class="row">
            <input placeholder="nome_do_emoji" maxlength="32" prop:value=move || name.get()
                   on:input=move |e| name.set(event_target_value(&e))/>
            <label class="btn primary">"Enviar imagem"
                <input type="file" accept="image/*" hidden on:change=move |e| {
                    let n = name.get_untracked();
                    if n.len() < 2 { return s.toast("Dê um nome ao emoji primeiro.", true) }
                    pick_image(&e, move |id| s.send_then(Method::POST, format!("/guilds/{guild}/emojis"),
                        Some(json!({ "name": n, "upload_id": id })), move |_| name.set(String::new())));
                }/>
            </label>
        </div>
        <ul class="people">
            {move || emojis().into_iter().map(|e| {
                let id = e.id;
                view! {
                    <li>
                        <img class="emoji big" src=api::file(&e.url) alt=""/>
                        <span class="name">":" {e.name} ":"</span>
                        <IconButton name="trash" title="Excluir" class="danger"
                            on_click=move |_| s.send(Method::DELETE, format!("/guilds/{guild}/emojis/{id}"), None)/>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

/// Lista carregada da API, com função para recarregar.
fn remote<T: serde::de::DeserializeOwned + Send + Sync + Clone + 'static>(path: String) -> (RwSignal<Vec<T>>, Callback<()>) {
    let s = store();
    let data = RwSignal::new(Vec::new());
    let load = Callback::new(move |_| {
        let path = path.clone();
        spawn_local(async move {
            match api::get::<Vec<T>>(&path).await {
                Ok(v) => {
                    let _ = data.try_set(v);
                }
                Err(e) => s.fail(e),
            }
        });
    });
    load.run(());
    (data, load)
}

#[component]
fn Invites(guild: Id) -> impl IntoView {
    let s = store();
    let (list, reload) = remote::<Invite>(format!("/guilds/{guild}/invites"));
    view! {
        <h3>"Convites ativos"</h3>
        <ul class="people">
            {move || list.get().into_iter().map(|i| {
                let code = i.code.clone();
                let copy = i.code.clone();
                view! {
                    <li>
                        <span class="two">
                            <span class="name">{i.code.clone()} <small>"por " {i.inviter.display_name}</small></span>
                            <small>{format!("Usos: {}/{} · {}", i.uses,
                                if i.max_uses == 0 { "∞".to_owned() } else { i.max_uses.to_string() },
                                i.expires_at.map(|t| format!("expira {}", util::stamp(t))).unwrap_or_else(|| "não expira".into()))}</small>
                        </span>
                        <IconButton name="copy" title="Copiar link"
                            on_click=move |_| platform::copy(&format!("{}/invite/{copy}", api::base()))/>
                        <IconButton name="trash" title="Revogar" class="danger" on_click=move |_| s.send_then(
                            Method::DELETE, format!("/invites/{code}"), None, move |_| reload.run(()))/>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

#[component]
fn Bans(guild: Id) -> impl IntoView {
    let s = store();
    let (list, reload) = remote::<Ban>(format!("/guilds/{guild}/bans"));
    view! {
        <h3>"Banimentos"</h3>
        <Show when=move || list.with(Vec::is_empty)><p class="muted">"Ninguém foi banido."</p></Show>
        <ul class="people">
            {move || list.get().into_iter().map(|b| {
                let id = b.user.id;
                view! {
                    <li>
                        {avatar(&b.user, 32, false)}
                        <span class="two">
                            <span class="name">{b.user.display_name.clone()}</span>
                            <small>{if b.reason.is_empty() { "Sem motivo informado".to_owned() } else { b.reason }}</small>
                        </span>
                        <button class="btn" on:click=move |_| s.send_then(
                            Method::DELETE, format!("/guilds/{guild}/bans/{id}"), None, move |_| reload.run(()))>
                            "Revogar"
                        </button>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

fn action_label(a: &str) -> &str {
    match a {
        "guild.rename" => "renomeou o servidor",
        "guild.icon" => "mudou o ícone",
        "guild.transfer" => "transferiu a posse",
        "channel.create" => "criou o canal",
        "channel.update" => "editou o canal",
        "channel.delete" => "excluiu o canal",
        "channel.permissions" => "mudou permissões de",
        "role.create" => "criou o cargo",
        "role.update" => "editou um cargo",
        "role.delete" => "excluiu o cargo",
        "member.kick" => "expulsou",
        "member.ban" => "baniu",
        "member.unban" => "removeu o banimento de",
        "member.nickname" => "mudou o apelido de",
        "member.timeout" => "castigou",
        "member.role_add" => "deu um cargo a",
        "member.role_remove" => "tirou um cargo de",
        "member.move" => "moveu",
        "member.server_mute" => "alterou o silêncio de",
        "member.server_deaf" => "alterou a surdez de",
        "message.delete" => "apagou uma mensagem em",
        "invite.create" => "criou o convite",
        "invite.delete" => "revogou o convite",
        "emoji.create" => "adicionou o emoji",
        "emoji.delete" => "removeu um emoji",
        other => other,
    }
}

#[component]
fn Audit(guild: Id) -> impl IntoView {
    let (list, _) = remote::<AuditEntry>(format!("/guilds/{guild}/audit-log"));
    view! {
        <h3>"Registro de auditoria"</h3>
        <ul class="people">
            {move || list.get().into_iter().map(|e| {
                // alvos numéricos são ids internos sem significado para quem lê
                let target = if e.target.parse::<i64>().is_ok() { String::new() } else { e.target.clone() };
                view! {
                    <li>
                        {avatar(&e.actor, 28, false)}
                        <span class="two">
                            <span><b>{e.actor.display_name.clone()}</b> " " {action_label(&e.action).to_owned()} " " <b>{target}</b></span>
                            <small>{util::stamp(id_timestamp(e.id))}</small>
                        </span>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

// ───────────────────────── Canal ─────────────────────────

#[component]
pub fn ChannelSettings(channel: Id) -> impl IntoView {
    let s = store();
    let Some(c) = s.channel_untracked(channel) else { return ().into_any() };
    let guild = c.guild_id.unwrap_or(0);
    let name = RwSignal::new(c.name.clone());
    let topic = RwSignal::new(c.topic.clone());
    let slowmode = RwSignal::new(c.slowmode);
    let limit = RwSignal::new(c.user_limit);
    let parent = RwSignal::new(c.parent_id.unwrap_or(0));
    let target = RwSignal::new(guild);
    let kind = c.kind;
    let categories: Vec<(Id, String)> = s
        .guilds
        .with_untracked(|g| g.iter().find(|g| g.id == guild).map(|g| g.channels.clone()).unwrap_or_default())
        .into_iter()
        .filter(|c| c.kind == ChannelKind::Category)
        .map(|c| (c.id, c.name))
        .collect();
    let can_perms = c.my_perms.has(Perms::MANAGE_ROLES) && kind != ChannelKind::Thread;

    let overwrite = Memo::new(move |_| {
        let t = target.get();
        s.channel(channel)
            .and_then(|c| c.overwrites.into_iter().find(|o| o.target == t))
            .map(|o| (o.allow, o.deny))
            .unwrap_or_default()
    });
    let roles = move || s.guild(guild).map(|g| g.roles).unwrap_or_default();
    let members = move || s.guild(guild).map(|g| g.members).unwrap_or_default();
    let is_role = move |t: Id| roles().iter().any(|r| r.id == t);
    // 1 = permitir, 0 = herdar, -1 = negar
    let set = move |bit: Perms, state: i8| {
        let t = target.get_untracked();
        let (mut allow, mut deny) = overwrite.get_untracked();
        allow = allow.without(bit);
        deny = deny.without(bit);
        match state {
            1 => allow |= bit,
            -1 => deny |= bit,
            _ => {}
        }
        let kind = if untrack(|| is_role(t)) { "role" } else { "member" };
        if allow == Perms::NONE && deny == Perms::NONE {
            s.send(Method::DELETE, format!("/channels/{channel}/overwrites/{t}"), None);
        } else {
            let body = json!({ "kind": kind, "allow": allow, "deny": deny });
            s.send(Method::PUT, format!("/channels/{channel}/overwrites/{t}"), Some(body));
        }
    };
    let relevant = match kind {
        ChannelKind::Voice => vec![
            Perms::VIEW_CHANNEL, Perms::CONNECT, Perms::SPEAK, Perms::VIDEO, Perms::MUTE_MEMBERS,
            Perms::DEAFEN_MEMBERS, Perms::MOVE_MEMBERS, Perms::SEND_MESSAGES, Perms::MANAGE_CHANNELS,
        ],
        _ => vec![
            Perms::VIEW_CHANNEL, Perms::READ_HISTORY, Perms::SEND_MESSAGES, Perms::ATTACH_FILES, Perms::ADD_REACTIONS,
            Perms::MENTION_EVERYONE, Perms::MANAGE_MESSAGES, Perms::CREATE_THREADS, Perms::CREATE_INVITE,
            Perms::MANAGE_CHANNELS,
        ],
    };

    view! {
        <Dialog title=format!("Canal: {}", c.name) class="wide">
            <form on:submit=move |e| {
                e.prevent_default();
                let body = json!({
                    "name": name.get_untracked(), "topic": topic.get_untracked(),
                    "slowmode": slowmode.get_untracked(), "user_limit": limit.get_untracked(),
                    "parent_id": parent.get_untracked(),
                });
                s.send_then(Method::PATCH, format!("/channels/{channel}"), Some(body), move |_| s.toast("Canal salvo.", false));
            }>
                <label>"Nome"
                    <input required maxlength="60" prop:value=move || name.get()
                           on:input=move |e| name.set(event_target_value(&e))/>
                </label>
                {matches!(kind, ChannelKind::Text).then(|| view! {
                    <label>"Tópico"
                        <textarea rows="2" maxlength="500" prop:value=move || topic.get()
                                  on:input=move |e| topic.set(event_target_value(&e))></textarea>
                    </label>
                })}
                {kind.has_text().then(|| view! {
                    <label>"Modo lento"
                        <select on:change=move |e| slowmode.set(event_target_value(&e).parse().unwrap_or(0))>
                            {[(0, "Desligado"), (5, "5 s"), (10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min"),
                              (900, "15 min"), (3600, "1 h")].map(|(v, l)| view! {
                                <option value=v.to_string() selected=c.slowmode == v>{l}</option>
                            }).collect_view()}
                        </select>
                    </label>
                })}
                {matches!(kind, ChannelKind::Voice).then(|| view! {
                    <label>{move || match limit.get() { 0 => "Limite de pessoas: sem limite".to_owned(),
                                                         n => format!("Limite de pessoas: {n}") }}
                        <input type="range" min="0" max="99" value=c.user_limit.to_string()
                               on:input=move |e| limit.set(event_target_value(&e).parse().unwrap_or(0))/>
                    </label>
                })}
                {matches!(kind, ChannelKind::Text | ChannelKind::Voice).then(|| view! {
                    <label>"Categoria"
                        <select on:change=move |e| parent.set(event_target_value(&e).parse().unwrap_or(0))>
                            <option value="0">"Nenhuma"</option>
                            {categories.clone().into_iter().map(|(id, n)| view! {
                                <option value=id.to_string() selected=c.parent_id == Some(id)>{n}</option>
                            }).collect_view()}
                        </select>
                    </label>
                })}
                <button class="btn primary">"Salvar"</button>
            </form>

            {can_perms.then(|| view! {
                <h4>"Permissões do canal"</h4>
                <label>"Para quem"
                    <select on:change=move |e| target.set(event_target_value(&e).parse().unwrap_or(guild))>
                        <optgroup label="Cargos">
                            {move || roles().into_iter().rev().map(|r| view! {
                                <option value=r.id.to_string() selected=target.get_untracked() == r.id>{r.name}</option>
                            }).collect_view()}
                        </optgroup>
                        <optgroup label="Membros">
                            {move || members().into_iter().map(|m| view! {
                                <option value=m.user.id.to_string() selected=target.get_untracked() == m.user.id>
                                    {m.name().to_owned()}
                                </option>
                            }).collect_view()}
                        </optgroup>
                    </select>
                </label>
                <div class="overwrites">
                    {relevant.into_iter().map(|bit| {
                        let label = Perms::ALL_NAMED.iter().find(|p| p.0 == bit).map(|p| p.1).unwrap_or("");
                        let state = move || {
                            let (a, d) = overwrite.get();
                            if a.has(bit) { 1 } else if d.has(bit) { -1 } else { 0 }
                        };
                        view! {
                            <div class="tri">
                                <span>{label}</span>
                                <span class="choices3">
                                    <button type="button" title="Negar" class:no=move || state() == -1
                                            on:click=move |_| set(bit, -1)>"✕"</button>
                                    <button type="button" title="Herdar" class:mid=move || state() == 0
                                            on:click=move |_| set(bit, 0)>"/"</button>
                                    <button type="button" title="Permitir" class:yes=move || state() == 1
                                            on:click=move |_| set(bit, 1)>"✓"</button>
                                </span>
                            </div>
                        }
                    }).collect_view()}
                </div>
            })}
        </Dialog>
    }
    .into_any()
}
