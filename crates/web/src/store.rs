//! Estado global reativo e operações sobre ele.

use std::collections::{HashMap, HashSet};

use gloo_net::http::Method;
use leptos::prelude::*;
use leptos::task::spawn_local;
use mental_protocol::{api::ApiError, *};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{api, js, platform};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    pub theme: String,
    pub compact: bool,
    pub font_scale: u32,
    pub sounds: bool,
    pub notifications: bool,
    pub input_device: String,
    pub output_device: String,
    pub camera_device: String,
    pub echo_cancel: bool,
    pub noise_suppression: bool,
    pub auto_gain: bool,
    /// "vad" (atividade de voz), "ptt" (apertar para falar) ou "open".
    pub input_mode: String,
    pub vad_threshold: f64,
    /// `KeyboardEvent.code` da tecla de falar.
    pub ptt_key: String,
    pub mute_key: String,
    pub screen_height: u32,
    pub screen_fps: u32,
    pub screen_audio: bool,
    pub show_members: bool,
    pub output_volume: f64,
    pub user_volumes: HashMap<Id, f64>,
    pub muted: HashSet<Id>,
    pub collapsed: HashSet<Id>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: "dark".into(),
            compact: false,
            font_scale: 100,
            sounds: true,
            notifications: true,
            input_device: String::new(),
            output_device: String::new(),
            camera_device: String::new(),
            echo_cancel: true,
            noise_suppression: true,
            auto_gain: true,
            input_mode: "vad".into(),
            vad_threshold: -55.0,
            ptt_key: "ControlRight".into(),
            mute_key: String::new(),
            screen_height: 1080,
            screen_fps: 30,
            screen_audio: true,
            show_members: true,
            output_volume: 1.0,
            user_volumes: HashMap::new(),
            muted: HashSet::new(),
            collapsed: HashSet::new(),
        }
    }
}

