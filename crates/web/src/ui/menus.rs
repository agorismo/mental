//! Itens dos menus de contexto (usuário, canal, servidor, mensagem).

use gloo_net::http::Method;
use leptos::prelude::*;
use mental_protocol::*;
use serde_json::json;

use crate::store::{MenuItem, Modal, Panel, Store};
use crate::{platform, voice};

/// Posição do cargo mais alto de um membro.
fn rank(g: &Guild, user: Id) -> i64 {
    if g.owner_id == user {
        return i64::MAX;
    }
    let Some(m) = g.members.iter().find(|m| m.user.id == user) else { return 0 };
    g.roles.iter().filter(|r| m.roles.contains(&r.id)).map(|r| r.position).max().unwrap_or(0)
}

pub fn user_menu(s: Store, user: Id, guild: Option<Id>) -> Vec<MenuItem> {
    let me = s.my_id();
    let mut items = vec![MenuItem::new("Ver perfil", move || s.modal.set(Some(Modal::Profile(user))))];
    if user != me {
        items.push(MenuItem::new("Enviar mensagem", move || s.open_dm(user)));
        items.push(MenuItem::new("Ligar", move || call_user(s, user)));
        let rel = s.relationships.get_untracked().into_iter().find(|r| r.user.id == user).map(|r| r.state);
        match rel {
            None => items.push(MenuItem::new("Adicionar amigo", move || {
                if let Some(u) = s.find_user(user) {
                    s.send(Method::POST, "/friends".into(), Some(json!({ "username": u.username })));
                    s.toast("Pedido de amizade enviado.", false);
                }
            })),
            Some(FriendState::Friend) => items.push(
                MenuItem::new("Remover amigo", move || {
                    s.confirm("Remover amigo", "Tem certeza?", "Remover", move || {
                        s.send(Method::DELETE, format!("/friends/{user}"), None)
                    })
                })
                .danger(),
            ),
            _ => {}
        }
        if rel == Some(FriendState::Blocked) {
            items.push(MenuItem::new("Desbloquear", move || s.send(Method::DELETE, format!("/blocks/{user}"), None)));
        } else {
            items.push(
                MenuItem::new("Bloquear", move || {
                    s.confirm("Bloquear", "Essa pessoa não poderá mais falar com você.", "Bloquear", move || {
                        s.send(Method::PUT, format!("/blocks/{user}"), None)
                    })
                })
                .danger(),
            );
        }
    }

    let Some(g) = guild.and_then(|g| s.guilds.get_untracked().into_iter().find(|x| x.id == g)) else { return items };
    let Some(member) = g.members.iter().find(|m| m.user.id == user).cloned() else { return items };
    let gid = g.id;
    let p = g.my_perms;
    let above = user != me && rank(&g, me) > rank(&g, user);
    let base = format!("/guilds/{gid}/members/{user}");

    if (user == me && p.has(Perms::CHANGE_NICKNAME)) || (above && p.has(Perms::MANAGE_NICKNAMES)) {
        let (url, current) = (base.clone(), member.nickname.clone().unwrap_or_default());
        items.push(MenuItem::new("Mudar apelido", move || {
            let url = url.clone();
            s.prompt("Mudar apelido", "Apelido (vazio remove)", current.clone(), "Salvar", move |v| {
                s.send(Method::PATCH, url.clone(), Some(json!({ "nickname": v })))
            })
        }));
    }

    // voz
    if let Some(vs) = s.voice_states.get_untracked().get(&user).filter(|v| v.guild_id == Some(gid)) {
        if p.has(Perms::MUTE_MEMBERS) && (above || user == me) {
            let (url, on) = (base.clone(), vs.server_mute);
            items.push(
                MenuItem::new("Silenciar no servidor", move || {
                    s.send(Method::PATCH, url.clone(), Some(json!({ "server_mute": !on })))
                })
                .checked(on),
            );
        }
        if p.has(Perms::DEAFEN_MEMBERS) && (above || user == me) {
            let (url, on) = (base.clone(), vs.server_deaf);
            items.push(
                MenuItem::new("Ensurdecer no servidor", move || {
                    s.send(Method::PATCH, url.clone(), Some(json!({ "server_deaf": !on })))
                })
                .checked(on),
            );
        }
        if p.has(Perms::MOVE_MEMBERS) && (above || user == me) {
            for c in g.channels.iter().filter(|c| c.kind == ChannelKind::Voice && c.id != vs.channel_id) {
                let (url, target) = (base.clone(), c.id);
                items.push(MenuItem::new(format!("Mover para {}", c.name), move || {
                    s.send(Method::PATCH, url.clone(), Some(json!({ "voice_channel_id": target })))
                }));
            }
            let url = base.clone();
            items.push(
                MenuItem::new("Desconectar da voz", move || {
                    s.send(Method::PATCH, url.clone(), Some(json!({ "voice_channel_id": 0 })))
                })
                .danger(),
            );
        }
    }

    if p.has(Perms::MANAGE_ROLES) {
        let my_rank = rank(&g, me);
        for r in g.roles.iter().filter(|r| r.id != gid && r.position < my_rank) {
            let has = member.roles.contains(&r.id);
            let url = format!("{base}/roles/{}", r.id);
            items.push(
                MenuItem::new(format!("Cargo: {}", r.name), move || {
                    s.send(if has { Method::DELETE } else { Method::PUT }, url.clone(), None)
                })
                .checked(has),
            );
        }
    }

    if above && p.has(Perms::MODERATE_MEMBERS) {
        if member.timeout_until.is_some() {
            let url = base.clone();
            items.push(MenuItem::new("Remover castigo", move || {
                s.send(Method::PATCH, url.clone(), Some(json!({ "timeout_secs": 0 })))
            }));
        } else {
            for (label, secs) in [("1 min", 60), ("10 min", 600), ("1 hora", 3600), ("1 dia", 86_400), ("1 semana", 604_800)] {
                let url = base.clone();
                items.push(
                    MenuItem::new(format!("Castigar por {label}"), move || {
                        s.send(Method::PATCH, url.clone(), Some(json!({ "timeout_secs": secs })))
                    })
                    .danger(),
                );
            }
        }
    }
    if above && p.has(Perms::KICK_MEMBERS) {
        let url = base.clone();
        items.push(
            MenuItem::new("Expulsar", move || {
                let url = url.clone();
                s.confirm("Expulsar membro", "A pessoa pode voltar com um novo convite.", "Expulsar", move || {
                    s.send(Method::DELETE, url.clone(), None)
                })
            })
            .danger(),
        );
    }
    if above && p.has(Perms::BAN_MEMBERS) {
        items.push(
            MenuItem::new("Banir", move || {
                s.prompt("Banir membro", "Motivo (opcional). Apaga as mensagens do último dia.", "", "Banir", move |reason| {
                    s.send(
                        Method::PUT,
                        format!("/guilds/{gid}/bans/{user}"),
                        Some(json!({ "reason": reason, "delete_message_days": 1 })),
                    )
                })
            })
            .danger(),
        );
    }
    items
}

