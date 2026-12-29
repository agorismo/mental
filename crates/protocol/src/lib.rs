//! Tipos compartilhados entre o servidor e os clientes do Mental.

use serde::{Deserialize, Serialize};

pub mod perms;
pub use perms::Perms;

pub type Id = i64;

/// Instantes são sempre milissegundos desde a época Unix.
pub type Millis = i64;

pub const EPOCH_MS: i64 = 1_735_689_600_000; // 2025-01-01

/// Momento em que um id (snowflake) foi criado.
pub fn id_timestamp(id: Id) -> Millis {
    (id >> 12) + EPOCH_MS
}

pub const MAX_MESSAGE_LEN: usize = 4000;
pub const MAX_ATTACHMENTS: usize = 10;

// ───────────────────────── Usuários ─────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Online,
    Idle,
    Dnd,
    Invisible,
    Offline,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: Id,
    pub username: String,
    pub display_name: String,
    pub avatar: Option<String>,
    pub accent: String,
    pub bio: String,
    pub custom_status: String,
    /// Presença visível para os outros (invisível aparece como offline).
    pub status: Status,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelfUser {
    #[serde(flatten)]
    pub user: User,
    /// Status escolhido pelo próprio usuário.
    pub preferred_status: Status,
    pub totp_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FriendState {
    Friend,
    Incoming,
    Outgoing,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub user: User,
    pub state: FriendState,
}

// ───────────────────────── Servidores ─────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelKind {
    #[default]
    Text,
    Voice,
    Category,
    Thread,
    Dm,
    Group,
}

