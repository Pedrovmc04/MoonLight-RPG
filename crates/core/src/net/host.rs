use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

use iroh::{
    Endpoint,
    endpoint::{Connection, Incoming, VarInt},
};
use tokio::{
    runtime::Handle,
    sync::{Notify, Semaphore, oneshot},
    task::{JoinHandle, JoinSet},
    time::{MissedTickBehavior, interval, timeout},
};

use super::{HANDSHAKE_TIMEOUT, NetMode, Streams, bind, finish};
use crate::{
    docs::{ImageId, MAX_IMAGE_BYTES},
    invite::Invite,
    model::{Action, ChatEntry, PersonId, PlayerId, Reject},
    protocol::{
        ALPN, HostMsg, IMAGE_PART, MAX_FROM_HOST, MAX_FROM_PLAYER, MAX_HELLO, PlayerMsg, Refusal,
        VERSION, WireError, read_greeting, read_msg, write_greeting, write_msg,
    },
    sheet::catalog::Catalog,
    sound::SoundId,
    store::{Store, StoreError, now_ms},
    table::{Admission, Event, Events, Status, Table},
};

const MAX_CONNECTIONS: usize = 64;
/// Pedidos de imagem esperando, por jogador.
const MAX_IMAGE_QUEUE: usize = 256;
const MAX_SOUND_QUEUE: usize = 32;
/// Intervalo entre avisos de versão diferente, para ninguém encher a tela do mestre.
const VERSION_NOTICE: Duration = Duration::from_secs(30);

type SharedTable = Arc<Mutex<Table>>;

