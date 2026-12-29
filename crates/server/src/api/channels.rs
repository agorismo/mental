use axum::Json;
use axum::extract::{Path, State};
use mental_protocol::{api::*, *};
use rusqlite::{Connection, params};

use super::*;
use crate::auth::Auth;
use crate::db::new_id;
use crate::views::{self, audit, kind_str};

/// Canais de texto seguem o formato `nome-do-canal`.
fn channel_name(raw: &str, kind: ChannelKind) -> Result<String> {
    let name = clean(raw, 60, "Nome do canal")?;
    Ok(if kind == ChannelKind::Text {
        name.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
    } else {
        name
    })
}

fn check_parent(conn: &Connection, guild: Id, parent: Id) -> Result<()> {
    let p = views::channel_raw(conn, parent)?;
    if p.guild_id != Some(guild) || p.kind != ChannelKind::Category {
        return Err(Error::bad("Categoria inválida."));
    }
    Ok(())
}

pub async fn create(State(st): S, a: Auth, Path(guild): Path<Id>, Json(req): Json<CreateChannel>) -> Result<Json<Channel>> {
    if !matches!(req.kind, ChannelKind::Text | ChannelKind::Voice | ChannelKind::Category) {
        return Err(Error::bad("Tipo de canal inválido."));
    }
    let name = channel_name(&req.name, req.kind)?;
    let id = new_id();
    {
        let conn = st.db.lock();
        views::require_guild(&conn, guild, a.user_id, Perms::MANAGE_CHANNELS)?;
        let count: i64 = conn.query_row("SELECT count(*) FROM channels WHERE guild_id=?1", [guild], |r| r.get(0))?;
        if count >= 500 {
            return Err(Error::bad("Limite de canais atingido."));
        }
        let parent = req.parent_id.filter(|p| *p != 0 && req.kind != ChannelKind::Category);
        if let Some(p) = parent {
            check_parent(&conn, guild, p)?;
        }
        conn.execute(
            "INSERT INTO channels(id, guild_id, parent_id, kind, name, position)
             VALUES(?1,?2,?3,?4,?5,(SELECT IFNULL(MAX(position),0)+1 FROM channels WHERE guild_id=?2))",
            params![id, guild, parent, kind_str(req.kind), name],
        )?;
        // um canal novo herda a privacidade da categoria
        if let Some(p) = parent {
            conn.execute(
                "INSERT INTO overwrites(channel_id, target, kind, allow, deny)
                 SELECT ?1, target, kind, allow, deny FROM overwrites WHERE channel_id=?2",
                [id, p],
            )?;
        }
        if req.private {
            conn.execute(
                "INSERT OR REPLACE INTO overwrites(channel_id, target, kind, allow, deny) VALUES(?1,?2,'role',0,?3)",
                params![id, guild, Perms::VIEW_CHANNEL.0 as i64],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO overwrites(channel_id, target, kind, allow, deny) VALUES(?1,?2,'member',?3,0)",
                params![id, a.user_id, Perms::VIEW_CHANNEL.0 as i64],
            )?;
        }
        audit(&conn, guild, a.user_id, "channel.create", &name, kind_str(req.kind));
    }
    views::sync_guild(&st, guild);
    let ch = views::channel_access(&st.db.lock(), id, a.user_id)?.0;
    Ok(Json(ch))
}

