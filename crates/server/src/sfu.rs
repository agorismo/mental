//! SFU: recebe a mídia de cada participante uma vez e repassa a quem assiste.
//!
//! Cada participante tem uma conexão de envio (`Publish`, o cliente oferta), uma
//! de recebimento (`Subscribe`, o servidor oferta) e, no Android, uma extra para
//! a captura de tela nativa. Separar envio e recebimento elimina colisões de
//! negociação. Tudo roda em uma thread própria, sobre um único socket UDP.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mental_protocol::{Id, PcKind, ServerEvent, TrackInfo, TrackSource};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, KeyframeRequestKind, MediaData, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::mpsc::UnboundedSender;

/// Tempo que uma conexão pode ficar caída antes de ser descartada.
const GRACE: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Debug)]
pub enum Cmd {
    Join { user: Id, channel: Id, perms: MediaPerms },
    Leave { user: Id },
    Update { user: Id, perms: MediaPerms },
    Offer { user: Id, pc: PcKind, sdp: String, tracks: Vec<TrackInfo> },
    Answer { user: Id, sdp: String },
    Watch { user: Id, target: Id, source: TrackSource, on: bool },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MediaPerms {
    /// Pode ser ouvido.
    pub speak: bool,
    /// Ouve os outros.
    pub hear: bool,
    pub video: bool,
}

#[derive(Debug)]
pub enum SfuEvent {
    ToUser { user: Id, event: ServerEvent },
    Published { user: Id, camera: bool, screen: bool },
    Failed { user: Id, reason: &'static str },
}

pub struct SfuHandle {
    tx: mpsc::Sender<Cmd>,
    waker: UdpSocket,
    wake_addr: SocketAddr,
    pub media_addr: SocketAddr,
}

impl SfuHandle {
    pub fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            let _ = self.waker.send_to(&[0xff], self.wake_addr);
        }
    }
}

pub fn start(port: u16, public_ip: IpAddr, events: UnboundedSender<SfuEvent>) -> anyhow::Result<SfuHandle> {
    str0m::crypto::from_feature_flags().install_process_default();

    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None)?;
    // vídeo gera rajadas; buffers pequenos descartam pacotes
    let _ = socket.set_recv_buffer_size(4 * 1024 * 1024);
    let _ = socket.set_send_buffer_size(4 * 1024 * 1024);
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    let socket: UdpSocket = socket.into();
    let port = socket.local_addr()?.port();
    let media_addr = SocketAddr::new(public_ip, port);
    let waker = UdpSocket::bind("127.0.0.1:0")?;
    let wake_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("sfu".into()).spawn(move || {
        loop {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Sfu {
                    socket: &socket,
                    addr: media_addr,
                    events: events.clone(),
                    peers: HashMap::new(),
                    routes: HashMap::new(),
                }
                .run(&rx)
            }));
            match run {
                Ok(()) => break,
                Err(_) => tracing::error!("o SFU falhou e foi reiniciado"),
            }
        }
    })?;

    Ok(SfuHandle { tx, waker, wake_addr, media_addr })
}

struct Peer {
    rtc: Rtc,
    created: Instant,
    connected: bool,
    lost_at: Option<Instant>,
}

struct PubTrack {
    mid: Mid,
    source: TrackSource,
    last_keyframe: Option<Instant>,
}

struct Publisher {
    peer: Peer,
    tracks: Vec<PubTrack>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    owner: Id,
    pc: PcKind,
    mid: Mid,
    source: TrackSource,
}

struct Slot {
    mid: Mid,
    kind: MediaKind,
    /// Faixa que o slot carrega; `None` = livre.
    key: Option<Key>,
    /// Só depois da resposta do cliente a mídia pode ser escrita.
    ready: bool,
}

struct Subscriber {
    peer: Peer,
    pending: Option<SdpPendingOffer>,
    slots: Vec<Slot>,
}

struct Participant {
    channel: Id,
    perms: MediaPerms,
    publish: Option<Publisher>,
    native: Option<Publisher>,
    sub: Option<Subscriber>,
    watching: HashSet<(Id, TrackSource)>,
}

