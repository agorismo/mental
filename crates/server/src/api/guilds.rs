//! Servidores, cargos, moderação, convites, emojis e auditoria.

use axum::Json;
use axum::extract::{Path, State};
use mental_protocol::{api::*, *};
use rusqlite::{Connection, OptionalExtension, params};

use super::*;
use crate::auth::{Auth, random_code};
use crate::db::{new_id, now_ms};
use crate::state::AppState;
use crate::views::{self, audit, require_guild};

const MAX_GUILDS: i64 = 100;

fn guild_count(conn: &Connection, user: Id) -> Result<()> {
    let n: i64 = conn.query_row("SELECT count(*) FROM members WHERE user_id=?1", [user], |r| r.get(0))?;
    if n >= MAX_GUILDS {
        return Err(Error::bad("Você atingiu o limite de servidores."));
    }
    Ok(())
}

pub async fn create(State(st): S, a: Auth, Json(req): Json<CreateGuild>) -> Result<Json<Guild>> {
    let name = clean(&req.name, 80, "Nome do servidor")?;
    let gid = new_id();
    {
        let mut conn = st.db.lock();
        guild_count(&conn, a.user_id)?;
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO guilds(id, name, owner_id) VALUES(?1,?2,?3)", params![gid, name, a.user_id])?;
        tx.execute(
            "INSERT INTO roles(id, guild_id, name, position, permissions) VALUES(?1,?1,'@everyone',0,?2)",
            params![gid, Perms::DEFAULT.0 as i64],
        )?;
        tx.execute("INSERT INTO members(guild_id, user_id, joined_at) VALUES(?1,?2,?3)", params![gid, a.user_id, now_ms()])?;
        let (text, voice) = (new_id(), new_id());
        for (id, parent, kind, cname, pos) in [
            (text, None, "category", "Canais de texto", 1),
            (new_id(), Some(text), "text", "geral", 2),
            (voice, None, "category", "Canais de voz", 3),
            (new_id(), Some(voice), "voice", "Geral", 4),
        ] {
            tx.execute(
                "INSERT INTO channels(id, guild_id, parent_id, kind, name, position) VALUES(?1,?2,?3,?4,?5,?6)",
                params![id, gid, parent, kind, cname, pos],
            )?;
        }
        tx.commit()?;
    }
    views::sync_guild(&st, gid);
    let guild = views::load_guild(&st.db.lock(), &st.hub, gid)?;
    views::tailor(&guild, a.user_id).map(Json).ok_or_else(Error::not_found)
}

fn owner_of(conn: &Connection, guild: Id) -> Result<Id> {
    Ok(conn.query_row("SELECT owner_id FROM guilds WHERE id=?1", [guild], |r| r.get(0))?)
}

