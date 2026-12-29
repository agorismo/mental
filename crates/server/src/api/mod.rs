mod account;
mod channels;
mod files;
mod guilds;
mod messages;
mod social;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};

use crate::error::{Error, Result};
use crate::state::AppState;

pub type S = axum::extract::State<Arc<AppState>>;
pub type Ok_ = Result<Json<serde_json::Value>>;

pub fn done() -> Ok_ {
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Texto obrigatório, aparado e com limite de caracteres.
pub fn clean(value: &str, max: usize, what: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty() || v.chars().count() > max || v.chars().any(|c| c.is_control()) {
        return Err(Error::bad(format!("{what} deve ter de 1 a {max} caracteres.")));
    }
    Ok(v.to_owned())
}

/// Texto opcional (pode ficar vazio e conter quebras de linha).
pub fn clean_opt(value: &str, max: usize, what: &str) -> Result<String> {
    let v = value.trim();
    if v.chars().count() > max || v.chars().any(|c| c.is_control() && c != '\n') {
        return Err(Error::bad(format!("{what} deve ter no máximo {max} caracteres.")));
    }
    Ok(v.to_owned())
}

pub fn clean_color(value: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty() || (v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())) {
        Ok(v.to_ascii_lowercase())
    } else {
        Err(Error::bad("Cor inválida."))
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    let upload_limit = state.config.max_upload + 64 * 1024;
    let api = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/config", get(account::config))
        .route("/auth/register", post(account::register))
        .route("/auth/login", post(account::login))
        .route("/auth/logout", post(account::logout))
        .route("/auth/password", post(account::change_password))
        .route("/auth/sessions", get(account::sessions))
        .route("/auth/sessions/{id}", delete(account::revoke_session))
        .route("/auth/totp/setup", post(account::totp_setup))
        .route("/auth/totp/enable", post(account::totp_enable))
        .route("/auth/totp/disable", post(account::totp_disable))
        .route("/me", patch(account::update_me))
        .route("/me/delete", post(account::delete_me))
        .route("/users/{id}", get(account::profile))
        .route("/friends", post(social::add_friend))
        .route("/friends/{user}", put(social::accept_friend).delete(social::remove_friend))
        .route("/blocks/{user}", put(social::block).delete(social::unblock))
        .route("/dms", post(social::create_dm))
        .route("/dms/{channel}", delete(social::close_dm).patch(social::rename_group))
        .route("/dms/{channel}/members/{user}", put(social::add_to_group).delete(social::remove_from_group))
        .route("/guilds", post(guilds::create))
        .route("/guilds/{guild}", patch(guilds::update).delete(guilds::remove))
        .route("/guilds/{guild}/leave", post(guilds::leave))
        .route("/guilds/{guild}/channels", post(channels::create))
        .route("/guilds/{guild}/roles", post(guilds::create_role))
        .route("/guilds/{guild}/roles/{role}", patch(guilds::update_role).delete(guilds::delete_role))
        .route("/guilds/{guild}/members/{user}", patch(guilds::update_member).delete(guilds::kick))
        .route("/guilds/{guild}/members/{user}/roles/{role}", put(guilds::add_role).delete(guilds::remove_role))
        .route("/guilds/{guild}/bans", get(guilds::bans))
        .route("/guilds/{guild}/bans/{user}", put(guilds::ban).delete(guilds::unban))
        .route("/guilds/{guild}/invites", get(guilds::invites))
        .route("/guilds/{guild}/audit-log", get(guilds::audit_log))
        .route("/guilds/{guild}/emojis", post(guilds::create_emoji))
        .route("/guilds/{guild}/emojis/{emoji}", delete(guilds::delete_emoji))
        .route("/invites/{code}", get(guilds::invite_info).post(guilds::accept_invite).delete(guilds::delete_invite))
        .route("/channels/{channel}", patch(channels::update).delete(channels::remove))
        .route("/channels/{channel}/overwrites/{target}", put(channels::set_overwrite).delete(channels::delete_overwrite))
        .route("/channels/{channel}/invites", post(guilds::create_invite))
        .route("/channels/{channel}/messages", get(messages::list).post(messages::create))
        .route("/channels/{channel}/messages/{message}", patch(messages::edit).delete(messages::remove))
        .route("/channels/{channel}/messages/{message}/threads", post(messages::create_thread))
        .route("/channels/{channel}/messages/{message}/poll/{option}", put(messages::vote))
        .route(
            "/channels/{channel}/messages/{message}/reactions/{emoji}",
            put(messages::react).delete(messages::unreact),
        )
        .route("/channels/{channel}/pins", get(messages::pins))
        .route("/channels/{channel}/pins/{message}", put(messages::pin).delete(messages::unpin))
        .route("/channels/{channel}/typing", post(messages::typing))
        .route("/channels/{channel}/ack/{message}", put(messages::ack))
        .route("/search", get(messages::search))
        .route("/upload", post(files::upload).layer(DefaultBodyLimit::max(upload_limit)))
        .fallback(|| async { Error::not_found() });

    Router::new()
        .nest("/api", api)
        .route("/files/{id}/{key}/{name}", get(files::download))
        .route("/gateway", get(crate::gateway::upgrade))
        .with_state(state)
}
