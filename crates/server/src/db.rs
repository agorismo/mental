use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mental_protocol::{EPOCH_MS, Id, Millis};
use parking_lot::{Mutex, MutexGuard};
use rusqlite::Connection;

pub fn now_ms() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Ids ordenáveis por tempo: 41 bits de milissegundos + 12 bits de sequência.
pub fn new_id() -> Id {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let base = (now_ms() - EPOCH_MS) << 12;
    let mut prev = LAST.load(Ordering::Relaxed);
    loop {
        let next = base.max(prev + 1);
        match LAST.compare_exchange_weak(prev, next, Ordering::SeqCst, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(p) => prev = p,
        }
    }
}

pub struct Db(Mutex<Connection>);

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS uploads(
  id INTEGER PRIMARY KEY, key TEXT NOT NULL, uploader_id INTEGER NOT NULL,
  name TEXT NOT NULL, size INTEGER NOT NULL, mime TEXT NOT NULL,
  message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL);
CREATE INDEX IF NOT EXISTS uploads_msg ON uploads(message_id);

CREATE TABLE IF NOT EXISTS users(
  id INTEGER PRIMARY KEY, username TEXT NOT NULL UNIQUE COLLATE NOCASE,
  display_name TEXT NOT NULL, password_hash TEXT NOT NULL, avatar TEXT,
  accent TEXT NOT NULL DEFAULT '', bio TEXT NOT NULL DEFAULT '',
  custom_status TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'online',
  totp_secret TEXT, totp_enabled INTEGER NOT NULL DEFAULT 0, totp_last INTEGER NOT NULL DEFAULT 0,
  deleted INTEGER NOT NULL DEFAULT 0);

CREATE TABLE IF NOT EXISTS sessions(
  id INTEGER PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  device TEXT NOT NULL, created_at INTEGER NOT NULL, last_seen INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS relationships(
  user_id INTEGER NOT NULL, other_id INTEGER NOT NULL, state TEXT NOT NULL,
  PRIMARY KEY(user_id, other_id));

CREATE TABLE IF NOT EXISTS guilds(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, icon TEXT, owner_id INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS roles(
  id INTEGER PRIMARY KEY, guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  name TEXT NOT NULL, color TEXT NOT NULL DEFAULT '', position INTEGER NOT NULL,
  hoist INTEGER NOT NULL DEFAULT 0, mentionable INTEGER NOT NULL DEFAULT 0,
  permissions INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS members(
  guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  nickname TEXT, joined_at INTEGER NOT NULL, timeout_until INTEGER,
  server_mute INTEGER NOT NULL DEFAULT 0, server_deaf INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(guild_id, user_id));
CREATE INDEX IF NOT EXISTS members_user ON members(user_id);

CREATE TABLE IF NOT EXISTS member_roles(
  guild_id INTEGER NOT NULL, user_id INTEGER NOT NULL,
  role_id INTEGER NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  PRIMARY KEY(guild_id, user_id, role_id),
  FOREIGN KEY(guild_id, user_id) REFERENCES members(guild_id, user_id) ON DELETE CASCADE);

CREATE TABLE IF NOT EXISTS channels(
  id INTEGER PRIMARY KEY, guild_id INTEGER REFERENCES guilds(id) ON DELETE CASCADE,
  parent_id INTEGER, kind TEXT NOT NULL, name TEXT NOT NULL, topic TEXT NOT NULL DEFAULT '',
  position INTEGER NOT NULL DEFAULT 0, slowmode INTEGER NOT NULL DEFAULT 0,
  user_limit INTEGER NOT NULL DEFAULT 0, owner_id INTEGER, last_message_id INTEGER);
CREATE INDEX IF NOT EXISTS channels_guild ON channels(guild_id);

CREATE TABLE IF NOT EXISTS overwrites(
  channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  target INTEGER NOT NULL, kind TEXT NOT NULL, allow INTEGER NOT NULL, deny INTEGER NOT NULL,
  PRIMARY KEY(channel_id, target));

CREATE TABLE IF NOT EXISTS recipients(
  channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL, hidden INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(channel_id, user_id));
CREATE INDEX IF NOT EXISTS recipients_user ON recipients(user_id);

CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY, channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  author_id INTEGER NOT NULL, kind TEXT NOT NULL DEFAULT 'normal', content TEXT NOT NULL,
  edited_at INTEGER, reply_to INTEGER, mention_everyone INTEGER NOT NULL DEFAULT 0,
  pinned INTEGER NOT NULL DEFAULT 0, thread_id INTEGER, poll_question TEXT,
  poll_multi INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS messages_channel ON messages(channel_id, id);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  content, content='messages', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content); END;
CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, content) VALUES('delete', old.id, old.content); END;
CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF content ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, content) VALUES('delete', old.id, old.content);
  INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content); END;

CREATE TABLE IF NOT EXISTS mentions(
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  target_id INTEGER NOT NULL, is_role INTEGER NOT NULL,
  PRIMARY KEY(message_id, target_id));

CREATE TABLE IF NOT EXISTS reactions(
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  emoji TEXT NOT NULL, user_id INTEGER NOT NULL,
  PRIMARY KEY(message_id, emoji, user_id));

CREATE TABLE IF NOT EXISTS poll_options(
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, text TEXT NOT NULL, PRIMARY KEY(message_id, idx));
CREATE TABLE IF NOT EXISTS poll_votes(
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, user_id INTEGER NOT NULL, PRIMARY KEY(message_id, idx, user_id));

CREATE TABLE IF NOT EXISTS read_states(
  user_id INTEGER NOT NULL, channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  last_read INTEGER NOT NULL DEFAULT 0, mentions INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(user_id, channel_id));

CREATE TABLE IF NOT EXISTS invites(
  code TEXT PRIMARY KEY, guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
  inviter_id INTEGER NOT NULL, uses INTEGER NOT NULL DEFAULT 0,
  max_uses INTEGER NOT NULL, expires_at INTEGER);

CREATE TABLE IF NOT EXISTS bans(
  guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL, reason TEXT NOT NULL, PRIMARY KEY(guild_id, user_id));

CREATE TABLE IF NOT EXISTS emojis(
  id INTEGER PRIMARY KEY, guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  name TEXT NOT NULL, upload_id INTEGER NOT NULL, UNIQUE(guild_id, name));

CREATE TABLE IF NOT EXISTS audit(
  id INTEGER PRIMARY KEY, guild_id INTEGER NOT NULL REFERENCES guilds(id) ON DELETE CASCADE,
  actor_id INTEGER NOT NULL, action TEXT NOT NULL, target TEXT NOT NULL, detail TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS audit_guild ON audit(guild_id, id);
"#;

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Db> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        conn.set_prepared_statement_cache_capacity(128);
        Ok(Db(Mutex::new(conn)))
    }

    /// Acesso exclusivo à conexão. Não segure o guarda através de um `.await`.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_strictly_increasing() {
        let mut last = 0;
        for _ in 0..10_000 {
            let id = new_id();
            assert!(id > last);
            last = id;
        }
    }
}