impl ChannelKind {
    pub fn is_private(self) -> bool {
        matches!(self, ChannelKind::Dm | ChannelKind::Group)
    }
    pub fn has_voice(self) -> bool {
        matches!(self, ChannelKind::Voice | ChannelKind::Dm | ChannelKind::Group)
    }
    pub fn has_text(self) -> bool {
        !matches!(self, ChannelKind::Category)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverwriteKind {
    Role,
    Member,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overwrite {
    pub target: Id,
    pub kind: OverwriteKind,
    pub allow: Perms,
    pub deny: Perms,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub id: Id,
    pub guild_id: Option<Id>,
    pub parent_id: Option<Id>,
    pub kind: ChannelKind,
    pub name: String,
    pub topic: String,
    pub position: i64,
    /// Segundos entre mensagens (modo lento).
    pub slowmode: u32,
    /// Limite de pessoas em canais de voz (0 = sem limite).
    pub user_limit: u32,
    /// Dono do grupo ou criador da thread.
    pub owner_id: Option<Id>,
    pub overwrites: Vec<Overwrite>,
    /// Participantes (somente DM e grupo).
    pub recipients: Vec<User>,
    pub last_message_id: Option<Id>,
    /// Permissões do usuário que recebeu este objeto.
    pub my_perms: Perms,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Role {
    pub id: Id,
    pub name: String,
    /// Cor em #rrggbb, vazio = sem cor.
    pub color: String,
    pub position: i64,
    pub hoist: bool,
    pub mentionable: bool,
    pub permissions: Perms,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    pub user: User,
    pub nickname: Option<String>,
    pub roles: Vec<Id>,
    pub joined_at: Millis,
    pub timeout_until: Option<Millis>,
    pub server_mute: bool,
    pub server_deaf: bool,
}

impl Member {
    pub fn name(&self) -> &str {
        self.nickname.as_deref().unwrap_or(&self.user.display_name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emoji {
    pub id: Id,
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Guild {
    pub id: Id,
    pub name: String,
    pub icon: Option<String>,
    pub owner_id: Id,
    pub roles: Vec<Role>,
    pub channels: Vec<Channel>,
    pub members: Vec<Member>,
    pub emojis: Vec<Emoji>,
    /// Permissões gerais (sem sobrescritas de canal) do destinatário.
    pub my_perms: Perms,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    pub guild_id: Id,
    pub guild_name: String,
    pub guild_icon: Option<String>,
    pub channel_id: Id,
    pub inviter: User,
    pub uses: u32,
    pub max_uses: u32,
    pub expires_at: Option<Millis>,
    pub member_count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ban {
    pub user: User,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: Id,
    pub actor: User,
    pub action: String,
    pub target: String,
    pub detail: String,
}

// ───────────────────────── Mensagens ─────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: Id,
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    /// Emoji unicode ou `:nome:id` para emojis do servidor.
    pub emoji: String,
    pub users: Vec<Id>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PollOption {
    pub text: String,
    pub voters: Vec<Id>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Poll {
    pub question: String,
    pub multi: bool,
    pub options: Vec<PollOption>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplyPreview {
    pub id: Id,
    pub author: User,
    pub content: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    #[default]
    Normal,
    Join,
    Pin,
    Call,
    ThreadCreated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: Id,
    pub channel_id: Id,
    pub guild_id: Option<Id>,
    pub author: User,
    pub kind: MessageKind,
    pub content: String,
    pub edited_at: Option<Millis>,
    pub reply_to: Option<ReplyPreview>,
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    pub mentions: Vec<Id>,
    pub mention_roles: Vec<Id>,
    pub mention_everyone: bool,
    pub pinned: bool,
    pub poll: Option<Poll>,
    pub thread_id: Option<Id>,
    /// Devolvido ao remetente para casar o eco com o envio otimista.
    pub nonce: Option<String>,
}

// ───────────────────────── Voz ─────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSource {
    #[default]
    Mic,
    Camera,
    Screen,
    ScreenAudio,
}

impl TrackSource {
    pub fn is_video(self) -> bool {
        matches!(self, TrackSource::Camera | TrackSource::Screen)
    }
}

/// Qual conexão WebRTC a sinalização se refere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PcKind {
    /// O cliente envia mídia (cliente faz a oferta).
    Publish,
    /// Captura de tela nativa do Android (cliente faz a oferta).
    Native,
    /// O cliente recebe mídia (servidor faz a oferta).
    Subscribe,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub mid: String,
    pub source: TrackSource,
    /// Preenchido nas ofertas do servidor.
    #[serde(default)]
    pub user_id: Id,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VoiceState {
    pub user_id: Id,
    pub channel_id: Id,
    pub guild_id: Option<Id>,
    pub self_mute: bool,
    pub self_deaf: bool,
    pub server_mute: bool,
    pub server_deaf: bool,
    pub camera: bool,
    pub streaming: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub credential: Option<String>,
}

// ───────────────────────── Gateway ─────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", content = "d", rename_all = "snake_case")]
pub enum ClientEvent {
    Identify { token: String },
    Ping { ts: f64 },
    SetIdle { idle: bool },

    VoiceJoin { channel_id: Id, self_mute: bool, self_deaf: bool },
    VoiceLeave,
    VoiceSelf { self_mute: bool, self_deaf: bool },
    Speaking { speaking: bool },
    RtcOffer { pc: PcKind, sdp: String, tracks: Vec<TrackInfo> },
    RtcAnswer { sdp: String },
    /// Começa ou para de assistir ao vídeo de alguém.
    Watch { user_id: Id, source: TrackSource, on: bool },
    /// Chama os participantes de uma DM/grupo.
    Ring { channel_id: Id },
    RingDecline { channel_id: Id },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadState {
    pub channel_id: Id,
    pub last_read: Id,
    pub mentions: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ready {
    pub me: SelfUser,
    pub guilds: Vec<Guild>,
    pub dms: Vec<Channel>,
    pub relationships: Vec<Relationship>,
    pub read_states: Vec<ReadState>,
    pub voice_states: Vec<VoiceState>,
    pub ice_servers: Vec<IceServer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", content = "d", rename_all = "snake_case")]
pub enum ServerEvent {
    Ready(Box<Ready>),
    InvalidSession,
    Pong { ts: f64 },

    MeUpdate(Box<SelfUser>),
    UserUpdate(User),
    /// Estado completo de um servidor do ponto de vista do destinatário.
    GuildSync(Box<Guild>),
    GuildRemove { guild_id: Id },
    ChannelSync(Box<Channel>),
    ChannelRemove { channel_id: Id },
    RelationshipUpdate(Relationship),
    RelationshipRemove { user_id: Id },

    MessageCreate(Box<Message>),
    MessageUpdate(Box<Message>),
    MessageDelete { channel_id: Id, message_id: Id },
    Typing { channel_id: Id, user_id: Id },
    Ack(ReadState),

    VoiceState(VoiceState),
    VoiceRemove { user_id: Id, channel_id: Id },
    Speaking { channel_id: Id, user_id: Id, speaking: bool },
    /// Confirma a entrada no canal; o cliente pode negociar mídia.
    VoiceReady { channel_id: Id },
    VoiceKicked { reason: String },
    RtcAnswer { pc: PcKind, sdp: String },
    RtcOffer { sdp: String, tracks: Vec<TrackInfo> },
    Ring { channel_id: Id, from: User },
    RingStop { channel_id: Id },
    Error { message: String },
}

// ───────────────────────── Corpos da API REST ─────────────────────────

pub mod api {
    use super::*;

    #[derive(Debug, Serialize, Deserialize)]
    pub struct Register {
        pub username: String,
        pub password: String,
        pub display_name: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct Login {
        pub username: String,
        pub password: String,
        #[serde(default)]
        pub totp: Option<String>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct AuthResponse {
        pub token: String,
        pub user: SelfUser,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct ApiError {
        pub code: String,
        pub message: String,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct UpdateMe {
        pub display_name: Option<String>,
        /// Id de um upload; string vazia remove.
        pub avatar: Option<String>,
        pub accent: Option<String>,
        pub bio: Option<String>,
        pub custom_status: Option<String>,
        pub status: Option<Status>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct ChangePassword {
        pub old: String,
        pub new: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct PasswordOnly {
        pub password: String,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub struct TotpSetup {
        pub secret: String,
        pub uri: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct TotpCode {
        pub code: String,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub struct SessionInfo {
        pub id: Id,
        pub device: String,
        pub created_at: Millis,
        pub last_seen: Millis,
        pub current: bool,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct AddFriend {
        pub username: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateDm {
        pub user_ids: Vec<Id>,
        pub name: Option<String>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateGuild {
        pub name: String,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct UpdateGuild {
        pub name: Option<String>,
        pub icon: Option<String>,
        pub owner_id: Option<Id>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateChannel {
        pub name: String,
        pub kind: ChannelKind,
        pub parent_id: Option<Id>,
        #[serde(default)]
        pub private: bool,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct UpdateChannel {
        pub name: Option<String>,
        pub topic: Option<String>,
        pub slowmode: Option<u32>,
        pub user_limit: Option<u32>,
        pub position: Option<i64>,
        /// 0 = sem categoria.
        pub parent_id: Option<Id>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct SetOverwrite {
        pub kind: OverwriteKind,
        pub allow: Perms,
        pub deny: Perms,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct UpdateRole {
        pub name: Option<String>,
        pub color: Option<String>,
        pub hoist: Option<bool>,
        pub mentionable: Option<bool>,
        pub permissions: Option<Perms>,
        pub position: Option<i64>,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct UpdateMember {
        pub nickname: Option<String>,
        /// Duração do castigo em segundos; 0 remove.
        pub timeout_secs: Option<u64>,
        pub server_mute: Option<bool>,
        pub server_deaf: Option<bool>,
        /// Move para outro canal de voz; 0 desconecta.
        pub voice_channel_id: Option<Id>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateBan {
        #[serde(default)]
        pub reason: String,
        #[serde(default)]
        pub delete_message_days: u32,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateInvite {
        /// Segundos; 0 = nunca expira.
        pub max_age: u64,
        /// 0 = ilimitado.
        pub max_uses: u32,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateEmoji {
        pub name: String,
        pub upload_id: Id,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct NewPoll {
        pub question: String,
        pub options: Vec<String>,
        pub multi: bool,
    }

    #[derive(Debug, Default, Serialize, Deserialize)]
    pub struct CreateMessage {
        #[serde(default)]
        pub content: String,
        #[serde(default)]
        pub reply_to: Option<Id>,
        #[serde(default)]
        pub attachments: Vec<Id>,
        #[serde(default)]
        pub poll: Option<NewPoll>,
        #[serde(default)]
        pub nonce: Option<String>,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct EditMessage {
        pub content: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct CreateThread {
        pub name: String,
    }

    #[derive(Debug, Serialize, Deserialize)]
    pub struct PollVote {
        pub on: bool,
    }
}