pub async fn update(State(st): S, a: Auth, Path(channel): Path<Id>, Json(req): Json<UpdateChannel>) -> Ok_ {
    let guild;
    {
        let conn = st.db.lock();
        let (ch, perms) = views::channel_access(&conn, channel, a.user_id)?;
        guild = ch.guild_id.ok_or_else(|| Error::bad("Canal privado."))?;
        let own_thread = ch.kind == ChannelKind::Thread && ch.owner_id == Some(a.user_id);
        if !perms.has(Perms::MANAGE_CHANNELS) && !own_thread {
            return Err(Error::forbidden());
        }
        let set = |col: &str, v: &dyn rusqlite::ToSql| -> Result<()> {
            conn.execute(&format!("UPDATE channels SET {col}=?1 WHERE id=?2"), params![v, channel])?;
            Ok(())
        };
        if let Some(v) = &req.name {
            set("name", &channel_name(v, ch.kind)?)?;
        }
        if let Some(v) = &req.topic {
            set("topic", &clean_opt(v, 500, "Tópico")?)?;
        }
        if let Some(v) = req.slowmode {
            set("slowmode", &v.min(21_600))?;
        }
        if let Some(v) = req.user_limit {
            set("user_limit", &v.min(99))?;
        }
        if perms.has(Perms::MANAGE_CHANNELS) {
            if let Some(v) = req.position {
                set("position", &v)?;
            }
            if let Some(v) = req.parent_id
                && ch.kind != ChannelKind::Category
                && ch.kind != ChannelKind::Thread
            {
                if v != 0 {
                    check_parent(&conn, guild, v)?;
                }
                set("parent_id", &(v != 0).then_some(v))?;
            }
        }
        audit(&conn, guild, a.user_id, "channel.update", &ch.name, "");
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn remove(State(st): S, a: Auth, Path(channel): Path<Id>) -> Ok_ {
    let guild;
    let removed: Vec<Id>;
    {
        let conn = st.db.lock();
        let (ch, perms) = views::channel_access(&conn, channel, a.user_id)?;
        guild = ch.guild_id.ok_or_else(|| Error::bad("Canal privado."))?;
        let own_thread = ch.kind == ChannelKind::Thread && ch.owner_id == Some(a.user_id);
        if !perms.has(Perms::MANAGE_CHANNELS) && !own_thread {
            return Err(Error::forbidden());
        }
        let mut s = conn.prepare("SELECT id FROM channels WHERE id=?1 OR (parent_id=?1 AND kind='thread')")?;
        removed = s.query_map([channel], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        conn.execute("DELETE FROM channels WHERE parent_id=?1 AND kind='thread'", [channel])?;
        conn.execute("UPDATE channels SET parent_id=NULL WHERE parent_id=?1", [channel])?;
        conn.execute("UPDATE messages SET thread_id=NULL WHERE thread_id=?1", [channel])?;
        conn.execute("DELETE FROM channels WHERE id=?1", [channel])?;
        audit(&conn, guild, a.user_id, "channel.delete", &ch.name, kind_str(ch.kind));
    }
    for id in removed {
        crate::voice::close_channel(&st, id);
    }
    views::sync_guild(&st, guild);
    done()
}

/// Quem edita sobrescritas não pode conceder o que não tem.
fn overwrite_guard(conn: &Connection, channel: Id, user: Id) -> Result<(Channel, Perms)> {
    let (ch, perms) = views::channel_access(conn, channel, user)?;
    if ch.guild_id.is_none() || !perms.has(Perms::MANAGE_ROLES) {
        return Err(Error::forbidden());
    }
    Ok((ch, perms))
}

pub async fn set_overwrite(
    State(st): S,
    a: Auth,
    Path((channel, target)): Path<(Id, Id)>,
    Json(req): Json<SetOverwrite>,
) -> Ok_ {
    let guild;
    {
        let conn = st.db.lock();
        let (ch, mine) = overwrite_guard(&conn, channel, a.user_id)?;
        guild = ch.guild_id.ok_or_else(Error::forbidden)?;
        let allow = req.allow & Perms::ALL.without(Perms::ADMINISTRATOR);
        let deny = req.deny & Perms::ALL.without(Perms::ADMINISTRATOR);
        if !mine.has(Perms::ADMINISTRATOR) && !mine.has(allow) {
            return Err(Error::forbidden());
        }
        let table = match req.kind {
            OverwriteKind::Role => "SELECT 1 FROM roles WHERE id=?1 AND guild_id=?2",
            OverwriteKind::Member => "SELECT 1 FROM members WHERE user_id=?1 AND guild_id=?2",
        };
        conn.query_row(table, [target, guild], |_| Ok(()))?;
        let kind = if req.kind == OverwriteKind::Role { "role" } else { "member" };
        conn.execute(
            "INSERT OR REPLACE INTO overwrites(channel_id, target, kind, allow, deny) VALUES(?1,?2,?3,?4,?5)",
            params![channel, target, kind, allow.0 as i64, deny.0 as i64],
        )?;
        audit(&conn, guild, a.user_id, "channel.permissions", &ch.name, "");
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn delete_overwrite(State(st): S, a: Auth, Path((channel, target)): Path<(Id, Id)>) -> Ok_ {
    let guild;
    {
        let conn = st.db.lock();
        let (ch, _) = overwrite_guard(&conn, channel, a.user_id)?;
        guild = ch.guild_id.ok_or_else(Error::forbidden)?;
        conn.execute("DELETE FROM overwrites WHERE channel_id=?1 AND target=?2", [channel, target])?;
        audit(&conn, guild, a.user_id, "channel.permissions", &ch.name, "");
    }
    views::sync_guild(&st, guild);
    done()
}
