//! Pessoas, papéis, mensagens e a regra de quem pode ver e fazer o quê.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    dice::{DiceError, Mode, Roll},
    library::Proposed,
    light::WallId,
    pieces::{DeckId, Macro, MacroId, PieceError, TableId},
    scene::{MarkId, Pt, SceneError, Shape, TokenId},
    sheet::{Change, RollRef, Sheet, SheetError, SheetId, TemplateRef, template::TemplateError},
};

pub const GM_NAME: &str = "Mestre";
pub const MAX_NAME_CHARS: usize = 32;
pub const MAX_ROOM_NAME_CHARS: usize = 60;
pub const MAX_TEXT_CHARS: usize = 2000;

/// Chave pública do jogador. A conexão prova a posse da chave privada,
/// então ninguém consegue se passar por outro jogador.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlayerId(pub [u8; 32]);

impl std::fmt::Debug for PlayerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PlayerId({})",
            data_encoding::HEXLOWER.encode(&self.0[..4])
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PersonId {
    Gm,
    Player(PlayerId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audience {
    Everyone,
    /// Rolagem secreta: nunca sai do computador do mestre.
    GmOnly,
    Whisper {
        to: PersonId,
        to_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    Text(String),
    Roll(Roll),
    /// Sorteio de uma tabela ou carta mostrada.
    Drawn {
        title: String,
        lines: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEntry {
    /// Milissegundos desde 1970 (UTC), no relógio do mestre.
    pub at: i64,
    pub from: PersonId,
    pub from_name: String,
    pub audience: Audience,
    pub body: Body,
}

impl ChatEntry {
    /// O mestre guarda e vê tudo; o jogador vê o que é público e os sussurros
    /// que enviou ou recebeu.
    pub fn visible_to(&self, viewer: PersonId) -> bool {
        viewer == PersonId::Gm
            || match &self.audience {
                Audience::Everyone => true,
                Audience::GmOnly => false,
                Audience::Whisper { to, .. } => *to == viewer || self.from == viewer,
            }
    }
}

/// Tudo que alguém pode pedir à mesa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Say {
        text: String,
        to: Option<PersonId>,
    },
    Roll {
        expr: String,
        secret: bool,
    },
    Remove(PlayerId),
    Readmit(PlayerId),
    RenewInvite,
    /// Ficha em branco. O dono só vale quando quem pede é o mestre.
    NewSheet {
        template: TemplateRef,
        name: String,
        owner: Option<PlayerId>,
    },
    /// Cópia independente de uma ficha de fora, com o modelo dela.
    BringSheet {
        sheet: Sheet,
        template: String,
    },
    EditSheet {
        sheet: SheetId,
        change: Change,
    },
    RollSheet {
        sheet: SheetId,
        roll: RollRef,
        mode: Mode,
        secret: bool,
    },
    /// Mudanças feitas fora da sala, para o mestre aceitar ou recusar.
    Propose {
        sheet: SheetId,
        draft: u64,
        changes: Vec<Proposed>,
    },
    /// O jogador só move os próprios tokens.
    MoveToken {
        token: TokenId,
        to: Pt,
    },
    /// `hidden` só vale para o mestre.
    AddMark {
        shape: Shape,
        color: [u8; 3],
        hidden: bool,
    },
    RemoveMark(MarkId),
    /// Chama a atenção para um ponto da cena.
    Ping(Pt),
    /// Rola a iniciativa de um token próprio que ainda não tem.
    RollInitiative(TokenId),
    /// Termina o turno de um token próprio.
    EndTurn,
    /// Abre ou fecha uma porta à vista e ao alcance.
    UseDoor(WallId),
    RollTable {
        table: TableId,
        secret: bool,
    },
    /// Cria ou muda uma macro própria.
    SaveMacro(Macro),
    DeleteMacro(MacroId),
    RunMacro(MacroId),
    DrawCards {
        deck: DeckId,
        count: u32,
    },
    /// Usa uma carta da própria mão: mostra a todos ou descarta sem mostrar.
    PlayCard {
        deck: DeckId,
        card: u16,
        show: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum Reject {
    #[error("Só o mestre pode fazer isso.")]
    GmOnly,
    #[error("A mensagem está vazia.")]
    EmptyText,
    #[error("A mensagem passou de {MAX_TEXT_CHARS} caracteres.")]
    TextTooLong,
    #[error("Essa pessoa não está conectada.")]
    NotConnected,
    #[error("Você não pode sussurrar para si.")]
    WhisperToSelf,
    #[error("Jogador não encontrado.")]
    UnknownPlayer,
    #[error("{0}")]
    Dice(String),
    #[error("Muitas ações em pouco tempo. Espere um instante.")]
    TooFast,
    #[error("O mestre não conseguiu gravar no arquivo da sala.")]
    Storage,
    #[error("{0}")]
    Sheet(SheetError),
    #[error("Você não tem uma ficha assim nesta sala.")]
    UnknownSheet,
    #[error("Você já tem fichas demais nesta sala.")]
    TooManySheets,
    #[error("O mestre não tem esse modelo de ficha.")]
    UnknownTemplate,
    #[error("{0}")]
    BadTemplate(String),
    #[error("{0}")]
    Scene(SceneError),
    #[error("{0}")]
    Piece(PieceError),
}

impl From<PieceError> for Reject {
    fn from(e: PieceError) -> Self {
        Self::Piece(e)
    }
}

impl From<SceneError> for Reject {
    fn from(e: SceneError) -> Self {
        Self::Scene(e)
    }
}

impl From<SheetError> for Reject {
    fn from(e: SheetError) -> Self {
        Self::Sheet(e)
    }
}

impl From<TemplateError> for Reject {
    fn from(e: TemplateError) -> Self {
        Self::BadTemplate(e.to_string())
    }
}

impl From<DiceError> for Reject {
    fn from(e: DiceError) -> Self {
        Self::Dice(e.to_string())
    }
}

/// Permissão por papel, conferida antes de qualquer efeito.
pub fn authorize(who: PersonId, action: &Action) -> Result<(), Reject> {
    let gm_only = match action {
        Action::Say { .. } => false,
        Action::Roll { secret, .. }
        | Action::RollSheet { secret, .. }
        | Action::RollTable { secret, .. } => *secret,
        // De quem é a ficha, a mesa confere: aqui só se vê o papel.
        Action::NewSheet { .. }
        | Action::BringSheet { .. }
        | Action::EditSheet { .. }
        | Action::Propose { .. }
        | Action::MoveToken { .. }
        | Action::AddMark { hidden: false, .. }
        | Action::RemoveMark(_)
        | Action::Ping(_)
        | Action::RollInitiative(_)
        | Action::EndTurn
        | Action::UseDoor(_)
        | Action::SaveMacro(_)
        | Action::DeleteMacro(_)
        | Action::RunMacro(_)
        | Action::DrawCards { .. }
        | Action::PlayCard { .. } => false,
        Action::AddMark { hidden: true, .. }
        | Action::Remove(_)
        | Action::Readmit(_)
        | Action::RenewInvite => true,
    };
    if gm_only && who != PersonId::Gm {
        Err(Reject::GmOnly)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: PersonId,
    pub name: String,
    pub online: bool,
    pub removed: bool,
}

/// Caracteres invisíveis ou que invertem a escrita servem para imitar outro nome.
pub(crate) fn is_deceptive(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// Nome limpo de pessoa ou sala, ou `None` se vazio ou longo demais.
pub fn clean_name(raw: &str, max_chars: usize) -> Option<String> {
    let visible: String = raw
        .chars()
        .filter(|c| c.is_whitespace() || !is_deceptive(*c))
        .collect();
    let name = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty() && name.chars().count() <= max_chars).then_some(name)
}

pub fn clean_text(raw: &str) -> Result<String, Reject> {
    let text: String = raw
        .trim()
        .chars()
        .filter(|c| *c == '\n' || !is_deceptive(*c))
        .collect();
    if text.trim().is_empty() {
        Err(Reject::EmptyText)
    } else if text.chars().count() > MAX_TEXT_CHARS {
        Err(Reject::TextTooLong)
    } else {
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANA: PersonId = PersonId::Player(PlayerId([1; 32]));
    const BIA: PersonId = PersonId::Player(PlayerId([2; 32]));
    const CAIO: PersonId = PersonId::Player(PlayerId([3; 32]));

    fn entry(from: PersonId, audience: Audience) -> ChatEntry {
        ChatEntry {
            at: 0,
            from,
            from_name: "x".into(),
            audience,
            body: Body::Text("oi".into()),
        }
    }

    #[test]
    fn visibility_rules() {
        let whisper = |to| Audience::Whisper {
            to,
            to_name: "y".into(),
        };
        let who_sees = |e: ChatEntry| [PersonId::Gm, ANA, BIA, CAIO].map(|p| e.visible_to(p));
        assert_eq!(who_sees(entry(ANA, Audience::Everyone)), [true; 4]);
        assert_eq!(
            who_sees(entry(PersonId::Gm, Audience::GmOnly)),
            [true, false, false, false]
        );
        assert_eq!(
            who_sees(entry(ANA, whisper(BIA))),
            [true, true, true, false]
        );
        assert_eq!(
            who_sees(entry(PersonId::Gm, whisper(BIA))),
            [true, false, true, false]
        );
        assert_eq!(
            who_sees(entry(ANA, whisper(PersonId::Gm))),
            [true, true, false, false]
        );
    }

    #[test]
    fn players_cannot_use_gm_actions() {
        let id = PlayerId([2; 32]);
        let secret = Action::Roll {
            expr: "1d20".into(),
            secret: true,
        };
        for action in [
            secret,
            Action::Remove(id),
            Action::Readmit(id),
            Action::RenewInvite,
        ] {
            assert_eq!(authorize(ANA, &action), Err(Reject::GmOnly));
            assert_eq!(authorize(PersonId::Gm, &action), Ok(()));
        }
        let open = Action::Roll {
            expr: "1d20".into(),
            secret: false,
        };
        assert_eq!(authorize(ANA, &open), Ok(()));
    }

    #[test]
    fn names_and_text_are_cleaned() {
        assert_eq!(
            clean_name("  Zé   da\tRua ", 32).as_deref(),
            Some("Zé da Rua")
        );
        assert_eq!(
            clean_name("Mes\u{200B}tre\u{202E}", 32).as_deref(),
            Some("Mestre")
        );
        assert_eq!(clean_name("\u{200B} \n", 32), None);
        assert_eq!(clean_name(&"a".repeat(33), 32), None);
        assert_eq!(clean_text(" oi\nvocê\u{7} ").unwrap(), "oi\nvocê");
        assert_eq!(clean_text(" \n "), Err(Reject::EmptyText));
        assert_eq!(clean_text(&"é".repeat(2001)), Err(Reject::TextTooLong));
        assert!(clean_text(&"é".repeat(2000)).is_ok());
    }
}