struct Sfu<'a> {
    socket: &'a UdpSocket,
    addr: SocketAddr,
    events: UnboundedSender<SfuEvent>,
    peers: HashMap<Id, Participant>,
    /// endereço remoto → conexão, para não testar todas a cada pacote
    routes: HashMap<SocketAddr, (Id, PcKind)>,
}

fn new_peer(addr: SocketAddr) -> Option<Peer> {
    let now = Instant::now();
    let mut rtc = Rtc::builder()
        .set_ice_lite(true)
        .clear_codecs()
        .enable_opus(true, false)
        .enable_vp8(true)
        .enable_h264(true)
        .build(now);
    let candidate = Candidate::host(addr, "udp").ok()?;
    rtc.add_local_candidate(candidate);
    Some(Peer { rtc, created: now, connected: false, lost_at: None })
}

/// Esvazia as saídas de uma conexão e devolve o próximo instante de acordar.
fn drain(peer: &mut Peer, socket: &UdpSocket, mut on_event: impl FnMut(Event)) -> Option<Instant> {
    while peer.rtc.is_alive() {
        match peer.rtc.poll_output() {
            Ok(Output::Transmit(t)) => {
                let _ = socket.send_to(&t.contents, t.destination);
            }
            Ok(Output::Timeout(t)) => return Some(t),
            Ok(Output::Event(e)) => {
                match &e {
                    Event::Connected => {
                        peer.connected = true;
                        peer.lost_at = None;
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        peer.lost_at.get_or_insert_with(Instant::now);
                    }
                    Event::IceConnectionStateChange(_) => peer.lost_at = None,
                    _ => {}
                }
                on_event(e);
            }
            Err(e) => {
                tracing::debug!("conexão de mídia encerrada: {e}");
                peer.rtc.disconnect();
            }
        }
    }
    None
}

fn peer_expired(p: &Peer, now: Instant) -> bool {
    !p.rtc.is_alive()
        || p.lost_at.is_some_and(|t| now - t > GRACE)
        || (!p.connected && now - p.created > CONNECT_TIMEOUT)
}

impl Participant {
    fn peer_mut(&mut self, pc: PcKind) -> Option<&mut Peer> {
        match pc {
            PcKind::Publish => self.publish.as_mut().map(|p| &mut p.peer),
            PcKind::Native => self.native.as_mut().map(|p| &mut p.peer),
            PcKind::Subscribe => self.sub.as_mut().map(|p| &mut p.peer),
        }
    }

    fn publisher(&mut self, pc: PcKind) -> Option<&mut Publisher> {
        match pc {
            PcKind::Publish => self.publish.as_mut(),
            PcKind::Native => self.native.as_mut(),
            PcKind::Subscribe => None,
        }
    }

    fn published(&self) -> impl Iterator<Item = (PcKind, &PubTrack)> {
        let a = self.publish.iter().flat_map(|p| p.tracks.iter().map(|t| (PcKind::Publish, t)));
        let b = self.native.iter().flat_map(|p| p.tracks.iter().map(|t| (PcKind::Native, t)));
        a.chain(b)
    }
}

struct Forward {
    from: Id,
    pc: PcKind,
    data: MediaData,
}

enum Feedback {
    /// Um espectador pediu um quadro-chave da faixa.
    Keyframe(Key, KeyframeRequestKind),
}

