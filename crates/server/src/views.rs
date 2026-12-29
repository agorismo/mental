//! Leitura dos modelos no banco, cálculo de permissões e difusão de estados.

use std::collections::{HashMap, HashSet};

use mental_protocol::perms::{base_perms, channel_perms};
use mental_protocol::*;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::db::now_ms;
use crate::error::{Error, Result};
use crate::hub::Hub;
use crate::state::AppState;

pub fn status_from(s: &str) -> Status {
    match s {
        "idle" => Status::Idle,
        "dnd" => Status::Dnd,
        "invisible" => Status::Invisible,
        "offline" => Status::Offline,
        _ => Status::Online,
    }
}

pub fn status_str(s: Status) -> &'static str {
    match s {
        Status::Online => "online",
        Status::Idle => "idle",
        Status::Dnd => "dnd",
        Status::Invisible | Status::Offline => "invisible",
    }
}

pub fn kind_str(k: ChannelKind) -> &'static str {
    match k {
        ChannelKind::Text => "text",
        ChannelKind::Voice => "voice",
        ChannelKind::Category => "category",
        ChannelKind::Thread => "thread",
        ChannelKind::Dm => "dm",
        ChannelKind::Group => "group",
    }
}

fn kind_from(s: &str) -> ChannelKind {
    match s {
        "voice" => ChannelKind::Voice,
        "category" => ChannelKind::Category,
        "thread" => ChannelKind::Thread,
        "dm" => ChannelKind::Dm,
        "group" => ChannelKind::Group,
        _ => ChannelKind::Text,
    }
}

pub fn file_url(id: Id, key: &str, name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' })
        .collect();
    format!("/files/{id}/{key}/{safe}")
}

// ───────────────────────── Usuários ─────────────────────────

const USER_COLS: &str =
    "u.id, u.username, u.display_name, u.avatar, u.accent, u.bio, u.custom_status, u.status, u.deleted";

fn user_row(r: &Row, at: usize, hub: &Hub) -> rusqlite::Result<User> {
    let id: Id = r.get(at)?;
    let preferred = status_from(&r.get::<_, String>(at + 7)?);
    let deleted: bool = r.get(at + 8)?;
    let status = if deleted { Status::Offline } else { hub.presence(id, preferred) };
    Ok(User {
        id,
        username: r.get(at + 1)?,
        display_name: r.get(at + 2)?,
        avatar: r.get(at + 3)?,
        accent: r.get(at + 4)?,
        bio: r.get(at + 5)?,
        custom_status: if status == Status::Offline { String::new() } else { r.get(at + 6)? },
        status,
    })
}

pub fn load_user(conn: &Connection, hub: &Hub, id: Id) -> Result<User> {
    let mut s = conn.prepare_cached(&format!("SELECT {USER_COLS} FROM users u WHERE u.id=?1"))?;
    Ok(s.query_row([id], |r| user_row(r, 0, hub))?)
}

pub fn load_self(conn: &Connection, hub: &Hub, id: Id) -> Result<SelfUser> {
    let user = load_user(conn, hub, id)?;
    let (status, totp, custom): (String, bool, String) = conn.query_row(
        "SELECT status, totp_enabled, custom_status FROM users WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(SelfUser {
        user: User { custom_status: custom, ..user },
        preferred_status: status_from(&status),
        totp_enabled: totp,
    })
}

// ───────────────────────── Canais e permissões ─────────────────────────

const CHANNEL_COLS: &str =
    "id, guild_id, parent_id, kind, name, topic, position, slowmode, user_limit, owner_id, last_message_id";

fn channel_row(r: &Row) -> rusqlite::Result<Channel> {
    Ok(Channel {
        id: r.get(0)?,
        guild_id: r.get(1)?,
        parent_id: r.get(2)?,
        kind: kind_from(&r.get::<_, String>(3)?),
        name: r.get(4)?,
        topic: r.get(5)?,
        position: r.get(6)?,
        slowmode: r.get(7)?,
        user_limit: r.get(8)?,
        owner_id: r.get(9)?,
        last_message_id: r.get(10)?,
        overwrites: Vec::new(),
        recipients: Vec::new(),
        my_perms: Perms::NONE,
    })
}

