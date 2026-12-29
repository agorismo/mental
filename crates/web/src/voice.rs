//! Motor de voz e vídeo: microfone, câmera, tela e reprodução dos outros.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};

use gloo_timers::future::TimeoutFuture;
use js_sys::{Array, Reflect};
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::*;

use crate::store::Store;
use crate::{audio, gateway, js, platform};

#[derive(Clone, Copy)]
pub struct VoiceUi {
    pub channel: RwSignal<Option<Id>>,
    pub connected: RwSignal<bool>,
    pub muted: RwSignal<bool>,
    pub deafened: RwSignal<bool>,
    pub camera: RwSignal<bool>,
    pub screen: RwSignal<bool>,
    /// Incrementado quando as faixas de vídeo disponíveis mudam.
    pub videos: RwSignal<u32>,
    pub watching: RwSignal<HashSet<(Id, TrackSource)>>,
    /// Nível do microfone em dBFS (para o medidor).
    pub level: RwSignal<f64>,
    /// Latência e perda de pacotes da mídia.
    pub quality: RwSignal<Option<(u32, f64)>>,
    pub ptt_down: RwSignal<bool>,
}

struct Playback {
    mid: String,
    audio: Option<HtmlAudioElement>,
    boost: Option<(MediaStreamAudioSourceNode, GainNode)>,
}

struct Mic {
    raw: MediaStream,
    send: MediaStreamTrack,
    source: Option<MediaStreamAudioSourceNode>,
    gate: Option<AudioWorkletNode>,
    _on_message: Option<Closure<dyn FnMut(MessageEvent)>>,
}

impl Drop for Mic {
    fn drop(&mut self) {
        stop_stream(&self.raw);
        self.send.stop();
        if let Some(s) = &self.source {
            let _ = s.disconnect();
        }
        if let Some(g) = &self.gate {
            if let Ok(p) = g.port() {
                p.set_onmessage(None);
            }
            let _ = g.disconnect();
        }
    }
}

#[derive(Default)]
struct Engine {
    /// Muda a cada entrada/saída; tarefas assíncronas antigas se anulam.
    epoch: u32,
    store: Option<Store>,
    pub_pc: Option<RtcPeerConnection>,
    sub_pc: Option<RtcPeerConnection>,
    negotiating: bool,
    dirty: bool,
    tx: HashMap<TrackSource, RtcRtpTransceiver>,
    mic: Option<Mic>,
    camera: Option<MediaStream>,
    screen: Option<MediaStream>,
    native_screen: bool,
    playing: HashMap<(Id, TrackSource), Playback>,
    offers: VecDeque<(String, Vec<TrackInfo>)>,
    processing: bool,
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
    static STREAMS: RefCell<HashMap<String, MediaStream>> = RefCell::new(HashMap::new());
    static UI: Cell<Option<VoiceUi>> = const { Cell::new(None) };
    static WORKLET_LOADED: Cell<bool> = const { Cell::new(false) };
}

pub fn ui() -> VoiceUi {
    UI.get().expect("voice::init não foi chamado")
}

pub fn init(store: Store) -> VoiceUi {
    let ui = VoiceUi {
        channel: RwSignal::new(None),
        connected: RwSignal::new(false),
        muted: RwSignal::new(false),
        deafened: RwSignal::new(false),
        camera: RwSignal::new(false),
        screen: RwSignal::new(false),
        videos: RwSignal::new(0),
        watching: RwSignal::new(HashSet::new()),
        level: RwSignal::new(-100.0),
        quality: RwSignal::new(None),
        ptt_down: RwSignal::new(false),
    };
    UI.set(Some(ui));
    ENGINE.with_borrow_mut(|e| e.store = Some(store));
    install_keys(store);
    gloo_timers::callback::Interval::new(3000, measure_quality).forget();
    platform::on_native_event("ptt", |v| set_ptt(v.as_bool().unwrap_or(false)));
    platform::on_native_event("screen-stopped", |_| stop_screen());
    platform::on_native_event("toggle-mute", |_| toggle_mute());
    platform::on_native_event("toggle-deafen", |_| toggle_deafen());
    platform::on_native_event("hang-up", |_| leave());
    ui
}

fn store() -> Store {
    ENGINE.with_borrow(|e| e.store.expect("voice::init"))
}

fn epoch() -> u32 {
    ENGINE.with_borrow(|e| e.epoch)
}

pub fn channel() -> Option<Id> {
    UI.get().and_then(|u| u.channel.get_untracked())
}

pub fn in_call() -> bool {
    channel().is_some()
}

pub fn stream(key: &str) -> Option<MediaStream> {
    STREAMS.with_borrow(|s| s.get(key).cloned())
}

pub fn stream_key(user: Id, source: TrackSource) -> String {
    format!("{user}-{source:?}")
}

fn set_stream(key: String, stream: Option<MediaStream>) {
    STREAMS.with_borrow_mut(|s| match stream {
        Some(m) => {
            s.insert(key, m);
        }
        None => {
            s.remove(&key);
        }
    });
    ui().videos.update(|v| *v += 1);
}

fn stop_stream(s: &MediaStream) {
    for t in s.get_tracks().iter() {
        let t: MediaStreamTrack = t.unchecked_into();
        t.set_onended(None);
        t.stop();
    }
}