pub async fn update(State(st): S, a: Auth, Path(guild): Path<Id>, Json(req): Json<UpdateGuild>) -> Ok_ {
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::MANAGE_GUILD)?;
        if let Some(v) = &req.name {
            let v = clean(v, 80, "Nome do servidor")?;
            conn.execute("UPDATE guilds SET name=?1 WHERE id=?2", params![v, guild])?;
            audit(&conn, guild, a.user_id, "guild.rename", &v, "");
        }
        if let Some(v) = &req.icon {
            let url = super::files::own_image(&conn, a.user_id, v)?;
            conn.execute("UPDATE guilds SET icon=?1 WHERE id=?2", params![url, guild])?;
            audit(&conn, guild, a.user_id, "guild.icon", "", "");
        }
        if let Some(new_owner) = req.owner_id {
            if owner_of(&conn, guild)? != a.user_id {
                return Err(Error::forbidden());
            }
            views::member_perms(&conn, guild, new_owner)?;
            conn.execute("UPDATE guilds SET owner_id=?1 WHERE id=?2", [new_owner, guild])?;
            audit(&conn, guild, a.user_id, "guild.transfer", &new_owner.to_string(), "");
        }
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn remove(State(st): S, a: Auth, Path(guild): Path<Id>) -> Ok_ {
    let (members, channels) = {
        let conn = st.db.lock();
        views::member_perms(&conn, guild, a.user_id)?;
        if owner_of(&conn, guild)? != a.user_id {
            return Err(Error::forbidden());
        }
        let members = views::member_ids(&conn, guild)?;
        let mut s = conn.prepare("SELECT id FROM channels WHERE guild_id=?1")?;
        let channels: Vec<Id> = s.query_map([guild], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        conn.execute("DELETE FROM guilds WHERE id=?1", [guild])?;
        (members, channels)
    };
    for c in channels {
        crate::voice::close_channel(&st, c);
    }
    st.hub.send_users(members, &ServerEvent::GuildRemove { guild_id: guild });
    done()
}

fn remove_membership(st: &AppState, guild: Id, user: Id) -> Result<()> {
    crate::voice::leave_guild(st, user, guild);
    {
        let conn = st.db.lock();
        conn.execute("DELETE FROM members WHERE guild_id=?1 AND user_id=?2", [guild, user])?;
        conn.execute(
            "DELETE FROM overwrites WHERE target=?1 AND kind='member' AND channel_id IN
             (SELECT id FROM channels WHERE guild_id=?2)",
            [user, guild],
        )?;
    }
    st.hub.send_user(user, ServerEvent::GuildRemove { guild_id: guild });
    views::sync_guild(st, guild);
    Ok(())
}

pub async fn leave(State(st): S, a: Auth, Path(guild): Path<Id>) -> Ok_ {
    {
        let conn = st.db.lock();
        views::member_perms(&conn, guild, a.user_id)?;
        if owner_of(&conn, guild)? == a.user_id {
            return Err(Error::bad("Transfira a posse ou exclua o servidor antes de sair."));
        }
    }
    remove_membership(&st, guild, a.user_id)?;
    done()
}

// ───────────────────────── Hierarquia ─────────────────────────

/// Posição do cargo mais alto (o dono fica acima de todos).
fn rank(conn: &Connection, guild: Id, user: Id) -> Result<i64> {
    if owner_of(conn, guild)? == user {
        return Ok(i64::MAX);
    }
    Ok(conn.query_row(
        "SELECT IFNULL(MAX(r.position),0) FROM member_roles m JOIN roles r ON r.id=m.role_id
         WHERE m.guild_id=?1 AND m.user_id=?2",
        [guild, user],
        |r| r.get(0),
    )?)
}

/// `actor` precisa estar acima de `target` para moderá-lo.
fn outranks(conn: &Connection, guild: Id, actor: Id, target: Id) -> Result<()> {
    if actor == target || rank(conn, guild, actor)? <= rank(conn, guild, target)? {
        return Err(Error::new(
            axum::http::StatusCode::FORBIDDEN,
            "forbidden",
            "Essa pessoa tem um cargo igual ou acima do seu.",
        ));
    }
    Ok(())
}

fn username(conn: &Connection, user: Id) -> String {
    conn.query_row("SELECT username FROM users WHERE id=?1", [user], |r| r.get(0))
        .unwrap_or_else(|_| user.to_string())
}

// ───────────────────────── Cargos ─────────────────────────

fn role_position(conn: &Connection, guild: Id, role: Id) -> Result<i64> {
    Ok(conn.query_row("SELECT position FROM roles WHERE id=?1 AND guild_id=?2", [role, guild], |r| r.get(0))?)
}

pub async fn create_role(State(st): S, a: Auth, Path(guild): Path<Id>, Json(req): Json<UpdateRole>) -> Result<Json<serde_json::Value>> {
    let id = new_id();
    {
        let conn = st.db.lock();
        let mine = require_guild(&conn, guild, a.user_id, Perms::MANAGE_ROLES)?;
        let n: i64 = conn.query_row("SELECT count(*) FROM roles WHERE guild_id=?1", [guild], |r| r.get(0))?;
        if n >= 100 {
            return Err(Error::bad("Limite de cargos atingido."));
        }
        let name = clean(req.name.as_deref().unwrap_or("novo cargo"), 60, "Nome do cargo")?;
        let perms = req.permissions.unwrap_or(Perms::NONE) & mine;
        let color = clean_color(req.color.as_deref().unwrap_or(""))?;
        // novos cargos entram logo acima de @everyone
        conn.execute("UPDATE roles SET position=position+1 WHERE guild_id=?1 AND position>0", [guild])?;
        conn.execute(
            "INSERT INTO roles(id, guild_id, name, color, position, hoist, mentionable, permissions)
             VALUES(?1,?2,?3,?4,1,?5,?6,?7)",
            params![id, guild, name, color, req.hoist.unwrap_or(false), req.mentionable.unwrap_or(false), perms.0 as i64],
        )?;
        audit(&conn, guild, a.user_id, "role.create", &name, "");
    }
    views::sync_guild(&st, guild);
    Ok(Json(serde_json::json!({ "id": id })))
}

pub async fn update_role(State(st): S, a: Auth, Path((guild, role)): Path<(Id, Id)>, Json(req): Json<UpdateRole>) -> Ok_ {
    {
        let conn = st.db.lock();
        let mine = require_guild(&conn, guild, a.user_id, Perms::MANAGE_ROLES)?;
        let pos = role_position(&conn, guild, role)?;
        let my_rank = rank(&conn, guild, a.user_id)?;
        let everyone = role == guild;
        if !everyone && pos >= my_rank {
            return Err(Error::forbidden());
        }
        let set = |col: &str, v: &dyn rusqlite::ToSql| -> Result<()> {
            conn.execute(&format!("UPDATE roles SET {col}=?1 WHERE id=?2"), params![v, role])?;
            Ok(())
        };
        if let Some(v) = &req.name
            && !everyone
        {
            set("name", &clean(v, 60, "Nome do cargo")?)?;
        }
        if let Some(v) = &req.color
            && !everyone
        {
            set("color", &clean_color(v)?)?;
        }
        if let Some(v) = req.hoist
            && !everyone
        {
            set("hoist", &v)?;
        }
        if let Some(v) = req.mentionable
            && !everyone
        {
            set("mentionable", &v)?;
        }
        if let Some(v) = req.permissions {
            let old: i64 = conn.query_row("SELECT permissions FROM roles WHERE id=?1", [role], |r| r.get(0))?;
            let changed = old as u64 ^ v.0;
            if !mine.has(Perms(changed & Perms::ALL.0)) {
                return Err(Error::forbidden());
            }
            set("permissions", &((v & Perms::ALL).0 as i64))?;
        }
        if let Some(target) = req.position
            && !everyone
        {
            let target = target.max(1).min(my_rank.saturating_sub(1));
            let mut s = conn.prepare("SELECT id FROM roles WHERE guild_id=?1 AND position>0 AND id<>?2 ORDER BY position, id")?;
            let mut order: Vec<Id> = s.query_map([guild, role], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            order.insert(((target - 1) as usize).min(order.len()), role);
            for (i, r) in order.iter().enumerate() {
                conn.execute("UPDATE roles SET position=?1 WHERE id=?2", params![i as i64 + 1, r])?;
            }
        }
        audit(&conn, guild, a.user_id, "role.update", &role.to_string(), "");
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn delete_role(State(st): S, a: Auth, Path((guild, role)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::MANAGE_ROLES)?;
        if role == guild || role_position(&conn, guild, role)? >= rank(&conn, guild, a.user_id)? {
            return Err(Error::forbidden());
        }
        let name: String = conn.query_row("SELECT name FROM roles WHERE id=?1", [role], |r| r.get(0))?;
        conn.execute("DELETE FROM roles WHERE id=?1", [role])?;
        conn.execute(
            "DELETE FROM overwrites WHERE target=?1 AND channel_id IN (SELECT id FROM channels WHERE guild_id=?2)",
            [role, guild],
        )?;
        audit(&conn, guild, a.user_id, "role.delete", &name, "");
    }
    views::sync_guild(&st, guild);
    done()
}

fn assignable(conn: &Connection, guild: Id, actor: Id, target: Id, role: Id) -> Result<()> {
    require_guild(conn, guild, actor, Perms::MANAGE_ROLES)?;
    views::member_perms(conn, guild, target)?;
    if role == guild || role_position(conn, guild, role)? >= rank(conn, guild, actor)? {
        return Err(Error::forbidden());
    }
    Ok(())
}

pub async fn add_role(State(st): S, a: Auth, Path((guild, user, role)): Path<(Id, Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        assignable(&conn, guild, a.user_id, user, role)?;
        conn.execute(
            "INSERT OR IGNORE INTO member_roles(guild_id, user_id, role_id) VALUES(?1,?2,?3)",
            [guild, user, role],
        )?;
        audit(&conn, guild, a.user_id, "member.role_add", &username(&conn, user), &role.to_string());
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn remove_role(State(st): S, a: Auth, Path((guild, user, role)): Path<(Id, Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        assignable(&conn, guild, a.user_id, user, role)?;
        conn.execute("DELETE FROM member_roles WHERE guild_id=?1 AND user_id=?2 AND role_id=?3", [guild, user, role])?;
        audit(&conn, guild, a.user_id, "member.role_remove", &username(&conn, user), &role.to_string());
    }
    views::sync_guild(&st, guild);
    done()
}

// ───────────────────────── Membros ─────────────────────────

pub async fn update_member(
    State(st): S,
    a: Auth,
    Path((guild, user)): Path<(Id, Id)>,
    Json(req): Json<UpdateMember>,
) -> Ok_ {
    let me = user == a.user_id;
    {
        let conn = st.db.lock();
        views::member_perms(&conn, guild, user)?;
        let name = username(&conn, user);
        if let Some(nick) = &req.nickname {
            if me {
                require_guild(&conn, guild, a.user_id, Perms::CHANGE_NICKNAME)?;
            } else {
                require_guild(&conn, guild, a.user_id, Perms::MANAGE_NICKNAMES)?;
                outranks(&conn, guild, a.user_id, user)?;
            }
            let nick = clean_opt(nick, 32, "Apelido")?.replace('\n', " ");
            conn.execute(
                "UPDATE members SET nickname=?1 WHERE guild_id=?2 AND user_id=?3",
                params![(!nick.is_empty()).then_some(&nick), guild, user],
            )?;
            audit(&conn, guild, a.user_id, "member.nickname", &name, &nick);
        }
        if let Some(secs) = req.timeout_secs {
            require_guild(&conn, guild, a.user_id, Perms::MODERATE_MEMBERS)?;
            outranks(&conn, guild, a.user_id, user)?;
            let until = (secs > 0).then(|| now_ms() + (secs.min(28 * 86_400) as i64) * 1000);
            conn.execute(
                "UPDATE members SET timeout_until=?1 WHERE guild_id=?2 AND user_id=?3",
                params![until, guild, user],
            )?;
            audit(&conn, guild, a.user_id, "member.timeout", &name, &secs.to_string());
        }
        for (value, column, need) in [
            (req.server_mute, "server_mute", Perms::MUTE_MEMBERS),
            (req.server_deaf, "server_deaf", Perms::DEAFEN_MEMBERS),
        ] {
            if let Some(v) = value {
                require_guild(&conn, guild, a.user_id, need)?;
                if !me {
                    outranks(&conn, guild, a.user_id, user)?;
                }
                conn.execute(
                    &format!("UPDATE members SET {column}=?1 WHERE guild_id=?2 AND user_id=?3"),
                    params![v, guild, user],
                )?;
                audit(&conn, guild, a.user_id, &format!("member.{column}"), &name, if v { "on" } else { "off" });
            }
        }
        if let Some(target) = req.voice_channel_id {
            require_guild(&conn, guild, a.user_id, Perms::MOVE_MEMBERS)?;
            if !me {
                outranks(&conn, guild, a.user_id, user)?;
            }
            if target != 0 {
                let (ch, _) = views::require_channel(&conn, target, a.user_id, Perms::CONNECT)?;
                if ch.guild_id != Some(guild) || ch.kind != ChannelKind::Voice {
                    return Err(Error::bad("Canal de voz inválido."));
                }
            }
            audit(&conn, guild, a.user_id, "member.move", &name, &target.to_string());
        }
    }
    if let Some(target) = req.voice_channel_id {
        crate::voice::move_user(&st, guild, user, target);
    }
    if req.server_mute.is_some() || req.server_deaf.is_some() {
        crate::voice::refresh_member(&st, guild, user);
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn kick(State(st): S, a: Auth, Path((guild, user)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::KICK_MEMBERS)?;
        views::member_perms(&conn, guild, user)?;
        outranks(&conn, guild, a.user_id, user)?;
        audit(&conn, guild, a.user_id, "member.kick", &username(&conn, user), "");
    }
    remove_membership(&st, guild, user)?;
    done()
}

pub async fn ban(State(st): S, a: Auth, Path((guild, user)): Path<(Id, Id)>, Json(req): Json<CreateBan>) -> Ok_ {
    let deleted: Vec<(Id, Id)>;
    let was_member;
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::BAN_MEMBERS)?;
        views::load_user(&conn, &st.hub, user)?;
        was_member = views::member_perms(&conn, guild, user).is_ok();
        if was_member {
            outranks(&conn, guild, a.user_id, user)?;
        } else if user == a.user_id || user == owner_of(&conn, guild)? {
            return Err(Error::forbidden());
        }
        let reason = clean_opt(&req.reason, 300, "Motivo")?;
        conn.execute(
            "INSERT OR REPLACE INTO bans(guild_id, user_id, reason) VALUES(?1,?2,?3)",
            params![guild, user, reason],
        )?;
        let days = req.delete_message_days.min(7) as i64;
        deleted = if days > 0 {
            let cutoff = (now_ms() - days * 86_400_000 - EPOCH_MS) << 12;
            let mut s = conn.prepare(
                "SELECT m.channel_id, m.id FROM messages m JOIN channels c ON c.id=m.channel_id
                 WHERE c.guild_id=?1 AND m.author_id=?2 AND m.id>?3",
            )?;
            let v: Vec<(Id, Id)> = s
                .query_map([guild, user, cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (_, m) in &v {
                conn.execute("DELETE FROM messages WHERE id=?1", [m])?;
            }
            v
        } else {
            Vec::new()
        };
        audit(&conn, guild, a.user_id, "member.ban", &username(&conn, user), &reason);
    }
    for (channel_id, message_id) in deleted {
        let audience = views::channel_audience(&st.db.lock(), &st.hub, channel_id).unwrap_or_default();
        st.hub.send_users(audience, &ServerEvent::MessageDelete { channel_id, message_id });
    }
    if was_member {
        remove_membership(&st, guild, user)?;
    }
    done()
}

pub async fn unban(State(st): S, a: Auth, Path((guild, user)): Path<(Id, Id)>) -> Ok_ {
    let conn = st.db.lock();
    require_guild(&conn, guild, a.user_id, Perms::BAN_MEMBERS)?;
    conn.execute("DELETE FROM bans WHERE guild_id=?1 AND user_id=?2", [guild, user])?;
    audit(&conn, guild, a.user_id, "member.unban", &username(&conn, user), "");
    done()
}

pub async fn bans(State(st): S, a: Auth, Path(guild): Path<Id>) -> Result<Json<Vec<Ban>>> {
    let conn = st.db.lock();
    require_guild(&conn, guild, a.user_id, Perms::BAN_MEMBERS)?;
    let mut s = conn.prepare("SELECT user_id, reason FROM bans WHERE guild_id=?1")?;
    let rows: Vec<(Id, String)> = s.query_map([guild], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (u, reason) in rows {
        out.push(Ban { user: views::load_user(&conn, &st.hub, u)?, reason });
    }
    Ok(Json(out))
}

// ───────────────────────── Convites ─────────────────────────

fn load_invite(st: &AppState, conn: &Connection, code: &str) -> Result<Invite> {
    let (gid, channel_id, inviter, uses, max_uses, expires_at): (Id, Id, Id, u32, u32, Option<i64>) = conn
        .query_row(
            "SELECT guild_id, channel_id, inviter_id, uses, max_uses, expires_at FROM invites WHERE code=?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?
        .ok_or_else(|| Error::new(axum::http::StatusCode::NOT_FOUND, "invalid_invite", "Convite inválido ou expirado."))?;
    if expires_at.is_some_and(|e| e < now_ms()) || (max_uses > 0 && uses >= max_uses) {
        conn.execute("DELETE FROM invites WHERE code=?1", [code])?;
        return Err(Error::new(axum::http::StatusCode::NOT_FOUND, "invalid_invite", "Convite inválido ou expirado."));
    }
    let (guild_name, guild_icon): (String, Option<String>) =
        conn.query_row("SELECT name, icon FROM guilds WHERE id=?1", [gid], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(Invite {
        code: code.to_owned(),
        guild_id: gid,
        guild_name,
        guild_icon,
        channel_id,
        inviter: views::load_user(conn, &st.hub, inviter)?,
        uses,
        max_uses,
        expires_at,
        member_count: conn.query_row("SELECT count(*) FROM members WHERE guild_id=?1", [gid], |r| r.get(0))?,
    })
}

pub async fn create_invite(State(st): S, a: Auth, Path(channel): Path<Id>, Json(req): Json<CreateInvite>) -> Result<Json<Invite>> {
    let conn = st.db.lock();
    let (ch, _) = views::require_channel(&conn, channel, a.user_id, Perms::CREATE_INVITE)?;
    let guild = ch.guild_id.ok_or_else(|| Error::bad("Convites são apenas para servidores."))?;
    let code = random_code(8);
    let expires = (req.max_age > 0).then(|| now_ms() + (req.max_age.min(365 * 86_400) as i64) * 1000);
    conn.execute(
        "INSERT INTO invites(code, guild_id, channel_id, inviter_id, max_uses, expires_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![code, guild, channel, a.user_id, req.max_uses.min(1000), expires],
    )?;
    audit(&conn, guild, a.user_id, "invite.create", &code, "");
    Ok(Json(load_invite(&st, &conn, &code)?))
}

pub async fn invites(State(st): S, a: Auth, Path(guild): Path<Id>) -> Result<Json<Vec<Invite>>> {
    let conn = st.db.lock();
    require_guild(&conn, guild, a.user_id, Perms::MANAGE_GUILD)?;
    let mut s = conn.prepare("SELECT code FROM invites WHERE guild_id=?1")?;
    let codes: Vec<String> = s.query_map([guild], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Json(codes.iter().filter_map(|c| load_invite(&st, &conn, c).ok()).collect()))
}

pub async fn invite_info(State(st): S, a: Auth, Path(code): Path<String>) -> Result<Json<Invite>> {
    if !st.limiter.check(&format!("invite:{}", a.user_id), 30, std::time::Duration::from_secs(60)) {
        return Err(Error::rate_limited("Muitas tentativas."));
    }
    let conn = st.db.lock();
    Ok(Json(load_invite(&st, &conn, &code)?))
}

pub async fn accept_invite(State(st): S, a: Auth, Path(code): Path<String>) -> Result<Json<serde_json::Value>> {
    if !st.limiter.check(&format!("invite:{}", a.user_id), 30, std::time::Duration::from_secs(60)) {
        return Err(Error::rate_limited("Muitas tentativas."));
    }
    let (guild, channel, joined, system_channel) = {
        let conn = st.db.lock();
        let inv = load_invite(&st, &conn, &code)?;
        let banned = conn
            .query_row("SELECT 1 FROM bans WHERE guild_id=?1 AND user_id=?2", [inv.guild_id, a.user_id], |_| Ok(()))
            .optional()?
            .is_some();
        if banned {
            return Err(Error::new(axum::http::StatusCode::FORBIDDEN, "banned", "Você foi banido deste servidor."));
        }
        let already = views::member_perms(&conn, inv.guild_id, a.user_id).is_ok();
        let mut system = None;
        if !already {
            guild_count(&conn, a.user_id)?;
            conn.execute(
                "INSERT INTO members(guild_id, user_id, joined_at) VALUES(?1,?2,?3)",
                params![inv.guild_id, a.user_id, now_ms()],
            )?;
            conn.execute("UPDATE invites SET uses=uses+1 WHERE code=?1", [&code])?;
            system = conn
                .query_row(
                    "SELECT id FROM channels WHERE guild_id=?1 AND kind='text' ORDER BY position, id LIMIT 1",
                    [inv.guild_id],
                    |r| r.get::<_, Id>(0),
                )
                .optional()?;
        }
        (inv.guild_id, inv.channel_id, !already, system)
    };
    if joined {
        views::sync_guild(&st, guild);
        if let Some(c) = system_channel {
            views::system_message(&st, c, a.user_id, MessageKind::Join, "");
        }
    }
    Ok(Json(serde_json::json!({ "guild_id": guild, "channel_id": channel })))
}

pub async fn delete_invite(State(st): S, a: Auth, Path(code): Path<String>) -> Ok_ {
    let conn = st.db.lock();
    let (guild, inviter): (Id, Id) = conn.query_row(
        "SELECT guild_id, inviter_id FROM invites WHERE code=?1",
        [&code],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if inviter != a.user_id {
        require_guild(&conn, guild, a.user_id, Perms::MANAGE_GUILD)?;
    } else {
        views::member_perms(&conn, guild, a.user_id)?;
    }
    conn.execute("DELETE FROM invites WHERE code=?1", [&code])?;
    audit(&conn, guild, a.user_id, "invite.delete", &code, "");
    done()
}

// ───────────────────────── Auditoria e emojis ─────────────────────────

pub async fn audit_log(State(st): S, a: Auth, Path(guild): Path<Id>) -> Result<Json<Vec<AuditEntry>>> {
    let conn = st.db.lock();
    require_guild(&conn, guild, a.user_id, Perms::VIEW_AUDIT_LOG)?;
    let mut s = conn.prepare(
        "SELECT id, actor_id, action, target, detail FROM audit WHERE guild_id=?1 ORDER BY id DESC LIMIT 100",
    )?;
    let rows: Vec<(Id, Id, String, String, String)> = s
        .query_map([guild], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, actor, action, target, detail) in rows {
        out.push(AuditEntry { id, actor: views::load_user(&conn, &st.hub, actor)?, action, target, detail });
    }
    Ok(Json(out))
}

pub async fn create_emoji(State(st): S, a: Auth, Path(guild): Path<Id>, Json(req): Json<CreateEmoji>) -> Ok_ {
    let name = req.name.trim().to_owned();
    if !(2..=32).contains(&name.len()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Error::bad("Nome do emoji: 2 a 32 letras, números ou sublinhado."));
    }
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::MANAGE_EMOJIS)?;
        let n: i64 = conn.query_row("SELECT count(*) FROM emojis WHERE guild_id=?1", [guild], |r| r.get(0))?;
        if n >= 100 {
            return Err(Error::bad("Limite de emojis atingido."));
        }
        let (mime, size, uploader): (String, i64, Id) = conn.query_row(
            "SELECT mime, size, uploader_id FROM uploads WHERE id=?1",
            [req.upload_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if uploader != a.user_id || !super::files::is_image(&mime) || size > 512 * 1024 {
            return Err(Error::bad("O emoji precisa ser uma imagem de até 512 KB."));
        }
        let n = conn.execute(
            "INSERT OR IGNORE INTO emojis(id, guild_id, name, upload_id) VALUES(?1,?2,?3,?4)",
            params![new_id(), guild, name, req.upload_id],
        )?;
        if n == 0 {
            return Err(Error::conflict("Já existe um emoji com esse nome."));
        }
        audit(&conn, guild, a.user_id, "emoji.create", &name, "");
    }
    views::sync_guild(&st, guild);
    done()
}

pub async fn delete_emoji(State(st): S, a: Auth, Path((guild, emoji)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        require_guild(&conn, guild, a.user_id, Perms::MANAGE_EMOJIS)?;
        conn.execute("DELETE FROM emojis WHERE id=?1 AND guild_id=?2", [emoji, guild])?;
        audit(&conn, guild, a.user_id, "emoji.delete", &emoji.to_string(), "");
    }
    views::sync_guild(&st, guild);
    done()
}