fn overwrite_row(r: &Row, at: usize) -> rusqlite::Result<Overwrite> {
    Ok(Overwrite {
        target: r.get(at)?,
        kind: if r.get::<_, String>(at + 1)? == "member" { OverwriteKind::Member } else { OverwriteKind::Role },
        allow: Perms(r.get::<_, i64>(at + 2)? as u64),
        deny: Perms(r.get::<_, i64>(at + 3)? as u64),
    })
}

pub fn load_overwrites(conn: &Connection, channel_id: Id) -> Result<Vec<Overwrite>> {
    let mut s = conn.prepare_cached("SELECT target, kind, allow, deny FROM overwrites WHERE channel_id=?1")?;
    let v = s.query_map([channel_id], |r| overwrite_row(r, 0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

pub fn channel_raw(conn: &Connection, id: Id) -> Result<Channel> {
    let mut s = conn.prepare_cached(&format!("SELECT {CHANNEL_COLS} FROM channels WHERE id=?1"))?;
    Ok(s.query_row([id], channel_row)?)
}

pub fn recipients(conn: &Connection, channel_id: Id) -> Result<Vec<Id>> {
    let mut s = conn.prepare_cached("SELECT user_id FROM recipients WHERE channel_id=?1")?;
    let v = s.query_map([channel_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// Permissões gerais e cargos de um membro. `NotFound` se não for membro.
pub fn member_perms(conn: &Connection, guild_id: Id, user_id: Id) -> Result<(Perms, Vec<Id>)> {
    let (owner, timeout): (Id, Option<i64>) = conn
        .query_row(
            "SELECT g.owner_id, m.timeout_until FROM members m JOIN guilds g ON g.id=m.guild_id
             WHERE m.guild_id=?1 AND m.user_id=?2",
            [guild_id, user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(Error::not_found)?;
    let mut s = conn.prepare_cached(
        "SELECT r.id, r.permissions FROM roles r WHERE r.guild_id=?1 AND (r.id=?1 OR r.id IN
         (SELECT role_id FROM member_roles WHERE guild_id=?1 AND user_id=?2))",
    )?;
    let rows: Vec<(Id, i64)> = s
        .query_map([guild_id, user_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let everyone = rows.iter().find(|r| r.0 == guild_id).map(|r| Perms(r.1 as u64)).unwrap_or_default();
    let roles: Vec<Id> = rows.iter().filter(|r| r.0 != guild_id).map(|r| r.0).collect();
    let mut p = base_perms(
        owner == user_id,
        everyone,
        rows.iter().filter(|r| r.0 != guild_id).map(|r| Perms(r.1 as u64)),
    );
    if timeout.is_some_and(|t| t > now_ms()) && !p.has(Perms::ADMINISTRATOR) {
        p = timed_out(p);
    }
    Ok((p, roles))
}

fn timed_out(p: Perms) -> Perms {
    p & (Perms::VIEW_CHANNEL | Perms::READ_HISTORY)
}

/// O canal e o que `user_id` pode fazer nele. `NotFound` se não puder vê-lo.
pub fn channel_access(conn: &Connection, channel_id: Id, user_id: Id) -> Result<(Channel, Perms)> {
    let ch = channel_raw(conn, channel_id)?;
    let perms = match ch.guild_id {
        None => {
            let member = conn
                .query_row(
                    "SELECT 1 FROM recipients WHERE channel_id=?1 AND user_id=?2",
                    [channel_id, user_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !member {
                return Err(Error::not_found());
            }
            Perms::DM
        }
        Some(g) => {
            let (base, roles) = member_perms(conn, g, user_id)?;
            // tópicos herdam as sobrescritas do canal de origem
            let source = match (ch.kind, ch.parent_id) {
                (ChannelKind::Thread, Some(p)) => p,
                _ => ch.id,
            };
            let ow = load_overwrites(conn, source)?;
            channel_perms(base, g, user_id, &roles, &ow)
        }
    };
    if !perms.has(Perms::VIEW_CHANNEL) {
        return Err(Error::not_found());
    }
    Ok((ch, perms))
}

/// Exige que o usuário tenha `need` no canal.
pub fn require_channel(conn: &Connection, channel_id: Id, user_id: Id, need: Perms) -> Result<(Channel, Perms)> {
    let (ch, p) = channel_access(conn, channel_id, user_id)?;
    if !p.has(need) {
        return Err(Error::forbidden());
    }
    Ok((ch, p))
}

pub fn require_guild(conn: &Connection, guild_id: Id, user_id: Id, need: Perms) -> Result<Perms> {
    let (p, _) = member_perms(conn, guild_id, user_id)?;
    if !p.has(need) {
        return Err(Error::forbidden());
    }
    Ok(p)
}

/// Todos os usuários que podem ver o canal.
pub fn channel_audience(conn: &Connection, hub: &Hub, channel_id: Id) -> Result<Vec<Id>> {
    let ch = channel_raw(conn, channel_id)?;
    let Some(gid) = ch.guild_id else { return recipients(conn, channel_id) };
    let guild = load_guild(conn, hub, gid)?;
    let cid = if ch.kind == ChannelKind::Thread { ch.parent_id.unwrap_or(ch.id) } else { ch.id };
    let ow = load_overwrites(conn, cid)?;
    Ok(guild
        .members
        .iter()
        .filter(|m| channel_perms(perms_of(&guild, m), gid, m.user.id, &m.roles, &ow).has(Perms::VIEW_CHANNEL))
        .map(|m| m.user.id)
        .collect())
}

fn perms_of(g: &Guild, m: &Member) -> Perms {
    let everyone = g.roles.iter().find(|r| r.id == g.id).map(|r| r.permissions).unwrap_or_default();
    let p = base_perms(
        g.owner_id == m.user.id,
        everyone,
        g.roles.iter().filter(|r| m.roles.contains(&r.id)).map(|r| r.permissions),
    );
    if m.timeout_until.is_some_and(|t| t > now_ms()) && !p.has(Perms::ADMINISTRATOR) {
        timed_out(p)
    } else {
        p
    }
}

// ───────────────────────── Servidores ─────────────────────────

pub fn load_guild(conn: &Connection, hub: &Hub, id: Id) -> Result<Guild> {
    let mut guild = conn.query_row("SELECT name, icon, owner_id FROM guilds WHERE id=?1", [id], |r| {
        Ok(Guild { id, name: r.get(0)?, icon: r.get(1)?, owner_id: r.get(2)?, ..Default::default() })
    })?;

    let mut s = conn.prepare_cached(
        "SELECT id, name, color, position, hoist, mentionable, permissions FROM roles
         WHERE guild_id=?1 ORDER BY position DESC, id",
    )?;
    guild.roles = s
        .query_map([id], |r| {
            Ok(Role {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
                position: r.get(3)?,
                hoist: r.get(4)?,
                mentionable: r.get(5)?,
                permissions: Perms(r.get::<_, i64>(6)? as u64),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut s = conn.prepare_cached(&format!(
        "SELECT {CHANNEL_COLS} FROM channels WHERE guild_id=?1 ORDER BY position, id"
    ))?;
    guild.channels = s.query_map([id], channel_row)?.collect::<rusqlite::Result<_>>()?;

    let mut s = conn.prepare_cached(
        "SELECT o.channel_id, o.target, o.kind, o.allow, o.deny FROM overwrites o
         JOIN channels c ON c.id=o.channel_id WHERE c.guild_id=?1",
    )?;
    let ows: Vec<(Id, Overwrite)> = s
        .query_map([id], |r| Ok((r.get(0)?, overwrite_row(r, 1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (cid, o) in ows {
        if let Some(c) = guild.channels.iter_mut().find(|c| c.id == cid) {
            c.overwrites.push(o);
        }
    }

    let mut s = conn.prepare_cached("SELECT user_id, role_id FROM member_roles WHERE guild_id=?1")?;
    let mut roles: HashMap<Id, Vec<Id>> = HashMap::new();
    for row in s.query_map([id], |r| Ok((r.get::<_, Id>(0)?, r.get::<_, Id>(1)?)))? {
        let (u, r) = row?;
        roles.entry(u).or_default().push(r);
    }

    let mut s = conn.prepare_cached(&format!(
        "SELECT {USER_COLS}, m.nickname, m.joined_at, m.timeout_until, m.server_mute, m.server_deaf
         FROM members m JOIN users u ON u.id=m.user_id WHERE m.guild_id=?1 ORDER BY u.display_name COLLATE NOCASE"
    ))?;
    guild.members = s
        .query_map([id], |r| {
            let user = user_row(r, 0, hub)?;
            Ok(Member {
                roles: roles.get(&user.id).cloned().unwrap_or_default(),
                user,
                nickname: r.get(9)?,
                joined_at: r.get(10)?,
                timeout_until: r.get::<_, Option<i64>>(11)?.filter(|t| *t > now_ms()),
                server_mute: r.get(12)?,
                server_deaf: r.get(13)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut s = conn.prepare_cached(
        "SELECT e.id, e.name, u.id, u.key, u.name FROM emojis e JOIN uploads u ON u.id=e.upload_id
         WHERE e.guild_id=?1 ORDER BY e.name",
    )?;
    guild.emojis = s
        .query_map([id], |r| {
            Ok(Emoji {
                id: r.get(0)?,
                name: r.get(1)?,
                url: file_url(r.get(2)?, &r.get::<_, String>(3)?, &r.get::<_, String>(4)?),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(guild)
}

/// Recorta o servidor para o que `user_id` pode ver.
pub fn tailor(guild: &Guild, user_id: Id) -> Option<Guild> {
    let me = guild.members.iter().find(|m| m.user.id == user_id)?;
    let base = perms_of(guild, me);
    let mut out = guild.clone();
    out.my_perms = base;
    let by_id: HashMap<Id, &Channel> = guild.channels.iter().map(|c| (c.id, c)).collect();
    out.channels.retain_mut(|c| {
        let source = match (c.kind, c.parent_id) {
            (ChannelKind::Thread, Some(p)) => by_id.get(&p).map(|p| p.overwrites.as_slice()).unwrap_or(&[]),
            _ => c.overwrites.as_slice(),
        };
        c.my_perms = channel_perms(base, guild.id, user_id, &me.roles, source);
        c.my_perms.has(Perms::VIEW_CHANNEL)
    });
    // categorias vazias só aparecem para quem pode gerenciá-las
    let used: HashSet<Id> = out.channels.iter().filter_map(|c| c.parent_id).collect();
    out.channels.retain(|c| {
        c.kind != ChannelKind::Category || used.contains(&c.id) || c.my_perms.has(Perms::MANAGE_CHANNELS)
    });
    Some(out)
}

pub fn member_ids(conn: &Connection, guild_id: Id) -> Result<Vec<Id>> {
    let mut s = conn.prepare_cached("SELECT user_id FROM members WHERE guild_id=?1")?;
    let v = s.query_map([guild_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// Reenvia o servidor atualizado a todos os membros conectados.
pub fn sync_guild(state: &AppState, guild_id: Id) {
    let guild = {
        let conn = state.db.lock();
        load_guild(&conn, &state.hub, guild_id)
    };
    let Ok(guild) = guild else { return };
    for m in &guild.members {
        if state.hub.is_connected(m.user.id)
            && let Some(g) = tailor(&guild, m.user.id)
        {
            state.hub.send_user(m.user.id, ServerEvent::GuildSync(Box::new(g)));
        }
    }
    // quem perdeu acesso a um canal de voz é retirado dele
    crate::voice::enforce_permissions(state, guild_id);
}

// ───────────────────────── Conversas privadas ─────────────────────────

pub fn load_dm(conn: &Connection, hub: &Hub, channel_id: Id) -> Result<Channel> {
    let mut ch = channel_raw(conn, channel_id)?;
    ch.my_perms = Perms::DM;
    let mut s = conn.prepare_cached(&format!(
        "SELECT {USER_COLS} FROM recipients r JOIN users u ON u.id=r.user_id WHERE r.channel_id=?1"
    ))?;
    ch.recipients = s.query_map([channel_id], |r| user_row(r, 0, hub))?.collect::<rusqlite::Result<_>>()?;
    Ok(ch)
}

pub fn sync_dm(state: &AppState, channel_id: Id) {
    let ch = {
        let conn = state.db.lock();
        load_dm(&conn, &state.hub, channel_id)
    };
    if let Ok(ch) = ch {
        let ids: Vec<Id> = ch.recipients.iter().map(|u| u.id).collect();
        state.hub.send_users(ids, &ServerEvent::ChannelSync(Box::new(ch)));
    }
}

// ───────────────────────── Relações ─────────────────────────

pub fn load_relationships(conn: &Connection, hub: &Hub, user_id: Id) -> Result<Vec<Relationship>> {
    let mut s = conn.prepare_cached(&format!(
        "SELECT {USER_COLS}, r.state FROM relationships r JOIN users u ON u.id=r.other_id
         WHERE r.user_id=?1 ORDER BY u.display_name COLLATE NOCASE"
    ))?;
    let v = s
        .query_map([user_id], |r| {
            Ok(Relationship { user: user_row(r, 0, hub)?, state: friend_state(&r.get::<_, String>(9)?) })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

fn friend_state(s: &str) -> FriendState {
    match s {
        "friend" => FriendState::Friend,
        "incoming" => FriendState::Incoming,
        "outgoing" => FriendState::Outgoing,
        _ => FriendState::Blocked,
    }
}

pub fn relationship(conn: &Connection, user_id: Id, other: Id) -> Option<FriendState> {
    conn.query_row(
        "SELECT state FROM relationships WHERE user_id=?1 AND other_id=?2",
        [user_id, other],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .map(|s| friend_state(&s))
}

/// Quem deve saber das mudanças de perfil/presença de `user_id`.
pub fn user_audience(conn: &Connection, user_id: Id) -> Result<Vec<Id>> {
    let mut s = conn.prepare_cached(
        "SELECT m2.user_id FROM members m1 JOIN members m2 ON m2.guild_id=m1.guild_id WHERE m1.user_id=?1
         UNION SELECT user_id FROM relationships WHERE other_id=?1 AND state<>'blocked'
         UNION SELECT r2.user_id FROM recipients r1 JOIN recipients r2 ON r2.channel_id=r1.channel_id
               WHERE r1.user_id=?1
         UNION SELECT ?1",
    )?;
    let v = s.query_map([user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

pub fn broadcast_user(state: &AppState, user_id: Id) {
    let (user, audience) = {
        let conn = state.db.lock();
        let Ok(user) = load_user(&conn, &state.hub, user_id) else { return };
        (user, user_audience(&conn, user_id).unwrap_or_default())
    };
    state.hub.send_users(audience, &ServerEvent::UserUpdate(user));
}

// ───────────────────────── Mensagens ─────────────────────────

const MESSAGE_COLS: &str = "m.id, m.channel_id, m.author_id, m.kind, m.content, m.edited_at, m.reply_to,
    m.mention_everyone, m.pinned, m.thread_id, m.poll_question, m.poll_multi, c.guild_id";

pub fn message_kind_str(k: MessageKind) -> &'static str {
    match k {
        MessageKind::Normal => "normal",
        MessageKind::Join => "join",
        MessageKind::Pin => "pin",
        MessageKind::Call => "call",
        MessageKind::ThreadCreated => "thread_created",
    }
}

fn message_kind(s: &str) -> MessageKind {
    match s {
        "join" => MessageKind::Join,
        "pin" => MessageKind::Pin,
        "call" => MessageKind::Call,
        "thread_created" => MessageKind::ThreadCreated,
        _ => MessageKind::Normal,
    }
}

pub fn load_messages(conn: &Connection, hub: &Hub, ids: &[Id]) -> Result<Vec<Message>> {
    let mut users: HashMap<Id, User> = HashMap::new();
    let mut user = |id: Id| -> Result<User> {
        if let Some(u) = users.get(&id) {
            return Ok(u.clone());
        }
        let u = load_user(conn, hub, id)?;
        users.insert(id, u.clone());
        Ok(u)
    };
    let mut out = Vec::with_capacity(ids.len());
    let mut s = conn.prepare_cached(&format!(
        "SELECT {MESSAGE_COLS} FROM messages m JOIN channels c ON c.id=m.channel_id WHERE m.id=?1"
    ))?;
    for &id in ids {
        let row = s
            .query_row([id], |r| {
                Ok((
                    Message {
                        id: r.get(0)?,
                        channel_id: r.get(1)?,
                        guild_id: r.get(12)?,
                        author: User::default(),
                        kind: message_kind(&r.get::<_, String>(3)?),
                        content: r.get(4)?,
                        edited_at: r.get(5)?,
                        reply_to: None,
                        attachments: Vec::new(),
                        reactions: Vec::new(),
                        mentions: Vec::new(),
                        mention_roles: Vec::new(),
                        mention_everyone: r.get(7)?,
                        pinned: r.get(8)?,
                        poll: r.get::<_, Option<String>>(10)?.map(|q| Poll {
                            question: q,
                            multi: r.get(11).unwrap_or(false),
                            options: Vec::new(),
                        }),
                        thread_id: r.get(9)?,
                        nonce: None,
                    },
                    r.get::<_, Id>(2)?,
                    r.get::<_, Option<Id>>(6)?,
                ))
            })
            .optional()?;
        let Some((mut m, author, reply_to)) = row else { continue };
        m.author = user(author)?;

        if let Some(rid) = reply_to {
            let found: Option<(Id, String)> = conn
                .query_row("SELECT author_id, substr(content,1,200) FROM messages WHERE id=?1", [rid], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            m.reply_to = Some(match found {
                Some((a, content)) => ReplyPreview { id: rid, author: user(a)?, content },
                // a mensagem respondida foi apagada
                None => ReplyPreview { id: 0, author: User::default(), content: String::new() },
            });
        }

        let mut q = conn.prepare_cached(
            "SELECT id, name, size, mime, key FROM uploads WHERE message_id=?1 ORDER BY id",
        )?;
        m.attachments = q
            .query_map([id], |r| {
                let (aid, name): (Id, String) = (r.get(0)?, r.get(1)?);
                Ok(Attachment {
                    id: aid,
                    url: file_url(aid, &r.get::<_, String>(4)?, &name),
                    name,
                    size: r.get::<_, i64>(2)? as u64,
                    mime: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut q = conn.prepare_cached("SELECT emoji, user_id FROM reactions WHERE message_id=?1 ORDER BY rowid")?;
        for row in q.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Id>(1)?)))? {
            let (emoji, uid) = row?;
            match m.reactions.iter_mut().find(|x| x.emoji == emoji) {
                Some(x) => x.users.push(uid),
                None => m.reactions.push(Reaction { emoji, users: vec![uid] }),
            }
        }

        let mut q = conn.prepare_cached("SELECT target_id, is_role FROM mentions WHERE message_id=?1")?;
        for row in q.query_map([id], |r| Ok((r.get::<_, Id>(0)?, r.get::<_, bool>(1)?)))? {
            let (t, is_role) = row?;
            if is_role { m.mention_roles.push(t) } else { m.mentions.push(t) }
        }

        if let Some(poll) = &mut m.poll {
            let mut q = conn.prepare_cached("SELECT text FROM poll_options WHERE message_id=?1 ORDER BY idx")?;
            poll.options = q
                .query_map([id], |r| Ok(PollOption { text: r.get(0)?, voters: Vec::new() }))?
                .collect::<rusqlite::Result<_>>()?;
            let mut q = conn.prepare_cached("SELECT idx, user_id FROM poll_votes WHERE message_id=?1")?;
            for row in q.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Id>(1)?)))? {
                let (i, u) = row?;
                if let Some(o) = poll.options.get_mut(i as usize) {
                    o.voters.push(u);
                }
            }
        }
        out.push(m);
    }
    Ok(out)
}

pub fn load_message(conn: &Connection, hub: &Hub, id: Id) -> Result<Message> {
    load_messages(conn, hub, &[id])?.into_iter().next().ok_or_else(Error::not_found)
}

/// Insere uma mensagem de sistema e a distribui.
pub fn system_message(state: &AppState, channel_id: Id, author: Id, kind: MessageKind, content: &str) {
    let res = (|| -> Result<(Message, Vec<Id>)> {
        let conn = state.db.lock();
        let id = crate::db::new_id();
        conn.execute(
            "INSERT INTO messages(id, channel_id, author_id, kind, content) VALUES(?1,?2,?3,?4,?5)",
            params![id, channel_id, author, message_kind_str(kind), content],
        )?;
        conn.execute("UPDATE channels SET last_message_id=?1 WHERE id=?2", [id, channel_id])?;
        let msg = load_message(&conn, &state.hub, id)?;
        Ok((msg, channel_audience(&conn, &state.hub, channel_id)?))
    })();
    if let Ok((msg, audience)) = res {
        state.hub.send_users(audience, &ServerEvent::MessageCreate(Box::new(msg)));
    }
}

pub fn audit(conn: &Connection, guild_id: Id, actor: Id, action: &str, target: &str, detail: &str) {
    let r = conn.execute(
        "INSERT INTO audit(id, guild_id, actor_id, action, target, detail) VALUES(?1,?2,?3,?4,?5,?6)",
        params![crate::db::new_id(), guild_id, actor, action, target, detail],
    );
    if let Err(e) = r {
        tracing::warn!("auditoria: {e}");
    }
}

// ───────────────────────── Ready ─────────────────────────

pub fn ready(state: &AppState, user_id: Id) -> Result<Ready> {
    let voice_all = state.voice.all();
    let conn = state.db.lock();
    let hub = &state.hub;
    let me = load_self(&conn, hub, user_id)?;

    let mut s = conn.prepare_cached("SELECT guild_id FROM members WHERE user_id=?1 ORDER BY joined_at")?;
    let guild_ids: Vec<Id> = s.query_map([user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut guilds = Vec::new();
    for g in guild_ids {
        if let Some(g) = tailor(&load_guild(&conn, hub, g)?, user_id) {
            guilds.push(g);
        }
    }

    let mut s = conn.prepare_cached(
        "SELECT r.channel_id FROM recipients r JOIN channels c ON c.id=r.channel_id
         WHERE r.user_id=?1 AND r.hidden=0 ORDER BY IFNULL(c.last_message_id, c.id) DESC",
    )?;
    let dm_ids: Vec<Id> = s.query_map([user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let dms = dm_ids.into_iter().map(|c| load_dm(&conn, hub, c)).collect::<Result<Vec<_>>>()?;

    let mut s = conn.prepare_cached("SELECT channel_id, last_read, mentions FROM read_states WHERE user_id=?1")?;
    let read_states = s
        .query_map([user_id], |r| {
            Ok(ReadState { channel_id: r.get(0)?, last_read: r.get(1)?, mentions: r.get(2)? })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let visible: HashSet<Id> = guilds
        .iter()
        .flat_map(|g| g.channels.iter().map(|c| c.id))
        .chain(dms.iter().map(|c| c.id))
        .collect();
    let voice_states = voice_all.into_iter().filter(|v| visible.contains(&v.channel_id)).collect();

    Ok(Ready {
        me,
        guilds,
        dms,
        relationships: load_relationships(&conn, hub, user_id)?,
        read_states,
        voice_states,
        ice_servers: state.config.ice_servers.clone(),
    })
}