fn lock(table: &SharedTable) -> MutexGuard<'_, Table> {
    table.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Online {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Sala aberta no computador do mestre. Funciona sem rede; hospedar é opcional.
pub struct HostSession {
    table: SharedTable,
    events: Events,
    rt: Handle,
    refresh_invite: Arc<Notify>,
    online: Option<Online>,
    /// Troca as músicas na hora, mesmo com a janela minimizada.
    metronome: JoinHandle<()>,
}

impl HostSession {
    pub fn create(
        dir: &Path,
        name: &str,
        catalog: Arc<Catalog>,
        rt: Handle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(Self, mpsc::Receiver<Event>), StoreError> {
        Self::start(Store::create(dir, name)?, catalog, rt, wake)
    }

    pub fn open(
        path: &Path,
        catalog: Arc<Catalog>,
        rt: Handle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(Self, mpsc::Receiver<Event>), StoreError> {
        Self::start(Store::open(path)?, catalog, rt, wake)
    }

    fn start(
        store: Store,
        catalog: Arc<Catalog>,
        rt: Handle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(Self, mpsc::Receiver<Event>), StoreError> {
        let (events, rx) = Events::new(wake);
        let table = Table::new(store, events.clone(), catalog)?;
        events.send(Event::Status(Status::Local));
        let table = Arc::new(Mutex::new(table));
        let weak = Arc::downgrade(&table);
        let metronome = rt.spawn(async move {
            let mut tick = interval(Duration::from_millis(200));
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(table) = weak.upgrade() else { break };
                lock(&table).tick(now_ms());
            }
        });
        let session = Self {
            table,
            metronome,
            events,
            rt,
            refresh_invite: Arc::default(),
            online: None,
        };
        Ok((session, rx))
    }

    pub fn act(&self, action: Action) -> Result<(), Reject> {
        let renewed = action == Action::RenewInvite;
        lock(&self.table).act(PersonId::Gm, action)?;
        if renewed {
            self.refresh_invite.notify_one();
        }
        Ok(())
    }

    /// Ações que só existem no computador do mestre: documentos, propostas e cópias.
    pub fn table<R>(&self, work: impl FnOnce(&mut Table) -> R) -> R {
        work(&mut lock(&self.table))
    }

    /// Salva uma cópia da sala, para chamar em outra linha de execução.
    pub fn exporter(&self) -> impl FnOnce(&Path) -> Result<(), StoreError> + Send + 'static {
        let table = self.table.clone();
        move |target| lock(&table).export(target)
    }

    pub fn older(&self, before: u64) -> Result<(u64, Vec<ChatEntry>), StoreError> {
        lock(&self.table).older(before)
    }

    pub fn go_online(&mut self, mode: NetMode) -> Result<(), StoreError> {
        if self.online.as_ref().is_some_and(|o| !o.task.is_finished()) {
            return Ok(());
        }
        let key = lock(&self.table).key()?;
        let (stop, stopped) = oneshot::channel();
        self.events.send(Event::Status(Status::Starting));
        let (table, events) = (self.table.clone(), self.events.clone());
        let refresh = self.refresh_invite.clone();
        let task = self.rt.spawn(async move {
            serve(mode, key, &table, &events, &refresh, stopped).await;
            lock(&table).clear_seats();
            events.send(Event::Status(Status::Local));
        });
        self.online = Some(Online { stop, task });
        Ok(())
    }

    /// Para de hospedar. A tarefa devolvida termina quando a rede foi fechada.
    pub fn go_offline(&mut self) -> Option<JoinHandle<()>> {
        let online = self.online.take()?;
        let _ = online.stop.send(());
        Some(online.task)
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        self.metronome.abort();
        // As tarefas de rede guardam a mesa; é preciso soltá-las para liberar o arquivo.
        if let Some(task) = self.go_offline()
            && Handle::try_current().is_err()
        {
            let _ = self
                .rt
                .block_on(async { timeout(Duration::from_secs(3), task).await });
        }
    }
}

async fn serve(
    mode: NetMode,
    key: [u8; 32],
    table: &SharedTable,
    events: &Events,
    refresh: &Notify,
    mut stopped: oneshot::Receiver<()>,
) {
    let endpoint = tokio::select! {
        _ = &mut stopped => return,
        bound = bind(mode, key, vec![ALPN.to_vec()]) => match bound {
            Ok(endpoint) => endpoint,
            Err(e) => {
                events.send(Event::Notice(format!("Não foi possível abrir a sala para a rede: {e}")));
                return;
            }
        },
    };
    let has_relay = !matches!(mode, NetMode::Loopback { .. });
    if has_relay {
        // O convite só serve pela internet depois que o servidor de apoio responde.
        tokio::select! {
            _ = &mut stopped => return endpoint.close().await,
            _ = timeout(Duration::from_secs(10), endpoint.online()) => {}
        }
    }

    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let warned = Arc::new(Mutex::new(None::<Instant>));
    let mut shown = None;
    let mut guests = JoinSet::new();
    let mut tick = interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            _ = tick.tick() => {}
            _ = refresh.notified() => {}
            Some(_) = guests.join_next() => continue,
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break };
                match slots.clone().try_acquire_owned() {
                    Ok(slot) => {
                        let (table, warned) = (table.clone(), warned.clone());
                        guests.spawn(async move {
                            let _slot = slot;
                            welcome(incoming, &table, &warned).await;
                        });
                    }
                    Err(_) => incoming.refuse(),
                }
                continue;
            }
        }
        let status = hosting_status(&endpoint, table);
        if shown.as_ref() != Some(&status) {
            events.send(Event::Status(status.clone()));
            shown = Some(status);
        }
    }
    lock(table).clear_seats();
    endpoint.close().await;
    // Cada conexão guarda a mesa; esperar por todas libera o arquivo da sala.
    let _ = timeout(Duration::from_secs(2), async {
        while guests.join_next().await.is_some() {}
    })
    .await;
}

fn hosting_status(endpoint: &Endpoint, table: &SharedTable) -> Status {
    let addr = endpoint.addr();
    let relay = addr.relay_urls().next().is_some();
    let invite = Invite::new(addr, lock(table).token()).encode();
    Status::Hosting { invite, relay }
}

fn warn_version(table: &SharedTable, warned: &Mutex<Option<Instant>>, theirs: u16) {
    let mut last = warned.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_none_or(|at| at.elapsed() > VERSION_NOTICE) {
        *last = Some(Instant::now());
        let which = if theirs < VERSION {
            "mais antiga"
        } else {
            "mais nova"
        };
        lock(table).notice(format!(
            "Alguém tentou entrar com uma versão {which} do MoonLight-RPG. \
             Todos precisam usar a mesma versão."
        ));
    }
}