/// Abre a DM e começa a chamada.
pub fn call_user(s: Store, user: Id) {
    s.modal.set(None);
    s.send_then(Method::POST, "/dms".into(), Some(json!({ "user_ids": [user] })), move |v| {
        if let Ok(c) = serde_json::from_value::<Channel>(v) {
            let id = c.id;
            s.upsert_dm(c);
            s.go_channel(id);
            start_call(id);
        }
    });
}

/// Entra na voz de uma DM/grupo e toca para os outros.
pub fn start_call(channel: Id) {
    voice::join(channel);
    // o toque só vale depois que o servidor registrou nossa entrada
    gloo_timers::callback::Timeout::new(600, move || {
        crate::gateway::send(ClientEvent::Ring { channel_id: channel })
    })
    .forget();
}

fn mute_item(s: Store, id: Id, label: &str) -> MenuItem {
    let on = s.prefs.get_untracked().muted.contains(&id);
    MenuItem::new(label, move || {
        s.set_prefs(|p| {
            if !p.muted.remove(&id) {
                p.muted.insert(id);
            }
        })
    })
    .checked(on)
}

pub fn channel_menu(s: Store, c: Channel) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let id = c.id;
    if c.kind.has_text() && c.kind != ChannelKind::Category {
        if let Some(last) = c.last_message_id {
            let _ = last;
            items.push(MenuItem::new("Marcar como lido", move || s.ack(id)));
        }
        items.push(mute_item(s, id, "Silenciar notificações"));
    }
    if c.kind.is_private() {
        if c.kind == ChannelKind::Group {
            let name = c.name.clone();
            items.push(MenuItem::new("Renomear grupo", move || {
                s.prompt("Renomear grupo", "Nome", name.clone(), "Salvar", move |v| {
                    s.send(Method::PATCH, format!("/dms/{id}"), Some(json!({ "name": v })))
                })
            }));
            items.push(MenuItem::new("Adicionar pessoas", move || s.modal.set(Some(Modal::NewDm { group: Some(id) }))));
        }
        let label = if c.kind == ChannelKind::Group { "Sair do grupo" } else { "Fechar conversa" };
        items.push(MenuItem::new(label, move || s.send(Method::DELETE, format!("/dms/{id}"), None)).danger());
        return items;
    }
    let guild = c.guild_id.unwrap_or(0);
    if c.my_perms.has(Perms::CREATE_INVITE) && c.kind != ChannelKind::Category && c.kind != ChannelKind::Thread {
        items.push(MenuItem::new("Convidar pessoas", move || s.modal.set(Some(Modal::Invite(id)))));
    }
    let own_thread = c.kind == ChannelKind::Thread && c.owner_id == Some(s.my_id());
    if c.my_perms.has(Perms::MANAGE_CHANNELS) || c.my_perms.has(Perms::MANAGE_ROLES) || own_thread {
        items.push(MenuItem::new("Editar canal", move || s.modal.set(Some(Modal::ChannelSettings(id)))));
    }
    if c.my_perms.has(Perms::MANAGE_CHANNELS) {
        if c.kind == ChannelKind::Category {
            for (label, kind) in [("Criar canal de texto", ChannelKind::Text), ("Criar canal de voz", ChannelKind::Voice)] {
                items.push(MenuItem::new(label, move || {
                    s.modal.set(Some(Modal::CreateChannel { guild, parent: Some(id), kind }))
                }));
            }
        }
        for (label, delta) in [("Mover para cima", -1i64), ("Mover para baixo", 1)] {
            items.push(MenuItem::new(label, move || move_channel(s, guild, id, delta)));
        }
    }
    if c.my_perms.has(Perms::MANAGE_CHANNELS) || own_thread {
        let name = c.name.clone();
        items.push(
            MenuItem::new("Excluir canal", move || {
                s.confirm("Excluir canal", format!("Excluir \"{name}\"? Isso não pode ser desfeito."), "Excluir", move || {
                    s.send(Method::DELETE, format!("/channels/{id}"), None)
                })
            })
            .danger(),
        );
    }
    items
}

