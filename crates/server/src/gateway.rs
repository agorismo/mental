//! WebSocket: autenticação, presença, sinalização de voz e eventos.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use mental_protocol::{ClientEvent, Id, ServerEvent};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::state::AppState;
use crate::{auth, views, voice};

const QUEUE: usize = 2048;
/// O cliente manda ping a cada 15 s.
const IDLE_LIMIT: Duration = Duration::from_secs(60);

pub async fn upgrade(ws: WebSocketUpgrade, State(st): State<Arc<AppState>>) -> Response {
    ws.max_message_size(256 * 1024).on_upgrade(move |socket| handle(socket, st))
}

fn encode(ev: &ServerEvent) -> Option<Message> {
    serde_json::to_string(ev).ok().map(|s| Message::Text(s.into()))
}

fn decode(msg: Message) -> Option<ClientEvent> {
    match msg {
        Message::Text(t) => serde_json::from_str(&t).ok(),
        _ => None,
    }
}

async fn handle(mut socket: WebSocket, st: Arc<AppState>) {
    // o token vai na primeira mensagem, nunca na URL (que aparece em logs)
    let identified = timeout(Duration::from_secs(10), socket.recv()).await;
    let token = match identified {
        Ok(Some(Ok(msg))) => match decode(msg) {
            Some(ClientEvent::Identify { token }) => token,
            _ => return,
        },
        _ => return,
    };
    let Ok(session) = auth::authenticate(&st, &token) else {
        if let Some(m) = encode(&ServerEvent::InvalidSession) {
            let _ = socket.send(m).await;
        }
        return;
    };
    let user = session.user_id;

    let (tx, mut rx) = mpsc::channel(QUEUE);
    let was_online = st.hub.is_connected(user);
    let conn = st.hub.add(user, session.session_id, tx);
    let ready = match views::ready(&st, user) {
        Ok(r) => r,
        Err(_) => {
            st.hub.remove(conn);
            return;
        }
    };
    let (mut sink, mut stream) = socket.split();
    let sent = match encode(&ServerEvent::Ready(Box::new(ready))) {
        Some(m) => sink.send(m).await.is_ok(),
        None => false,
    };
    if !sent {
        st.hub.remove(conn);
        return;
    }
    if !was_online {
        views::broadcast_user(&st, user);
    }

    let writer = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let stop = matches!(ev, ServerEvent::InvalidSession);
            let Some(m) = encode(&ev) else { continue };
            if sink.send(m).await.is_err() || stop {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let mut writer = writer;
    loop {
        tokio::select! {
            // a fila fecha quando a sessão é revogada ou o cliente não acompanha
            _ = &mut writer => break,
            msg = timeout(IDLE_LIMIT, stream.next()) => {
                let Ok(Some(Ok(msg))) = msg else { break };
                if matches!(msg, Message::Close(_)) {
                    break;
                }
                let Some(ev) = decode(msg) else { continue };
                if !st.limiter.check(&format!("ws:{conn}"), 200, Duration::from_secs(10)) {
                    continue;
                }
                event(&st, user, conn, ev);
            }
        }
    }

    writer.abort();
    st.hub.remove(conn);
    voice::disconnect_conn(&st, user, conn);
    views::broadcast_user(&st, user);
}

fn event(st: &AppState, user: Id, conn: u64, ev: ClientEvent) {
    match ev {
        ClientEvent::Identify { .. } => {}
        ClientEvent::Ping { ts } => st.hub.send_conn(conn, ServerEvent::Pong { ts }),
        ClientEvent::SetIdle { idle } => {
            st.hub.set_idle(conn, idle);
            views::broadcast_user(st, user);
        }
        ClientEvent::VoiceJoin { channel_id, self_mute, self_deaf } => {
            if let Err(message) = voice::join(st, user, conn, channel_id, self_mute, self_deaf) {
                st.hub.send_conn(conn, ServerEvent::VoiceKicked { reason: message });
            }
        }
        ClientEvent::VoiceLeave => voice::disconnect_conn(st, user, conn),
        ClientEvent::VoiceSelf { self_mute, self_deaf } => voice::set_self(st, user, conn, self_mute, self_deaf),
        ClientEvent::Speaking { speaking } => voice::speaking(st, user, conn, speaking),
        ClientEvent::RtcOffer { pc, sdp, tracks } => voice::rtc_offer(st, user, conn, pc, sdp, tracks),
        ClientEvent::RtcAnswer { sdp } => voice::rtc_answer(st, user, conn, sdp),
        ClientEvent::Watch { user_id, source, on } => voice::watch(st, user, conn, user_id, source, on),
        ClientEvent::Ring { channel_id } => voice::ring(st, user, channel_id),
        ClientEvent::RingDecline { channel_id } => voice::ring_decline(st, user, channel_id),
    }
}
