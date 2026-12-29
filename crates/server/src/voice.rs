//! Estado das chamadas: quem está em qual canal e o que pode fazer.

use std::collections::HashMap;
use std::sync::Arc;

use mental_protocol::*;
use parking_lot::Mutex;

use crate::hub::ConnId;
use crate::sfu::{Cmd, MediaPerms, SfuEvent, SfuHandle};
use crate::state::AppState;
use crate::views;

struct Session {
    state: VoiceState,
    conn: ConnId,
    can_speak: bool,
    can_video: bool,
}

impl Session {
    fn media(&self) -> MediaPerms {
        MediaPerms {
            speak: self.can_speak && !self.state.server_mute && !self.state.self_mute && !self.state.self_deaf,
            hear: !self.state.server_deaf && !self.state.self_deaf,
            video: self.can_video,
        }
    }
}

pub struct Voice {
    sessions: Mutex<HashMap<Id, Session>>,
    pub sfu: SfuHandle,
}

impl Voice {
    pub fn new(sfu: SfuHandle) -> Voice {
        Voice { sessions: Mutex::new(HashMap::new()), sfu }
    }

    pub fn all(&self) -> Vec<VoiceState> {
        self.sessions.lock().values().map(|s| s.state.clone()).collect()
    }

    pub fn state_of(&self, user: Id) -> Option<VoiceState> {
        self.sessions.lock().get(&user).map(|s| s.state.clone())
    }

    /// A conexão WebSocket que é dona da chamada deste usuário.
    fn owned_by(&self, user: Id, conn: ConnId) -> bool {
        self.sessions.lock().get(&user).is_some_and(|s| s.conn == conn)
    }

    fn in_channel(&self, channel: Id) -> Vec<Id> {
        self.sessions.lock().values().filter(|s| s.state.channel_id == channel).map(|s| s.state.user_id).collect()
    }
}

fn audience(st: &AppState, channel: Id) -> Vec<Id> {
    views::channel_audience(&st.db.lock(), &st.hub, channel).unwrap_or_default()
}

fn broadcast(st: &AppState, state: &VoiceState) {
    st.hub.send_users(audience(st, state.channel_id), &ServerEvent::VoiceState(state.clone()));
}

/// (pode falar, pode usar vídeo, mudo pelo servidor, surdo pelo servidor)
fn member_flags(st: &AppState, guild: Option<Id>, channel: Id, user: Id) -> Option<(bool, bool, bool, bool)> {
    let conn = st.db.lock();
    let (_, perms) = views::channel_access(&conn, channel, user).ok()?;
    if !perms.has(Perms::CONNECT) {
        return None;
    }
    let (mute, deaf) = match guild {
        Some(g) => conn
            .query_row(
                "SELECT server_mute, server_deaf FROM members WHERE guild_id=?1 AND user_id=?2",
                [g, user],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
            )
            .ok()?,
        None => (false, false),
    };
    Some((perms.has(Perms::SPEAK), perms.has(Perms::VIDEO), mute, deaf))
}

pub fn join(st: &AppState, user: Id, conn_id: ConnId, channel: Id, self_mute: bool, self_deaf: bool) -> Result<(), String> {
    let ch = {
        let conn = st.db.lock();
        let (ch, perms) = views::channel_access(&conn, channel, user).map_err(|_| "Canal não encontrado.")?;
        if !ch.kind.has_voice() {
            return Err("Esse não é um canal de voz.".into());
        }
        if !perms.has(Perms::CONNECT) {
            return Err("Você não pode conectar neste canal.".into());
        }
        if ch.kind == ChannelKind::Dm {
            let others = views::recipients(&conn, channel).unwrap_or_default();
            let blocked = others.iter().any(|&o| {
                o != user && views::relationship(&conn, o, user) == Some(FriendState::Blocked)
            });
            if blocked {
                return Err("Não foi possível ligar.".into());
            }
        }
        if ch.user_limit > 0 && !perms.has(Perms::MOVE_MEMBERS) {
            let others = st.voice.in_channel(channel).into_iter().filter(|u| *u != user).count();
            if others >= ch.user_limit as usize {
                return Err("O canal de voz está cheio.".into());
            }
        }
        ch
    };
    let (speak, video, server_mute, server_deaf) =
        member_flags(st, ch.guild_id, channel, user).ok_or("Você não pode conectar neste canal.")?;

    // outro aparelho do mesmo usuário é desconectado
    if let Some(old) = st.voice.sessions.lock().get(&user).map(|s| s.conn)
        && old != conn_id
    {
        st.hub.send_conn(old, ServerEvent::VoiceKicked { reason: "Você entrou na chamada em outro aparelho.".into() });
    }
    leave(st, user);

    let first_in_call = st.voice.in_channel(channel).is_empty();
    let session = Session {
        state: VoiceState {
            user_id: user,
            channel_id: channel,
            guild_id: ch.guild_id,
            self_mute,
            self_deaf,
            server_mute,
            server_deaf,
            camera: false,
            streaming: false,
        },
        conn: conn_id,
        can_speak: speak,
        can_video: video,
    };
    let (state, media) = (session.state.clone(), session.media());
    st.voice.sessions.lock().insert(user, session);
    st.voice.sfu.send(Cmd::Join { user, channel, perms: media });
    broadcast(st, &state);
    st.hub.send_conn(conn_id, ServerEvent::VoiceReady { channel_id: channel });
    st.hub.send_user(user, ServerEvent::RingStop { channel_id: channel });
    if first_in_call && ch.kind.is_private() {
        views::system_message(st, channel, user, MessageKind::Call, "");
    }
    Ok(())
}