fn first_track(s: &MediaStream, video: bool) -> Option<MediaStreamTrack> {
    let list = if video { s.get_video_tracks() } else { s.get_audio_tracks() };
    (list.length() > 0).then(|| list.get(0).unchecked_into())
}

fn media_devices() -> Option<MediaDevices> {
    js::window().navigator().media_devices().ok()
}

async fn user_media(audio: JsValue, video: JsValue) -> Result<MediaStream, JsValue> {
    let devices = media_devices().filter(|d| !d.is_undefined()).ok_or_else(|| {
        JsValue::from(js_sys::Error::new("o navegador só libera microfone e câmera em HTTPS ou localhost"))
    })?;
    let c = MediaStreamConstraints::new();
    c.set_audio(&audio);
    c.set_video(&video);
    let s = JsFuture::from(devices.get_user_media_with_constraints(&c)?).await?;
    Ok(s.unchecked_into())
}

fn device_error(what: &str, e: &JsValue) -> String {
    match js::error_name(e).as_str() {
        "NotAllowedError" => format!("Permissão de {what} negada."),
        "NotFoundError" => format!("Nenhum dispositivo de {what} encontrado."),
        "NotReadableError" => format!("O {what} está sendo usado por outro programa."),
        _ => format!("Falha ao abrir {what}: {}", js::error_text(e)),
    }
}

fn mic_constraints(store: Store) -> JsValue {
    let p = store.prefs.get_untracked();
    let mut pairs = vec![
        ("echoCancellation", p.echo_cancel.into()),
        ("noiseSuppression", p.noise_suppression.into()),
        ("autoGainControl", p.auto_gain.into()),
    ];
    if !p.input_device.is_empty() {
        pairs.push(("deviceId", js::object(&[("ideal", p.input_device.as_str().into())])));
    }
    js::object(&pairs)
}

// ───────────────────────── Microfone e porta de ruído ─────────────────────────

async fn load_worklet(ctx: &AudioContext) -> bool {
    if WORKLET_LOADED.get() {
        return true;
    }
    let Ok(worklet) = ctx.audio_worklet() else { return false };
    let Ok(promise) = worklet.add_module("/gate-worklet.js") else { return false };
    let ok = JsFuture::from(promise).await.is_ok();
    WORKLET_LOADED.set(ok);
    ok
}

async fn open_mic(store: Store, on_speaking: impl Fn(bool) + 'static) -> Result<Mic, JsValue> {
    let raw = user_media(mic_constraints(store), JsValue::FALSE).await?;
    let original = first_track(&raw, false).ok_or_else(|| JsValue::from_str("sem áudio"))?;
    let fallback = |raw: MediaStream, send: MediaStreamTrack| Mic { raw, send, source: None, gate: None, _on_message: None };

    let Some(ctx) = audio::context() else { return Ok(fallback(raw, original)) };
    if !load_worklet(&ctx).await {
        return Ok(fallback(raw, original));
    }
    let graph = (|| -> Result<_, JsValue> {
        let source = ctx.create_media_stream_source(&raw)?;
        let gate = AudioWorkletNode::new(&ctx, "mental-gate")?;
        let dest = ctx.create_media_stream_destination()?;
        source.connect_with_audio_node(&gate)?;
        gate.connect_with_audio_node(&dest)?;
        let track = first_track(&dest.stream(), false).ok_or_else(|| JsValue::from_str("sem faixa"))?;
        Ok((source, gate, track))
    })();
    let Ok((source, gate, send)) = graph else { return Ok(fallback(raw, original)) };

    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
        let data = e.data();
        if let Some(s) = js::get(&data, "speaking").as_bool() {
            on_speaking(s);
        }
        if let Some(db) = js::get(&data, "level").as_f64() {
            let level = ui().level;
            if (level.get_untracked() - db).abs() > 0.5 {
                level.set(db);
            }
        }
    });
    gate.port()?.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    Ok(Mic { raw, send, source: Some(source), gate: Some(gate), _on_message: Some(on_message) })
}

fn configure_gate(mic: &Mic, store: Store) {
    let Some(gate) = &mic.gate else {
        // sem worklet: liga e desliga a faixa diretamente
        let u = ui();
        let p = store.prefs.get_untracked();
        let open = !u.muted.get_untracked() && (p.input_mode != "ptt" || u.ptt_down.get_untracked());
        mic.send.set_enabled(open);
        return;
    };
    let u = ui();
    let p = store.prefs.get_untracked();
    let msg = js::object(&[
        ("threshold", p.vad_threshold.into()),
        ("mode", p.input_mode.as_str().into()),
        ("ptt", u.ptt_down.get_untracked().into()),
        ("muted", u.muted.get_untracked().into()),
    ]);
    if let Ok(port) = gate.port() {
        let _ = port.post_message(&msg);
    }
}

/// Reaplica sensibilidade, modo, mudo e PTT.
pub fn refresh_gate() {
    let s = store();
    ENGINE.with_borrow(|e| {
        if let Some(mic) = &e.mic {
            configure_gate(mic, s);
        }
    });
    TEST.with_borrow(|t| {
        if let Some(mic) = t {
            configure_gate(mic, s);
        }
    });
}

fn report_speaking(speaking: bool) {
    let s = store();
    if !in_call() {
        return;
    }
    let me = s.my_id();
    s.speaking.update(|set| {
        if speaking {
            set.insert(me);
        } else {
            set.remove(&me);
        }
    });
    gateway::send(ClientEvent::Speaking { speaking });
}

