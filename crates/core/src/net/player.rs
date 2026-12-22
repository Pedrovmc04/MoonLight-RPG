use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use iroh::{
    Endpoint,
    endpoint::{Connection, VarInt},
};
use tokio::{
    runtime::Handle,
    sync::mpsc as channel,
    task::JoinHandle,
    time::{interval, sleep, timeout},
};

use super::{HANDSHAKE_TIMEOUT, NetMode, Streams, bind, finish};
use crate::{
    docs::{Access, Doc, DocView, ImageId, MAX_IMAGE_BYTES},
    invite::Invite,
    model::{Action, PersonId, PlayerId},
    protocol::{
        ALPN, HostMsg, MAX_FROM_HOST, MAX_FROM_PLAYER, PlayerMsg, VERSION, WireError,
        read_greeting, read_msg, write_greeting, write_msg,
    },
    sheet::{Sheet, template::Template},
    sound::{MAX_SOUND_BYTES, SoundId},
    store::{RoomSheet, now_ms},
    table::{Event, Events, HISTORY, Status},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// De quanto em quanto tempo acerta o relógio.
const CLOCK_EVERY: Duration = Duration::from_secs(10);
const BACKOFF_SECONDS: [u64; 5] = [1, 2, 4, 8, 15];

enum Request {
    Act(Action),
    Image(ImageId),
    Sound(SoundId),
}

/// Conexão do jogador com a sala. Reconecta sozinha até ser descartada.
pub struct PlayerSession {
    actions: Option<channel::UnboundedSender<Request>>,
    task: Option<JoinHandle<()>>,
    rt: Handle,
}

impl PlayerSession {
    /// `key` identifica o jogador e precisa ser a mesma nas próximas vezes.
    pub fn join(
        invite: Invite,
        name: String,
        key: [u8; 32],
        mode: NetMode,
        rt: Handle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> (Self, mpsc::Receiver<Event>) {
        let (events, rx) = Events::new(wake);
        let (tx, actions) = channel::unbounded_channel();
        events.send(Event::Status(Status::Connecting));
        let task = rt.spawn(async move {
            match bind(mode, key, Vec::new()).await {
                Ok(endpoint) => {
                    let link = Link {
                        endpoint,
                        invite,
                        name,
                        events,
                        actions,
                        have: 0,
                    };
                    link.run().await;
                }
                Err(e) => events.send(Event::Status(Status::Ended(format!(
                    "Não foi possível usar a rede: {e}"
                )))),
            }
        });
        let session = Self {
            actions: Some(tx),
            task: Some(task),
            rt,
        };
        (session, rx)
    }

    pub fn act(&self, action: Action) {
        if let Some(actions) = &self.actions {
            let _ = actions.send(Request::Act(action));
        }
    }

    /// Pede uma imagem. A resposta é sempre um [`Event::Image`].
    pub fn want_image(&self, id: ImageId) {
        if let Some(actions) = &self.actions {
            let _ = actions.send(Request::Image(id));
        }
    }

    /// Pede um som. A resposta é sempre um [`Event::Sound`].
    pub fn want_sound(&self, id: SoundId) {
        if let Some(actions) = &self.actions {
            let _ = actions.send(Request::Sound(id));
        }
    }

    /// Sai da sala avisando o mestre.
    pub fn leave(&mut self) -> Option<JoinHandle<()>> {
        self.actions = None;
        self.task.take()
    }
}

impl Drop for PlayerSession {
    fn drop(&mut self) {
        if let Some(task) = self.leave()
            && Handle::try_current().is_err()
        {
            let _ = self
                .rt
                .block_on(async { timeout(Duration::from_secs(3), task).await });
        }
    }
}

enum Exit {
    /// O jogador saiu.
    Left,
    /// Não adianta tentar de novo.
    Fatal(String),
    Lost {
        was_connected: bool,
    },
}

struct Link {
    endpoint: Endpoint,
    invite: Invite,
    name: String,
    events: Events,
    actions: channel::UnboundedReceiver<Request>,
    /// Mensagens visíveis já recebidas.
    have: u64,
}

impl Link {
    async fn run(mut self) {
        let mut attempt = 0u32;
        loop {
            match self.attempt().await {
                Exit::Left => break,
                Exit::Fatal(reason) => {
                    self.events.send(Event::Status(Status::Ended(reason)));
                    break;
                }
                Exit::Lost { was_connected } => {
                    attempt = if was_connected { 1 } else { attempt + 1 };
                    self.events
                        .send(Event::Status(Status::Reconnecting { attempt }));
                    let step = (attempt as usize - 1).min(BACKOFF_SECONDS.len() - 1);
                    let wait = sleep(Duration::from_secs(BACKOFF_SECONDS[step]));
                    if while_offline(&mut self.actions, &self.events, wait)
                        .await
                        .is_none()
                    {
                        break;
                    }
                }
            }
        }
        self.endpoint.close().await;
    }

    async fn attempt(&mut self) -> Exit {
        let hello = PlayerMsg::Hello {
            token: self.invite.token,
            name: self.name.clone(),
            have: self.have,
        };
        let dial = open(&self.endpoint, &self.invite, hello);
        match while_offline(&mut self.actions, &self.events, dial).await {
            None => Exit::Left,
            Some(Err(WireError::Version { theirs })) => Exit::Fatal(if theirs > VERSION {
                "O mestre usa uma versão mais nova do MoonLight-RPG. \
                 Peça a ele o aplicativo atual e abra por ele."
                    .into()
            } else {
                "O mestre usa uma versão mais antiga do MoonLight-RPG. \
                 Os dois precisam da mesma: envie a ele o aplicativo que você usa."
                    .into()
            }),
            Some(Err(WireError::NotMoonlight)) => {
                Exit::Fatal("Este convite não leva a uma sala do MoonLight-RPG.".into())
            }
            Some(Err(_)) => Exit::Lost {
                was_connected: false,
            },
            Some(Ok((conn, streams, first))) => {
                let exit = self.connected(streams, first).await;
                conn.close(VarInt::from_u32(0), b"");
                exit
            }
        }
    }

    async fn connected(&mut self, (mut send, mut recv): Streams, first: HostMsg) -> Exit {
        let me;
        let mut history = match first {
            HostMsg::Refused(refusal) => return Exit::Fatal(refusal.to_string()),
            HostMsg::Welcome {
                room,
                you,
                start,
                history,
            } if u64::from(history) <= HISTORY => {
                me = you;
                self.events.send(Event::Room {
                    name: room,
                    you: PersonId::Player(you),
                });
                let mut entries = Vec::new();
                for _ in 0..history {
                    match timeout(HANDSHAKE_TIMEOUT, read_msg(&mut recv, MAX_FROM_HOST)).await {
                        Ok(Ok(HostMsg::Entry(entry))) => entries.push(entry),
                        _ => {
                            return Exit::Lost {
                                was_connected: false,
                            };
                        }
                    }
                }
                Some((start, entries))
            }
            _ => {
                return Exit::Lost {
                    was_connected: false,
                };
            }
        };
        if let Some((start, entries)) = history.take() {
            let reset = start != self.have || self.have == 0;
            self.have = start + entries.len() as u64;
            self.events.send(Event::History {
                reset,
                start,
                entries,
            });
        }
        self.events.send(Event::Status(Status::Connected));

        // A leitura tem tarefa própria porque um quadro não pode ser lido pela metade.
        let (tx, mut inbox) = channel::channel(64);
        let reader = tokio::spawn(async move {
            while let Ok(msg) = read_msg::<HostMsg>(&mut recv, MAX_FROM_HOST).await {
                if tx.send(msg).await.is_err() {
                    break;
                }
            }
        });

        let mut waiting = BTreeMap::new();
        let mut next_id = 0u32;
        let mut images: HashMap<ImageId, Vec<u8>> = HashMap::new();
        let mut sounds: HashMap<SoundId, Vec<u8>> = HashMap::new();
        let mut clock = Clock::default();
        let mut beat = interval(CLOCK_EVERY);
        let exit = loop {
            tokio::select! {
                _ = beat.tick() => {
                    let ask = PlayerMsg::Clock(clock.ask());
                    if write_msg(&mut send, &ask, MAX_FROM_PLAYER).await.is_err() {
                        break Exit::Lost { was_connected: true };
                    }
                }
                msg = inbox.recv() => match msg {
                    Some(HostMsg::Entry(entry)) => {
                        self.have += 1;
                        self.events.send(Event::Entry(entry));
                    }
                    Some(HostMsg::People(people)) => self.events.send(Event::People(people)),
                    Some(HostMsg::Done { id }) => {
                        waiting.remove(&id);
                    }
                    Some(HostMsg::Rejected { id, reason }) => {
                        waiting.remove(&id);
                        self.events.send(Event::Notice(reason.to_string()));
                    }
                    Some(HostMsg::ImagePart { id, total, bytes }) => {
                        // Só o que foi pedido, e nunca além do limite.
                        let Some(have) = images.get_mut(&id) else { continue };
                        have.extend(bytes);
                        let total = total as usize;
                        let done = have.len() == total;
                        if done || have.len() > total || total > MAX_IMAGE_BYTES {
                            let bytes = images.remove(&id).filter(|_| done);
                            let bytes = bytes.map(Into::into);
                            self.events.send(Event::Image { id, bytes });
                        }
                    }
                    Some(HostMsg::ImageMissing(id)) => {
                        if images.remove(&id).is_some() {
                            self.events.send(Event::Image { id, bytes: None });
                        }
                    }
                    Some(HostMsg::SoundPart { id, total, bytes }) => {
                        let Some(have) = sounds.get_mut(&id) else { continue };
                        have.extend(bytes);
                        let total = total as usize;
                        let done = have.len() == total;
                        if done || have.len() > total || total > MAX_SOUND_BYTES {
                            let bytes = sounds.remove(&id).filter(|_| done);
                            let bytes = bytes.map(Into::into);
                            self.events.send(Event::Sound { id, bytes });
                        }
                    }
                    Some(HostMsg::SoundMissing(id)) => {
                        if sounds.remove(&id).is_some() {
                            self.events.send(Event::Sound { id, bytes: None });
                        }
                    }
                    Some(HostMsg::Clock { echo, now }) => {
                        if let Some(offset) = clock.answer(echo, now) {
                            self.events.send(Event::Clock(offset));
                        }
                    }
                    Some(HostMsg::Desk(desk)) => self.events.send(Event::Desk(desk)),
                    Some(HostMsg::Deck(view)) => self.events.send(Event::Deck(view)),
                    Some(HostMsg::Music(music)) => self.events.send(Event::Music(music)),
                    Some(HostMsg::Effect { id, at }) => self.events.send(Event::Effect { id, at }),
                    Some(HostMsg::Board(update)) => self.events.send(Event::Board(update)),
                    Some(HostMsg::Tile { map, index, bytes }) => {
                        self.events.send(Event::Tile {
                            map,
                            index,
                            bytes: bytes.into(),
                        });
                    }
                    Some(HostMsg::Ping { at, name }) => self.events.send(Event::Ping { at, name }),
                    Some(HostMsg::Shelf(shelf)) => self.events.send(Event::Shelf(shelf)),
                    Some(HostMsg::Templates(list)) => self.events.send(Event::Templates(list)),
                    Some(HostMsg::Template(source)) => match Template::parse(&source) {
                        Ok(template) => {
                            self.events.send(Event::Template(Arc::new(template)));
                        }
                        Err(e) => self.events.send(Event::Notice(e.to_string())),
                    },
                    Some(HostMsg::Sheet(sheet)) => self.events.send(own_sheet(sheet, me)),
                    Some(HostMsg::SheetGone(id)) => self.events.send(Event::SheetGone(id)),
                    Some(HostMsg::Decided(decision)) => {
                        self.events.send(Event::Decided(decision));
                    }
                    Some(HostMsg::Doc(view)) => self.events.send(shown_doc(view)),
                    Some(HostMsg::DocGone(id)) => self.events.send(Event::DocGone(id)),
                    Some(HostMsg::ShowDoc(id)) => self.events.send(Event::ShowDoc(id)),
                    Some(HostMsg::Removed) => {
                        break Exit::Fatal("O mestre removeu você desta sala.".into());
                    }
                    Some(HostMsg::Replaced) => {
                        break Exit::Fatal("Você entrou nesta sala por outra janela.".into());
                    }
                    Some(HostMsg::Welcome { .. } | HostMsg::Refused(_)) | None => {
                        break Exit::Lost { was_connected: true };
                    }
                },
                action = self.actions.recv() => {
                    let action = match action {
                        None => break Exit::Left,
                        Some(Request::Act(action)) => action,
                        Some(Request::Image(id)) => {
                            images.insert(id, Vec::new());
                            let ask = PlayerMsg::GetImage(id);
                            if write_msg(&mut send, &ask, MAX_FROM_PLAYER).await.is_err() {
                                break Exit::Lost { was_connected: true };
                            }
                            continue;
                        }
                        Some(Request::Sound(id)) => {
                            sounds.insert(id, Vec::new());
                            let ask = PlayerMsg::GetSound(id);
                            if write_msg(&mut send, &ask, MAX_FROM_PLAYER).await.is_err() {
                                break Exit::Lost { was_connected: true };
                            }
                            continue;
                        }
                    };
                    next_id = next_id.wrapping_add(1);
                    let label = describe(&action);
                    let msg = PlayerMsg::Act { id: next_id, action };
                    waiting.insert(next_id, label);
                    match write_msg(&mut send, &msg, MAX_FROM_PLAYER).await {
                        Ok(()) => {}
                        Err(WireError::TooBig(_)) => {
                            waiting.remove(&next_id);
                            self.events.send(Event::Notice("A mensagem é grande demais.".into()));
                        }
                        Err(_) => break Exit::Lost { was_connected: true },
                    }
                }
            }
        };
        if matches!(exit, Exit::Left) {
            finish(&mut send).await;
        } else {
            for label in waiting.into_values() {
                self.events.send(Event::Notice(format!(
                    "A conexão caiu antes da confirmação. Confira se chegou: {label}"
                )));
            }
        }
        for id in images.into_keys() {
            self.events.send(Event::Image { id, bytes: None });
        }
        for id in sounds.into_keys() {
            self.events.send(Event::Sound { id, bytes: None });
        }
        reader.abort();
        exit
    }
}

/// Diferença para o relógio do mestre. Vale a resposta mais rápida das últimas.
#[derive(Default)]
struct Clock {
    count: u32,
    asked: Option<(u32, Instant)>,
    /// Ida e volta e diferença, em milissegundos.
    samples: VecDeque<(i64, i64)>,
}

impl Clock {
    fn ask(&mut self) -> u32 {
        self.count = self.count.wrapping_add(1);
        self.asked = Some((self.count, Instant::now()));
        self.count
    }

    fn answer(&mut self, echo: u32, theirs: i64) -> Option<i64> {
        let (_, at) = self.asked.take_if(|(n, _)| *n == echo)?;
        let trip = at.elapsed().as_millis() as i64;
        self.samples.push_back((trip, theirs + trip / 2 - now_ms()));
        if self.samples.len() > 6 {
            self.samples.pop_front();
        }
        self.samples.iter().min().map(|(_, offset)| *offset)
    }
}

fn own_sheet(sheet: Sheet, me: PlayerId) -> Event {
    Event::Sheet(RoomSheet {
        sheet,
        owner: Some(me),
        decided: None,
    })
}

/// O jogador não sabe a pasta nem quem mais vê o documento.
fn shown_doc(view: DocView) -> Event {
    Event::Doc(Doc {
        id: view.id,
        title: view.title,
        folder: String::new(),
        body: view.body,
        access: Access::Everyone,
        updated: 0,
    })
}

/// Espera `work` sem deixar ações na fila: elas não podem sair depois, fora de hora.
/// Devolve `None` quando o jogador sai.
async fn while_offline<T>(
    actions: &mut channel::UnboundedReceiver<Request>,
    events: &Events,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Some(done),
            action = actions.recv() => {
                let action = match action? {
                    Request::Act(action) => action,
                    Request::Image(id) => {
                        events.send(Event::Image { id, bytes: None });
                        continue;
                    }
                    Request::Sound(id) => {
                        events.send(Event::Sound { id, bytes: None });
                        continue;
                    }
                };
                events.send(Event::Notice(format!("Sem conexão. Não foi enviado: {}", describe(&action))));
            }
        }
    }
}