pub fn leave(st: &AppState, user: Id) {
    let Some(s) = st.voice.sessions.lock().remove(&user) else { return };
    st.voice.sfu.send(Cmd::Leave { user });
    let channel_id = s.state.channel_id;
    let mut users = audience(st, channel_id);
    if !users.contains(&user) {
        users.push(user);
    }
    st.hub.send_users(users.iter().copied(), &ServerEvent::VoiceRemove { user_id: user, channel_id });
    // chamada encerrada: parar de tocar
    if s.state.guild_id.is_none() && st.voice.in_channel(channel_id).is_empty() {
        st.hub.send_users(users, &ServerEvent::RingStop { channel_id });
    }
}

fn kick(st: &AppState, user: Id, reason: &str) {
    let conn = st.voice.sessions.lock().get(&user).map(|s| s.conn);
    let Some(conn) = conn else { return };
    leave(st, user);
    st.hub.send_conn(conn, ServerEvent::VoiceKicked { reason: reason.to_owned() });
}

pub fn leave_channel(st: &AppState, user: Id, channel: Id) {
    if st.voice.state_of(user).is_some_and(|s| s.channel_id == channel) {
        kick(st, user, "Você saiu da conversa.");
    }
}

pub fn leave_guild(st: &AppState, user: Id, guild: Id) {
    if st.voice.state_of(user).is_some_and(|s| s.guild_id == Some(guild)) {
        kick(st, user, "Você saiu do servidor.");
    }
}

pub fn close_channel(st: &AppState, channel: Id) {
    for user in st.voice.in_channel(channel) {
        kick(st, user, "O canal foi excluído.");
    }
}

/// Fecha a conexão: a chamada pertence ao WebSocket que a iniciou.
pub fn disconnect_conn(st: &AppState, user: Id, conn: ConnId) {
    if st.voice.owned_by(user, conn) {
        leave(st, user);
    }
}

pub fn move_user(st: &AppState, guild: Id, user: Id, target: Id) {
    let Some(current) = st.voice.state_of(user) else { return };
    if current.guild_id != Some(guild) {
        return;
    }
    let conn = st.voice.sessions.lock().get(&user).map(|s| s.conn);
    let Some(conn) = conn else { return };
    if target == 0 {
        kick(st, user, "Um moderador desconectou você.");
    } else if let Err(e) = join(st, user, conn, target, current.self_mute, current.self_deaf) {
        st.hub.send_conn(conn, ServerEvent::Error { message: e });
    }
}

fn update(st: &AppState, user: Id, change: impl FnOnce(&mut Session)) {
    let updated = {
        let mut g = st.voice.sessions.lock();
        let Some(s) = g.get_mut(&user) else { return };
        change(s);
        (s.state.clone(), s.media())
    };
    st.voice.sfu.send(Cmd::Update { user, perms: updated.1 });
    broadcast(st, &updated.0);
}