impl Prefs {
    fn load() -> Prefs {
        api::storage_get("mental.prefs").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    LoggedOut,
    Connecting,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendsTab {
    Online,
    All,
    Pending,
    Blocked,
    Add,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Friends(FriendsTab),
    Dm(Id),
    Guild(Id, Option<Id>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Pins,
    Search,
    Threads,
}

#[derive(Clone)]
pub enum Modal {
    CreateGuild,
    Invite(Id),
    JoinInvite(String),
    CreateChannel { guild: Id, parent: Option<Id>, kind: ChannelKind },
    ChannelSettings(Id),
    GuildSettings(Id),
    UserSettings,
    Profile(Id),
    Confirm { title: String, text: String, button: String, action: Callback<()> },
    Prompt { title: String, label: String, initial: String, button: String, action: Callback<String> },
    NewDm { group: Option<Id> },
    ScreenShare,
    Image(String),
    QuickSwitcher,
    CreatePoll(Id),
}

#[derive(Clone)]
pub struct MenuItem {
    pub label: String,
    pub danger: bool,
    pub checked: Option<bool>,
    pub action: Callback<()>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, action: impl Fn() + Send + Sync + 'static) -> MenuItem {
        MenuItem { label: label.into(), danger: false, checked: None, action: Callback::new(move |_| action()) }
    }
    pub fn danger(mut self) -> MenuItem {
        self.danger = true;
        self
    }
    pub fn checked(mut self, on: bool) -> MenuItem {
        self.checked = Some(on);
        self
    }
}

#[derive(Clone)]
pub struct Menu {
    pub x: f64,
    pub y: f64,
    pub items: Vec<MenuItem>,
    /// Controle de volume no topo do menu (usuário em chamada).
    pub volume_for: Option<Id>,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
}

#[derive(Clone, Default)]
pub struct Log {
    pub list: Vec<Message>,
    pub loaded: bool,
    pub loading: bool,
    /// Há mensagens mais antigas no servidor.
    pub has_more: bool,
    /// A lista termina na mensagem mais recente (falso ao pular para uma antiga).
    pub at_latest: bool,
}

#[derive(Clone, Copy)]
pub struct Store {
    pub session: RwSignal<Session>,
    pub connected: RwSignal<bool>,
    pub me: RwSignal<Option<SelfUser>>,
    pub guilds: RwSignal<Vec<Guild>>,
    pub dms: RwSignal<Vec<Channel>>,
    pub relationships: RwSignal<Vec<Relationship>>,
    pub reads: RwSignal<HashMap<Id, ReadState>>,
    pub logs: RwSignal<HashMap<Id, Log>>,
    pub typing: RwSignal<HashMap<(Id, Id), f64>>,
    pub voice_states: RwSignal<HashMap<Id, VoiceState>>,
    pub speaking: RwSignal<HashSet<Id>>,
    pub ice: RwSignal<Vec<IceServer>>,
    pub ping: RwSignal<Option<u32>>,

    pub route: RwSignal<Route>,
    pub modal: RwSignal<Option<Modal>>,
    pub menu: RwSignal<Option<Menu>>,
    pub toasts: RwSignal<Vec<Toast>>,
    pub ring: RwSignal<Option<(Id, User)>>,
    pub panel: RwSignal<Option<Panel>>,
    /// Gaveta de navegação (telas estreitas).
    pub drawer: RwSignal<bool>,
    pub reply_to: RwSignal<Option<Message>>,
    pub editing: RwSignal<Option<Id>>,
    pub highlight: RwSignal<Option<Id>>,
    pub prefs: RwSignal<Prefs>,
}

pub fn store() -> Store {
    expect_context::<Store>()
}

impl Store {
    pub fn new() -> Store {
        let prefs = Prefs::load();
        Store {
            session: RwSignal::new(if api::token().is_some() { Session::Connecting } else { Session::LoggedOut }),
            connected: RwSignal::new(false),
            me: RwSignal::new(None),
            guilds: RwSignal::new(Vec::new()),
            dms: RwSignal::new(Vec::new()),
            relationships: RwSignal::new(Vec::new()),
            reads: RwSignal::new(HashMap::new()),
            logs: RwSignal::new(HashMap::new()),
            typing: RwSignal::new(HashMap::new()),
            voice_states: RwSignal::new(HashMap::new()),
            speaking: RwSignal::new(HashSet::new()),
            ice: RwSignal::new(Vec::new()),
            ping: RwSignal::new(None),
            route: RwSignal::new(Route::Friends(FriendsTab::Online)),
            modal: RwSignal::new(None),
            menu: RwSignal::new(None),
            toasts: RwSignal::new(Vec::new()),
            ring: RwSignal::new(None),
            panel: RwSignal::new(None),
            drawer: RwSignal::new(false),
            reply_to: RwSignal::new(None),
            editing: RwSignal::new(None),
            highlight: RwSignal::new(None),
            prefs: RwSignal::new(prefs),
        }
    }

    pub fn set_prefs(self, f: impl FnOnce(&mut Prefs)) {
        self.prefs.update(f);
        if let Ok(s) = serde_json::to_string(&self.prefs.get_untracked()) {
            api::storage_set("mental.prefs", Some(&s));
        }
    }

    pub fn my_id(self) -> Id {
        self.me.with_untracked(|m| m.as_ref().map(|m| m.user.id).unwrap_or(0))
    }

    // ───────────── avisos ─────────────

    pub fn toast(self, text: impl Into<String>, error: bool) {
        let id = (js::now() * 1000.0) as u64;
        let toast = Toast { id, text: text.into(), error };
        self.toasts.update(|t| {
            t.push(toast);
            if t.len() > 4 {
                t.remove(0);
            }
        });
        let toasts = self.toasts;
        gloo_timers::callback::Timeout::new(5000, move || toasts.update(|t| t.retain(|x| x.id != id))).forget();
    }

    pub fn fail(self, e: ApiError) {
        self.toast(e.message, true);
    }

    pub fn confirm(self, title: &str, text: impl Into<String>, button: &str, action: impl Fn() + Send + Sync + 'static) {
        self.modal.set(Some(Modal::Confirm {
            title: title.into(),
            text: text.into(),
            button: button.into(),
            action: Callback::new(move |_| action()),
        }));
    }

    pub fn prompt(
        self,
        title: &str,
        label: &str,
        initial: impl Into<String>,
        button: &str,
        action: impl Fn(String) + Send + Sync + 'static,
    ) {
        self.modal.set(Some(Modal::Prompt {
            title: title.into(),
            label: label.into(),
            initial: initial.into(),
            button: button.into(),
            action: Callback::new(action),
        }));
    }

    pub fn open_menu(self, ev: &web_sys::MouseEvent, items: Vec<MenuItem>, volume_for: Option<Id>) {
        ev.prevent_default();
        ev.stop_propagation();
        if items.is_empty() && volume_for.is_none() {
            return;
        }
        self.menu.set(Some(Menu { x: ev.client_x() as f64, y: ev.client_y() as f64, items, volume_for }));
    }

    // ───────────── chamadas à API ─────────────

    /// Faz uma chamada em segundo plano e mostra o erro, se houver.
    pub fn send(self, method: Method, path: String, body: Option<Value>) {
        self.send_then(method, path, body, |_| {});
    }

    pub fn send_then(self, method: Method, path: String, body: Option<Value>, ok: impl FnOnce(Value) + 'static) {
        spawn_local(async move {
            match api::request::<Value>(method, &path, body).await {
                Ok(v) => ok(v),
                Err(e) => self.fail(e),
            }
        });
    }

    // ───────────── consultas ─────────────

    /// O canal, onde quer que esteja (servidor ou conversa privada).
    pub fn channel(self, id: Id) -> Option<Channel> {
        self.guilds
            .with(|g| g.iter().flat_map(|g| &g.channels).find(|c| c.id == id).cloned())
            .or_else(|| self.dms.with(|d| d.iter().find(|c| c.id == id).cloned()))
    }

    pub fn channel_untracked(self, id: Id) -> Option<Channel> {
        untrack(|| self.channel(id))
    }

    pub fn guild(self, id: Id) -> Option<Guild> {
        self.guilds.with(|g| g.iter().find(|g| g.id == id).cloned())
    }

    pub fn current_channel(self) -> Option<Id> {
        match self.route.get() {
            Route::Dm(c) => Some(c),
            Route::Guild(_, c) => c,
            Route::Friends(_) => None,
        }
    }

    pub fn current_guild(self) -> Option<Id> {
        match self.route.get() {
            Route::Guild(g, _) => Some(g),
            _ => None,
        }
    }

    pub fn find_user(self, id: Id) -> Option<User> {
        if let Some(u) = self.me.with_untracked(|m| m.as_ref().filter(|m| m.user.id == id).map(|m| m.user.clone())) {
            return Some(u);
        }
        self.guilds
            .with_untracked(|g| g.iter().flat_map(|g| &g.members).find(|m| m.user.id == id).map(|m| m.user.clone()))
            .or_else(|| {
                self.dms.with_untracked(|d| d.iter().flat_map(|c| &c.recipients).find(|u| u.id == id).cloned())
            })
            .or_else(|| {
                self.relationships.with_untracked(|r| r.iter().find(|r| r.user.id == id).map(|r| r.user.clone()))
            })
    }

    /// Apelido no servidor, ou nome de exibição.
    pub fn name_in(self, guild: Option<Id>, user: Id) -> String {
        if let Some(g) = guild
            && let Some(n) = self.guilds.with(|gs| {
                gs.iter().find(|x| x.id == g).and_then(|g| g.members.iter().find(|m| m.user.id == user)).map(|m| m.name().to_owned())
            })
        {
            return n;
        }
        self.find_user(user).map(|u| u.display_name).unwrap_or_else(|| "desconhecido".into())
    }

    /// Cor do cargo mais alto que tenha cor.
    pub fn color_in(self, guild: Option<Id>, user: Id) -> String {
        let Some(g) = guild else { return String::new() };
        self.guilds.with(|gs| {
            let Some(g) = gs.iter().find(|x| x.id == g) else { return String::new() };
            let Some(m) = g.members.iter().find(|m| m.user.id == user) else { return String::new() };
            g.roles
                .iter()
                .filter(|r| m.roles.contains(&r.id) && !r.color.is_empty())
                .max_by_key(|r| r.position)
                .map(|r| r.color.clone())
                .unwrap_or_default()
        })
    }

    /// Nome de uma conversa privada visto por mim.
    pub fn dm_name(self, c: &Channel) -> String {
        if !c.name.is_empty() {
            return c.name.clone();
        }
        let me = self.my_id();
        let names: Vec<&str> = c.recipients.iter().filter(|u| u.id != me).map(|u| u.display_name.as_str()).collect();
        if names.is_empty() { "Conversa vazia".into() } else { names.join(", ") }
    }

    pub fn channel_title(self, c: &Channel) -> String {
        if c.kind.is_private() { self.dm_name(c) } else { c.name.clone() }
    }

    // ───────────── não lidas ─────────────

    fn joined_marker(self, guild: Option<Id>) -> Id {
        let me = self.my_id();
        guild
            .and_then(|g| {
                self.guilds.with_untracked(|gs| {
                    gs.iter().find(|x| x.id == g).and_then(|g| g.members.iter().find(|m| m.user.id == me)).map(|m| (m.joined_at - EPOCH_MS) << 12)
                })
            })
            .unwrap_or(0)
    }

    pub fn is_unread(self, c: &Channel) -> bool {
        let Some(last) = c.last_message_id else { return false };
        let read = self.reads.with(|r| r.get(&c.id).map(|r| r.last_read));
        last > read.unwrap_or_else(|| self.joined_marker(c.guild_id))
    }

    pub fn mentions(self, channel: Id) -> u32 {
        self.reads.with(|r| r.get(&channel).map(|r| r.mentions).unwrap_or(0))
    }

    pub fn is_muted(self, id: Id) -> bool {
        self.prefs.with(|p| p.muted.contains(&id))
    }

    pub fn guild_unread(self, g: &Guild) -> (bool, u32) {
        let mut unread = false;
        let mut mentions = 0;
        for c in g.channels.iter().filter(|c| c.kind.has_text() && c.kind != ChannelKind::Voice) {
            mentions += self.mentions(c.id);
            unread |= !self.is_muted(c.id) && self.is_unread(c);
        }
        (unread && !self.is_muted(g.id), mentions)
    }

    pub fn update_badge(self) {
        let total = self.reads.with_untracked(|r| r.values().map(|r| r.mentions).sum());
        platform::set_badge(total);
    }

    /// Marca como lido até a última mensagem.
    pub fn ack(self, channel: Id) {
        let Some(c) = self.channel_untracked(channel) else { return };
        let Some(last) = c.last_message_id else { return };
        let done = self.reads.with_untracked(|r| r.get(&channel).is_some_and(|r| r.last_read >= last && r.mentions == 0));
        if done {
            return;
        }
        self.reads.update(|r| {
            r.insert(channel, ReadState { channel_id: channel, last_read: last, mentions: 0 });
        });
        self.update_badge();
        self.send(Method::PUT, format!("/channels/{channel}/ack/{last}"), None);
    }

    // ───────────── navegação ─────────────

    pub fn go(self, route: Route) {
        if self.route.get_untracked() != route {
            self.route.set(route);
            self.reply_to.set(None);
            self.editing.set(None);
            self.panel.set(None);
        }
        self.drawer.set(false);
        self.menu.set(None);
    }

    /// Abre um servidor no último canal de texto visitado, ou no primeiro.
    pub fn go_guild(self, guild: Id) {
        let last = api::storage_get(&format!("mental.last.{guild}")).and_then(|s| s.parse::<Id>().ok());
        let channel = self.guilds.with_untracked(|gs| {
            let g = gs.iter().find(|g| g.id == guild)?;
            let text = |c: &&Channel| c.kind == ChannelKind::Text;
            g.channels
                .iter()
                .find(|c| Some(c.id) == last && c.kind != ChannelKind::Category)
                .or_else(|| g.channels.iter().find(text))
                .map(|c| c.id)
        });
        self.route.set(Route::Guild(guild, channel));
        self.reply_to.set(None);
        self.editing.set(None);
        self.panel.set(None);
    }

    pub fn go_channel(self, channel: Id) {
        let Some(c) = self.channel_untracked(channel) else { return };
        match c.guild_id {
            Some(g) => {
                api::storage_set(&format!("mental.last.{g}"), Some(&channel.to_string()));
                self.go(Route::Guild(g, Some(channel)));
            }
            None => self.go(Route::Dm(channel)),
        }
    }

    pub fn open_dm(self, user: Id) {
        self.modal.set(None);
        self.send_then(Method::POST, "/dms".into(), Some(serde_json::json!({ "user_ids": [user] })), move |v| {
            if let Ok(c) = serde_json::from_value::<Channel>(v) {
                let id = c.id;
                self.upsert_dm(c);
                self.go(Route::Dm(id));
            }
        });
    }

    pub fn upsert_dm(self, c: Channel) {
        self.dms.update(|d| match d.iter_mut().find(|x| x.id == c.id) {
            Some(x) => *x = c,
            None => d.insert(0, c),
        });
    }

    // ───────────── mensagens ─────────────

    pub fn load_latest(self, channel: Id) {
        let skip = self.logs.with_untracked(|l| l.get(&channel).is_some_and(|l| l.loading || (l.loaded && l.at_latest)));
        if !skip {
            self.fetch(channel, String::new(), |log, list| {
                log.has_more = list.len() >= 50;
                log.at_latest = true;
                log.list = list;
            });
        }
    }

    pub fn load_older(self, channel: Id) {
        let first = self.logs.with_untracked(|l| {
            l.get(&channel).filter(|l| l.loaded && !l.loading && l.has_more).and_then(|l| l.list.first().map(|m| m.id))
        });
        if let Some(first) = first {
            self.fetch(channel, format!("&before={first}"), |log, mut list| {
                log.has_more = list.len() >= 50;
                list.append(&mut log.list);
                log.list = list;
            });
        }
    }

    pub fn load_newer(self, channel: Id) {
        let last = self.logs.with_untracked(|l| {
            l.get(&channel).filter(|l| l.loaded && !l.loading && !l.at_latest).and_then(|l| l.list.last().map(|m| m.id))
        });
        if let Some(last) = last {
            self.fetch(channel, format!("&after={last}"), |log, list| {
                log.at_latest = list.len() < 50;
                log.list.extend(list);
            });
        }
    }

    /// Pula para uma mensagem antiga (busca, fixadas, resposta).
    pub fn jump(self, channel: Id, message: Id) {
        self.go_channel(channel);
        self.highlight.set(Some(message));
        let present = self.logs.with_untracked(|l| l.get(&channel).is_some_and(|l| l.list.iter().any(|m| m.id == message)));
        if present {
            self.logs.update(|_| {});
        } else {
            self.fetch(channel, format!("&around={message}"), |log, list| {
                log.has_more = true;
                log.at_latest = false;
                log.list = list;
            });
        }
    }

    fn fetch(self, channel: Id, query: String, apply: impl FnOnce(&mut Log, Vec<Message>) + 'static) {
        self.logs.update(|l| l.entry(channel).or_default().loading = true);
        spawn_local(async move {
            let res = api::get::<Vec<Message>>(&format!("/channels/{channel}/messages?limit=50{query}")).await;
            self.logs.update(|l| {
                let log = l.entry(channel).or_default();
                log.loading = false;
                log.loaded = true;
                match res {
                    Ok(list) => apply(log, list),
                    Err(e) => self.fail(e),
                }
            });
        });
    }

    // ───────────── sessão ─────────────

    pub fn logout(self) {
        crate::voice::leave();
        if api::token().is_some() {
            spawn_local(async {
                let _ = api::post::<Value>("/auth/logout", serde_json::json!({})).await;
                api::set_token(None);
                // recarregar descarta todo o estado em memória
                let _ = js::window().location().reload();
            });
        }
    }

    pub fn session_expired(self) {
        api::set_token(None);
        let _ = js::window().location().reload();
    }
}