/// Troca o microfone em uso (mudança de dispositivo ou de processamento).
pub fn restart_mic() {
    if !ENGINE.with_borrow(|e| e.mic.is_some()) {
        return;
    }
    let (s, ep) = (store(), epoch());
    spawn_local(async move {
        match open_mic(s, report_speaking).await {
            Ok(mic) => {
                if ep != epoch() {
                    return;
                }
                configure_gate(&mic, s);
                let sender = ENGINE.with_borrow(|e| e.tx.get(&TrackSource::Mic).map(|t| t.sender()));
                if let Some(sender) = sender {
                    let _ = JsFuture::from(sender.replace_track(Some(&mic.send))).await;
                }
                ENGINE.with_borrow_mut(|e| e.mic = Some(mic));
            }
            Err(e) => s.toast(device_error("microfone", &e), true),
        }
    });
}

thread_local! {
    static TEST: RefCell<Option<Mic>> = const { RefCell::new(None) };
}

/// Liga o medidor da tela de configurações (quando não há chamada).
pub fn mic_test(on: bool) {
    if !on {
        TEST.with_borrow_mut(|t| *t = None);
        ui().level.set(-100.0);
        return;
    }
    if in_call() {
        return;
    }
    let s = store();
    spawn_local(async move {
        match open_mic(s, |_| {}).await {
            Ok(mic) => {
                configure_gate(&mic, s);
                TEST.with_borrow_mut(|t| *t = Some(mic));
            }
            Err(e) => s.toast(device_error("microfone", &e), true),
        }
    });
}

// ───────────────────────── Entrar e sair ─────────────────────────

pub fn join(channel: Id) {
    let s = store();
    let u = ui();
    if u.channel.get_untracked() == Some(channel) {
        return;
    }
    if !platform::has_webrtc() {
        s.toast("Este ambiente não tem suporte a WebRTC. Abra o Mental no Chrome, Edge ou Firefox.", true);
        return;
    }
    teardown();
    // o contexto de áudio precisa nascer dentro do clique
    let _ = audio::context();
    u.channel.set(Some(channel));
    gateway::send(ClientEvent::VoiceJoin {
        channel_id: channel,
        self_mute: u.muted.get_untracked(),
        self_deaf: u.deafened.get_untracked(),
    });
}

pub fn leave() {
    if in_call() {
        gateway::send(ClientEvent::VoiceLeave);
        audio::play(audio::Sound::Leave);
    }
    teardown();
}

fn teardown() {
    let Some(u) = UI.get() else { return };
    let store = ENGINE.with_borrow_mut(|e| {
        e.epoch += 1;
        for pc in [e.pub_pc.take(), e.sub_pc.take()].into_iter().flatten() {
            pc.close();
        }
        e.negotiating = false;
        e.dirty = false;
        e.tx.clear();
        e.mic = None;
        for s in [e.camera.take(), e.screen.take()].into_iter().flatten() {
            stop_stream(&s);
        }
        if std::mem::take(&mut e.native_screen) {
            spawn_local(async {
                let _ = platform::invoke("screen_stop", &[]).await;
            });
        }
        for (_, p) in e.playing.drain() {
            release(p);
        }
        e.offers.clear();
        e.processing = false;
        e.store
    });
    if let Some(s) = store {
        let me = s.my_id();
        s.speaking.update(|set| {
            set.remove(&me);
        });
    }
    STREAMS.with_borrow_mut(|s| s.clear());
    u.channel.set(None);
    u.connected.set(false);
    u.camera.set(false);
    u.screen.set(false);
    u.quality.set(None);
    u.ptt_down.set(false);
    u.watching.set(HashSet::new());
    u.videos.update(|v| *v += 1);
}

/// Depois de reconectar o WebSocket, volta para a chamada.
pub fn reconnect() {
    if let Some(c) = channel() {
        teardown();
        join(c);
    }
}

pub fn on_kicked(store: Store, reason: String) {
    teardown();
    audio::play(audio::Sound::Leave);
    store.toast(reason, true);
}

fn new_pc(store: Store) -> Result<RtcPeerConnection, JsValue> {
    let config = RtcConfiguration::new();
    let servers = Array::new();
    for s in store.ice.get_untracked() {
        let urls: Array = s.urls.iter().map(|u| JsValue::from_str(u)).collect();
        let mut pairs = vec![("urls", urls.into())];
        if let Some(u) = &s.username {
            pairs.push(("username", u.as_str().into()));
        }
        if let Some(c) = &s.credential {
            pairs.push(("credential", c.as_str().into()));
        }
        servers.push(&js::object(&pairs));
    }
    config.set_ice_servers(&servers);
    js::set(config.as_ref(), "bundlePolicy", "max-bundle");
    RtcPeerConnection::new_with_configuration(&config)
}

