//! Amigos, bloqueios, DMs e grupos.

use axum::Json;
use axum::extract::{Path, State};
use mental_protocol::{api::*, *};
use rusqlite::{Connection, OptionalExtension, params};

use super::*;
use crate::auth::Auth;
use crate::db::new_id;
use crate::state::AppState;
use crate::views::{self, relationship};

const GROUP_MAX: usize = 10;

fn set_rel(conn: &Connection, user: Id, other: Id, state: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO relationships(user_id, other_id, state) VALUES(?1,?2,?3)
         ON CONFLICT(user_id, other_id) DO UPDATE SET state=excluded.state",
        params![user, other, state],
    )?;
    Ok(())
}

fn drop_rel(conn: &Connection, user: Id, other: Id) -> Result<()> {
    conn.execute("DELETE FROM relationships WHERE user_id=?1 AND other_id=?2", [user, other])?;
    Ok(())
}

/// Envia a cada lado o estado atual da relação.
fn notify(st: &AppState, a: Id, b: Id) {
    for (me, other) in [(a, b), (b, a)] {
        let ev = {
            let conn = st.db.lock();
            match relationship(&conn, me, other) {
                Some(state) => views::load_user(&conn, &st.hub, other)
                    .ok()
                    .map(|user| ServerEvent::RelationshipUpdate(Relationship { user, state })),
                None => Some(ServerEvent::RelationshipRemove { user_id: other }),
            }
        };
        if let Some(ev) = ev {
            st.hub.send_user(me, ev);
        }
    }
}

pub async fn add_friend(State(st): S, a: Auth, Json(req): Json<AddFriend>) -> Ok_ {
    let other;
    {
        let conn = st.db.lock();
        let name = req.username.trim().trim_start_matches('@');
        other = conn
            .query_row("SELECT id FROM users WHERE username=?1 AND deleted=0", [name], |r| r.get::<_, Id>(0))
            .optional()?
            .ok_or_else(|| Error::bad("Nenhum usuário com esse nome."))?;
        if other == a.user_id {
            return Err(Error::bad("Você não pode adicionar a si mesmo."));
        }
        match (relationship(&conn, a.user_id, other), relationship(&conn, other, a.user_id)) {
            (Some(FriendState::Friend), _) => return Err(Error::conflict("Vocês já são amigos.")),
            (Some(FriendState::Blocked), _) => return Err(Error::bad("Desbloqueie essa pessoa primeiro.")),
            (_, Some(FriendState::Blocked)) => return Err(Error::bad("Não foi possível enviar o pedido.")),
            (Some(FriendState::Incoming), _) => {
                set_rel(&conn, a.user_id, other, "friend")?;
                set_rel(&conn, other, a.user_id, "friend")?;
            }
            _ => {
                set_rel(&conn, a.user_id, other, "outgoing")?;
                set_rel(&conn, other, a.user_id, "incoming")?;
            }
        }
    }
    notify(&st, a.user_id, other);
    done()
}

pub async fn accept_friend(State(st): S, a: Auth, Path(user): Path<Id>) -> Ok_ {
    {
        let conn = st.db.lock();
        if relationship(&conn, a.user_id, user) != Some(FriendState::Incoming) {
            return Err(Error::not_found());
        }
        set_rel(&conn, a.user_id, user, "friend")?;
        set_rel(&conn, user, a.user_id, "friend")?;
    }
    notify(&st, a.user_id, user);
    done()
}

pub async fn remove_friend(State(st): S, a: Auth, Path(user): Path<Id>) -> Ok_ {
    {
        let conn = st.db.lock();
        if relationship(&conn, a.user_id, user) != Some(FriendState::Blocked) {
            drop_rel(&conn, a.user_id, user)?;
        }
        if relationship(&conn, user, a.user_id) != Some(FriendState::Blocked) {
            drop_rel(&conn, user, a.user_id)?;
        }
    }
    notify(&st, a.user_id, user);
    done()
}

