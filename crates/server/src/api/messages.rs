use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use mental_protocol::{api::*, *};
use rusqlite::{Connection, OptionalExtension, params};

use super::*;
use crate::auth::Auth;
use crate::db::{new_id, now_ms};
use crate::state::AppState;
use crate::views::{self, load_message, load_messages, require_channel};

#[derive(serde::Deserialize)]
pub struct Page {
    before: Option<Id>,
    after: Option<Id>,
    around: Option<Id>,
    limit: Option<u32>,
}

fn ids(conn: &Connection, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Id>> {
    let mut s = conn.prepare_cached(sql)?;
    let v = s.query_map(p, |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// Mensagens em ordem cronológica.
pub async fn list(State(st): S, a: Auth, Path(channel): Path<Id>, Query(q): Query<Page>) -> Result<Json<Vec<Message>>> {
    let conn = st.db.lock();
    require_channel(&conn, channel, a.user_id, Perms::READ_HISTORY)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    const BEFORE: &str = "SELECT id FROM messages WHERE channel_id=?1 AND id<?2 ORDER BY id DESC LIMIT ?3";
    const AFTER: &str = "SELECT id FROM messages WHERE channel_id=?1 AND id>?2 ORDER BY id LIMIT ?3";
    let list = if let Some(around) = q.around {
        let half = limit / 2;
        let mut v = ids(&conn, BEFORE, &[&channel, &around, &half])?;
        v.reverse();
        v.extend(ids(&conn, AFTER, &[&channel, &(around - 1), &(limit - half)])?);
        v
    } else if let Some(after) = q.after {
        ids(&conn, AFTER, &[&channel, &after, &limit])?
    } else {
        let mut v = ids(&conn, BEFORE, &[&channel, &q.before.unwrap_or(i64::MAX), &limit])?;
        v.reverse();
        v
    };
    Ok(Json(load_messages(&conn, &st.hub, &list)?))
}

struct Mentions {
    users: HashSet<Id>,
    roles: HashSet<Id>,
    everyone: bool,
}

/// Reconhece `<@id>`, `<@&id>`, `@everyone` e `@here`.
fn parse_mentions(content: &str) -> Mentions {
    let mut m = Mentions { users: HashSet::new(), roles: HashSet::new(), everyone: false };
    m.everyone = content.split_whitespace().any(|w| {
        let w = w.trim_end_matches(|c: char| ",.!?:;".contains(c));
        w == "@everyone" || w == "@here"
    });
    let mut rest = content;
    while let Some(i) = rest.find("<@") {
        rest = &rest[i + 2..];
        let (role, tail) = match rest.strip_prefix('&') {
            Some(t) => (true, t),
            None => (false, rest),
        };
        if let Some(end) = tail.find('>')
            && let Ok(id) = tail[..end].parse::<Id>()
        {
            if role { m.roles.insert(id) } else { m.users.insert(id) };
        }
    }
    m
}

fn audience(st: &AppState, channel: Id) -> Vec<Id> {
    views::channel_audience(&st.db.lock(), &st.hub, channel).unwrap_or_default()
}

fn publish_update(st: &AppState, channel: Id, message: Id) -> Result<Json<Message>> {
    let msg = load_message(&st.db.lock(), &st.hub, message)?;
    st.hub.send_users(audience(st, channel), &ServerEvent::MessageUpdate(Box::new(msg.clone())));
    Ok(Json(msg))
}

pub async fn create(State(st): S, a: Auth, Path(channel): Path<Id>, Json(req): Json<CreateMessage>) -> Result<Json<Message>> {
    if !st.limiter.check(&format!("msg:{}", a.user_id), 10, Duration::from_secs(8)) {
        return Err(Error::rate_limited("Você está enviando mensagens rápido demais."));
    }
    let content = req.content.trim_end().to_owned();
    if content.chars().count() > MAX_MESSAGE_LEN {
        return Err(Error::bad(format!("A mensagem passa de {MAX_MESSAGE_LEN} caracteres.")));
    }
    if content.trim().is_empty() && req.attachments.is_empty() && req.poll.is_none() {
        return Err(Error::bad("Mensagem vazia."));
    }
    if req.attachments.len() > MAX_ATTACHMENTS {
        return Err(Error::bad("Anexos demais em uma mensagem."));
    }
    let poll = match &req.poll {
        Some(p) => {
            let question = clean(&p.question, 300, "Pergunta")?;
            let options: Vec<String> = p
                .options
                .iter()
                .filter(|o| !o.trim().is_empty())
                .map(|o| clean(o, 100, "Opção"))
                .collect::<Result<_>>()?;
            if !(2..=10).contains(&options.len()) {
                return Err(Error::bad("A enquete precisa de 2 a 10 opções."));
            }
            Some((question, options, p.multi))
        }
        None => None,
    };

    let id = new_id();
    let (msg, audience, new_dm) = {
        let mut conn = st.db.lock();
        let (ch, perms) = require_channel(&conn, channel, a.user_id, Perms::SEND_MESSAGES)?;
        if !ch.kind.has_text() {
            return Err(Error::bad("Este canal não aceita mensagens."));
        }
        if !req.attachments.is_empty() && !perms.has(Perms::ATTACH_FILES) {
            return Err(Error::forbidden());
        }
        if ch.kind == ChannelKind::Dm {
            let others = views::recipients(&conn, channel)?;
            if others.iter().any(|&u| u != a.user_id && super::social::blocked_between(&conn, a.user_id, u)) {
                return Err(Error::forbidden());
            }
        }
        if ch.slowmode > 0 && !perms.has(Perms::MANAGE_MESSAGES) && !perms.has(Perms::MANAGE_CHANNELS) {
            let last: Option<Id> = conn.query_row(
                "SELECT MAX(id) FROM messages WHERE channel_id=?1 AND author_id=?2 AND kind='normal'",
                [channel, a.user_id],
                |r| r.get(0),
            )?;
            if let Some(last) = last {
                let wait = id_timestamp(last) + ch.slowmode as i64 * 1000 - now_ms();
                if wait > 0 {
                    return Err(Error::rate_limited(format!("Modo lento: aguarde {}s.", wait / 1000 + 1)));
                }
            }
        }
        if let Some(r) = req.reply_to {
            conn.query_row("SELECT 1 FROM messages WHERE id=?1 AND channel_id=?2", [r, channel], |_| Ok(()))?;
        }

        let found = parse_mentions(&content);
        let everyone = found.everyone && perms.has(Perms::MENTION_EVERYONE);
        let recipients = views::channel_audience(&conn, &st.hub, channel)?;
        let allowed: HashSet<Id> = recipients.iter().copied().collect();
        let mut mentioned: HashSet<Id> = found.users.intersection(&allowed).copied().collect();
        let mut roles = HashMap::new();
        if let Some(g) = ch.guild_id {
            for r in found.roles {
                let mentionable: Option<bool> = conn
                    .query_row("SELECT mentionable FROM roles WHERE id=?1 AND guild_id=?2", [r, g], |x| x.get(0))
                    .optional()?;
                if mentionable.is_some_and(|m| m || perms.has(Perms::MENTION_EVERYONE)) {
                    let members = ids(&conn, "SELECT user_id FROM member_roles WHERE role_id=?1", &[&r])?;
                    roles.insert(r, members);
                }
            }
        }

        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO messages(id, channel_id, author_id, content, reply_to, mention_everyone, poll_question, poll_multi)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                id,
                channel,
                a.user_id,
                content,
                req.reply_to,
                everyone,
                poll.as_ref().map(|p| &p.0),
                poll.as_ref().is_some_and(|p| p.2)
            ],
        )?;
        for att in &req.attachments {
            let n = tx.execute(
                "UPDATE uploads SET message_id=?1 WHERE id=?2 AND uploader_id=?3 AND message_id IS NULL",
                [id, *att, a.user_id],
            )?;
            if n == 0 {
                return Err(Error::bad("Anexo inválido."));
            }
        }
        if let Some((_, options, _)) = &poll {
            for (i, text) in options.iter().enumerate() {
                tx.execute("INSERT INTO poll_options(message_id, idx, text) VALUES(?1,?2,?3)", params![id, i as i64, text])?;
            }
        }
        for u in &mentioned {
            tx.execute("INSERT INTO mentions(message_id, target_id, is_role) VALUES(?1,?2,0)", [id, *u])?;
        }
        for (r, members) in &roles {
            tx.execute("INSERT OR IGNORE INTO mentions(message_id, target_id, is_role) VALUES(?1,?2,1)", [id, *r])?;
            mentioned.extend(members.iter().filter(|u| allowed.contains(u)));
        }
        if everyone || ch.kind.is_private() {
            mentioned.extend(allowed.iter().copied());
        }
        if let Some(r) = req.reply_to {
            let author: Id = tx.query_row("SELECT author_id FROM messages WHERE id=?1", [r], |x| x.get(0))?;
            if allowed.contains(&author) {
                mentioned.insert(author);
            }
        }
        mentioned.remove(&a.user_id);
        for u in &mentioned {
            tx.execute(
                "INSERT INTO read_states(user_id, channel_id, mentions) VALUES(?1,?2,1)
                 ON CONFLICT(user_id, channel_id) DO UPDATE SET mentions=mentions+1",
                [*u, channel],
            )?;
        }
        tx.execute(
            "INSERT INTO read_states(user_id, channel_id, last_read) VALUES(?1,?2,?3)
             ON CONFLICT(user_id, channel_id) DO UPDATE SET last_read=?3, mentions=0",
            [a.user_id, channel, id],
        )?;
        tx.execute("UPDATE channels SET last_message_id=?1 WHERE id=?2", [id, channel])?;
        let unhidden = tx.execute("UPDATE recipients SET hidden=0 WHERE channel_id=?1 AND hidden=1", [channel])?;
        tx.commit()?;

        let mut msg = load_message(&conn, &st.hub, id)?;
        msg.nonce = req.nonce.map(|n| n.chars().take(40).collect());
        (msg, recipients, unhidden > 0)
    };
    if new_dm {
        views::sync_dm(&st, channel);
    }
    st.hub.send_users(audience, &ServerEvent::MessageCreate(Box::new(msg.clone())));
    Ok(Json(msg))
}

fn message_row(conn: &Connection, channel: Id, message: Id) -> Result<(Id, bool)> {
    Ok(conn.query_row(
        "SELECT author_id, kind='normal' FROM messages WHERE id=?1 AND channel_id=?2",
        [message, channel],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

pub async fn edit(
    State(st): S,
    a: Auth,
    Path((channel, message)): Path<(Id, Id)>,
    Json(req): Json<EditMessage>,
) -> Result<Json<Message>> {
    let content = req.content.trim_end().to_owned();
    if content.trim().is_empty() || content.chars().count() > MAX_MESSAGE_LEN {
        return Err(Error::bad("Conteúdo inválido."));
    }
    {
        let conn = st.db.lock();
        require_channel(&conn, channel, a.user_id, Perms::SEND_MESSAGES)?;
        let (author, normal) = message_row(&conn, channel, message)?;
        if author != a.user_id || !normal {
            return Err(Error::forbidden());
        }
        conn.execute("UPDATE messages SET content=?1, edited_at=?2 WHERE id=?3", params![content, now_ms(), message])?;
    }
    publish_update(&st, channel, message)
}

pub async fn remove(State(st): S, a: Auth, Path((channel, message)): Path<(Id, Id)>) -> Ok_ {
    let files: Vec<Id>;
    {
        let conn = st.db.lock();
        let (ch, perms) = views::channel_access(&conn, channel, a.user_id)?;
        let (author, _) = message_row(&conn, channel, message)?;
        if author != a.user_id {
            if !perms.has(Perms::MANAGE_MESSAGES) {
                return Err(Error::forbidden());
            }
            if let Some(g) = ch.guild_id {
                views::audit(&conn, g, a.user_id, "message.delete", &author.to_string(), &ch.name);
            }
        }
        files = ids(&conn, "SELECT id FROM uploads WHERE message_id=?1", &[&message])?;
        conn.execute("DELETE FROM uploads WHERE message_id=?1", [message])?;
        conn.execute("DELETE FROM messages WHERE id=?1", [message])?;
        conn.execute(
            "UPDATE channels SET last_message_id=(SELECT MAX(id) FROM messages WHERE channel_id=?1) WHERE id=?1",
            [channel],
        )?;
    }
    for f in files {
        let _ = tokio::fs::remove_file(st.files_dir().join(f.to_string())).await;
    }
    st.hub.send_users(audience(&st, channel), &ServerEvent::MessageDelete { channel_id: channel, message_id: message });
    done()
}

fn valid_emoji(conn: &Connection, guild: Option<Id>, emoji: &str) -> Result<()> {
    if let Some(custom) = emoji.strip_prefix(':') {
        let id: Id = custom
            .rsplit(':')
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::bad("Emoji inválido."))?;
        conn.query_row("SELECT 1 FROM emojis WHERE id=?1 AND guild_id=?2", params![id, guild], |_| Ok(()))?;
        return Ok(());
    }
    if emoji.is_empty() || emoji.chars().count() > 12 || emoji.chars().any(|c| c.is_ascii_alphabetic() || c.is_whitespace()) {
        return Err(Error::bad("Emoji inválido."));
    }
    Ok(())
}

pub async fn react(State(st): S, a: Auth, Path((channel, message, emoji)): Path<(Id, Id, String)>) -> Ok_ {
    {
        let conn = st.db.lock();
        let (ch, perms) = require_channel(&conn, channel, a.user_id, Perms::READ_HISTORY)?;
        message_row(&conn, channel, message)?;
        valid_emoji(&conn, ch.guild_id, &emoji)?;
        let exists = conn
            .query_row("SELECT 1 FROM reactions WHERE message_id=?1 AND emoji=?2", params![message, emoji], |_| Ok(()))
            .optional()?
            .is_some();
        // quem não pode adicionar reações ainda pode somar a uma existente
        if !exists {
            if !perms.has(Perms::ADD_REACTIONS) {
                return Err(Error::forbidden());
            }
            let distinct: i64 = conn.query_row(
                "SELECT count(DISTINCT emoji) FROM reactions WHERE message_id=?1",
                [message],
                |r| r.get(0),
            )?;
            if distinct >= 20 {
                return Err(Error::bad("Limite de reações atingido."));
            }
        }
        conn.execute(
            "INSERT OR IGNORE INTO reactions(message_id, emoji, user_id) VALUES(?1,?2,?3)",
            params![message, emoji, a.user_id],
        )?;
    }
    let _ = publish_update(&st, channel, message)?;
    done()
}

pub async fn unreact(State(st): S, a: Auth, Path((channel, message, emoji)): Path<(Id, Id, String)>) -> Ok_ {
    {
        let conn = st.db.lock();
        views::channel_access(&conn, channel, a.user_id)?;
        message_row(&conn, channel, message)?;
        conn.execute(
            "DELETE FROM reactions WHERE message_id=?1 AND emoji=?2 AND user_id=?3",
            params![message, emoji, a.user_id],
        )?;
    }
    let _ = publish_update(&st, channel, message)?;
    done()
}

fn set_pin(st: &AppState, user: Id, channel: Id, message: Id, on: bool) -> Result<()> {
    {
        let conn = st.db.lock();
        let (ch, perms) = views::channel_access(&conn, channel, user)?;
        if ch.guild_id.is_some() && !perms.has(Perms::MANAGE_MESSAGES) {
            return Err(Error::forbidden());
        }
        message_row(&conn, channel, message)?;
        if on {
            let n: i64 = conn.query_row(
                "SELECT count(*) FROM messages WHERE channel_id=?1 AND pinned=1",
                [channel],
                |r| r.get(0),
            )?;
            if n >= 50 {
                return Err(Error::bad("Limite de 50 mensagens fixadas."));
            }
        }
        conn.execute("UPDATE messages SET pinned=?1 WHERE id=?2", params![on, message])?;
    }
    let _ = publish_update(st, channel, message)?;
    Ok(())
}

pub async fn pin(State(st): S, a: Auth, Path((channel, message)): Path<(Id, Id)>) -> Ok_ {
    set_pin(&st, a.user_id, channel, message, true)?;
    views::system_message(&st, channel, a.user_id, MessageKind::Pin, "");
    done()
}

pub async fn unpin(State(st): S, a: Auth, Path((channel, message)): Path<(Id, Id)>) -> Ok_ {
    set_pin(&st, a.user_id, channel, message, false)?;
    done()
}

pub async fn pins(State(st): S, a: Auth, Path(channel): Path<Id>) -> Result<Json<Vec<Message>>> {
    let conn = st.db.lock();
    require_channel(&conn, channel, a.user_id, Perms::READ_HISTORY)?;
    let list = ids(&conn, "SELECT id FROM messages WHERE channel_id=?1 AND pinned=1 ORDER BY id DESC", &[&channel])?;
    Ok(Json(load_messages(&conn, &st.hub, &list)?))
}

pub async fn typing(State(st): S, a: Auth, Path(channel): Path<Id>) -> Ok_ {
    if st.limiter.check(&format!("typing:{}:{channel}", a.user_id), 1, Duration::from_secs(3)) {
        require_channel(&st.db.lock(), channel, a.user_id, Perms::SEND_MESSAGES)?;
        let others = audience(&st, channel).into_iter().filter(|u| *u != a.user_id);
        st.hub.send_users(others, &ServerEvent::Typing { channel_id: channel, user_id: a.user_id });
    }
    done()
}

pub async fn ack(State(st): S, a: Auth, Path((channel, message)): Path<(Id, Id)>) -> Ok_ {
    {
        let conn = st.db.lock();
        views::channel_access(&conn, channel, a.user_id)?;
        conn.execute(
            "INSERT INTO read_states(user_id, channel_id, last_read) VALUES(?1,?2,?3)
             ON CONFLICT(user_id, channel_id) DO UPDATE SET last_read=?3, mentions=0",
            [a.user_id, channel, message],
        )?;
    }
    // sincroniza o "lido" entre os aparelhos do mesmo usuário
    st.hub.send_user(a.user_id, ServerEvent::Ack(ReadState { channel_id: channel, last_read: message, mentions: 0 }));
    done()
}

pub async fn vote(
    State(st): S,
    a: Auth,
    Path((channel, message, option)): Path<(Id, Id, i64)>,
    Json(req): Json<PollVote>,
) -> Ok_ {
    {
        let conn = st.db.lock();
        require_channel(&conn, channel, a.user_id, Perms::READ_HISTORY)?;
        message_row(&conn, channel, message)?;
        let multi: bool = conn.query_row(
            "SELECT m.poll_multi FROM messages m JOIN poll_options o ON o.message_id=m.id WHERE m.id=?1 AND o.idx=?2",
            [message, option],
            |r| r.get(0),
        )?;
        if req.on {
            if !multi {
                conn.execute("DELETE FROM poll_votes WHERE message_id=?1 AND user_id=?2", [message, a.user_id])?;
            }
            conn.execute(
                "INSERT OR IGNORE INTO poll_votes(message_id, idx, user_id) VALUES(?1,?2,?3)",
                [message, option, a.user_id],
            )?;
        } else {
            conn.execute(
                "DELETE FROM poll_votes WHERE message_id=?1 AND idx=?2 AND user_id=?3",
                [message, option, a.user_id],
            )?;
        }
    }
    let _ = publish_update(&st, channel, message)?;
    done()
}

pub async fn create_thread(
    State(st): S,
    a: Auth,
    Path((channel, message)): Path<(Id, Id)>,
    Json(req): Json<CreateThread>,
) -> Result<Json<serde_json::Value>> {
    let name = clean(&req.name, 80, "Nome do tópico")?;
    let id = new_id();
    let guild;
    {
        let conn = st.db.lock();
        let (ch, _) = require_channel(&conn, channel, a.user_id, Perms::CREATE_THREADS)?;
        guild = ch.guild_id.ok_or_else(|| Error::bad("Tópicos só existem em servidores."))?;
        if ch.kind != ChannelKind::Text {
            return Err(Error::bad("Só é possível criar tópicos em canais de texto."));
        }
        message_row(&conn, channel, message)?;
        let existing: Option<Id> = conn.query_row("SELECT thread_id FROM messages WHERE id=?1", [message], |r| r.get(0))?;
        if let Some(t) = existing {
            return Ok(Json(serde_json::json!({ "id": t })));
        }
        conn.execute(
            "INSERT INTO channels(id, guild_id, parent_id, kind, name, owner_id) VALUES(?1,?2,?3,'thread',?4,?5)",
            params![id, guild, channel, name, a.user_id],
        )?;
        conn.execute("UPDATE messages SET thread_id=?1 WHERE id=?2", [id, message])?;
    }
    views::sync_guild(&st, guild);
    let _ = publish_update(&st, channel, message)?;
    views::system_message(&st, channel, a.user_id, MessageKind::ThreadCreated, &name);
    Ok(Json(serde_json::json!({ "id": id })))
}

#[derive(serde::Deserialize)]
pub struct Search {
    guild_id: Option<Id>,
    channel_id: Option<Id>,
    q: Option<String>,
    author_id: Option<Id>,
    /// "file" | "link" | "image"
    has: Option<String>,
    before: Option<Id>,
}

/// Transforma o texto digitado em uma consulta FTS segura (prefixos, todos os termos).
fn fts_query(q: &str) -> String {
    q.split_whitespace()
        .take(10)
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub async fn search(State(st): S, a: Auth, Query(q): Query<Search>) -> Result<Json<Vec<Message>>> {
    let conn = st.db.lock();
    // canais em que a busca pode olhar
    let channels: Vec<Id> = if let Some(c) = q.channel_id {
        require_channel(&conn, c, a.user_id, Perms::READ_HISTORY)?;
        vec![c]
    } else if let Some(g) = q.guild_id {
        let guild = views::load_guild(&conn, &st.hub, g)?;
        views::tailor(&guild, a.user_id)
            .ok_or_else(Error::not_found)?
            .channels
            .iter()
            .filter(|c| c.my_perms.has(Perms::READ_HISTORY))
            .map(|c| c.id)
            .collect()
    } else {
        return Err(Error::bad("Informe onde buscar."));
    };
    let list = channels.iter().map(Id::to_string).collect::<Vec<_>>().join(",");
    if list.is_empty() {
        return Ok(Json(Vec::new()));
    }
    // `list` contém apenas números gerados pelo servidor
    let mut sql = format!("SELECT m.id FROM messages m WHERE m.channel_id IN ({list}) AND m.kind='normal'");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    let text = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if let Some(t) = text {
        sql.push_str(" AND m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?)");
        args.push(Box::new(fts_query(t)));
    }
    if let Some(u) = q.author_id {
        sql.push_str(" AND m.author_id=?");
        args.push(Box::new(u));
    }
    match q.has.as_deref() {
        Some("file") => sql.push_str(" AND EXISTS(SELECT 1 FROM uploads u WHERE u.message_id=m.id)"),
        Some("image") => {
            sql.push_str(" AND EXISTS(SELECT 1 FROM uploads u WHERE u.message_id=m.id AND u.mime LIKE 'image/%')")
        }
        Some("link") => sql.push_str(" AND (m.content LIKE '%http://%' OR m.content LIKE '%https://%')"),
        _ => {}
    }
    if let Some(b) = q.before {
        sql.push_str(" AND m.id<?");
        args.push(Box::new(b));
    }
    sql.push_str(" ORDER BY m.id DESC LIMIT 25");
    let mut s = conn.prepare(&sql)?;
    let found: Vec<Id> = s
        .query_map(rusqlite::params_from_iter(args.iter()), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(load_messages(&conn, &st.hub, &found)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_parsed() {
        let m = parse_mentions("oi <@12> e <@&34>, @everyone! <@abc> <@");
        assert_eq!(m.users, HashSet::from([12]));
        assert_eq!(m.roles, HashSet::from([34]));
        assert!(m.everyone);
        assert!(!parse_mentions("email@everyone.com").everyone);
    }

    #[test]
    fn fts_query_is_quoted() {
        assert_eq!(fts_query("ola \"x\" OR"), "\"ola\"* \"\"\"x\"\"\"* \"OR\"*");
    }
}