impl Sfu<'_> {
    fn run(mut self, rx: &mpsc::Receiver<Cmd>) {
        let mut buf = vec![0u8; 2048];
        loop {
            loop {
                match rx.try_recv() {
                    Ok(cmd) => self.command(cmd),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            self.expire();
            self.reconcile();
            let timeout = self.poll_all();

            let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            let _ = self.socket.set_read_timeout(Some(wait));
            match self.socket.recv_from(&mut buf) {
                Ok((n, source)) => self.receive(source, &buf[..n]),
                Err(e) => match e.kind() {
                    // Windows devolve ConnectionReset quando o destino fecha a porta
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset => {}
                    _ => {
                        tracing::warn!("leitura UDP: {e}");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                },
            }

            let now = Instant::now();
            for p in self.peers.values_mut() {
                for pc in [PcKind::Publish, PcKind::Native, PcKind::Subscribe] {
                    if let Some(peer) = p.peer_mut(pc)
                        && peer.rtc.is_alive()
                        && peer.rtc.handle_input(Input::Timeout(now)).is_err()
                    {
                        peer.rtc.disconnect();
                    }
                }
            }
        }
    }

    fn receive(&mut self, source: SocketAddr, data: &[u8]) {
        let Ok(contents) = data.try_into() else { return };
        let input = Input::Receive(
            Instant::now(),
            Receive { proto: Protocol::Udp, source, destination: self.addr, contents },
        );
        let cached = self.routes.get(&source).copied().filter(|(user, pc)| {
            self.peers
                .get_mut(user)
                .and_then(|p| p.peer_mut(*pc))
                .is_some_and(|peer| peer.rtc.accepts(&input))
        });
        let route = cached.or_else(|| {
            self.peers.iter_mut().find_map(|(user, p)| {
                [PcKind::Publish, PcKind::Subscribe, PcKind::Native]
                    .into_iter()
                    .find(|pc| p.peer_mut(*pc).is_some_and(|peer| peer.rtc.accepts(&input)))
                    .map(|pc| (*user, pc))
            })
        });
        let Some((user, pc)) = route else { return };
        self.routes.insert(source, (user, pc));
        if let Some(peer) = self.peers.get_mut(&user).and_then(|p| p.peer_mut(pc))
            && let Err(e) = peer.rtc.handle_input(input)
        {
            tracing::debug!("entrada de {user}: {e}");
            peer.rtc.disconnect();
        }
    }

    fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join { user, channel, perms } => {
                self.remove(user);
                self.peers.insert(
                    user,
                    Participant { channel, perms, publish: None, native: None, sub: None, watching: HashSet::new() },
                );
            }
            Cmd::Leave { user } => self.remove(user),
            Cmd::Update { user, perms } => {
                if let Some(p) = self.peers.get_mut(&user) {
                    p.perms = perms;
                }
            }
            Cmd::Offer { user, pc, sdp, tracks } => self.offer(user, pc, &sdp, tracks),
            Cmd::Answer { user, sdp } => self.answer(user, &sdp),
            Cmd::Watch { user, target, source, on } => {
                if let Some(p) = self.peers.get_mut(&user) {
                    if on {
                        p.watching.insert((target, source));
                    } else {
                        p.watching.remove(&(target, source));
                    }
                }
            }
        }
    }

    fn remove(&mut self, user: Id) {
        self.peers.remove(&user);
        self.routes.retain(|_, (u, _)| *u != user);
        for p in self.peers.values_mut() {
            p.watching.retain(|(owner, _)| *owner != user);
        }
    }

    fn error(&self, user: Id, message: &str) {
        let _ = self.events.send(SfuEvent::ToUser { user, event: ServerEvent::Error { message: message.into() } });
    }

    fn offer(&mut self, user: Id, pc: PcKind, sdp: &str, tracks: Vec<TrackInfo>) {
        let addr = self.addr;
        let Some(p) = self.peers.get_mut(&user) else { return };
        let slot = match pc {
            PcKind::Publish => &mut p.publish,
            PcKind::Native => {
                // cada captura nativa é uma conexão nova; sem faixas = encerrar
                p.native = None;
                if tracks.is_empty() {
                    self.announce(user);
                    return;
                }
                &mut p.native
            }
            PcKind::Subscribe => return,
        };
        let parsed = match SdpOffer::from_sdp_string(sdp) {
            Ok(o) => o,
            Err(e) => {
                tracing::debug!("oferta inválida de {user}: {e}");
                return self.error(user, "Oferta de mídia inválida.");
            }
        };
        if slot.is_none() {
            let Some(peer) = new_peer(addr) else { return self.error(user, "Falha ao criar a conexão de mídia.") };
            *slot = Some(Publisher { peer, tracks: Vec::new() });
        }
        let Some(publisher) = slot.as_mut() else { return };
        tracing::debug!(user, ?pc, tracks = tracks.len(), "oferta recebida");
        let answer = match publisher.peer.rtc.sdp_api().accept_offer(parsed) {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!("oferta recusada de {user}: {e}");
                *slot = None;
                return self.error(user, "O servidor recusou a oferta de mídia.");
            }
        };
        publisher.tracks = tracks
            .iter()
            .take(4)
            .filter_map(|t| {
                if t.mid.is_empty() || t.mid.len() > 16 {
                    return None;
                }
                Some(PubTrack { mid: Mid::from(t.mid.as_str()), source: t.source, last_keyframe: None })
            })
            .collect();
        let _ = self.events.send(SfuEvent::ToUser {
            user,
            event: ServerEvent::RtcAnswer { pc, sdp: answer.to_sdp_string() },
        });
        self.announce(user);
    }

    /// Informa se o usuário está com câmera ou tela ativas.
    fn announce(&self, user: Id) {
        let Some(p) = self.peers.get(&user) else { return };
        let has = |s| p.perms.video && p.published().any(|(_, t)| t.source == s);
        let _ = self.events.send(SfuEvent::Published {
            user,
            camera: has(TrackSource::Camera),
            screen: has(TrackSource::Screen),
        });
    }

    fn answer(&mut self, user: Id, sdp: &str) {
        tracing::debug!(user, "resposta recebida");
        let Some(sub) = self.peers.get_mut(&user).and_then(|p| p.sub.as_mut()) else { return };
        let Some(pending) = sub.pending.take() else { return };
        let result = SdpAnswer::from_sdp_string(sdp)
            .map_err(|e| e.to_string())
            .and_then(|a| sub.peer.rtc.sdp_api().accept_answer(pending, a).map_err(|e| e.to_string()));
        if let Err(e) = result {
            tracing::warn!("resposta recusada de {user}: {e}");
            sub.peer.rtc.disconnect();
            return;
        }
        let mut fresh = Vec::new();
        for slot in &mut sub.slots {
            if !slot.ready
                && let Some(key) = slot.key
            {
                slot.ready = true;
                if key.source.is_video() {
                    fresh.push(key);
                }
            }
        }
        for key in fresh {
            self.keyframe(key, KeyframeRequestKind::Pli);
        }
    }

    fn keyframe(&mut self, key: Key, kind: KeyframeRequestKind) {
        let Some(publisher) = self.peers.get_mut(&key.owner).and_then(|p| p.publisher(key.pc)) else { return };
        let Some(track) = publisher.tracks.iter_mut().find(|t| t.mid == key.mid) else { return };
        if track.last_keyframe.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        if let Some(mut w) = publisher.peer.rtc.writer(key.mid)
            && w.request_keyframe(None, kind).is_ok()
        {
            track.last_keyframe = Some(Instant::now());
        }
    }

    /// Faz as faixas de cada assinante refletirem o que ele deveria receber.
    fn reconcile(&mut self) {
        // o que cada um publica agora
        let published: Vec<(Id, Id, Key)> = self
            .peers
            .iter()
            .flat_map(|(user, p)| {
                p.published()
                    .filter(|(_, t)| if t.source.is_video() { p.perms.video } else { p.perms.speak })
                    .map(|(pc, t)| (*user, p.channel, Key { owner: *user, pc, mid: t.mid, source: t.source }))
            })
            .collect();

        let addr = self.addr;
        let events = self.events.clone();
        for (&user, p) in &mut self.peers {
            let wanted: Vec<Key> = published
                .iter()
                .filter(|(owner, channel, _)| *owner != user && *channel == p.channel)
                .map(|(_, _, key)| *key)
                .filter(|k| match k.source {
                    TrackSource::Mic => p.perms.hear,
                    TrackSource::Camera | TrackSource::Screen => p.watching.contains(&(k.owner, k.source)),
                    TrackSource::ScreenAudio => p.perms.hear && p.watching.contains(&(k.owner, TrackSource::Screen)),
                })
                .collect();

            if p.sub.is_none() {
                if wanted.is_empty() {
                    continue;
                }
                let Some(peer) = new_peer(addr) else { continue };
                p.sub = Some(Subscriber { peer, pending: None, slots: Vec::new() });
            }
            let Some(sub) = p.sub.as_mut() else { continue };
            if sub.pending.is_some() || !sub.peer.rtc.is_alive() {
                continue;
            }

            let release: Vec<Mid> = sub
                .slots
                .iter()
                .filter(|s| s.key.is_some_and(|k| !wanted.contains(&k)))
                .map(|s| s.mid)
                .collect();
            let missing: Vec<Key> = wanted
                .iter()
                .copied()
                .filter(|k| !sub.slots.iter().any(|s| s.key == Some(*k)))
                .collect();
            if release.is_empty() && missing.is_empty() {
                continue;
            }

            let mut change = sub.peer.rtc.sdp_api();
            let mut released = Vec::new();
            for slot in &mut sub.slots {
                if release.contains(&slot.mid) {
                    slot.key = None;
                    slot.ready = false;
                    released.push(slot.mid);
                }
            }
            for key in missing {
                let kind = if key.source.is_video() { MediaKind::Video } else { MediaKind::Audio };
                if let Some(slot) = sub.slots.iter_mut().find(|s| s.key.is_none() && s.kind == kind) {
                    slot.key = Some(key);
                    slot.ready = false;
                    released.retain(|m| *m != slot.mid);
                    change.set_direction(slot.mid, Direction::SendOnly);
                } else {
                    let stream = format!("u{}", key.owner);
                    let mid = change.add_media(kind, Direction::SendOnly, Some(stream), None, None);
                    sub.slots.push(Slot { mid, kind, key: Some(key), ready: false });
                }
            }
            for mid in released {
                change.set_direction(mid, Direction::Inactive);
            }

            // trocar só o dono de um slot já ativo não gera mudança no SDP
            let applied = change.apply();
            let tracks: Vec<TrackInfo> = sub
                .slots
                .iter()
                .filter_map(|s| {
                    s.key.map(|k| TrackInfo { mid: s.mid.to_string(), source: k.source, user_id: k.owner })
                })
                .collect();
            match applied {
                Some((offer, pending)) => {
                    tracing::debug!(user, tracks = tracks.len(), "enviando oferta de recebimento");
                    sub.pending = Some(pending);
                    let _ = events.send(SfuEvent::ToUser {
                        user,
                        event: ServerEvent::RtcOffer { sdp: offer.to_sdp_string(), tracks },
                    });
                }
                None => {
                    for slot in &mut sub.slots {
                        slot.ready = slot.key.is_some();
                    }
                    // oferta vazia: apenas atualiza o mapa de faixas no cliente
                    let _ = events.send(SfuEvent::ToUser {
                        user,
                        event: ServerEvent::RtcOffer { sdp: String::new(), tracks },
                    });
                }
            }
        }
    }

    fn poll_all(&mut self) -> Instant {
        loop {
            let mut timeout = Instant::now() + Duration::from_millis(200);
            let mut media = Vec::new();
            let mut feedback = Vec::new();
            let mut connected = Vec::new();
            let socket = self.socket;
            for (&user, p) in &mut self.peers {
                for (pc, publisher) in [(PcKind::Publish, &mut p.publish), (PcKind::Native, &mut p.native)] {
                    let Some(publisher) = publisher else { continue };
                    let t = drain(&mut publisher.peer, socket, |e| {
                        if let Event::MediaData(data) = e {
                            media.push(Forward { from: user, pc, data });
                        }
                    });
                    if let Some(t) = t {
                        timeout = timeout.min(t);
                    }
                }
                if let Some(sub) = &mut p.sub {
                    let slots = &sub.slots;
                    let t = drain(&mut sub.peer, socket, |e| match e {
                        Event::KeyframeRequest(req) => {
                            if let Some(key) = slots.iter().find(|s| s.mid == req.mid).and_then(|s| s.key) {
                                feedback.push(Feedback::Keyframe(key, req.kind));
                            }
                        }
                        Event::Connected => {
                            connected.extend(slots.iter().filter_map(|s| s.key).filter(|k| k.source.is_video()));
                        }
                        _ => {}
                    });
                    if let Some(t) = t {
                        timeout = timeout.min(t);
                    }
                }
            }

            let more = !media.is_empty() || !feedback.is_empty() || !connected.is_empty();
            for f in media {
                self.forward(f);
            }
            for f in feedback {
                let Feedback::Keyframe(key, kind) = f;
                self.keyframe(key, kind);
            }
            for key in connected {
                self.keyframe(key, KeyframeRequestKind::Pli);
            }
            if !more {
                return timeout;
            }
        }
    }

    fn forward(&mut self, f: Forward) {
        let Some(origin) = self.peers.get(&f.from) else { return };
        let channel = origin.channel;
        let Some(source) = origin.published().find(|(pc, t)| *pc == f.pc && t.mid == f.data.mid).map(|(_, t)| t.source)
        else {
            return;
        };
        let key = Key { owner: f.from, pc: f.pc, mid: f.data.mid, source };
        if !f.data.contiguous && source.is_video() {
            self.keyframe(key, KeyframeRequestKind::Fir);
        }
        for p in self.peers.values_mut() {
            if p.channel != channel {
                continue;
            }
            let Some(sub) = p.sub.as_mut() else { continue };
            let Some(mid) = sub.slots.iter().find(|s| s.ready && s.key == Some(key)).map(|s| s.mid) else { continue };
            let Some(mut writer) = sub.peer.rtc.writer(mid) else { continue };
            let Some(pt) = writer.match_params(f.data.params) else { continue };
            // a rotação da câmera do celular viaja numa extensão RTP
            if let Some(o) = f.data.ext_vals.video_orientation {
                writer = writer.video_orientation(o);
            }
            if let Err(e) = writer.write(pt, f.data.network_time, f.data.time, f.data.data.clone()) {
                tracing::debug!("escrita de mídia: {e}");
            }
        }
    }

    /// Descarta conexões mortas.
    fn expire(&mut self) {
        let now = Instant::now();
        let mut failed = Vec::new();
        let mut native_gone = Vec::new();
        let mut sub_dropped = Vec::new();
        for (&user, p) in &mut self.peers {
            // A conexão de publicação é a "linha de vida" da pessoa na chamada:
            // se ela cai, a pessoa está realmente desconectada.
            if let Some(x) = &p.publish
                && peer_expired(&x.peer, now)
            {
                tracing::debug!(user, alive = x.peer.rtc.is_alive(), lost = x.peer.lost_at.is_some(), connected = x.peer.connected, "conexão de publicação expirada");
                failed.push(user);
            }
            // A conexão de recebimento é descartável: se ela morre, apenas a
            // recriamos; nunca derruba a pessoa da chamada.
            if let Some(x) = &p.sub
                && peer_expired(&x.peer, now)
            {
                tracing::debug!(user, alive = x.peer.rtc.is_alive(), lost = x.peer.lost_at.is_some(), connected = x.peer.connected, "conexão de recebimento expirada; recriando");
                p.sub = None;
                sub_dropped.push(user);
            }
            if p.native.as_ref().is_some_and(|x| peer_expired(&x.peer, now)) {
                p.native = None;
                native_gone.push(user);
            }
        }
        for user in native_gone {
            self.announce(user);
        }
        failed.dedup();
        for user in failed {
            if self.peers.contains_key(&user) {
                self.remove(user);
                let _ = self.events.send(SfuEvent::Failed {
                    user,
                    reason: "A conexão de voz caiu. Verifique se a porta UDP do servidor está liberada.",
                });
            }
        }
        // recria as assinaturas que precisarem voltar
        if !sub_dropped.is_empty() {
            self.reconcile();
        }
    }
}