pub fn on_ready(store: Store, channel: Id) {
    if ui().channel.get_untracked() != Some(channel) {
        return;
    }
    audio::play(audio::Sound::Join);
    ui().connected.set(true);
    watch_existing_cameras(store);
    let ep = epoch();
    spawn_local(async move {
        let mic = match open_mic(store, report_speaking).await {
            Ok(m) => m,
            Err(e) => {
                store.toast(format!("{} Você está apenas ouvindo.", device_error("microfone", &e)), true);
                return;
            }
        };
        if ep != epoch() {
            return;
        }
        configure_gate(&mic, store);
        let result = ENGINE.with_borrow_mut(|e| {
            let pc = match &e.pub_pc {
                Some(pc) => pc.clone(),
                None => new_pc(store)?,
            };
            e.pub_pc = Some(pc.clone());
            add_sender(e, &pc, TrackSource::Mic, &mic.send);
            e.mic = Some(mic);
            Ok::<_, JsValue>(())
        });
        match result {
            Ok(()) => negotiate(),
            Err(e) => store.toast(format!("Falha ao iniciar a voz: {}", js::error_text(&e)), true),
        }
    });
}

/// Liga uma faixa local, reaproveitando o transceptor da mesma fonte.
fn add_sender(e: &mut Engine, pc: &RtcPeerConnection, source: TrackSource, track: &MediaStreamTrack) {
    if let Some(t) = e.tx.get(&source) {
        t.set_direction(RtcRtpTransceiverDirection::Sendonly);
        let _ = t.sender().replace_track(Some(track));
        return;
    }
    let init = RtcRtpTransceiverInit::new();
    init.set_direction(RtcRtpTransceiverDirection::Sendonly);
    let t = pc.add_transceiver_with_media_stream_track_and_init(track, &init);
    e.tx.insert(source, t);
}

fn remove_sender(e: &mut Engine, source: TrackSource) {
    if let Some(t) = e.tx.get(&source) {
        let _ = t.sender().replace_track(None);
        t.set_direction(RtcRtpTransceiverDirection::Inactive);
    }
}

fn ensure_pub(store: Store) -> Option<RtcPeerConnection> {
    ENGINE.with_borrow_mut(|e| {
        if e.pub_pc.is_none() {
            e.pub_pc = new_pc(store).ok();
        }
        e.pub_pc.clone()
    })
}

/// Espera os candidatos ICE locais entrarem no SDP (com limite de tempo).
async fn gathered(pc: &RtcPeerConnection) {
    for _ in 0..30 {
        if pc.ice_gathering_state() == RtcIceGatheringState::Complete {
            return;
        }
        TimeoutFuture::new(50).await;
    }
}

async fn local_sdp(pc: &RtcPeerConnection, description: JsValue) -> Result<String, JsValue> {
    let init: RtcSessionDescriptionInit = description.unchecked_into();
    JsFuture::from(pc.set_local_description(&init)).await?;
    gathered(pc).await;
    Ok(pc.local_description().map(|d| d.sdp()).unwrap_or_default())
}

fn negotiate() {
    let Some(pc) = ENGINE.with_borrow_mut(|e| {
        if e.negotiating {
            e.dirty = true;
            return None;
        }
        let pc = e.pub_pc.clone()?;
        e.negotiating = true;
        e.dirty = false;
        Some(pc)
    }) else {
        return;
    };
    let ep = epoch();
    spawn_local(async move {
        let result = async {
            let offer = JsFuture::from(pc.create_offer()).await?;
            local_sdp(&pc, offer).await
        }
        .await;
        if ep != epoch() {
            return;
        }
        match result {
            Ok(sdp) => {
                let tracks = ENGINE.with_borrow(|e| {
                    e.tx.iter()
                        .filter(|(source, _)| match source {
                            TrackSource::Mic => e.mic.is_some(),
                            TrackSource::Camera => e.camera.is_some(),
                            TrackSource::Screen => e.screen.is_some(),
                            TrackSource::ScreenAudio => {
                                e.screen.as_ref().is_some_and(|s| first_track(s, false).is_some())
                            }
                        })
                        .filter_map(|(source, t)| Some(TrackInfo { mid: t.mid()?, source: *source, user_id: 0 }))
                        .collect()
                });
                gateway::send(ClientEvent::RtcOffer { pc: PcKind::Publish, sdp, tracks });
            }
            Err(e) => {
                ENGINE.with_borrow_mut(|e| e.negotiating = false);
                store().toast(format!("Falha na negociação de mídia: {}", js::error_text(&e)), true);
            }
        }
    });
}

async fn set_remote(pc: &RtcPeerConnection, kind: RtcSdpType, sdp: &str) -> Result<(), JsValue> {
    let d = RtcSessionDescriptionInit::new(kind);
    d.set_sdp(sdp);
    JsFuture::from(pc.set_remote_description(&d)).await.map(drop)
}

pub fn on_answer(kind: PcKind, sdp: String) {
    if kind == PcKind::Native {
        spawn_local(async move {
            if let Err(e) = platform::invoke("screen_answer", &[("sdp", sdp.into())]).await {
                store().toast(format!("Transmissão de tela: {e}"), true);
                stop_screen();
            }
        });
        return;
    }
    let Some(pc) = ENGINE.with_borrow(|e| e.pub_pc.clone()) else { return };
    let ep = epoch();
    spawn_local(async move {
        let result = set_remote(&pc, RtcSdpType::Answer, &sdp).await;
        if ep != epoch() {
            return;
        }
        let again = ENGINE.with_borrow_mut(|e| {
            e.negotiating = false;
            e.dirty
        });
        if let Err(e) = result {
            store().toast(format!("Resposta de mídia recusada: {}", js::error_text(&e)), true);
        } else {
            apply_bitrates();
        }
        if again {
            negotiate();
        }
    });
}