/// Troca a posição com o vizinho da mesma categoria.
fn move_channel(s: Store, guild: Id, channel: Id, delta: i64) {
    let Some(g) = s.guilds.get_untracked().into_iter().find(|g| g.id == guild) else { return };
    let Some(c) = g.channels.iter().find(|c| c.id == channel) else { return };
    let category = c.kind == ChannelKind::Category;
    let mut peers: Vec<&Channel> = g
        .channels
        .iter()
        .filter(|x| x.kind != ChannelKind::Thread && (x.kind == ChannelKind::Category) == category && x.parent_id == c.parent_id)
        .collect();
    peers.sort_by_key(|x| (x.position, x.id));
    let Some(i) = peers.iter().position(|x| x.id == channel) else { return };
    let j = i as i64 + delta;
    if j < 0 || j as usize >= peers.len() {
        return;
    }
    peers.swap(i, j as usize);
    // renumera os irmãos para que posições repetidas não travem a ordem
    let start = peers.iter().map(|x| x.position).min().unwrap_or(0);
    for (n, x) in peers.iter().enumerate() {
        let position = start + n as i64;
        if x.position != position {
            s.send(Method::PATCH, format!("/channels/{}", x.id), Some(json!({ "position": position })));
        }
    }
}

pub fn guild_menu(s: Store, g: Guild) -> Vec<MenuItem> {
    let id = g.id;
    let p = g.my_perms;
    let mut items = Vec::new();
    let invite_channel = g
        .channels
        .iter()
        .find(|c| c.kind == ChannelKind::Text && c.my_perms.has(Perms::CREATE_INVITE))
        .map(|c| c.id);
    if let Some(c) = invite_channel {
        items.push(MenuItem::new("Convidar pessoas", move || s.modal.set(Some(Modal::Invite(c)))));
    }
    let manage = p.has(Perms::MANAGE_GUILD)
        || p.has(Perms::MANAGE_ROLES)
        || p.has(Perms::BAN_MEMBERS)
        || p.has(Perms::MANAGE_EMOJIS)
        || p.has(Perms::VIEW_AUDIT_LOG);
    if manage {
        items.push(MenuItem::new("Configurações do servidor", move || s.modal.set(Some(Modal::GuildSettings(id)))));
    }
    if p.has(Perms::MANAGE_CHANNELS) {
        items.push(MenuItem::new("Criar canal", move || {
            s.modal.set(Some(Modal::CreateChannel { guild: id, parent: None, kind: ChannelKind::Text }))
        }));
        items.push(MenuItem::new("Criar categoria", move || {
            s.modal.set(Some(Modal::CreateChannel { guild: id, parent: None, kind: ChannelKind::Category }))
        }));
    }
    let me = s.my_id();
    if p.has(Perms::CHANGE_NICKNAME) {
        let current = g.members.iter().find(|m| m.user.id == me).and_then(|m| m.nickname.clone()).unwrap_or_default();
        items.push(MenuItem::new("Mudar meu apelido", move || {
            s.prompt("Meu apelido", "Apelido neste servidor", current.clone(), "Salvar", move |v| {
                s.send(Method::PATCH, format!("/guilds/{id}/members/{me}"), Some(json!({ "nickname": v })))
            })
        }));
    }
    items.push(mute_item(s, id, "Silenciar servidor"));
    let channels: Vec<Id> = g.channels.iter().map(|c| c.id).collect();
    items.push(MenuItem::new("Marcar tudo como lido", move || channels.iter().for_each(|c| s.ack(*c))));
    items.push(MenuItem::new("Copiar ID", move || platform::copy(&id.to_string())));
    if g.owner_id != me {
        items.push(
            MenuItem::new("Sair do servidor", move || {
                s.confirm("Sair do servidor", "Você precisará de um convite para voltar.", "Sair", move || {
                    s.send(Method::POST, format!("/guilds/{id}/leave"), Some(json!({})))
                })
            })
            .danger(),
        );
    }
    items
}

