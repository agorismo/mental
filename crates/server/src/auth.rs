use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use axum::extract::FromRequestParts;
use axum::http::{header, request::Parts};
use hmac::{Hmac, KeyInit, Mac};
use mental_protocol::Id;
use parking_lot::Mutex;
use rusqlite::{OptionalExtension, params};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::db::now_ms;
use crate::error::{Error, Result};
use crate::state::AppState;

pub async fn hash_password(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(Error::internal)
    })
    .await
    .map_err(Error::internal)?
}

pub async fn verify_password(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

pub fn check_password_rules(password: &str) -> Result<()> {
    let n = password.chars().count();
    if !(8..=128).contains(&n) {
        return Err(Error::bad("A senha precisa ter entre 8 e 128 caracteres."));
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_token() -> String {
    hex(&rand::random::<[u8; 32]>())
}

/// Código curto e legível (sem caracteres ambíguos).
pub fn random_code(len: usize) -> String {
    const A: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789";
    (0..len)
        .map(|_| A[rand::random_range(0..A.len())] as char)
        .collect()
}

pub fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn create_session(state: &AppState, user_id: Id, device: &str) -> Result<String> {
    let token = random_token();
    let device: String = device.chars().take(120).collect();
    state.db.lock().execute(
        "INSERT INTO sessions(id, token_hash, user_id, device, created_at, last_seen) VALUES(?1,?2,?3,?4,?5,?5)",
        params![crate::db::new_id(), token_hash(&token), user_id, device, now_ms()],
    )?;
    Ok(token)
}

#[derive(Clone, Copy, Debug)]
pub struct Auth {
    pub user_id: Id,
    pub session_id: Id,
}

pub fn authenticate(state: &AppState, token: &str) -> Result<Auth> {
    let conn = state.db.lock();
    let auth = conn
        .query_row(
            "SELECT s.user_id, s.id, s.last_seen FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND u.deleted = 0",
            [token_hash(token)],
            |r| Ok((r.get::<_, Id>(0)?, r.get::<_, Id>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?
        .ok_or_else(Error::unauthorized)?;
    let now = now_ms();
    if now - auth.2 > 60_000 {
        conn.execute("UPDATE sessions SET last_seen=?1 WHERE id=?2", params![now, auth.1])?;
    }
    Ok(Auth { user_id: auth.0, session_id: auth.1 })
}

impl FromRequestParts<Arc<AppState>> for Auth {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> Result<Self> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(Error::unauthorized)?;
        let auth = authenticate(state, token)?;
        // limite geral por usuário
        if !state.limiter.check(&format!("api:{}", auth.user_id), 120, Duration::from_secs(10)) {
            return Err(Error::rate_limited("Muitas requisições. Aguarde um instante."));
        }
        Ok(auth)
    }
}

// ───────────────────────── Limite de taxa ─────────────────────────

#[derive(Default)]
pub struct RateLimiter(Mutex<HashMap<String, (Instant, u32, Duration)>>);

impl RateLimiter {
    /// Janela fixa: até `max` eventos por `window`.
    pub fn check(&self, key: &str, max: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut map = self.0.lock();
        if map.len() > 10_000 {
            map.retain(|_, (start, _, w)| now.duration_since(*start) < *w);
        }
        let e = map.entry(key.to_owned()).or_insert((now, 0, window));
        if now.duration_since(e.0) >= window {
            *e = (now, 0, window);
        }
        e.1 += 1;
        e.1 <= max
    }
}

// ───────────────────────── TOTP (RFC 6238) ─────────────────────────

const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let (mut buf, mut bits, mut out) = (0u32, 0u32, String::new());
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let (mut buf, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for c in s.bytes().filter(|c| *c != b'=' && *c != b' ') {
        let v = B32.iter().position(|&x| x == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

pub fn totp_at(secret: &[u8], counter: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("hmac aceita qualquer tamanho");
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 0x0f) as usize;
    let n = u32::from_be_bytes([h[off], h[off + 1], h[off + 2], h[off + 3]]) & 0x7fff_ffff;
    format!("{:06}", n % 1_000_000)
}

/// Verifica o código com tolerância de um passo. Devolve o passo usado,
/// para impedir a reutilização do mesmo código.
pub fn totp_verify(secret_b32: &str, code: &str, last_step: i64) -> Option<i64> {
    let secret = base32_decode(secret_b32)?;
    let step = now_ms() / 1000 / 30;
    [step - 1, step, step + 1]
        .into_iter()
        .find(|&s| s > last_step && totp_at(&secret, s as u64) == code.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_rfc_vectors() {
        let s = b"12345678901234567890";
        assert_eq!(totp_at(s, 1), "287082");
        assert_eq!(totp_at(s, 59 / 30), "287082");
        assert_eq!(totp_at(s, 1111111109 / 30), "081804");
    }

    #[test]
    fn base32_roundtrip() {
        let d = b"hello mental!";
        assert_eq!(base32_decode(&base32_encode(d)).unwrap(), d);
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
    }

    #[test]
    fn rate_limiter_blocks_after_max() {
        let l = RateLimiter::default();
        for _ in 0..3 {
            assert!(l.check("a", 3, Duration::from_secs(60)));
        }
        assert!(!l.check("a", 3, Duration::from_secs(60)));
        assert!(l.check("b", 3, Duration::from_secs(60)));
    }
}