// ───────────────────────── Recebimento ─────────────────────────

pub fn on_offer(sdp: String, tracks: Vec<TrackInfo>) {
    if !in_call() {
        return;
    }
    let start = ENGINE.with_borrow_mut(|e| {
        e.offers.push_back((sdp, tracks));
        !std::mem::replace(&mut e.processing, true)
    });
    if !start {
        return;
    }
    let (s, ep) = (store(), epoch());
    // as ofertas são aplicadas uma de cada vez, em ordem
    spawn_local(async move {
        loop {
            if ep != epoch() {
                return;
            }
            let Some((sdp, tracks)) = ENGINE.with_borrow_mut(|e| {
                let next = e.offers.pop_front();
                if next.is_none() {
                    e.processing = false;
                }
                next
            }) else {
                return;
            };
            if let Err(e) = apply_offer(s, ep, &sdp).await {
                s.toast(format!("Falha ao receber mídia: {}", js::error_text(&e)), true);
            }
            if ep == epoch() {
                sync_playback(s, tracks);
            }
        }
    });
}

async fn apply_offer(store: Store, ep: u32, sdp: &str) -> Result<(), JsValue> {
    if sdp.is_empty() {
        return Ok(());
    }
    let pc = ENGINE.with_borrow_mut(|e| {
        if e.sub_pc.is_none() {
            e.sub_pc = Some(new_pc(store)?);
        }
        Ok::<_, JsValue>(e.sub_pc.clone())
    })?;
    let Some(pc) = pc else { return Ok(()) };
    set_remote(&pc, RtcSdpType::Offer, sdp).await?;
    let answer = JsFuture::from(pc.create_answer()).await?;
    let sdp = local_sdp(&pc, answer).await?;
    if ep == epoch() {
        gateway::send(ClientEvent::RtcAnswer { sdp });
    }
    Ok(())
}

fn release(p: Playback) {
    if let Some(a) = p.audio {
        let _ = a.pause();
        a.set_src_object(None);
    }
    if let Some((src, gain)) = p.boost {
        let _ = src.disconnect();
        let _ = gain.disconnect();
    }
}

/// Liga as faixas recebidas aos elementos de áudio e vídeo.
fn sync_playback(store: Store, tracks: Vec<TrackInfo>) {
    let Some(pc) = ENGINE.with_borrow(|e| e.sub_pc.clone()) else { return };
    let by_mid: HashMap<String, MediaStreamTrack> = pc
        .get_transceivers()
        .iter()
        .filter_map(|t| {
            let t: RtcRtpTransceiver = t.unchecked_into();
            Some((t.mid()?, t.receiver().track()))
        })
        .collect();
    let wanted: HashMap<(Id, TrackSource), String> =
        tracks.iter().map(|t| ((t.user_id, t.source), t.mid.clone())).collect();

    type Key = (Id, TrackSource);
    let (gone, new): (Vec<Key>, Vec<(Key, String)>) = ENGINE.with_borrow(|e| {
        let gone = e.playing.iter().filter(|(k, p)| wanted.get(k) != Some(&p.mid)).map(|(k, _)| *k).collect();
        let new = wanted
            .iter()
            .filter(|(k, mid)| e.playing.get(k).is_none_or(|p| &p.mid != *mid))
            .map(|(k, m)| (*k, m.clone()))
            .collect();
        (gone, new)
    });
    for key in gone {
        if let Some(p) = ENGINE.with_borrow_mut(|e| e.playing.remove(&key)) {
            release(p);
        }
        if key.1.is_video() {
            set_stream(stream_key(key.0, key.1), None);
        }
    }
    for ((user, source), mid) in new {
        let Some(track) = by_mid.get(&mid) else { continue };
        let Ok(media) = MediaStream::new() else { continue };
        media.add_track(track);
        let audio = if source.is_video() {
            set_stream(stream_key(user, source), Some(media));
            None
        } else {
            HtmlAudioElement::new().ok().inspect(|a| {
                a.set_autoplay(true);
                a.set_src_object(Some(&media));
                let output = store.prefs.get_untracked().output_device;
                if !output.is_empty() && js::has(a, "setSinkId") {
                    js::fire(a, "setSinkId", &[output.into()]);
                }
                js::fire(a, "play", &[]);
            })
        };
        ENGINE.with_borrow_mut(|e| e.playing.insert((user, source), Playback { mid, audio, boost: None }));
    }
    apply_volumes();
}

/// Volume por pessoa (0 a 200%), volume geral e "ensurdecer".
pub fn apply_volumes() {
    let s = store();
    let prefs = s.prefs.get_untracked();
    let deaf = ui().deafened.get_untracked();
    ENGINE.with_borrow_mut(|e| {
        for ((user, source), p) in &mut e.playing {
            let Some(element) = &p.audio else { continue };
            let user_volume = prefs.user_volumes.get(user).copied().unwrap_or(1.0);
            let volume = if deaf { 0.0 } else { user_volume * prefs.output_volume };
            let _ = source;
            if volume > 1.0 {
                // acima de 100% é preciso passar pelo WebAudio
                if p.boost.is_none()
                    && let Some(ctx) = audio::context()
                    && let Some(media) = element.src_object()
                    && let Ok(src) = ctx.create_media_stream_source(&media)
                    && let Ok(gain) = ctx.create_gain()
                    && src.connect_with_audio_node(&gain).is_ok()
                    && gain.connect_with_audio_node(&ctx.destination()).is_ok()
                {
                    p.boost = Some((src, gain));
                }
            }
            match &p.boost {
                Some((_, gain)) if volume > 1.0 => {
                    element.set_muted(true);
                    gain.gain().set_value(volume as f32);
                }
                boost => {
                    if let Some((_, gain)) = boost {
                        gain.gain().set_value(0.0);
                    }
                    element.set_muted(false);
                    element.set_volume(volume.clamp(0.0, 1.0));
                }
            }
        }
    });
}

