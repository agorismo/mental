//! WebSocket com reconexão automática e aplicação dos eventos ao estado.

use std::cell::{Cell, RefCell};

use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gloo_net::websocket::{Message as Frame, futures::WebSocket};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;

use crate::store::{Route, Session, Store};
use crate::{api, audio, js, platform, voice};

thread_local! {
    static TX: RefCell<Option<mpsc::UnboundedSender<ClientEvent>>> = const { RefCell::new(None) };
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    static IDLE: Cell<bool> = const { Cell::new(false) };
    static LAST_ACTIVITY: Cell<f64> = const { Cell::new(0.0) };
}

pub fn send(ev: ClientEvent) {
    TX.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            let _ = t.unbounded_send(ev);
        }
    });
}

pub fn start(store: Store) {
    if RUNNING.replace(true) {
        return;
    }
    watch_activity(store);
    spawn_local(async move {
        let mut delay = 500;
        while let Some(token) = api::token() {
            if let Ok(ws) = WebSocket::open(&api::gateway_url())
                && run(store, ws, token).await
            {
                delay = 500;
            }
            TX.with(|t| *t.borrow_mut() = None);
            store.connected.set(false);
            if api::token().is_none() {
                break;
            }
            TimeoutFuture::new(delay).await;
            delay = (delay * 2).min(8000);
        }
        RUNNING.set(false);
    });
}