async fn welcome(incoming: Incoming, table: &SharedTable, warned: &Mutex<Option<Instant>>) {
    let Ok(Ok(conn)) = timeout(HANDSHAKE_TIMEOUT, incoming).await else {
        return;
    };
    let id = PlayerId(*conn.remote_id().as_bytes());
    let shaken = timeout(HANDSHAKE_TIMEOUT, handshake(&conn, id, table)).await;
    if let Ok(Err(WireError::Version { theirs })) = shaken {
        warn_version(table, warned, theirs);
    } else if let Ok(Ok(((mut send, recv), admission))) = shaken {
        match admission {
            Ok(admission) => {
                let number = admission.conn;
                seated(&conn, (send, recv), id, admission, table).await;
                lock(table).leave(id, number);
            }
            Err(refusal) => {
                let _ = write_msg(&mut send, &HostMsg::Refused(refusal), MAX_FROM_HOST).await;
                finish(&mut send).await;
            }
        }
    }
    conn.close(VarInt::from_u32(0), b"");
}

async fn handshake(
    conn: &Connection,
    id: PlayerId,
    table: &SharedTable,
) -> Result<(Streams, Result<Admission, Refusal>), WireError> {
    let (mut send, mut recv) = conn.accept_bi().await.map_err(std::io::Error::from)?;
    write_greeting(&mut send).await?;
    if let Err(e) = read_greeting(&mut recv).await {
        // O outro lado precisa receber a nossa versão para explicar o problema.
        finish(&mut send).await;
        return Err(e);
    }
    let PlayerMsg::Hello { token, name, have } = read_msg(&mut recv, MAX_HELLO).await? else {
        return Err(WireError::Malformed);
    };
    let admission = lock(table).admit(id, token, &name, have);
    Ok(((send, recv), admission))
}

async fn seated(
    conn: &Connection,
    (mut send, mut recv): Streams,
    id: PlayerId,
    admission: Admission,
    table: &SharedTable,
) {
    let Admission {
        conn: number,
        welcome,
        history,
        shelf,
        mut outbox,
        tiles,
    } = admission;
    let (songs, mut sounds) = tokio::sync::mpsc::channel::<SoundId>(MAX_SOUND_QUEUE);
    let (wanted, mut images) = tokio::sync::mpsc::channel::<ImageId>(MAX_IMAGE_QUEUE);
    // Um pedaço por vez: enquanto ele não sai, o próximo nem é lido.
    let (parts, mut next_part) = tokio::sync::mpsc::channel::<HostMsg>(1);
    let (replies, mut to_send) = tokio::sync::mpsc::channel::<HostMsg>(32);

    let reader = async {
        let mut limiter = Limiter::new(Instant::now());
        while let Ok(msg) = read_msg::<PlayerMsg>(&mut recv, MAX_FROM_PLAYER).await {
            let (request, action) = match msg {
                PlayerMsg::Act { id, action } => (id, action),
                PlayerMsg::GetImage(image) => {
                    if wanted.try_send(image).is_err() {
                        break;
                    }
                    continue;
                }
                PlayerMsg::GetSound(sound) => {
                    if songs.try_send(sound).is_err() {
                        break;
                    }
                    continue;
                }
                PlayerMsg::Clock(echo) => {
                    let now = now_ms();
                    if replies.send(HostMsg::Clock { echo, now }).await.is_err() {
                        break;
                    }
                    continue;
                }
                PlayerMsg::Hello { .. } => break,
            };
            let result = if limiter.allow(Instant::now()) {
                lock(table).act_from(id, number, action)
            } else {
                Err(Reject::TooFast)
            };
            let reply = match result {
                Ok(()) => HostMsg::Done { id: request },
                Err(reason) => HostMsg::Rejected {
                    id: request,
                    reason,
                },
            };
            if replies.send(reply).await.is_err() {
                break;
            }
        }
    };
    let gallery = async {
        while let Some(image) = images.recv().await {
            if !send_image(image, id, number, table, &parts).await {
                break;
            }
        }
        // Sem mais pedidos, só a leitura e a escrita decidem quando acabar.
        std::future::pending::<()>().await;
    };
    let jukebox = async {
        while let Some(sound) = sounds.recv().await {
            if !send_sound(sound, id, number, table, &parts).await {
                break;
            }
        }
        std::future::pending::<()>().await;
    };
    // O mapa vai um pedaço por vez, sem travar a mesa enquanto comprime.
    let cartographer = async {
        loop {
            let job = lock(table).next_tile(id, number);
            let Some(mut job) = job else {
                tiles.notified().await;
                continue;
            };
            let Ok((job, bytes)) = tokio::task::spawn_blocking(move || {
                let bytes = job.cut();
                (job, bytes)
            })
            .await
            else {
                break;
            };
            let Ok(space) = parts.reserve().await else {
                break;
            };
            // A névoa pode ter mudado enquanto isso: aí o pedaço é refeito.
            if lock(table).take_tile(id, number, &job) {
                space.send(HostMsg::Tile {
                    map: job.map,
                    index: job.index,
                    bytes: bytes.to_vec(),
                });
            }
        }
    };
    let writer = async {
        write_msg(&mut send, &welcome, MAX_FROM_HOST).await?;
        for entry in history {
            write_msg(&mut send, &HostMsg::Entry(entry), MAX_FROM_HOST).await?;
        }
        for msg in shelf {
            write_msg(&mut send, &msg, MAX_FROM_HOST).await?;
        }
        loop {
            // A fila da mesa vem antes: a mensagem chega antes da confirmação dela.
            let msg = tokio::select! {
                biased;
                msg = outbox.recv() => msg,
                Some(msg) = to_send.recv() => Some(msg),
                Some(msg) = next_part.recv() => Some(msg),
            };
            let Some(msg) = msg else { break };
            write_msg(&mut send, &msg, MAX_FROM_HOST).await?;
        }
        finish(&mut send).await;
        Ok::<_, WireError>(())
    };
    tokio::select! {
        _ = reader => {}
        _ = gallery => {}
        _ = jukebox => {}
        _ = cartographer => {}
        _ = writer => {}
        _ = conn.closed() => {}
    }
}