pub fn set_output_device(id: &str) {
    ENGINE.with_borrow(|e| {
        for p in e.playing.values() {
            if let Some(a) = &p.audio
                && js::has(a, "setSinkId")
            {
                js::fire(a, "setSinkId", &[id.into()]);
            }
        }
    });
    if let Some(ctx) = audio::context()
        && js::has(&ctx, "setSinkId")
    {
        js::fire(&ctx, "setSinkId", &[id.into()]);
    }
}

// ───────────────────────── Controles ─────────────────────────

fn publish_self_state() {
    let u = ui();
    refresh_gate();
    apply_volumes();
    if in_call() {
        gateway::send(ClientEvent::VoiceSelf {
            self_mute: u.muted.get_untracked(),
            self_deaf: u.deafened.get_untracked(),
        });
        if u.muted.get_untracked() {
            report_speaking(false);
        }
    }
}

pub fn toggle_mute() {
    let u = ui();
    let muted = !u.muted.get_untracked();
    u.muted.set(muted);
    // voltar a falar também reativa o som
    if !muted && u.deafened.get_untracked() {
        u.deafened.set(false);
    }
    audio::play(if muted { audio::Sound::Mute } else { audio::Sound::Unmute });
    publish_self_state();
}

pub fn toggle_deafen() {
    let u = ui();
    let deaf = !u.deafened.get_untracked();
    u.deafened.set(deaf);
    u.muted.set(deaf);
    audio::play(if deaf { audio::Sound::Mute } else { audio::Sound::Unmute });
    publish_self_state();
}

pub fn set_ptt(down: bool) {
    let u = ui();
    if u.ptt_down.get_untracked() != down {
        u.ptt_down.set(down);
        refresh_gate();
    }
}

