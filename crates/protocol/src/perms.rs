use serde::{Deserialize, Serialize};
use std::ops::{BitAnd, BitOr, BitOrAssign};

use crate::{Id, Overwrite, OverwriteKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Perms(pub u64);

macro_rules! perms {
    ($($name:ident = $bit:expr, $label:literal;)*) => {
        impl Perms {
            $(pub const $name: Perms = Perms(1 << $bit);)*
            /// (permissão, rótulo) na ordem em que aparecem nas configurações.
            pub const ALL_NAMED: &'static [(Perms, &'static str)] = &[$((Perms::$name, $label)),*];
        }
    };
}

perms! {
    ADMINISTRATOR = 0, "Administrador";
    VIEW_CHANNEL = 1, "Ver canais";
    MANAGE_CHANNELS = 2, "Gerenciar canais";
    MANAGE_GUILD = 3, "Gerenciar servidor";
    MANAGE_ROLES = 4, "Gerenciar cargos";
    MANAGE_EMOJIS = 5, "Gerenciar emojis";
    VIEW_AUDIT_LOG = 6, "Ver registro de auditoria";
    CREATE_INVITE = 7, "Criar convites";
    CHANGE_NICKNAME = 8, "Mudar o próprio apelido";
    MANAGE_NICKNAMES = 9, "Gerenciar apelidos";
    KICK_MEMBERS = 10, "Expulsar membros";
    BAN_MEMBERS = 11, "Banir membros";
    MODERATE_MEMBERS = 12, "Castigar membros";
    SEND_MESSAGES = 13, "Enviar mensagens";
    ATTACH_FILES = 14, "Anexar arquivos";
    ADD_REACTIONS = 15, "Adicionar reações";
    MENTION_EVERYONE = 16, "Mencionar @everyone e cargos";
    MANAGE_MESSAGES = 17, "Gerenciar mensagens";
    READ_HISTORY = 18, "Ver histórico";
    CREATE_THREADS = 19, "Criar tópicos";
    CONNECT = 20, "Conectar em voz";
    SPEAK = 21, "Falar";
    VIDEO = 22, "Câmera e transmissão de tela";
    MUTE_MEMBERS = 23, "Silenciar membros";
    DEAFEN_MEMBERS = 24, "Ensurdecer membros";
    MOVE_MEMBERS = 25, "Mover membros";
}

impl Perms {
    pub const NONE: Perms = Perms(0);
    pub const ALL: Perms = Perms((1 << 26) - 1);

    pub const DEFAULT: Perms = Perms(
        Perms::VIEW_CHANNEL.0
            | Perms::CREATE_INVITE.0
            | Perms::CHANGE_NICKNAME.0
            | Perms::SEND_MESSAGES.0
            | Perms::ATTACH_FILES.0
            | Perms::ADD_REACTIONS.0
            | Perms::READ_HISTORY.0
            | Perms::CREATE_THREADS.0
            | Perms::CONNECT.0
            | Perms::SPEAK.0
            | Perms::VIDEO.0,
    );

    /// Permissões em conversas privadas.
    pub const DM: Perms = Perms(
        Perms::DEFAULT.0 | Perms::MENTION_EVERYONE.0,
    );

    pub fn has(self, p: Perms) -> bool {
        self.0 & p.0 == p.0
    }
    pub fn without(self, p: Perms) -> Perms {
        Perms(self.0 & !p.0)
    }
}

impl BitOr for Perms {
    type Output = Perms;
    fn bitor(self, o: Perms) -> Perms {
        Perms(self.0 | o.0)
    }
}
impl BitOrAssign for Perms {
    fn bitor_assign(&mut self, o: Perms) {
        self.0 |= o.0;
    }
}
impl BitAnd for Perms {
    type Output = Perms;
    fn bitand(self, o: Perms) -> Perms {
        Perms(self.0 & o.0)
    }
}

/// Permissões gerais de um membro, somando @everyone e seus cargos.
pub fn base_perms(is_owner: bool, everyone: Perms, roles: impl IntoIterator<Item = Perms>) -> Perms {
    if is_owner {
        return Perms::ALL;
    }
    let p = roles.into_iter().fold(everyone, |a, b| a | b);
    if p.has(Perms::ADMINISTRATOR) { Perms::ALL } else { p }
}

/// Aplica as sobrescritas de um canal. O cargo @everyone tem o id do servidor.
pub fn channel_perms(
    base: Perms,
    guild_id: Id,
    user_id: Id,
    member_roles: &[Id],
    overwrites: &[Overwrite],
) -> Perms {
    if base.has(Perms::ADMINISTRATOR) {
        return Perms::ALL;
    }
    let mut p = base;
    if let Some(o) = overwrites
        .iter()
        .find(|o| o.kind == OverwriteKind::Role && o.target == guild_id)
    {
        p = p.without(o.deny) | o.allow;
    }
    let (mut allow, mut deny) = (Perms::NONE, Perms::NONE);
    for o in overwrites {
        if o.kind == OverwriteKind::Role && member_roles.contains(&o.target) {
            allow |= o.allow;
            deny |= o.deny;
        }
    }
    p = p.without(deny) | allow;
    if let Some(o) = overwrites
        .iter()
        .find(|o| o.kind == OverwriteKind::Member && o.target == user_id)
    {
        p = p.without(o.deny) | o.allow;
    }
    if !p.has(Perms::VIEW_CHANNEL) {
        return Perms::NONE;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ow(target: Id, kind: OverwriteKind, allow: Perms, deny: Perms) -> Overwrite {
        Overwrite { target, kind, allow, deny }
    }

    #[test]
    fn owner_and_admin_have_everything() {
        assert_eq!(base_perms(true, Perms::NONE, []), Perms::ALL);
        assert_eq!(base_perms(false, Perms::NONE, [Perms::ADMINISTRATOR]), Perms::ALL);
    }

    #[test]
    fn private_channel_hides_from_everyone_but_allowed_role() {
        let o = [
            ow(1, OverwriteKind::Role, Perms::NONE, Perms::VIEW_CHANNEL),
            ow(5, OverwriteKind::Role, Perms::VIEW_CHANNEL, Perms::NONE),
        ];
        assert_eq!(channel_perms(Perms::DEFAULT, 1, 9, &[], &o), Perms::NONE);
        assert!(channel_perms(Perms::DEFAULT, 1, 9, &[5], &o).has(Perms::SEND_MESSAGES));
    }

    #[test]
    fn member_overwrite_wins() {
        let o = [
            ow(5, OverwriteKind::Role, Perms::SEND_MESSAGES, Perms::NONE),
            ow(9, OverwriteKind::Member, Perms::NONE, Perms::SEND_MESSAGES),
        ];
        assert!(!channel_perms(Perms::DEFAULT, 1, 9, &[5], &o).has(Perms::SEND_MESSAGES));
    }
}
