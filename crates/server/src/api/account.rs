use std::net::SocketAddr;
use std::time::Duration;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, header};
use mental_protocol::{api::*, *};
use rusqlite::{OptionalExtension, params};

use super::*;
use crate::auth::{self, Auth};
use crate::db::{new_id, now_ms};
use crate::views;

const TOO_MANY: &str = "Muitas tentativas. Aguarde alguns minutos.";

fn device(h: &HeaderMap) -> String {
    h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("desconhecido").to_owned()
}

/// IP do cliente; só confia em X-Forwarded-For quando a conexão vem da própria máquina (proxy local).
fn client_ip(addr: SocketAddr, h: &HeaderMap) -> String {
    if addr.ip().is_loopback()
        && let Some(f) = h.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(last) = f.rsplit(',').next()
    {
        return last.trim().to_owned();
    }
    addr.ip().to_string()
}

pub async fn config(State(st): S) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "name": "Mental",
        "version": env!("CARGO_PKG_VERSION"),
        "registration_open": st.config.registration_open,
        "max_upload": st.config.max_upload,
    }))
}

pub async fn register(
    State(st): S,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<Register>,
) -> Result<Json<AuthResponse>> {
    if !st.config.registration_open {
        return Err(Error::forbidden());
    }
    let ip = client_ip(addr, &headers);
    if !st.limiter.check(&format!("reg:{ip}"), 30, Duration::from_secs(600)) {
        return Err(Error::rate_limited(TOO_MANY));
    }
    let username = req.username.trim().to_ascii_lowercase();
    if !(2..=32).contains(&username.len())
        || !username.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return Err(Error::bad("Nome de usuário: 2 a 32 letras, números, ponto ou sublinhado."));
    }
    let display = if req.display_name.trim().is_empty() {
        username.clone()
    } else {
        clean(&req.display_name, 32, "Nome de exibição")?
    };
    auth::check_password_rules(&req.password)?;
    let hash = auth::hash_password(req.password).await?;
    let id = new_id();
    {
        let conn = st.db.lock();
        let n = conn.execute(
            "INSERT OR IGNORE INTO users(id, username, display_name, password_hash) VALUES(?1,?2,?3,?4)",
            params![id, username, display, hash],
        )?;
        if n == 0 {
            return Err(Error::conflict("Esse nome de usuário já está em uso."));
        }
    }
    let token = auth::create_session(&st, id, &device(&headers))?;
    let user = views::load_self(&st.db.lock(), &st.hub, id)?;
    Ok(Json(AuthResponse { token, user }))
}