fn typing_in_field(e: &KeyboardEvent) -> bool {
    e.target()
        .and_then(|t| t.dyn_into::<HtmlElement>().ok())
        .is_some_and(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA") || el.is_content_editable())
}

fn install_keys(store: Store) {
    let target: EventTarget = js::window().into();
    js::listen(&target, "keydown", move |e: KeyboardEvent| {
        let p = store.prefs.get_untracked();
        let code = e.code();
        // teclas que escrevem texto não disparam atalhos dentro de campos
        let printable = e.key().chars().count() == 1 && !e.ctrl_key() && !e.alt_key();
        if printable && typing_in_field(&e) {
            return;
        }
        if p.input_mode == "ptt" && code == p.ptt_key {
            set_ptt(true);
        }
        if !p.mute_key.is_empty() && code == p.mute_key && !e.repeat() && in_call() {
            toggle_mute();
        }
    });
    js::listen(&target, "keyup", move |e: KeyboardEvent| {
        if e.code() == store.prefs.get_untracked().ptt_key {
            set_ptt(false);
        }
    });
    js::listen(&target, "blur", move |_: web_sys::Event| {
        // no app de desktop o atalho global cuida disso
        if !platform::is_app() {
            set_ptt(false);
        }
    });
}

// ───────────────────────── Câmera e tela ─────────────────────────

fn on_track_end(stream: &MediaStream, f: fn()) {
    if let Some(t) = first_track(stream, true) {
        let c = Closure::<dyn FnMut()>::new(f);
        t.set_onended(Some(c.as_ref().unchecked_ref()));
        c.forget();
    }
}

pub fn toggle_camera() {
    if !in_call() {
        return;
    }
    if ui().camera.get_untracked() {
        stop_camera();
        return;
    }
    let (s, ep) = (store(), epoch());
    spawn_local(async move {
        let device = s.prefs.get_untracked().camera_device;
        let mut pairs = vec![
            ("width", js::object(&[("ideal", 1280.into())])),
            ("height", js::object(&[("ideal", 720.into())])),
            ("frameRate", js::object(&[("ideal", 30.into())])),
        ];
        if !device.is_empty() {
            pairs.push(("deviceId", js::object(&[("ideal", device.as_str().into())])));
        }
        let media = match user_media(JsValue::FALSE, js::object(&pairs)).await {
            Ok(m) => m,
            Err(e) => return s.toast(device_error("câmera", &e), true),
        };
        if ep != epoch() {
            return stop_stream(&media);
        }
        let Some(track) = first_track(&media, true) else { return };
        let Some(pc) = ensure_pub(s) else { return };
        on_track_end(&media, stop_camera);
        ENGINE.with_borrow_mut(|e| {
            add_sender(e, &pc, TrackSource::Camera, &track);
            e.camera = Some(media.clone());
        });
        ui().camera.set(true);
        set_stream(stream_key(s.my_id(), TrackSource::Camera), Some(media));
        negotiate();
    });
}

pub fn stop_camera() {
    let had = ENGINE.with_borrow_mut(|e| {
        let cam = e.camera.take()?;
        stop_stream(&cam);
        remove_sender(e, TrackSource::Camera);
        Some(())
    });
    if had.is_some() {
        ui().camera.set(false);
        set_stream(stream_key(store().my_id(), TrackSource::Camera), None);
        negotiate();
    }
}

/// Começa a transmitir a tela com a resolução e os quadros escolhidos.
pub fn start_screen() {
    if !in_call() {
        return;
    }
    let (s, ep) = (store(), epoch());
    let p = s.prefs.get_untracked();
    if platform::is_app() && platform::is_android() {
        spawn_local(async move {
            let ice = serde_json::to_string(&s.ice.get_untracked()).unwrap_or_default();
            let args = [("height", p.screen_height.into()), ("fps", p.screen_fps.into()), ("ice", ice.into())];
            match platform::invoke("screen_start", &args).await {
                Ok(v) if ep == epoch() => {
                    let sdp = js::get(&v, "sdp").as_string().unwrap_or_default();
                    let mid = js::get(&v, "mid").as_string().unwrap_or_else(|| "0".into());
                    ENGINE.with_borrow_mut(|e| e.native_screen = true);
                    ui().screen.set(true);
                    audio::play(audio::Sound::StreamStart);
                    gateway::send(ClientEvent::RtcOffer {
                        pc: PcKind::Native,
                        sdp,
                        tracks: vec![TrackInfo { mid, source: TrackSource::Screen, user_id: 0 }],
                    });
                }
                Ok(_) => {
                    let _ = platform::invoke("screen_stop", &[]).await;
                }
                Err(e) => s.toast(format!("Não foi possível transmitir a tela: {e}"), true),
            }
        });
        return;
    }

    // precisa ser chamado direto no gesto do usuário
    let Some(devices) = media_devices().filter(|d| js::has(d, "getDisplayMedia")) else {
        return s.toast("Este ambiente não permite capturar a tela.", true);
    };
    let video = js::object(&[
        ("height", js::object(&[("ideal", p.screen_height.into()), ("max", p.screen_height.into())])),
        ("frameRate", js::object(&[("ideal", p.screen_fps.into()), ("max", p.screen_fps.into())])),
    ]);
    let audio_opts = if p.screen_audio {
        js::object(&[
            ("echoCancellation", false.into()),
            ("noiseSuppression", false.into()),
            ("autoGainControl", false.into()),
        ])
    } else {
        JsValue::FALSE
    };
    let options = js::object(&[
        ("video", video),
        ("audio", audio_opts),
        ("surfaceSwitching", "include".into()),
        ("selfBrowserSurface", "exclude".into()),
    ]);
    spawn_local(async move {
        let media: MediaStream = match js::call_async(&devices, "getDisplayMedia", &[options]).await {
            Ok(m) => m.unchecked_into(),
            Err(e) => {
                if js::error_name(&e) != "NotAllowedError" {
                    s.toast(format!("Falha ao capturar a tela: {}", js::error_text(&e)), true);
                }
                return;
            }
        };
        if ep != epoch() {
            return stop_stream(&media);
        }
        let Some(track) = first_track(&media, true) else { return };
        // texto nítido em baixa taxa, movimento fluido em alta
        js::set(&track, "contentHint", if p.screen_fps > 30 { "motion" } else { "detail" });
        let Some(pc) = ensure_pub(s) else { return };
        on_track_end(&media, stop_screen);
        ENGINE.with_borrow_mut(|e| {
            if let Some(old) = e.screen.take() {
                stop_stream(&old);
                remove_sender(e, TrackSource::ScreenAudio);
            }
            add_sender(e, &pc, TrackSource::Screen, &track);
            if let Some(sound) = first_track(&media, false) {
                add_sender(e, &pc, TrackSource::ScreenAudio, &sound);
            }
            e.screen = Some(media.clone());
        });
        ui().screen.set(true);
        audio::play(audio::Sound::StreamStart);
        set_stream(stream_key(s.my_id(), TrackSource::Screen), Some(media));
        negotiate();
    });
}

pub fn stop_screen() {
    let native = ENGINE.with_borrow_mut(|e| std::mem::take(&mut e.native_screen));
    if native {
        spawn_local(async {
            let _ = platform::invoke("screen_stop", &[]).await;
        });
        gateway::send(ClientEvent::RtcOffer { pc: PcKind::Native, sdp: String::new(), tracks: Vec::new() });
        ui().screen.set(false);
        return;
    }
    let had = ENGINE.with_borrow_mut(|e| {
        let screen = e.screen.take()?;
        stop_stream(&screen);
        remove_sender(e, TrackSource::Screen);
        remove_sender(e, TrackSource::ScreenAudio);
        Some(())
    });
    if had.is_some() {
        ui().screen.set(false);
        set_stream(stream_key(store().my_id(), TrackSource::Screen), None);
        negotiate();
    }
}

/// Limites de taxa: voz nítida, tela em alta definição.
fn apply_bitrates() {
    let p = store().prefs.get_untracked();
    let screen = match (p.screen_height, p.screen_fps) {
        (h, f) if h >= 1440 && f > 30 => 12_000_000,
        (h, f) if h >= 1080 && f > 30 => 8_000_000,
        (h, _) if h >= 1440 => 8_000_000,
        (h, _) if h >= 1080 => 5_000_000,
        _ => 2_500_000,
    };
    let senders: Vec<(TrackSource, RtcRtpSender)> =
        ENGINE.with_borrow(|e| e.tx.iter().map(|(s, t)| (*s, t.sender())).collect());
    for (source, sender) in senders {
        let max = match source {
            TrackSource::Mic => 96_000,
            TrackSource::ScreenAudio => 160_000,
            TrackSource::Camera => 2_500_000,
            TrackSource::Screen => screen,
        };
        let Ok(params) = js::call(&sender, "getParameters", &[]) else { continue };
        let encodings: Array = js::get(&params, "encodings").unchecked_into();
        if !encodings.is_object() || encodings.length() == 0 {
            continue;
        }
        let _ = Reflect::set(&encodings.get(0), &"maxBitrate".into(), &max.into());
        let _ = js::call(&sender, "setParameters", &[params]);
    }
}

pub fn watch(user: Id, source: TrackSource, on: bool) {
    let u = ui();
    u.watching.update(|w| {
        if on {
            w.insert((user, source));
        } else {
            w.remove(&(user, source));
        }
    });
    gateway::send(ClientEvent::Watch { user_id: user, source, on });
}

// ───────────────────────── Estados dos outros ─────────────────────────

pub fn on_state(store: Store, v: VoiceState) {
    let u = ui();
    let me = store.my_id();
    let before = store.voice_states.with_untracked(|s| s.get(&v.user_id).cloned());
    let mine = u.channel.get_untracked();
    store.voice_states.update(|s| {
        s.insert(v.user_id, v.clone());
    });
    if v.user_id == me || mine != Some(v.channel_id) {
        return;
    }
    if before.as_ref().is_none_or(|b| b.channel_id != v.channel_id) {
        audio::play(audio::Sound::Join);
    }
    if v.streaming && !before.as_ref().is_some_and(|b| b.streaming) {
        audio::play(audio::Sound::StreamStart);
    }
    // câmeras aparecem sozinhas; telas só quando a pessoa escolhe assistir
    let watching = u.watching.with_untracked(|w| w.contains(&(v.user_id, TrackSource::Camera)));
    if v.camera && !watching {
        watch(v.user_id, TrackSource::Camera, true);
    } else if !v.camera && watching {
        watch(v.user_id, TrackSource::Camera, false);
    }
    if !v.streaming && u.watching.with_untracked(|w| w.contains(&(v.user_id, TrackSource::Screen))) {
        watch(v.user_id, TrackSource::Screen, false);
    }
}

/// Câmeras que já estavam ligadas quando entramos no canal.
pub fn watch_existing_cameras(store: Store) {
    let me = store.my_id();
    let Some(c) = channel() else { return };
    let cameras: Vec<Id> = store.voice_states.with_untracked(|s| {
        s.values().filter(|v| v.channel_id == c && v.camera && v.user_id != me).map(|v| v.user_id).collect()
    });
    for user in cameras {
        watch(user, TrackSource::Camera, true);
    }
}

pub fn on_remove(store: Store, user: Id, channel_id: Id) {
    let removed = store.voice_states.with_untracked(|s| s.get(&user).is_some_and(|v| v.channel_id == channel_id));
    if !removed {
        return;
    }
    store.voice_states.update(|s| {
        s.remove(&user);
    });
    store.speaking.update(|s| {
        s.remove(&user);
    });
    if user != store.my_id() && channel() == Some(channel_id) {
        audio::play(audio::Sound::Leave);
        ui().watching.update(|w| w.retain(|(u, _)| *u != user));
    }
}

fn measure_quality() {
    let Some(pc) = ENGINE.with_borrow(|e| e.pub_pc.clone()) else { return };
    spawn_local(async move {
        let Ok(report) = JsFuture::from(pc.get_stats()).await else { return };
        let Ok(values) = js::call(&report, "values", &[]) else { return };
        let Ok(Some(iter)) = js_sys::try_iter(&values) else { return };
        let (mut rtt, mut loss) = (None, 0.0f64);
        for stat in iter.flatten() {
            match js::get(&stat, "type").as_string().as_deref() {
                Some("candidate-pair") if js::get(&stat, "state").as_string().as_deref() == Some("succeeded") => {
                    if let Some(v) = js::get(&stat, "currentRoundTripTime").as_f64() {
                        rtt = Some((v * 1000.0).round() as u32);
                    }
                }
                Some("remote-inbound-rtp") => {
                    if let Some(v) = js::get(&stat, "fractionLost").as_f64() {
                        loss = loss.max(v * 100.0);
                    }
                }
                _ => {}
            }
        }
        if let Some(rtt) = rtt
            && in_call()
        {
            ui().quality.set(Some((rtt, loss)));
        }
    });
}

/// Dispositivos disponíveis: (tipo, id, nome).
pub async fn devices() -> Vec<(MediaDeviceKind, String, String)> {
    let Some(d) = media_devices().filter(|d| !d.is_undefined()) else { return Vec::new() };
    let Ok(promise) = d.enumerate_devices() else { return Vec::new() };
    let Ok(list) = JsFuture::from(promise).await else { return Vec::new() };
    Array::from(&list)
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let d: MediaDeviceInfo = v.unchecked_into();
            let label = d.label();
            let label = if label.is_empty() { format!("Dispositivo {}", i + 1) } else { label };
            (d.kind(), d.device_id(), label)
        })
        .collect()
}