/// Reaplica permissões depois de mudanças em cargos, canais ou moderação.
pub fn refresh_member(st: &AppState, guild: Id, user: Id) {
    let Some(current) = st.voice.state_of(user) else { return };
    if current.guild_id != Some(guild) {
        return;
    }
    match member_flags(st, current.guild_id, current.channel_id, user) {
        None => kick(st, user, "Você perdeu o acesso ao canal de voz."),
        Some((speak, video, mute, deaf)) => update(st, user, |s| {
            s.can_speak = speak;
            s.can_video = video;
            s.state.server_mute = mute;
            s.state.server_deaf = deaf;
            if !video {
                s.state.camera = false;
                s.state.streaming = false;
            }
        }),
    }
}

pub fn enforce_permissions(st: &AppState, guild: Id) {
    let users: Vec<Id> =
        st.voice.sessions.lock().values().filter(|s| s.state.guild_id == Some(guild)).map(|s| s.state.user_id).collect();
    for u in users {
        refresh_member(st, guild, u);
    }
}

pub fn set_self(st: &AppState, user: Id, conn: ConnId, self_mute: bool, self_deaf: bool) {
    if st.voice.owned_by(user, conn) {
        update(st, user, |s| {
            s.state.self_mute = self_mute;
            s.state.self_deaf = self_deaf;
        });
    }
}

pub fn speaking(st: &AppState, user: Id, conn: ConnId, speaking: bool) {
    let channel = {
        let g = st.voice.sessions.lock();
        match g.get(&user) {
            Some(s) if s.conn == conn && (!speaking || s.media().speak) => s.state.channel_id,
            _ => return,
        }
    };
    let others = st.voice.in_channel(channel);
    st.hub.send_users(others, &ServerEvent::Speaking { channel_id: channel, user_id: user, speaking });
}

pub fn rtc_offer(st: &AppState, user: Id, conn: ConnId, pc: PcKind, sdp: String, tracks: Vec<TrackInfo>) {
    if st.voice.owned_by(user, conn) && sdp.len() < 100_000 {
        st.voice.sfu.send(Cmd::Offer { user, pc, sdp, tracks });
    }
}

pub fn rtc_answer(st: &AppState, user: Id, conn: ConnId, sdp: String) {
    if st.voice.owned_by(user, conn) && sdp.len() < 200_000 {
        st.voice.sfu.send(Cmd::Answer { user, sdp });
    }
}

pub fn watch(st: &AppState, user: Id, conn: ConnId, target: Id, source: TrackSource, on: bool) {
    if st.voice.owned_by(user, conn) {
        st.voice.sfu.send(Cmd::Watch { user, target, source, on });
    }
}

pub fn ring(st: &AppState, user: Id, channel: Id) {
    if st.voice.state_of(user).is_none_or(|s| s.channel_id != channel) {
        return;
    }
    if !st.limiter.check(&format!("ring:{user}"), 5, std::time::Duration::from_secs(30)) {
        return;
    }
    let (from, targets) = {
        let conn = st.db.lock();
        let Ok((ch, _)) = views::channel_access(&conn, channel, user) else { return };
        if !ch.kind.is_private() {
            return;
        }
        let Ok(from) = views::load_user(&conn, &st.hub, user) else { return };
        (from, views::recipients(&conn, channel).unwrap_or_default())
    };
    let inside = st.voice.in_channel(channel);
    let targets = targets.into_iter().filter(|u| !inside.contains(u));
    st.hub.send_users(targets, &ServerEvent::Ring { channel_id: channel, from });
}

pub fn ring_decline(st: &AppState, user: Id, channel: Id) {
    if views::channel_access(&st.db.lock(), channel, user).is_ok() {
        st.hub.send_user(user, ServerEvent::RingStop { channel_id: channel });
    }
}

/// Repassa os eventos do SFU para os clientes.
pub async fn pump(st: Arc<AppState>, mut events: tokio::sync::mpsc::UnboundedReceiver<SfuEvent>) {
    while let Some(ev) = events.recv().await {
        match ev {
            SfuEvent::ToUser { user, event } => {
                let conn = st.voice.sessions.lock().get(&user).map(|s| s.conn);
                if let Some(conn) = conn {
                    st.hub.send_conn(conn, event);
                }
            }
            SfuEvent::Published { user, camera, screen } => {
                let changed = st.voice.state_of(user).is_some_and(|s| s.camera != camera || s.streaming != screen);
                if changed {
                    update(&st, user, |s| {
                        s.state.camera = camera;
                        s.state.streaming = screen;
                    });
                }
            }
            SfuEvent::Failed { user, reason } => kick(&st, user, reason),
        }
    }
}
