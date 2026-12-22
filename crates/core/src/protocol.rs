//! Mensagens de rede. Cada lado abre com uma saudação fixa (marca e versão), que
//! continua legível mesmo entre versões incompatíveis. Depois vêm quadros com
//! tamanho (u32, little-endian) e conteúdo em postcard.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{
    docs::{DocId, DocView, ImageId},
    invite::Token,
    model::{Action, ChatEntry, Person, PlayerId, Reject},
    pieces::{DeckView, Desk},
    scene::{BoardUpdate, Pt},
    sheet::{Sheet, SheetId, TemplateRef},
    sound::{Music, SoundId},
    store::Decision,
};

pub const ALPN: &[u8] = b"moonlight-rpg";
pub const VERSION: u16 = 4;
/// Antes de se apresentar, ninguém manda nada maior que isto.
pub const MAX_HELLO: usize = 1024;
/// Cabe uma ficha inteira com o modelo dela.
pub const MAX_FROM_PLAYER: usize = 512 * 1024;
/// Cabe o maior documento.
pub const MAX_FROM_HOST: usize = 512 * 1024;
/// Imagens vão em pedaços, para a conversa passar entre eles.
pub const IMAGE_PART: usize = 32 * 1024;
const MAGIC: [u8; 4] = *b"MLRP";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerMsg {
    Hello {
        token: Token,
        name: String,
        /// Quantas mensagens visíveis o jogador já tem, para continuar dali.
        have: u64,
    },
    Act {
        id: u32,
        action: Action,
    },
    /// Pede uma imagem citada em um documento liberado.
    GetImage(ImageId),
    /// Pede um som que toca agora ou em seguida.
    GetSound(SoundId),
    /// Para acertar o relógio com o do mestre. O número volta igual.
    Clock(u32),
}

/// Modelo que o mestre oferece para fichas novas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub reference: TemplateRef,
    pub name: String,
}