pub async fn block(State(st): S, a: Auth, Path(user): Path<Id>) -> Ok_ {
    if user == a.user_id {
        return Err(Error::bad("Você não pode bloquear a si mesmo."));
    }
    {
        let conn = st.db.lock();
        views::load_user(&conn, &st.hub, user)?;
        set_rel(&conn, a.user_id, user, "blocked")?;
        if relationship(&conn, user, a.user_id) != Some(FriendState::Blocked) {
            drop_rel(&conn, user, a.user_id)?;
        }
    }
    notify(&st, a.user_id, user);
    done()
}

pub async fn unblock(State(st): S, a: Auth, Path(user): Path<Id>) -> Ok_ {
    {
        let conn = st.db.lock();
        conn.execute(
            "DELETE FROM relationships WHERE user_id=?1 AND other_id=?2 AND state='blocked'",
            [a.user_id, user],
        )?;
    }
    notify(&st, a.user_id, user);
    done()
}

pub fn blocked_between(conn: &Connection, a: Id, b: Id) -> bool {
    relationship(conn, a, b) == Some(FriendState::Blocked) || relationship(conn, b, a) == Some(FriendState::Blocked)
}

fn can_message(conn: &Connection, a: Id, b: Id) -> Result<()> {
    if blocked_between(conn, a, b) {
        return Err(Error::forbidden());
    }
    if relationship(conn, a, b) == Some(FriendState::Friend) {
        return Ok(());
    }
    conn.query_row(
        "SELECT 1 FROM members x JOIN members y ON x.guild_id=y.guild_id WHERE x.user_id=?1 AND y.user_id=?2",
        [a, b],
        |_| Ok(()),
    )
    .optional()?
    .ok_or_else(|| Error::new(axum::http::StatusCode::FORBIDDEN, "forbidden", "Vocês precisam ser amigos ou ter um servidor em comum."))
}

pub async fn create_dm(State(st): S, a: Auth, Json(req): Json<CreateDm>) -> Result<Json<Channel>> {
    let mut others = req.user_ids.clone();
    others.sort_unstable();
    others.dedup();
    others.retain(|u| *u != a.user_id);
    if others.is_empty() || others.len() + 1 > GROUP_MAX {
        return Err(Error::bad(format!("Um grupo tem de 2 a {GROUP_MAX} pessoas.")));
    }
    let channel = {
        let conn = st.db.lock();
        if let [other] = others[..] {
            can_message(&conn, a.user_id, other)?;
            let existing: Option<Id> = conn
                .query_row(
                    "SELECT c.id FROM channels c JOIN recipients x ON x.channel_id=c.id AND x.user_id=?1
                     JOIN recipients y ON y.channel_id=c.id AND y.user_id=?2 WHERE c.kind='dm'",
                    [a.user_id, other],
                    |r| r.get(0),
                )
                .optional()?;
            match existing {
                Some(id) => {
                    conn.execute("UPDATE recipients SET hidden=0 WHERE channel_id=?1 AND user_id=?2", [id, a.user_id])?;
                    id
                }
                None => {
                    let id = new_id();
                    conn.execute("INSERT INTO channels(id, kind, name) VALUES(?1,'dm','')", [id])?;
                    for u in [a.user_id, other] {
                        conn.execute("INSERT INTO recipients(channel_id, user_id) VALUES(?1,?2)", [id, u])?;
                    }
                    id
                }
            }
        } else {
            for &o in &others {
                if relationship(&conn, a.user_id, o) != Some(FriendState::Friend) {
                    return Err(Error::bad("Só é possível criar grupos com amigos."));
                }
            }
            let name = clean_opt(req.name.as_deref().unwrap_or(""), 50, "Nome do grupo")?;
            let id = new_id();
            conn.execute(
                "INSERT INTO channels(id, kind, name, owner_id) VALUES(?1,'group',?2,?3)",
                params![id, name, a.user_id],
            )?;
            for u in others.iter().copied().chain([a.user_id]) {
                conn.execute("INSERT INTO recipients(channel_id, user_id) VALUES(?1,?2)", [id, u])?;
            }
            id
        }
    };
    let ch = views::load_dm(&st.db.lock(), &st.hub, channel)?;
    st.hub.send_user(a.user_id, ServerEvent::ChannelSync(Box::new(ch.clone())));
    if ch.kind == ChannelKind::Group {
        views::sync_dm(&st, channel);
    }
    Ok(Json(ch))
}

