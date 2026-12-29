//! Voz e vídeo de ponta a ponta: clientes WebRTC reais passando pelo SFU.

mod common;

use std::net::UdpSocket;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use mental_protocol::{ClientEvent, PcKind, ServerEvent, TrackInfo, TrackSource};
use serde_json::{Value, json};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};

enum Cmd {
    Offer(Vec<MediaKind>, mpsc::Sender<(String, Vec<Mid>)>),
    Answer(String),
    AcceptOffer(String, mpsc::Sender<String>),
    Send(Mid),
}

/// Um "navegador" mínimo: uma conexão WebRTC rodando em sua própria thread.
struct Peer {
    tx: mpsc::Sender<Cmd>,
    rx: mpsc::Receiver<(Mid, usize)>,
}

impl Peer {
    fn new() -> Peer {
        let (tx, cmds) = mpsc::channel();
        let (media_tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(cmds, media_tx));
        Peer { tx, rx }
    }

    fn offer(&self, kinds: Vec<MediaKind>) -> (String, Vec<Mid>) {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Cmd::Offer(kinds, tx)).unwrap();
        rx.recv().unwrap()
    }

    fn accept_offer(&self, sdp: String) -> String {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Cmd::AcceptOffer(sdp, tx)).unwrap();
        rx.recv().unwrap()
    }

    /// Envia quadros em `mid` até `receiver` receber algo. Devolve o `mid` recebido.
    fn pump_until(&self, mid: Mid, receiver: &Peer) -> Option<Mid> {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            self.tx.send(Cmd::Send(mid)).unwrap();
            if let Ok((m, len)) = receiver.rx.recv_timeout(Duration::from_millis(20)) {
                assert!(len > 0);
                return Some(m);
            }
        }
        None
    }

    fn drain(&self) {
        while self.rx.recv_timeout(Duration::from_millis(150)).is_ok() {}
    }
}