/// Tudo a que o jogador tem acesso ao entrar. O que não está aqui, ele descarta.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf {
    pub docs: Vec<DocId>,
    pub sheets: Vec<SheetId>,
    pub decided: Vec<Decision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostMsg {
    Welcome {
        room: String,
        you: PlayerId,
        /// Posição da primeira mensagem que vem a seguir, contando só as visíveis
        /// a este jogador. Assim a contagem não denuncia mensagens secretas.
        start: u64,
        history: u32,
    },
    Refused(Refusal),
    Entry(ChatEntry),
    People(Vec<Person>),
    Done {
        id: u32,
    },
    Rejected {
        id: u32,
        reason: Reject,
    },
    Shelf(Shelf),
    Templates(Vec<TemplateInfo>),
    /// Conteúdo de um modelo, sempre antes da primeira ficha que o usa.
    Template(String),
    Sheet(Sheet),
    SheetGone(SheetId),
    Decided(Decision),
    /// Documento liberado, novo ou mudado.
    Doc(DocView),
    DocGone(DocId),
    /// O mestre pediu para mostrar este documento agora.
    ShowDoc(DocId),
    /// Pedaços em ordem; `total` é o tamanho da imagem inteira.
    ImagePart {
        id: ImageId,
        total: u32,
        bytes: Vec<u8>,
    },
    ImageMissing(ImageId),
    /// O que mudou na cena ativa, já filtrado para este jogador.
    Board(BoardUpdate),
    /// Um pedaço do mapa em JPEG, com o que a névoa cobre apagado.
    Tile {
        map: ImageId,
        index: u32,
        bytes: Vec<u8>,
    },
    Ping {
        at: Pt,
        name: String,
    },
    Desk(Desk),
    Deck(DeckView),
    /// O que toca agora; `None` para o silêncio.
    Music(Option<Music>),
    /// Efeito que começou em `at`, no relógio do mestre.
    Effect {
        id: SoundId,
        at: i64,
    },
    SoundPart {
        id: SoundId,
        total: u32,
        bytes: Vec<u8>,
    },
    SoundMissing(SoundId),
    Clock {
        echo: u32,
        now: i64,
    },
    /// O mestre removeu o jogador.
    Removed,
    /// A mesma pessoa entrou por outra janela.
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum Refusal {
    #[error("Este convite não vale mais. Peça um novo ao mestre.")]
    BadInvite,
    #[error("O mestre removeu você desta sala.")]
    Removed,
    #[error("Escolha um nome de 1 a 32 caracteres.")]
    BadName,
    #[error("Já há alguém com esse nome na sala. Escolha outro.")]
    NameTaken,
    #[error("A sala está cheia.")]
    Full,
    #[error("O mestre não conseguiu abrir o arquivo da sala.")]
    Storage,
}

#[derive(Debug, Error)]
pub enum WireError {
    #[error("a conexão caiu")]
    Io(#[from] std::io::Error),
    #[error("mensagem de {0} bytes passa do limite")]
    TooBig(usize),
    #[error("mensagem inválida")]
    Malformed,
    #[error("o outro lado não é o MoonLight-RPG")]
    NotMoonlight,
    #[error("versão {theirs} do protocolo")]
    Version { theirs: u16 },
}

pub async fn write_greeting(w: &mut (impl AsyncWrite + Unpin)) -> Result<(), WireError> {
    let mut bytes = [0; 6];
    bytes[..4].copy_from_slice(&MAGIC);
    bytes[4..].copy_from_slice(&VERSION.to_le_bytes());
    Ok(w.write_all(&bytes).await?)
}

pub async fn read_greeting(r: &mut (impl AsyncRead + Unpin)) -> Result<(), WireError> {
    let mut bytes = [0; 6];
    r.read_exact(&mut bytes).await?;
    if bytes[..4] != MAGIC {
        return Err(WireError::NotMoonlight);
    }
    match u16::from_le_bytes([bytes[4], bytes[5]]) {
        VERSION => Ok(()),
        theirs => Err(WireError::Version { theirs }),
    }
}

pub fn encode(msg: &impl Serialize, max: usize) -> Result<Vec<u8>, WireError> {
    let mut frame = postcard::to_extend(msg, vec![0; 4]).map_err(|_| WireError::Malformed)?;
    let len = frame.len() - 4;
    if len > max {
        return Err(WireError::TooBig(len));
    }
    frame[..4].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(frame)
}

pub async fn write_msg(
    w: &mut (impl AsyncWrite + Unpin),
    msg: &impl Serialize,
    max: usize,
) -> Result<(), WireError> {
    Ok(w.write_all(&encode(msg, max)?).await?)
}

/// Lê um quadro. O tamanho é conferido antes de reservar memória.
///
/// Não pode ser cancelada no meio: use em uma tarefa só de leitura.
pub async fn read_msg<T: DeserializeOwned>(
    r: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<T, WireError> {
    let mut len = [0; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(WireError::TooBig(len));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    match postcard::take_from_bytes(&body) {
        Ok((msg, [])) => Ok(msg),
        _ => Err(WireError::Malformed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dice::{Die, Mode, Roll, RolledTerm},
        model::{Audience, Body, MAX_TEXT_CHARS, PersonId},
    };

    fn entry(body: Body) -> HostMsg {
        HostMsg::Entry(ChatEntry {
            at: i64::MAX,
            from: PersonId::Player(PlayerId([255; 32])),
            from_name: "😀".repeat(32),
            audience: Audience::Whisper {
                to: PersonId::Player(PlayerId([255; 32])),
                to_name: "😀".repeat(32),
            },
            body,
        })
    }

    #[tokio::test]
    async fn the_largest_legal_messages_fit() {
        let text = "😀".repeat(MAX_TEXT_CHARS);
        let say = PlayerMsg::Act {
            id: u32::MAX,
            action: Action::Say {
                text: text.clone(),
                to: Some(PersonId::Gm),
            },
        };
        let frame = encode(&say, MAX_FROM_PLAYER).unwrap();
        let back: PlayerMsg = read_msg(&mut &frame[..], MAX_FROM_PLAYER).await.unwrap();
        assert_eq!(back, say);

        let roll = Roll {
            expr: "9".repeat(200),
            mode: Mode::Normal,
            terms: vec![RolledTerm::Dice {
                negative: false,
                sides: 1000,
                dice: vec![
                    Die {
                        value: 1000,
                        kept: true
                    };
                    100
                ],
            }],
            total: i64::MAX,
            label: None,
        };
        for msg in [entry(Body::Text(text)), entry(Body::Roll(roll))] {
            let frame = encode(&msg, MAX_FROM_HOST).unwrap();
            let back: HostMsg = read_msg(&mut &frame[..], MAX_FROM_HOST).await.unwrap();
            assert_eq!(back, msg);
        }
    }

    #[tokio::test]
    async fn refuses_oversized_and_malformed_frames() {
        let huge = u32::MAX.to_le_bytes();
        assert!(matches!(
            read_msg::<PlayerMsg>(&mut &huge[..], MAX_FROM_PLAYER).await,
            Err(WireError::TooBig(_))
        ));
        let long = PlayerMsg::Hello {
            token: [0; 16],
            name: "a".repeat(MAX_FROM_PLAYER),
            have: 0,
        };
        assert!(matches!(
            encode(&long, MAX_FROM_PLAYER),
            Err(WireError::TooBig(_))
        ));

        let garbage = [3, 0, 0, 0, 250, 1, 2];
        assert!(matches!(
            read_msg::<PlayerMsg>(&mut &garbage[..], MAX_FROM_PLAYER).await,
            Err(WireError::Malformed)
        ));
        // Sobra depois da mensagem também é recusada.
        let mut extra = encode(&HostMsg::Removed, MAX_FROM_HOST).unwrap();
        extra[0] += 1;
        extra.push(0);
        assert!(matches!(
            read_msg::<HostMsg>(&mut &extra[..], MAX_FROM_HOST).await,
            Err(WireError::Malformed)
        ));
    }

    #[tokio::test]
    async fn greeting_checks_the_version() {
        let mut ours = Vec::new();
        write_greeting(&mut ours).await.unwrap();
        assert!(read_greeting(&mut &ours[..]).await.is_ok());
        ours[4] = 9;
        assert!(matches!(
            read_greeting(&mut &ours[..]).await,
            Err(WireError::Version { theirs: 9 })
        ));
        assert!(matches!(
            read_greeting(&mut &b"HTTP/1.1"[..]).await,
            Err(WireError::NotMoonlight)
        ));
    }
}