/// Uma conexão do começo ao fim. Devolve verdadeiro se chegou a autenticar.
async fn run(store: Store, ws: WebSocket, token: String) -> bool {
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded::<ClientEvent>();
    let _ = tx.unbounded_send(ClientEvent::Identify { token });
    TX.with(|t| *t.borrow_mut() = Some(tx.clone()));
    spawn_local(async move {
        while let Some(ev) = rx.next().await {
            let Ok(json) = serde_json::to_string(&ev) else { continue };
            if sink.send(Frame::Text(json)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let last_pong = std::rc::Rc::new(Cell::new(js::now()));
    let pinger = {
        let last_pong = last_pong.clone();
        let tx = tx.clone();
        gloo_timers::callback::Interval::new(15_000, move || {
            // conexão morta que o navegador ainda não percebeu
            if js::now() - last_pong.get() > 50_000.0 {
                tx.close_channel();
            }
            let _ = tx.unbounded_send(ClientEvent::Ping { ts: js::now() });
        })
    };
    let _ = tx.unbounded_send(ClientEvent::Ping { ts: js::now() });

    let mut authenticated = false;
    while let Some(Ok(frame)) = stream.next().await {
        let Frame::Text(text) = frame else { continue };
        let ev = match serde_json::from_str::<ServerEvent>(&text) {
            Ok(ev) => ev,
            Err(e) => {
                leptos::logging::warn!("evento desconhecido: {e}");
                continue;
            }
        };
        authenticated |= matches!(ev, ServerEvent::Ready(_));
        if matches!(ev, ServerEvent::Pong { .. }) {
            last_pong.set(js::now());
        }
        apply(store, ev);
    }
    drop(pinger);
    tx.close_channel();
    authenticated
}

/// Marca como ausente depois de 10 minutos sem interação.
fn watch_activity(store: Store) {
    LAST_ACTIVITY.set(js::now());
    let target: web_sys::EventTarget = js::window().into();
    let active = move || {
        LAST_ACTIVITY.set(js::now());
        if IDLE.replace(false) {
            send(ClientEvent::SetIdle { idle: false });
        }
    };
    for name in ["mousemove", "keydown", "pointerdown", "focus"] {
        js::listen(&target, name, move |_: web_sys::Event| active());
    }
    js::listen(&target, "focus", move |_: web_sys::Event| {
        if let Some(c) = untrack(|| store.current_channel()) {
            store.ack(c);
        }
    });
    gloo_timers::callback::Interval::new(30_000, move || {
        if !IDLE.get() && js::now() - LAST_ACTIVITY.get() > 600_000.0 && !voice::in_call() {
            IDLE.set(true);
            send(ClientEvent::SetIdle { idle: true });
        }
    })
    .forget();
}

fn viewing(store: Store, channel: Id) -> bool {
    untrack(|| store.current_channel()) == Some(channel)
        && js::document().has_focus().unwrap_or(false)
        && !js::document().hidden()
}

fn on_message(store: Store, m: Message) {
    let channel = m.channel_id;
    let me = store.my_id();
    store.logs.update(|logs| {
        if let Some(log) = logs.get_mut(&channel)
            && log.loaded
            && log.at_latest
        {
            // substitui o envio otimista
            if let Some(nonce) = &m.nonce
                && m.author.id == me
            {
                log.list.retain(|x| x.nonce.as_ref() != Some(nonce));
            }
            match log.list.iter_mut().find(|x| x.id == m.id) {
                Some(x) => *x = m.clone(),
                None => log.list.push(m.clone()),
            }
        }
    });
    store.typing.update(|t| {
        t.remove(&(channel, m.author.id));
    });

    // atualiza o marcador de última mensagem
    store.guilds.update(|gs| {
        if let Some(c) = gs.iter_mut().flat_map(|g| &mut g.channels).find(|c| c.id == channel) {
            c.last_message_id = Some(m.id);
        }
    });
    store.dms.update(|d| {
        if let Some(i) = d.iter().position(|c| c.id == channel) {
            let mut c = d.remove(i);
            c.last_message_id = Some(m.id);
            d.insert(0, c);
        }
    });

    if m.author.id == me {
        store.reads.update(|r| {
            r.insert(channel, ReadState { channel_id: channel, last_read: m.id, mentions: 0 });
        });
        store.update_badge();
        return;
    }

    let c = store.channel_untracked(channel);
    let private = c.as_ref().is_some_and(|c| c.kind.is_private());
    let replied = m.reply_to.as_ref().is_some_and(|r| r.author.id == me);
    let my_roles: Vec<Id> = m
        .guild_id
        .and_then(|g| {
            untrack(|| store.guild(g)).and_then(|g| g.members.iter().find(|x| x.user.id == me).map(|x| x.roles.clone()))
        })
        .unwrap_or_default();
    let mentioned = m.mention_everyone
        || m.mentions.contains(&me)
        || m.mention_roles.iter().any(|r| my_roles.contains(r))
        || replied;

    if viewing(store, channel) {
        store.ack(channel);
        return;
    }
    if mentioned || private {
        store.reads.update(|r| {
            let e = r.entry(channel).or_insert(ReadState { channel_id: channel, last_read: 0, mentions: 0 });
            e.mentions += 1;
        });
        store.update_badge();
    }

    let prefs = store.prefs.get_untracked();
    let muted = prefs.muted.contains(&channel) || m.guild_id.is_some_and(|g| prefs.muted.contains(&g));
    let dnd = store.me.with_untracked(|u| u.as_ref().is_some_and(|u| u.preferred_status == Status::Dnd));
    if (mentioned || private) && !muted && !dnd {
        if prefs.sounds {
            audio::play(audio::Sound::Message);
        }
        if prefs.notifications {
            let title = match &c {
                Some(c) if !private => format!("{} (#{})", m.author.display_name, c.name),
                _ => m.author.display_name.clone(),
            };
            let body = if m.content.is_empty() { "enviou um anexo".to_owned() } else { crate::markdown::plain(store, &m) };
            let icon = m.author.avatar.as_deref().map(api::file);
            let id = m.id;
            platform::notify(&title, &body, icon.as_deref(), move || store.jump(channel, id));
        }
    }
}

fn update_user(store: Store, user: User) {
    store.me.update(|me| {
        if let Some(me) = me
            && me.user.id == user.id
        {
            let custom = me.user.custom_status.clone();
            me.user = user.clone();
            if me.preferred_status == Status::Invisible {
                me.user.custom_status = custom;
            }
        }
    });
    store.guilds.update(|gs| {
        for m in gs.iter_mut().flat_map(|g| &mut g.members).filter(|m| m.user.id == user.id) {
            m.user = user.clone();
        }
    });
    store.dms.update(|d| {
        for u in d.iter_mut().flat_map(|c| &mut c.recipients).filter(|u| u.id == user.id) {
            *u = user.clone();
        }
    });
    store.relationships.update(|r| {
        for r in r.iter_mut().filter(|r| r.user.id == user.id) {
            r.user = user.clone();
        }
    });
}

/// Tira o usuário de um canal que deixou de existir para ele.
fn fix_route(store: Store) {
    match store.route.get_untracked() {
        Route::Guild(g, c) => {
            let exists = store.guilds.with_untracked(|gs| {
                gs.iter().find(|x| x.id == g).map(|x| c.is_none_or(|c| x.channels.iter().any(|y| y.id == c)))
            });
            match exists {
                None => store.go(Route::Friends(crate::store::FriendsTab::Online)),
                Some(false) => store.go_guild(g),
                Some(true) => {}
            }
        }
        Route::Dm(c) => {
            if !store.dms.with_untracked(|d| d.iter().any(|x| x.id == c)) {
                store.go(Route::Friends(crate::store::FriendsTab::Online));
            }
        }
        Route::Friends(_) => {}
    }
}

fn apply(store: Store, ev: ServerEvent) {
    match ev {
        ServerEvent::Ready(r) => {
            let r = *r;
            let reconnect = store.session.get_untracked() == Session::Ready;
            batch_ready(store, r);
            store.session.set(Session::Ready);
            store.connected.set(true);
            IDLE.set(false);
            if reconnect {
                // mensagens podem ter chegado enquanto estávamos fora
                store.logs.set(Default::default());
                voice::reconnect();
            }
            fix_route(store);
            store.update_badge();
        }
        ServerEvent::InvalidSession => store.session_expired(),
        ServerEvent::Pong { ts } => store.ping.set(Some((js::now() - ts).max(0.0) as u32)),
        ServerEvent::MeUpdate(me) => store.me.set(Some(*me)),
        ServerEvent::UserUpdate(u) => update_user(store, u),
        ServerEvent::GuildSync(g) => {
            let g = *g;
            store.guilds.update(|gs| match gs.iter_mut().find(|x| x.id == g.id) {
                Some(x) => *x = g,
                None => gs.push(g),
            });
            fix_route(store);
        }
        ServerEvent::GuildRemove { guild_id } => {
            store.guilds.update(|gs| gs.retain(|g| g.id != guild_id));
            store.modal.set(None);
            fix_route(store);
        }
        ServerEvent::ChannelSync(c) => store.upsert_dm(*c),
        ServerEvent::ChannelRemove { channel_id } => {
            store.dms.update(|d| d.retain(|c| c.id != channel_id));
            fix_route(store);
        }
        ServerEvent::RelationshipUpdate(rel) => {
            if rel.state == FriendState::Incoming && !store.relationships.with_untracked(|r| r.iter().any(|x| x.user.id == rel.user.id)) {
                platform::notify("Pedido de amizade", &rel.user.display_name, None, || {});
            }
            store.relationships.update(|r| match r.iter_mut().find(|x| x.user.id == rel.user.id) {
                Some(x) => *x = rel,
                None => r.push(rel),
            });
        }
        ServerEvent::RelationshipRemove { user_id } => store.relationships.update(|r| r.retain(|x| x.user.id != user_id)),
        ServerEvent::MessageCreate(m) => on_message(store, *m),
        ServerEvent::MessageUpdate(m) => {
            let m = *m;
            store.logs.update(|logs| {
                if let Some(x) = logs.get_mut(&m.channel_id).and_then(|l| l.list.iter_mut().find(|x| x.id == m.id)) {
                    *x = m;
                }
            });
        }
        ServerEvent::MessageDelete { channel_id, message_id } => {
            store.logs.update(|logs| {
                if let Some(l) = logs.get_mut(&channel_id) {
                    l.list.retain(|m| m.id != message_id);
                    for m in &mut l.list {
                        if let Some(r) = &mut m.reply_to
                            && r.id == message_id
                        {
                            r.id = 0;
                            r.content.clear();
                        }
                    }
                }
            });
        }
        ServerEvent::Typing { channel_id, user_id } => {
            let until = js::now() + 8000.0;
            store.typing.update(|t| {
                t.insert((channel_id, user_id), until);
            });
            gloo_timers::callback::Timeout::new(8100, move || {
                store.typing.update(|t| t.retain(|_, v| *v > js::now()));
            })
            .forget();
        }
        ServerEvent::Ack(a) => {
            store.reads.update(|r| {
                r.insert(a.channel_id, a);
            });
            store.update_badge();
        }
        ServerEvent::VoiceState(v) => voice::on_state(store, v),
        ServerEvent::VoiceRemove { user_id, channel_id } => voice::on_remove(store, user_id, channel_id),
        ServerEvent::Speaking { user_id, speaking, .. } => store.speaking.update(|s| {
            if speaking {
                s.insert(user_id);
            } else {
                s.remove(&user_id);
            }
        }),
        ServerEvent::VoiceReady { channel_id } => voice::on_ready(store, channel_id),
        ServerEvent::VoiceKicked { reason } => voice::on_kicked(store, reason),
        ServerEvent::RtcAnswer { pc, sdp } => voice::on_answer(pc, sdp),
        ServerEvent::RtcOffer { sdp, tracks } => voice::on_offer(sdp, tracks),
        ServerEvent::Ring { channel_id, from } => {
            if voice::channel() != Some(channel_id) && !store.is_muted(channel_id) {
                platform::notify("Chamada recebida", &from.display_name, None, || {});
                store.ring.set(Some((channel_id, from)));
                audio::start_ringing();
            }
        }
        ServerEvent::RingStop { channel_id } => {
            if store.ring.with_untracked(|r| r.as_ref().is_some_and(|r| r.0 == channel_id)) {
                store.ring.set(None);
                audio::stop_ringing();
            }
        }
        ServerEvent::Error { message } => store.toast(message, true),
    }
}

fn batch_ready(store: Store, r: Ready) {
    store.ice.set(r.ice_servers);
    store.me.set(Some(r.me));
    store.guilds.set(r.guilds);
    store.dms.set(r.dms);
    store.relationships.set(r.relationships);
    store.reads.set(r.read_states.into_iter().map(|s| (s.channel_id, s)).collect());
    store.voice_states.set(r.voice_states.into_iter().map(|v| (v.user_id, v)).collect());
    store.speaking.set(Default::default());
    store.typing.set(Default::default());
}