pub async fn close_dm(State(st): S, a: Auth, Path(channel): Path<Id>) -> Ok_ {
    let ch = views::channel_access(&st.db.lock(), channel, a.user_id)?.0;
    match ch.kind {
        ChannelKind::Dm => {
            st.db.lock().execute(
                "UPDATE recipients SET hidden=1 WHERE channel_id=?1 AND user_id=?2",
                [channel, a.user_id],
            )?;
            st.hub.send_user(a.user_id, ServerEvent::ChannelRemove { channel_id: channel });
        }
        ChannelKind::Group => remove_member(&st, channel, a.user_id)?,
        _ => return Err(Error::bad("Isso não é uma conversa privada.")),
    }
    done()
}

fn group(conn: &Connection, channel: Id, user: Id) -> Result<Channel> {
    let (ch, _) = views::channel_access(conn, channel, user)?;
    if ch.kind != ChannelKind::Group {
        return Err(Error::bad("Isso não é um grupo."));
    }
    Ok(ch)
}

pub async fn rename_group(State(st): S, a: Auth, Path(channel): Path<Id>, Json(req): Json<UpdateChannel>) -> Ok_ {
    {
        let conn = st.db.lock();
        group(&conn, channel, a.user_id)?;
        let name = clean_opt(req.name.as_deref().unwrap_or(""), 50, "Nome do grupo")?;
        conn.execute("UPDATE channels SET name=?1 WHERE id=?2", params![name, channel])?;
    }
    views::sync_dm(&st, channel);
    done()
}

pub async fn add_to_group(State(st): S, a: Auth, Path((channel, user)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        group(&conn, channel, a.user_id)?;
        if relationship(&conn, a.user_id, user) != Some(FriendState::Friend) {
            return Err(Error::bad("Só é possível adicionar amigos."));
        }
        if views::recipients(&conn, channel)?.len() >= GROUP_MAX {
            return Err(Error::bad("O grupo está cheio."));
        }
        conn.execute("INSERT OR IGNORE INTO recipients(channel_id, user_id) VALUES(?1,?2)", [channel, user])?;
    }
    views::sync_dm(&st, channel);
    views::system_message(&st, channel, user, MessageKind::Join, "");
    done()
}

pub async fn remove_from_group(State(st): S, a: Auth, Path((channel, user)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        let ch = group(&conn, channel, a.user_id)?;
        if user != a.user_id && ch.owner_id != Some(a.user_id) {
            return Err(Error::forbidden());
        }
    }
    remove_member(&st, channel, user)?;
    done()
}

fn remove_member(st: &AppState, channel: Id, user: Id) -> Result<()> {
    crate::voice::leave_channel(st, user, channel);
    let empty = {
        let conn = st.db.lock();
        conn.execute("DELETE FROM recipients WHERE channel_id=?1 AND user_id=?2", [channel, user])?;
        let left = views::recipients(&conn, channel)?;
        if left.is_empty() {
            conn.execute("DELETE FROM channels WHERE id=?1", [channel])?;
            true
        } else {
            // passa a liderança adiante
            conn.execute(
                "UPDATE channels SET owner_id=?1 WHERE id=?2 AND owner_id=?3",
                [left[0], channel, user],
            )?;
            false
        }
    };
    st.hub.send_user(user, ServerEvent::ChannelRemove { channel_id: channel });
    if !empty {
        views::sync_dm(st, channel);
    }
    Ok(())
}