pub async fn login(
    State(st): S,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<Login>,
) -> Result<Json<AuthResponse>> {
    let ip = client_ip(addr, &headers);
    let username = req.username.trim().to_ascii_lowercase();
    let window = Duration::from_secs(300);
    if !st.limiter.check(&format!("login-ip:{ip}"), 30, window)
        || !st.limiter.check(&format!("login:{ip}:{username}"), 8, window)
    {
        return Err(Error::rate_limited(TOO_MANY));
    }
    let row: Option<(Id, String, Option<String>, bool, i64)> = st
        .db
        .lock()
        .query_row(
            "SELECT id, password_hash, totp_secret, totp_enabled, totp_last FROM users
             WHERE username=?1 AND deleted=0",
            [&username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let invalid = || Error::new(axum::http::StatusCode::UNAUTHORIZED, "invalid_login", "Usuário ou senha incorretos.");
    let Some((id, hash, secret, totp_on, totp_last)) = row else {
        // gasta o mesmo tempo para não revelar quais usuários existem
        let _ = auth::hash_password(req.password).await;
        return Err(invalid());
    };
    if !auth::verify_password(req.password, hash).await {
        return Err(invalid());
    }
    if totp_on {
        let code = req.totp.unwrap_or_default();
        if code.trim().is_empty() {
            return Err(Error::new(
                axum::http::StatusCode::UNAUTHORIZED,
                "totp_required",
                "Informe o código de verificação.",
            ));
        }
        let step = auth::totp_verify(&secret.unwrap_or_default(), &code, totp_last)
            .ok_or_else(|| Error::new(axum::http::StatusCode::UNAUTHORIZED, "totp_invalid", "Código inválido."))?;
        st.db.lock().execute("UPDATE users SET totp_last=?1 WHERE id=?2", [step, id])?;
    }
    let token = auth::create_session(&st, id, &device(&headers))?;
    let user = views::load_self(&st.db.lock(), &st.hub, id)?;
    Ok(Json(AuthResponse { token, user }))
}

pub async fn logout(State(st): S, a: Auth) -> Ok_ {
    st.db.lock().execute("DELETE FROM sessions WHERE id=?1", [a.session_id])?;
    st.hub.drop_sessions(a.user_id, |s| s != a.session_id);
    done()
}

async fn check_own_password(st: &crate::state::AppState, user: Id, password: String) -> Result<()> {
    if !st.limiter.check(&format!("pw:{user}"), 8, Duration::from_secs(300)) {
        return Err(Error::rate_limited(TOO_MANY));
    }
    let hash: String = st.db.lock().query_row("SELECT password_hash FROM users WHERE id=?1", [user], |r| r.get(0))?;
    if !auth::verify_password(password, hash).await {
        return Err(Error::bad("Senha incorreta."));
    }
    Ok(())
}

pub async fn change_password(State(st): S, a: Auth, Json(req): Json<ChangePassword>) -> Ok_ {
    auth::check_password_rules(&req.new)?;
    check_own_password(&st, a.user_id, req.old).await?;
    let hash = auth::hash_password(req.new).await?;
    {
        let conn = st.db.lock();
        conn.execute("UPDATE users SET password_hash=?1 WHERE id=?2", params![hash, a.user_id])?;
        conn.execute("DELETE FROM sessions WHERE user_id=?1 AND id<>?2", [a.user_id, a.session_id])?;
    }
    st.hub.drop_sessions(a.user_id, |s| s == a.session_id);
    done()
}

pub async fn sessions(State(st): S, a: Auth) -> Result<Json<Vec<SessionInfo>>> {
    let conn = st.db.lock();
    let mut s = conn.prepare("SELECT id, device, created_at, last_seen FROM sessions WHERE user_id=?1 ORDER BY last_seen DESC")?;
    let v = s
        .query_map([a.user_id], |r| {
            let id: Id = r.get(0)?;
            Ok(SessionInfo { id, device: r.get(1)?, created_at: r.get(2)?, last_seen: r.get(3)?, current: id == a.session_id })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(v))
}

pub async fn revoke_session(State(st): S, a: Auth, Path(id): Path<Id>) -> Ok_ {
    st.db.lock().execute("DELETE FROM sessions WHERE id=?1 AND user_id=?2", [id, a.user_id])?;
    st.hub.drop_sessions(a.user_id, |s| s != id);
    done()
}

pub async fn totp_setup(State(st): S, a: Auth) -> Result<Json<TotpSetup>> {
    let conn = st.db.lock();
    let (username, enabled): (String, bool) = conn.query_row(
        "SELECT username, totp_enabled FROM users WHERE id=?1",
        [a.user_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if enabled {
        return Err(Error::conflict("A verificação em duas etapas já está ativa."));
    }
    let secret = auth::base32_encode(&rand::random::<[u8; 20]>());
    conn.execute("UPDATE users SET totp_secret=?1 WHERE id=?2", params![secret, a.user_id])?;
    let uri = format!("otpauth://totp/Mental:{username}?secret={secret}&issuer=Mental");
    Ok(Json(TotpSetup { secret, uri }))
}

pub async fn totp_enable(State(st): S, a: Auth, Json(req): Json<TotpCode>) -> Ok_ {
    {
        let conn = st.db.lock();
        let secret: Option<String> =
            conn.query_row("SELECT totp_secret FROM users WHERE id=?1", [a.user_id], |r| r.get(0))?;
        let step = auth::totp_verify(&secret.unwrap_or_default(), &req.code, 0)
            .ok_or_else(|| Error::bad("Código inválido."))?;
        conn.execute("UPDATE users SET totp_enabled=1, totp_last=?1 WHERE id=?2", [step, a.user_id])?;
    }
    send_me(&st, a.user_id);
    done()
}

pub async fn totp_disable(State(st): S, a: Auth, Json(req): Json<PasswordOnly>) -> Ok_ {
    check_own_password(&st, a.user_id, req.password).await?;
    st.db.lock().execute("UPDATE users SET totp_enabled=0, totp_secret=NULL WHERE id=?1", [a.user_id])?;
    send_me(&st, a.user_id);
    done()
}

fn send_me(st: &crate::state::AppState, user: Id) {
    let me = views::load_self(&st.db.lock(), &st.hub, user);
    if let Ok(me) = me {
        st.hub.send_user(user, ServerEvent::MeUpdate(Box::new(me)));
    }
}

pub async fn update_me(State(st): S, a: Auth, Json(req): Json<UpdateMe>) -> Result<Json<SelfUser>> {
    {
        let conn = st.db.lock();
        let set = |col: &str, v: &dyn rusqlite::ToSql| -> Result<()> {
            conn.execute(&format!("UPDATE users SET {col}=?1 WHERE id=?2"), params![v, a.user_id])?;
            Ok(())
        };
        if let Some(v) = &req.display_name {
            set("display_name", &clean(v, 32, "Nome de exibição")?)?;
        }
        if let Some(v) = &req.accent {
            set("accent", &clean_color(v)?)?;
        }
        if let Some(v) = &req.bio {
            set("bio", &clean_opt(v, 300, "Sobre mim")?)?;
        }
        if let Some(v) = &req.custom_status {
            set("custom_status", &clean_opt(v, 100, "Status")?)?;
        }
        if let Some(v) = req.status {
            set("status", &views::status_str(v))?;
        }
        if let Some(v) = &req.avatar {
            set("avatar", &super::files::own_image(&conn, a.user_id, v)?)?;
        }
    }
    let me = views::load_self(&st.db.lock(), &st.hub, a.user_id)?;
    st.hub.send_user(a.user_id, ServerEvent::MeUpdate(Box::new(me.clone())));
    views::broadcast_user(&st, a.user_id);
    Ok(Json(me))
}

/// Perfil público com o que há em comum entre os dois usuários.
pub async fn profile(State(st): S, a: Auth, Path(id): Path<Id>) -> Result<Json<serde_json::Value>> {
    let conn = st.db.lock();
    let user = views::load_user(&conn, &st.hub, id)?;
    let mut s = conn.prepare(
        "SELECT g.id, g.name FROM guilds g JOIN members a ON a.guild_id=g.id AND a.user_id=?1
         JOIN members b ON b.guild_id=g.id AND b.user_id=?2",
    )?;
    let guilds: Vec<(Id, String)> =
        s.query_map([a.user_id, id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(Json(serde_json::json!({
        "user": user,
        "created_at": id_timestamp(id),
        "mutual_guilds": guilds,
    })))
}

pub async fn delete_me(State(st): S, a: Auth, Json(req): Json<PasswordOnly>) -> Ok_ {
    check_own_password(&st, a.user_id, req.password).await?;
    let (guilds, audience) = {
        let conn = st.db.lock();
        let owns: Option<String> = conn
            .query_row("SELECT name FROM guilds WHERE owner_id=?1 LIMIT 1", [a.user_id], |r| r.get(0))
            .optional()?;
        if let Some(name) = owns {
            return Err(Error::conflict(format!(
                "Transfira ou exclua o servidor \"{name}\" antes de apagar a conta."
            )));
        }
        let audience = views::user_audience(&conn, a.user_id)?;
        let mut s = conn.prepare("SELECT guild_id FROM members WHERE user_id=?1")?;
        let guilds: Vec<Id> = s.query_map([a.user_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        conn.execute("DELETE FROM members WHERE user_id=?1", [a.user_id])?;
        conn.execute("DELETE FROM sessions WHERE user_id=?1", [a.user_id])?;
        conn.execute("DELETE FROM relationships WHERE user_id=?1 OR other_id=?1", [a.user_id])?;
        conn.execute(
            "DELETE FROM recipients WHERE user_id=?1 AND channel_id IN (SELECT id FROM channels WHERE kind='group')",
            [a.user_id],
        )?;
        conn.execute(
            "UPDATE users SET deleted=1, username=?1, display_name='Usuário excluído', password_hash='', avatar=NULL,
             bio='', custom_status='', totp_secret=NULL, totp_enabled=0 WHERE id=?2",
            params![format!("excluido_{}_{}", a.user_id, now_ms()), a.user_id],
        )?;
        (guilds, audience)
    };
    crate::voice::leave(&st, a.user_id);
    st.hub.drop_sessions(a.user_id, |_| false);
    for g in guilds {
        views::sync_guild(&st, g);
    }
    for u in audience {
        st.hub.send_user(u, ServerEvent::RelationshipRemove { user_id: a.user_id });
    }
    views::broadcast_user(&st, a.user_id);
    done()
}