fn describe(action: &Action) -> String {
    let text = match action {
        Action::Say { text, .. } => text,
        Action::Roll { expr, .. } => expr,
        Action::RollSheet { .. } => return "rolagem da ficha".into(),
        Action::EditSheet { .. } => return "mudança na ficha".into(),
        Action::NewSheet { .. } | Action::BringSheet { .. } => return "ficha nova".into(),
        Action::Propose { .. } => return "mudanças feitas fora da sala".into(),
        Action::MoveToken { .. } => return "movimento do token".into(),
        Action::AddMark { .. } => return "desenho no mapa".into(),
        Action::RollInitiative(_) => return "iniciativa".into(),
        Action::EndTurn => return "fim do turno".into(),
        Action::UseDoor(_) => return "porta".into(),
        Action::RollTable { .. } => return "sorteio da tabela".into(),
        Action::SaveMacro(_) | Action::DeleteMacro(_) | Action::RunMacro(_) => {
            return "macro".into();
        }
        Action::DrawCards { .. } | Action::PlayCard { .. } => return "cartas".into(),
        _ => return "ação".into(),
    };
    let mut short: String = text.chars().take(80).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

async fn open(
    endpoint: &Endpoint,
    invite: &Invite,
    hello: PlayerMsg,
) -> Result<(Connection, Streams, HostMsg), WireError> {
    let late = |_| std::io::Error::from(std::io::ErrorKind::TimedOut);
    let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(invite.host.clone(), ALPN))
        .await
        .map_err(late)?
        .map_err(std::io::Error::other)?;
    let greet = async {
        let (mut send, mut recv) = conn.open_bi().await.map_err(std::io::Error::from)?;
        write_greeting(&mut send).await?;
        write_msg(&mut send, &hello, MAX_FROM_PLAYER).await?;
        read_greeting(&mut recv).await?;
        let first = read_msg(&mut recv, MAX_FROM_HOST).await?;
        Ok::<_, WireError>(((send, recv), first))
    };
    let (streams, first) = timeout(HANDSHAKE_TIMEOUT, greet).await.map_err(late)??;
    Ok((conn, streams, first))
}