pub fn message_menu(s: Store, m: Message) -> Vec<MenuItem> {
    let (channel, id) = (m.channel_id, m.id);
    let c = s.channel_untracked(channel);
    let perms = c.as_ref().map(|c| c.my_perms).unwrap_or_default();
    let private = c.as_ref().is_some_and(|c| c.kind.is_private());
    let mine = m.author.id == s.my_id();
    let mut items = Vec::new();
    let reply = m.clone();
    items.push(MenuItem::new("Responder", move || s.reply_to.set(Some(reply.clone()))));
    if mine && m.kind == MessageKind::Normal {
        items.push(MenuItem::new("Editar", move || s.editing.set(Some(id))));
    }
    let content = m.content.clone();
    items.push(MenuItem::new("Copiar texto", move || platform::copy(&content)));
    if private || perms.has(Perms::MANAGE_MESSAGES) {
        let pinned = m.pinned;
        items.push(MenuItem::new(if pinned { "Desafixar" } else { "Fixar" }, move || {
            let method = if pinned { Method::DELETE } else { Method::PUT };
            s.send(method, format!("/channels/{channel}/pins/{id}"), None)
        }));
    }
    let can_thread = c.as_ref().is_some_and(|c| c.kind == ChannelKind::Text) && perms.has(Perms::CREATE_THREADS);
    if can_thread && m.thread_id.is_none() {
        let name: String = m.content.chars().take(40).collect();
        items.push(MenuItem::new("Criar tópico", move || {
            s.prompt("Criar tópico", "Nome do tópico", name.clone(), "Criar", move |v| {
                s.send_then(
                    Method::POST,
                    format!("/channels/{channel}/messages/{id}/threads"),
                    Some(json!({ "name": v })),
                    move |r| {
                        if let Some(t) = r["id"].as_i64() {
                            s.go_channel(t);
                        }
                    },
                )
            })
        }));
    }
    items.push(MenuItem::new("Ver fixadas", move || s.panel.set(Some(Panel::Pins))));
    items.push(MenuItem::new("Marcar como não lida", move || {
        s.reads.update(|r| {
            r.insert(channel, ReadState { channel_id: channel, last_read: id - 1, mentions: 0 });
        });
        s.send(Method::PUT, format!("/channels/{channel}/ack/{}", id - 1), None);
    }));
    if mine || perms.has(Perms::MANAGE_MESSAGES) {
        items.push(
            MenuItem::new("Excluir mensagem", move || {
                s.confirm("Excluir mensagem", "Isso não pode ser desfeito.", "Excluir", move || {
                    s.send(Method::DELETE, format!("/channels/{channel}/messages/{id}"), None)
                })
            })
            .danger(),
        );
    }
    items
}