/// Envia a imagem em pedaços, conferindo o acesso antes de cada um. Devolve `false`
/// quando a conexão acabou.
async fn send_image(
    image: ImageId,
    player: PlayerId,
    conn: u64,
    table: &SharedTable,
    parts: &tokio::sync::mpsc::Sender<HostMsg>,
) -> bool {
    let allowed = || lock(table).may_see_image(player, conn, image);
    let bytes = if allowed() {
        lock(table).image(image).ok().flatten().unwrap_or_default()
    } else {
        Vec::new()
    };
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return parts.send(HostMsg::ImageMissing(image)).await.is_ok();
    }
    for part in bytes.chunks(IMAGE_PART) {
        if !allowed() {
            return parts.send(HostMsg::ImageMissing(image)).await.is_ok();
        }
        let message = HostMsg::ImagePart {
            id: image,
            total: bytes.len() as u32,
            bytes: part.to_vec(),
        };
        if parts.send(message).await.is_err() {
            return false;
        }
    }
    true
}

/// Como [`send_image`]: se a música muda no meio, o resto não vai.
async fn send_sound(
    sound: SoundId,
    player: PlayerId,
    conn: u64,
    table: &SharedTable,
    parts: &tokio::sync::mpsc::Sender<HostMsg>,
) -> bool {
    let allowed = || lock(table).may_hear(player, conn, sound);
    let bytes = if allowed() {
        lock(table).sound_bytes(sound).ok().flatten()
    } else {
        None
    };
    let bytes = bytes.unwrap_or_default();
    let total = bytes.len() as u32;
    for part in bytes.chunks(IMAGE_PART) {
        if !allowed() {
            return parts.send(HostMsg::SoundMissing(sound)).await.is_ok();
        }
        let message = HostMsg::SoundPart {
            id: sound,
            total,
            bytes: part.to_vec(),
        };
        if parts.send(message).await.is_err() {
            return false;
        }
    }
    total > 0 || parts.send(HostMsg::SoundMissing(sound)).await.is_ok()
}

/// Até 20 ações seguidas, recuperando 10 por segundo.
struct Limiter {
    credit: f32,
    last: Instant,
}

impl Limiter {
    const BURST: f32 = 20.0;
    const PER_SECOND: f32 = 10.0;

    fn new(now: Instant) -> Self {
        Self {
            credit: Self::BURST,
            last: now,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        let gained = now.duration_since(self.last).as_secs_f32() * Self::PER_SECOND;
        self.credit = (self.credit + gained).min(Self::BURST);
        self.last = now;
        let ok = self.credit >= 1.0;
        if ok {
            self.credit -= 1.0;
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_allows_a_burst_then_refills() {
        let start = Instant::now();
        let mut limiter = Limiter::new(start);
        let passed = (0..100).filter(|_| limiter.allow(start)).count();
        assert_eq!(passed, 20);
        let later = start + Duration::from_secs(1);
        assert_eq!((0..100).filter(|_| limiter.allow(later)).count(), 10);
    }
}