fn run(cmds: mpsc::Receiver<Cmd>, media: mpsc::Sender<(Mid, usize)>) {
    str0m::crypto::from_feature_flags().install_process_default();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = socket.local_addr().unwrap();
    let mut rtc = Rtc::builder()
        .clear_codecs()
        .enable_opus(true, false)
        .enable_vp8(true)
        .build(Instant::now());
    rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
    let mut pending: Option<SdpPendingOffer> = None;
    let start = Instant::now();
    let mut buf = vec![0; 2048];
    loop {
        loop {
            match cmds.try_recv() {
                Ok(Cmd::Offer(kinds, reply)) => {
                    let mut change = rtc.sdp_api();
                    let mids: Vec<Mid> = kinds
                        .into_iter()
                        .map(|k| change.add_media(k, Direction::SendOnly, None, None, None))
                        .collect();
                    let (offer, p) = change.apply().unwrap();
                    pending = Some(p);
                    reply.send((offer.to_sdp_string(), mids)).unwrap();
                }
                Ok(Cmd::Answer(sdp)) => {
                    let answer = SdpAnswer::from_sdp_string(&sdp).unwrap();
                    rtc.sdp_api().accept_answer(pending.take().unwrap(), answer).unwrap();
                }
                Ok(Cmd::AcceptOffer(sdp, reply)) => {
                    let offer = SdpOffer::from_sdp_string(&sdp).unwrap();
                    let answer = rtc.sdp_api().accept_offer(offer).unwrap();
                    reply.send(answer.to_sdp_string()).unwrap();
                }
                Ok(Cmd::Send(mid)) => {
                    let elapsed = start.elapsed();
                    if let Some(writer) = rtc.writer(mid) {
                        let params = writer.payload_params().next().map(|p| (p.pt(), p.spec().codec.is_video()));
                        if let Some((pt, video)) = params {
                            let freq = if video { Frequency::NINETY_KHZ } else { Frequency::FORTY_EIGHT_KHZ };
                            let time = MediaTime::new((elapsed.as_secs_f64() * freq.get() as f64) as u64, freq);
                            // primeiro byte 0x10: quadro-chave VP8
                            let mut frame = vec![0x10u8; if video { 3000 } else { 80 }];
                            frame[1] = 0x02;
                            let _ = writer.write(pt, Instant::now(), time, frame);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let timeout = loop {
            match rtc.poll_output().unwrap() {
                Output::Transmit(t) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Output::Timeout(t) => break t,
                Output::Event(Event::MediaData(d)) => {
                    let _ = media.send((d.mid, d.data.len()));
                }
                Output::Event(_) => {}
            }
        };
        let wait = timeout.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(10));
        socket.set_read_timeout(Some(wait)).unwrap();
        if let Ok((n, source)) = socket.recv_from(&mut buf)
            && let Ok(contents) = buf[..n].try_into()
        {
            let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: addr, contents });
            rtc.handle_input(input).unwrap();
        }
        rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
    }
}

fn channel(guild: &Value, kind: &str) -> i64 {
    guild["channels"].as_array().unwrap().iter().find(|c| c["kind"] == kind).unwrap()["id"].as_i64().unwrap()
}

/// Entra no canal e publica as faixas pedidas.
async fn publish(g: &mut Gateway, peer: &Peer, sources: &[TrackSource]) -> Vec<Mid> {
    let kinds = sources.iter().map(|s| if s.is_video() { MediaKind::Video } else { MediaKind::Audio }).collect();
    let (sdp, mids) = peer.offer(kinds);
    let tracks = sources
        .iter()
        .zip(&mids)
        .map(|(s, m)| TrackInfo { mid: m.to_string(), source: *s, user_id: 0 })
        .collect();
    g.send(ClientEvent::RtcOffer { pc: PcKind::Publish, sdp, tracks }).await;
    let answer = g.wait("resposta do SFU", |e| match e { ServerEvent::RtcAnswer { sdp, .. } => Some(sdp), _ => None }).await;
    peer.tx.send(Cmd::Answer(answer)).unwrap();
    mids
}

async fn accept(g: &mut Gateway, sub: &Peer) -> Vec<TrackInfo> {
    let (sdp, tracks) = g.wait("oferta do SFU", |e| match e { ServerEvent::RtcOffer { sdp, tracks } => Some((sdp, tracks)), _ => None }).await;
    if !sdp.is_empty() {
        let answer = sub.accept_offer(sdp);
        g.send(ClientEvent::RtcAnswer { sdp: answer }).await;
    }
    tracks
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_and_screen_share_flow_through_sfu() {
    let s = server().await;
    let ana = Client::register(&s, "ana").await;
    let bia = Client::register(&s, "bia").await;
    let guild = ana.ok("POST", "/api/guilds", Some(json!({ "name": "voz" }))).await;
    let text = channel(&guild, "text");
    let voice = channel(&guild, "voice");
    let invite = ana
        .ok("POST", &format!("/api/channels/{text}/invites"), Some(json!({ "max_age": 0, "max_uses": 0 })))
        .await;
    bia.ok("POST", &format!("/api/invites/{}", invite["code"].as_str().unwrap()), None).await;

    let mut ga = ana.gateway().await;
    let mut gb = bia.gateway().await;
    let join = ClientEvent::VoiceJoin { channel_id: voice, self_mute: false, self_deaf: false };
    ga.send(join.clone()).await;
    ga.wait("voice_ready", |e| matches!(e, ServerEvent::VoiceReady { .. }).then_some(())).await;
    let ana_pub = Peer::new();
    let mic = publish(&mut ga, &ana_pub, &[TrackSource::Mic]).await[0];

    gb.send(join).await;
    let bia_sub = Peer::new();
    let tracks = accept(&mut gb, &bia_sub).await;
    assert_eq!(tracks.len(), 1);
    assert_eq!((tracks[0].user_id, tracks[0].source), (ana.id, TrackSource::Mic));

    let got = ana_pub.pump_until(mic, &bia_sub).expect("o áudio não chegou pelo SFU");
    assert_eq!(got.to_string(), tracks[0].mid);

    // surda não recebe nada
    gb.send(ClientEvent::VoiceSelf { self_mute: true, self_deaf: true }).await;
    accept(&mut gb, &bia_sub).await;
    bia_sub.drain();
    for _ in 0..20 {
        ana_pub.tx.send(Cmd::Send(mic)).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(bia_sub.rx.recv_timeout(Duration::from_millis(300)).is_err(), "recebeu áudio ensurdecida");
    gb.send(ClientEvent::VoiceSelf { self_mute: false, self_deaf: false }).await;
    accept(&mut gb, &bia_sub).await;
    ana_pub.pump_until(mic, &bia_sub).expect("o áudio não voltou");

    // tela: só chega depois de "assistir"
    let ana_screen = Peer::new();
    let (sdp, mids) = ana_screen.offer(vec![MediaKind::Video]);
    ga.send(ClientEvent::RtcOffer {
        pc: PcKind::Native,
        sdp,
        tracks: vec![TrackInfo { mid: mids[0].to_string(), source: TrackSource::Screen, user_id: 0 }],
    })
    .await;
    let answer = ga.wait("resposta", |e| match e { ServerEvent::RtcAnswer { pc: PcKind::Native, sdp } => Some(sdp), _ => None }).await;
    ana_screen.tx.send(Cmd::Answer(answer)).unwrap();
    gb.wait("tela anunciada", |e| match e { ServerEvent::VoiceState(v) if v.user_id == ana.id && v.streaming => Some(()), _ => None }).await;

    gb.send(ClientEvent::Watch { user_id: ana.id, source: TrackSource::Screen, on: true }).await;
    let tracks = accept(&mut gb, &bia_sub).await;
    let screen = tracks.iter().find(|t| t.source == TrackSource::Screen).expect("faixa de tela");
    bia_sub.drain();
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = false;
    while !seen && Instant::now() < end {
        ana_screen.tx.send(Cmd::Send(mids[0])).unwrap();
        while let Ok((mid, len)) = bia_sub.rx.recv_timeout(Duration::from_millis(30)) {
            if mid.to_string() == screen.mid {
                assert!(len > 2000, "quadro incompleto: {len}");
                seen = true;
                break;
            }
        }
    }
    assert!(seen, "o vídeo não chegou pelo SFU");

    // sair avisa os outros
    ga.send(ClientEvent::VoiceLeave).await;
    gb.wait("saída", |e| match e { ServerEvent::VoiceRemove { user_id, .. } if user_id == ana.id => Some(()), _ => None }).await;
}
