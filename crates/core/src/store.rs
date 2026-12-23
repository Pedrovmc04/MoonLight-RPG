//! Um arquivo SQLite por sala, no computador do mestre.

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, params, types::Type};
use thiserror::Error;

use crate::{
    dice::{MAX_DICE, MAX_INPUT_CHARS, MAX_TERMS, RolledTerm},
    docs::{self, Access, Doc, DocId, ImageId},
    folders,
    invite::Token,
    library::{MAX_CHANGES, Proposed},
    light::{self, Light, LightId, Wall, WallId},
    model::{
        Audience, Body, ChatEntry, MAX_NAME_CHARS, MAX_ROOM_NAME_CHARS, MAX_TEXT_CHARS, PersonId,
        PlayerId, clean_name,
    },
    scene::{
        self, Combat, Encounter, EncounterId, Fog, LifeRule, Mark, MarkId, Scene, SceneId,
        Token as MapToken, TokenId,
    },
    sheet::{Sheet, SheetId, template::Template},
    sound::{Sound, SoundId},
};

pub const EXTENSION: &str = "mlroom";
const APPLICATION_ID: i32 = 0x4D4C_5250; // "MLRP"
const SCHEMA: i32 = 4;
/// Cópias feitas antes de mudar o formato de uma sala.
pub const COPIES_DIR: &str = "Cópias de segurança";
/// Arquivo exportado: uma sala inteira, com tudo dentro.
pub const EXPORT_EXTENSION: &str = "moonlight";
const MAX_IMPORT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Tabelas da primeira versão.
const SCHEMA_1: &str = "
    CREATE TABLE meta (key TEXT PRIMARY KEY, value ANY NOT NULL) STRICT, WITHOUT ROWID;
    CREATE TABLE players (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        name TEXT NOT NULL,
        removed INTEGER NOT NULL DEFAULT 0
    ) STRICT, WITHOUT ROWID;
    -- from_id e to_id nulos representam o mestre.
    -- audience: 0 todos, 1 só o mestre, 2 sussurro.
    CREATE TABLE chat (
        seq INTEGER PRIMARY KEY,
        at INTEGER NOT NULL,
        from_id BLOB,
        from_name TEXT NOT NULL,
        audience INTEGER NOT NULL CHECK (audience IN (0, 1, 2)),
        to_id BLOB,
        to_name TEXT,
        body TEXT NOT NULL
    ) STRICT;";

/// O que a segunda versão acrescenta: documentos, imagens e fichas.
const SCHEMA_2: &str = "
    -- access: 0 só o mestre, 1 quem está em doc_players, 2 todos.
    CREATE TABLE docs (
        id INTEGER PRIMARY KEY,
        title TEXT NOT NULL,
        folder TEXT NOT NULL,
        body TEXT NOT NULL,
        access INTEGER NOT NULL CHECK (access IN (0, 1, 2)),
        updated INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE doc_players (
        doc INTEGER NOT NULL,
        player BLOB NOT NULL CHECK (length(player) = 32),
        PRIMARY KEY (doc, player)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE images (id INTEGER PRIMARY KEY, bytes BLOB NOT NULL) STRICT;
    CREATE TABLE templates (
        id TEXT NOT NULL,
        version INTEGER NOT NULL,
        source TEXT NOT NULL,
        PRIMARY KEY (id, version)
    ) STRICT, WITHOUT ROWID;
    -- owner nulo: ficha do mestre. As colunas draft, accepted e refused guardam a última
    -- resposta a uma proposta, para quem estava fora saber.
    CREATE TABLE sheets (
        id INTEGER PRIMARY KEY,
        owner BLOB,
        body TEXT NOT NULL,
        draft INTEGER,
        accepted INTEGER,
        refused INTEGER
    ) STRICT;
    CREATE TABLE proposals (
        sheet INTEGER PRIMARY KEY,
        draft INTEGER NOT NULL,
        at INTEGER NOT NULL,
        changes TEXT NOT NULL
    ) STRICT;";

/// O que a terceira versão acrescenta: cenas, tokens, desenhos e encontros. A cena ativa,
/// o combate e a regra de vida ficam em `meta`.
const SCHEMA_3: &str = "
    CREATE TABLE scenes (id INTEGER PRIMARY KEY, body TEXT NOT NULL, fog BLOB) STRICT;
    CREATE TABLE tokens (
        id INTEGER PRIMARY KEY,
        scene INTEGER NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
    CREATE TABLE marks (
        id INTEGER PRIMARY KEY,
        scene INTEGER NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
    CREATE TABLE encounters (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;";

/// O que a quarta versão acrescenta: paredes, luzes, o que cada jogador explorou, sons e as
/// peças da mesa (tabelas, macros, baralhos e listas de música). O sistema da mesa e a
/// música que toca ficam em `meta`.
const SCHEMA_4: &str = "
    CREATE TABLE walls (
        id INTEGER PRIMARY KEY,
        scene INTEGER NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
    CREATE TABLE lights (
        id INTEGER PRIMARY KEY,
        scene INTEGER NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
    CREATE TABLE explored (
        scene INTEGER NOT NULL,
        player BLOB NOT NULL CHECK (length(player) = 32),
        mask BLOB NOT NULL,
        PRIMARY KEY (scene, player)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE pieces (
        kind TEXT NOT NULL,
        id INTEGER NOT NULL,
        body TEXT NOT NULL,
        PRIMARY KEY (kind, id)
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE sounds (
        id INTEGER PRIMARY KEY,
        body TEXT NOT NULL,
        bytes BLOB NOT NULL
    ) STRICT;";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("Escolha um nome de 1 a {MAX_ROOM_NAME_CHARS} caracteres para a sala.")]
    BadName,
    #[error("Esta sala já está aberta em outra janela.")]
    InUse,
    #[error("Este arquivo não é uma sala do MoonLight-RPG ou está danificado.")]
    NotARoom,
    #[error("Esta sala foi criada por uma versão mais nova do MoonLight-RPG.")]
    Newer,
    #[error(
        "Não foi possível guardar uma cópia antes de atualizar a sala, então ela não foi mudada: {0}"
    )]
    Copy(String),
    #[error("O arquivo não foi importado: {0}.")]
    Import(String),
    #[error("Falha no arquivo da sala: {0}")]
    Sql(rusqlite::Error),
    #[error("{}", folders::explain(.0))]
    Io(#[from] std::io::Error),
}

impl StoreError {
    /// O problema é da pasta, e não da sala.
    pub fn is_disk(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::InUse,
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => Self::NotARoom,
            Some(ErrorCode::DiskFull) => Self::Io(ErrorKind::StorageFull.into()),
            Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied | ErrorCode::CannotOpen) => {
                Self::Io(ErrorKind::PermissionDenied.into())
            }
            _ => Self::Sql(e),
        }
    }
}

type Result<T, E = StoreError> = std::result::Result<T, E>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownPlayer {
    pub id: PlayerId,
    pub name: String,
    pub removed: bool,
}

/// Ficha guardada na sala.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSheet {
    pub sheet: Sheet,
    /// `None` para as fichas do mestre.
    pub owner: Option<PlayerId>,
    pub decided: Option<Decision>,
}

/// Resposta do mestre às mudanças que o jogador fez fora da sala.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Decision {
    pub sheet: SheetId,
    pub draft: u64,
    pub accepted: u32,
    pub refused: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub sheet: SheetId,
    pub draft: u64,
    pub at: i64,
    pub changes: Vec<Proposed>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub path: PathBuf,
    pub name: String,
    /// Já havia esta sala aqui, então a importada ganhou outro convite.
    pub renewed: bool,
}

#[derive(Debug)]
pub struct RoomListing {
    pub path: PathBuf,
    /// Nome e último uso, ou o motivo de não dar para abrir.
    pub info: Result<RoomInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomInfo {
    pub name: String,
    pub last_opened: i64,
    /// Duas salas com a mesma chave são cópias uma da outra.
    pub key: Option<[u8; 32]>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Salas da pasta, da usada mais recentemente para a mais antiga.
pub fn list_rooms(dir: &Path) -> Result<Vec<RoomListing>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut rooms = Vec::new();
    for file in fs::read_dir(dir)? {
        let path = file?.path();
        if path.extension().is_some_and(|e| e == EXTENSION) && !path.is_dir() {
            let info = room_info(&path);
            rooms.push(RoomListing { path, info });
        }
    }
    rooms.sort_by_key(|r| std::cmp::Reverse(r.info.as_ref().map_or(0, |i| i.last_opened)));
    Ok(rooms)
}

/// Arquivos da mesma sala, como os que o OneDrive cria quando dois computadores mudam a
/// sala ao mesmo tempo.
pub fn twins(rooms: &[RoomListing]) -> Vec<Vec<&Path>> {
    let mut by_key: HashMap<[u8; 32], Vec<&Path>> = HashMap::new();
    for room in rooms {
        if let Ok(RoomInfo { key: Some(key), .. }) = room.info {
            by_key.entry(key).or_default().push(&room.path);
        }
    }
    let mut twins: Vec<_> = by_key.into_values().filter(|all| all.len() > 1).collect();
    twins.sort();
    twins
}

/// O arquivo está só na nuvem: ler agora faria a tela esperar a internet.
#[cfg(windows)]
fn in_the_cloud(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    fs::metadata(path)
        .is_ok_and(|m| m.file_attributes() & (RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0)
}

#[cfg(not(windows))]
fn in_the_cloud(_: &Path) -> bool {
    false
}

/// O SQLite só diz que não conseguiu abrir. O Windows diz o motivo, como outro programa
/// segurando o arquivo.
fn openable(path: &Path) -> Result<()> {
    fs::File::options().read(true).write(true).open(path)?;
    Ok(())
}

pub fn room_info(path: &Path) -> Result<RoomInfo> {
    if in_the_cloud(path) {
        return Ok(RoomInfo {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            last_opened: 0,
            key: None,
        });
    }
    openable(path)?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    check_header(&db)?;
    Ok(RoomInfo {
        name: meta(&db, "name")?.ok_or(StoreError::NotARoom)?,
        last_opened: meta(&db, "last_opened")?.unwrap_or(0),
        key: meta(&db, "key")?,
    })
}

/// Copia uma sala fechada para um arquivo só, com o que estava nos auxiliares, e confere a
/// cópia. O formato continua o mesmo.
pub fn copy_room(from: &Path, to: &Path) -> Result<()> {
    openable(from)?;
    let db = Connection::open_with_flags(from, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_millis(200))?;
    check_header(&db)?;
    integrity(&db)?;
    let store = Store {
        db,
        path: from.into(),
    };
    store.copy_to(to)?;
    let copy = Connection::open_with_flags(to, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if census(&store.db)? != census(&copy)? {
        return Err(StoreError::Copy(
            "a cópia saiu diferente do original".into(),
        ));
    }
    drop(copy);
    // Só depois de estar mesmo no disco o arquivo ganha o nome final.
    fs::File::options().write(true).open(to)?.sync_all()?;
    Ok(())
}

/// Linhas de cada tabela, e a chave da sala.
type Census = (Vec<(String, i64)>, Option<[u8; 32]>);

fn census(db: &Connection) -> Result<Census> {
    let mut query = db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY 1")?;
    let names = query.query_map([], |r| r.get::<_, String>(0))?;
    let mut tables = Vec::new();
    for name in names {
        let name = name?;
        let quoted = name.replace('"', "\"\"");
        let count = format!("SELECT count(*) FROM \"{quoted}\"");
        tables.push((name, db.query_row(&count, [], |r| r.get(0))?));
    }
    Ok((tables, meta(db, "key")?))
}

/// Apaga a sala para sempre, com os arquivos auxiliares do SQLite.
pub fn delete_room(path: &Path) -> Result<()> {
    if path.extension().is_none_or(|e| e != EXTENSION) {
        return Err(StoreError::NotARoom);
    }
    if matches!(room_info(path), Err(StoreError::InUse)) {
        return Err(StoreError::InUse);
    }
    fs::remove_file(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        match fs::remove_file(side) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

fn check_header(db: &Connection) -> Result<()> {
    let app: i32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let schema: i32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app != APPLICATION_ID || schema < 1 {
        Err(StoreError::NotARoom)
    } else if schema > SCHEMA {
        Err(StoreError::Newer)
    } else {
        Ok(())
    }
}

fn meta<T: rusqlite::types::FromSql>(db: &Connection, key: &str) -> Result<Option<T>> {
    Ok(db
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub struct Store {
    db: Connection,
    path: PathBuf,
}

impl Drop for Store {
    /// Fechada, a sala é um arquivo só: o auxiliar vazio também sai.
    fn drop(&mut self) {
        let mode = self
            .db
            .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0));
        if mode.is_ok_and(|m| m == "truncate") {
            let _ = self
                .db
                .pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()));
        }
    }
}

impl Store {
    pub fn create(dir: &Path, name: &str) -> Result<Self> {
        let name = clean_name(name, MAX_ROOM_NAME_CHARS).ok_or(StoreError::BadName)?;
        let path = folders::reserve(dir, &name, EXTENSION)?;
        Self::create_at(path.clone(), &name).inspect_err(|_| {
            let _ = fs::remove_file(path);
        })
    }

    fn create_at(path: PathBuf, name: &str) -> Result<Self> {
        let db = Connection::open(&path)?;
        Self::configure(&db)?;
        Self::initialize(db, path, name)
    }

    /// A simulação não abre o arquivo da mesa nem cria arquivos temporários.
    pub(crate) fn simulation() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?, PathBuf::new(), "Simulação")
    }

    fn initialize(mut db: Connection, path: PathBuf, name: &str) -> Result<Self> {
        let tx = db.transaction()?;
        tx.execute_batch(SCHEMA_1)?;
        tx.execute_batch(SCHEMA_2)?;
        tx.execute_batch(SCHEMA_3)?;
        tx.execute_batch(SCHEMA_4)?;
        let put = "INSERT INTO meta (key, value) VALUES (?1, ?2)";
        tx.execute(put, params!["name", name])?;
        tx.execute(put, params!["key", rand::random::<[u8; 32]>()])?;
        tx.execute(put, params!["token", rand::random::<Token>()])?;
        tx.execute(put, params!["last_opened", now_ms()])?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", SCHEMA)?;
        tx.commit()?;
        Ok(Self { db, path })
    }

    pub fn open(path: &Path) -> Result<Self> {
        openable(path)?;
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_millis(200))?;
        check_header(&db)?;
        Self::configure(&db)?;
        let mut store = Self {
            db,
            path: path.into(),
        };
        store.set_meta("last_opened", now_ms())?;
        store.upgrade()?;
        Ok(store)
    }

    /// Traz uma sala antiga para o formato atual. Antes, guarda uma cópia inteira dela;
    /// sem a cópia, nada muda.
    fn upgrade(&mut self) -> Result<()> {
        let schema: i32 = self
            .db
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if schema == SCHEMA {
            return Ok(());
        }
        let copy = || -> Result<()> {
            let dir = self
                .path
                .parent()
                .unwrap_or(Path::new("."))
                .join(COPIES_DIR);
            let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
            let name = format!("{stem} (formato {schema})");
            let target = folders::reserve(&dir, &name, EXTENSION)?;
            self.copy_to(&target).inspect_err(|_| {
                let _ = fs::remove_file(&target);
            })
        };
        copy().map_err(|e| StoreError::Copy(e.to_string()))?;
        let tx = self.db.transaction()?;
        if schema < 2 {
            tx.execute_batch(SCHEMA_2)?;
        }
        if schema < 3 {
            tx.execute_batch(SCHEMA_3)?;
        }
        tx.execute_batch(SCHEMA_4)?;
        tx.pragma_update(None, "user_version", SCHEMA)?;
        tx.commit()?;
        Ok(())
    }

    /// Cópia completa e consistente em um arquivo só, mesmo com a sala aberta.
    fn copy_to(&self, target: &Path) -> Result<()> {
        let text = target
            .to_str()
            .ok_or_else(|| StoreError::Copy("o caminho tem caracteres inválidos".into()))?;
        self.db.execute("VACUUM INTO ?1", [text])?;
        // Confere a cópia antes de confiar nela.
        let db = Connection::open_with_flags(target, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_header(&db)?;
        integrity(&db)
    }

    /// Salva a sala inteira em um arquivo. O arquivo antigo só é trocado no fim.
    pub fn export(&self, target: &Path) -> Result<()> {
        let mut temp = target.as_os_str().to_owned();
        temp.push(".parcial");
        let temp = PathBuf::from(temp);
        match fs::remove_file(&temp) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let done = self
            .copy_to(&temp)
            .and_then(|()| Ok(folders::rename(&temp, target)?));
        if done.is_err() {
            let _ = fs::remove_file(&temp);
        }
        done
    }

    /// Trava exclusiva: duas janelas nunca escrevem na mesma sala. Sem WAL, porque a pasta
    /// pode estar no OneDrive: depois de cada mudança a sala inteira está em um arquivo só,
    /// e levar esse arquivo para outro computador leva tudo.
    fn configure(db: &Connection) -> Result<()> {
        db.busy_timeout(Duration::from_millis(200))?;
        db.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        let mode: String =
            db.pragma_update_and_check(None, "journal_mode", "TRUNCATE", |r| r.get(0))?;
        if mode != "truncate" {
            return Err(StoreError::InUse);
        }
        db.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(())
    }

    fn set_meta(&self, key: &str, value: impl rusqlite::ToSql) -> Result<()> {
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    fn require<T: rusqlite::types::FromSql>(&self, key: &str) -> Result<T> {
        meta(&self.db, key)?.ok_or(StoreError::NotARoom)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> Result<String> {
        self.require("name")
    }

    /// Chave da sala: mantém o mesmo endereço cada vez que ela é aberta.
    pub fn key(&self) -> Result<[u8; 32]> {
        self.require("key")
    }

    pub fn token(&self) -> Result<Token> {
        self.require("token")
    }

    pub fn renew_token(&self) -> Result<()> {
        self.set_meta("token", rand::random::<Token>())
    }

    pub fn system(&self) -> Result<Option<String>> {
        meta(&self.db, "system")
    }

    pub fn set_system(&self, id: &str) -> Result<()> {
        self.set_meta("system", id)
    }

    pub fn pieces<T: serde::de::DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let mut query = self
            .db
            .prepare("SELECT body FROM pieces WHERE kind = ?1 ORDER BY id")?;
        let rows = query.query_map([kind], |r| from_json(r, 0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_piece(&self, kind: &str, id: u64, piece: &impl serde::Serialize) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO pieces (kind, id, body) VALUES (?1, ?2, ?3)",
            params![kind, id as i64, json(piece)],
        )?;
        Ok(())
    }

    pub fn drop_piece(&self, kind: &str, id: u64) -> Result<()> {
        self.db.execute(
            "DELETE FROM pieces WHERE kind = ?1 AND id = ?2",
            params![kind, id as i64],
        )?;
        Ok(())
    }

    pub fn sounds(&self) -> Result<Vec<Sound>> {
        let mut query = self.db.prepare("SELECT body FROM sounds ORDER BY id")?;
        let rows = query.query_map([], |r| from_json(r, 0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sound_bytes(&self, id: SoundId) -> Result<Option<Vec<u8>>> {
        let sql = "SELECT bytes FROM sounds WHERE id = ?1";
        let bytes = self.db.query_row(sql, [id.0 as i64], |r| r.get(0));
        Ok(bytes.optional()?)
    }

    pub fn put_sound(&self, sound: &Sound, bytes: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO sounds (id, body, bytes) VALUES (?1, ?2, ?3)",
            params![sound.id.0 as i64, json(sound), bytes],
        )?;
        Ok(())
    }

    pub fn edit_sound(&self, sound: &Sound) -> Result<()> {
        self.db.execute(
            "UPDATE sounds SET body = ?2 WHERE id = ?1",
            params![sound.id.0 as i64, json(sound)],
        )?;
        Ok(())
    }

    pub fn drop_sound(&self, id: SoundId) -> Result<()> {
        self.db
            .execute("DELETE FROM sounds WHERE id = ?1", [id.0 as i64])?;
        Ok(())
    }

    pub fn append(&self, entry: &ChatEntry) -> Result<()> {
        let (audience, to, to_name) = match &entry.audience {
            Audience::Everyone => (0, None, None),
            Audience::GmOnly => (1, None, None),
            Audience::Whisper { to, to_name } => (2, blob(to), Some(to_name)),
        };
        let body = serde_json::to_string(&entry.body).expect("mensagem sempre serializa");
        self.db
            .prepare_cached(
                "INSERT INTO chat (at, from_id, from_name, audience, to_id, to_name, body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                entry.at,
                blob(&entry.from),
                entry.from_name,
                audience,
                to,
                to_name,
                body
            ])?;
        Ok(())
    }

    pub fn count_visible(&self, viewer: PersonId) -> Result<u64> {
        let sql = format!("SELECT count(*) FROM chat WHERE {VISIBLE}");
        let n: i64 = self
            .db
            .prepare_cached(&sql)?
            .query_row(params![viewer == PersonId::Gm, blob(&viewer)], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Mensagens que `viewer` pode ver, em ordem, a partir da posição `start`.
    pub fn visible(&self, viewer: PersonId, start: u64, limit: u64) -> Result<Vec<ChatEntry>> {
        let sql = format!(
            "SELECT at, from_id, from_name, audience, to_id, to_name, body
             FROM chat WHERE {VISIBLE} ORDER BY seq LIMIT ?3 OFFSET ?4"
        );
        let mut query = self.db.prepare_cached(&sql)?;
        let rows = query.query_map(
            params![
                viewer == PersonId::Gm,
                blob(&viewer),
                limit as i64,
                start as i64
            ],
            read_entry,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_player(&self, id: PlayerId, name: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO players (id, name) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            params![id.0, name],
        )?;
        Ok(())
    }

    pub fn set_removed(&self, id: PlayerId, removed: bool) -> Result<bool> {
        let changed = self.db.execute(
            "UPDATE players SET removed = ?2 WHERE id = ?1",
            params![id.0, removed],
        )?;
        Ok(changed == 1)
    }

    pub fn players(&self) -> Result<Vec<KnownPlayer>> {
        let mut query = self
            .db
            .prepare_cached("SELECT id, name, removed FROM players ORDER BY name")?;
        let rows = query.query_map([], |r| {
            Ok(KnownPlayer {
                id: PlayerId(r.get(0)?),
                name: r.get(1)?,
                removed: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Documentos, imagens e fichas.
impl Store {
    pub(crate) fn folder_styles(&self) -> Result<docs::FolderStyles> {
        let text: Option<String> = meta(&self.db, "folder_styles")?;
        text.map(|s| serde_json::from_str(&s).map_err(|_| StoreError::NotARoom))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(crate) fn save_folder_styles(&self, styles: &docs::FolderStyles) -> Result<()> {
        self.set_meta("folder_styles", json(styles))
    }

    pub fn docs(&self) -> Result<Vec<Doc>> {
        let mut chosen: std::collections::HashMap<i64, std::collections::BTreeSet<PlayerId>> =
            Default::default();
        let mut query = self.db.prepare("SELECT doc, player FROM doc_players")?;
        for row in query.query_map([], |r| Ok((r.get(0)?, PlayerId(r.get(1)?))))? {
            let (doc, player) = row?;
            chosen.entry(doc).or_default().insert(player);
        }
        let mut query = self
            .db
            .prepare("SELECT id, title, folder, body, access, updated FROM docs")?;
        let rows = query.query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(Doc {
                id: DocId(id as u64),
                title: r.get(1)?,
                folder: r.get(2)?,
                body: r.get(3)?,
                access: match r.get::<_, i64>(4)? {
                    1 => Access::Players(chosen.remove(&id).unwrap_or_default()),
                    2 => Access::Everyone,
                    _ => Access::GmOnly,
                },
                updated: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_docs(&mut self, docs: &[&Doc]) -> Result<()> {
        let tx = self.db.transaction()?;
        for doc in docs {
            let id = doc.id.0 as i64;
            let access = match &doc.access {
                Access::GmOnly => 0,
                Access::Players(_) => 1,
                Access::Everyone => 2,
            };
            tx.execute(
                "INSERT OR REPLACE INTO docs (id, title, folder, body, access, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, doc.title, doc.folder, doc.body, access, doc.updated],
            )?;
            tx.execute("DELETE FROM doc_players WHERE doc = ?1", [id])?;
            if let Access::Players(players) = &doc.access {
                for player in players {
                    tx.execute(
                        "INSERT INTO doc_players (doc, player) VALUES (?1, ?2)",
                        params![id, player.0],
                    )?;
                }
            }
        }
        Ok(tx.commit()?)
    }

    pub fn delete_doc(&mut self, id: DocId) -> Result<()> {
        self.delete_docs(&[id], None)
    }

    pub(crate) fn delete_docs(
        &mut self,
        ids: &[DocId],
        styles: Option<&docs::FolderStyles>,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM docs WHERE id = ?1", [id.0 as i64])?;
            tx.execute("DELETE FROM doc_players WHERE doc = ?1", [id.0 as i64])?;
        }
        if let Some(styles) = styles {
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('folder_styles', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [json(styles)],
            )?;
        }
        Ok(tx.commit()?)
    }

    pub fn put_image(&self, id: ImageId, bytes: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT INTO images (id, bytes) VALUES (?1, ?2)",
            params![id.0 as i64, bytes],
        )?;
        Ok(())
    }

    pub fn image(&self, id: ImageId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .db
            .query_row(
                "SELECT bytes FROM images WHERE id = ?1",
                [id.0 as i64],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn image_ids(&self) -> Result<Vec<ImageId>> {
        let mut query = self.db.prepare("SELECT id FROM images")?;
        let rows = query.query_map([], |r| Ok(ImageId(r.get::<_, i64>(0)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Apaga imagens que nenhum documento cita e que não estão em `kept`. Só ao abrir a sala, quando não há texto
    /// sendo escrito.
    pub fn drop_unused_images(
        &self,
        docs: &[Doc],
        kept: impl Iterator<Item = ImageId>,
    ) -> Result<()> {
        let used: std::collections::BTreeSet<_> = docs
            .iter()
            .flat_map(|d| docs::images(&d.body))
            .chain(kept)
            .collect();
        for id in self.image_ids()? {
            if !used.contains(&id) {
                self.db
                    .execute("DELETE FROM images WHERE id = ?1", [id.0 as i64])?;
            }
        }
        Ok(())
    }

    pub fn put_template(&self, template: &Template) -> Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO templates (id, version, source) VALUES (?1, ?2, ?3)",
            params![template.id, template.version, template.source],
        )?;
        Ok(())
    }

    pub fn templates(&self) -> Result<Vec<String>> {
        let mut query = self
            .db
            .prepare("SELECT source FROM templates ORDER BY id, version")?;
        let rows = query.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sheets(&self) -> Result<Vec<RoomSheet>> {
        let mut query = self
            .db
            .prepare("SELECT id, owner, body, draft, accepted, refused FROM sheets")?;
        let rows = query.query_map([], |r| {
            let sheet: Sheet = from_json(r, 2)?;
            Ok(RoomSheet {
                owner: r.get::<_, Option<[u8; 32]>>(1)?.map(PlayerId),
                decided: r
                    .get::<_, Option<i64>>(3)?
                    .map(|draft| {
                        Ok::<_, rusqlite::Error>(Decision {
                            sheet: sheet.id,
                            draft: draft as u64,
                            accepted: r.get(4)?,
                            refused: r.get(5)?,
                        })
                    })
                    .transpose()?,
                sheet,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_sheet(&self, sheet: &RoomSheet) -> Result<()> {
        let decided = sheet.decided;
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO sheets (id, owner, body, draft, accepted, refused)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                sheet.sheet.id.0 as i64,
                sheet.owner.map(|p| p.0),
                serde_json::to_string(&sheet.sheet).expect("ficha sempre serializa"),
                decided.map(|d| d.draft as i64),
                decided.map(|d| d.accepted),
                decided.map(|d| d.refused),
            ])?;
        Ok(())
    }

    /// Grava a ficha e a resposta juntas: uma queda no meio não aplica duas vezes.
    pub fn decide(&mut self, sheet: &RoomSheet) -> Result<()> {
        self.db.execute_batch("BEGIN")?;
        let done = self
            .put_sheet(sheet)
            .and_then(|()| self.delete_proposal(sheet.sheet.id));
        self.db
            .execute_batch(if done.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
        done
    }

    pub fn delete_sheet(&mut self, id: SheetId, library: &scene::TokenLibrary) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM sheets WHERE id = ?1", [id.0 as i64])?;
        tx.execute("DELETE FROM proposals WHERE sheet = ?1", [id.0 as i64])?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('token_library', ?1)",
            [json(library)],
        )?;
        Ok(tx.commit()?)
    }

    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        let mut query = self
            .db
            .prepare("SELECT sheet, draft, at, changes FROM proposals ORDER BY at")?;
        let rows = query.query_map([], |r| {
            Ok(Proposal {
                sheet: SheetId(r.get::<_, i64>(0)? as u64),
                draft: r.get::<_, i64>(1)? as u64,
                at: r.get(2)?,
                changes: from_json(r, 3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_proposal(&self, proposal: &Proposal) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO proposals (sheet, draft, at, changes)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                proposal.sheet.0 as i64,
                proposal.draft as i64,
                proposal.at,
                serde_json::to_string(&proposal.changes).expect("proposta sempre serializa"),
            ],
        )?;
        Ok(())
    }

    pub fn delete_proposal(&self, sheet: SheetId) -> Result<()> {
        self.db
            .execute("DELETE FROM proposals WHERE sheet = ?1", [sheet.0 as i64])?;
        Ok(())
    }
}

/// Uma gravação do tabuleiro.
pub enum BoardRow<'a> {
    Scene(&'a Scene),
    /// Leva junto os tokens, os desenhos e o combate dela.
    NoScene(SceneId),
    Fog(SceneId, &'a Fog),
    Token(&'a MapToken),
    NoToken(TokenId),
    Mark(&'a Mark),
    NoMark(MarkId),
    Encounter(&'a Encounter),
    NoEncounter(EncounterId),
    TokenLibrary(&'a scene::TokenLibrary),
    Active(Option<SceneId>),
    Combat(Option<&'a Combat>),
    LifeRule(LifeRule),
    Wall(&'a Wall),
    NoWall(WallId),
    Light(&'a Light),
    NoLight(LightId),
    Explored(SceneId, PlayerId, &'a Fog),
    /// Esquece o que todos exploraram nela.
    NoExplored(SceneId),
}

/// O tabuleiro como está no arquivo.
#[derive(Debug, Default)]
pub struct SavedBoard {
    pub scenes: Vec<Scene>,
    pub fogs: HashMap<SceneId, Vec<u32>>,
    pub tokens: Vec<MapToken>,
    pub marks: Vec<Mark>,
    pub encounters: Vec<Encounter>,
    pub library: scene::TokenLibrary,
    pub active: Option<SceneId>,
    pub combat: Option<Combat>,
    pub life_rule: LifeRule,
    pub walls: Vec<Wall>,
    pub lights: Vec<Light>,
    pub explored: Vec<(SceneId, PlayerId, Vec<u32>)>,
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("o tabuleiro sempre serializa")
}

/// Cenas, tokens e combate.
impl Store {
    pub fn board(&self) -> Result<SavedBoard> {
        fn all<T: serde::de::DeserializeOwned>(db: &Connection, table: &str) -> Result<Vec<T>> {
            let mut query = db.prepare(&format!("SELECT body FROM {table} ORDER BY id"))?;
            let rows = query.query_map([], |r| from_json(r, 0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }
        let mut fogs = HashMap::new();
        let mut query = self
            .db
            .prepare("SELECT id, fog FROM scenes WHERE fog IS NOT NULL")?;
        let rows = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for row in rows {
            let (id, bytes) = row?;
            if let Ok(runs) = postcard::from_bytes(&bytes) {
                fogs.insert(SceneId(id as u64), runs);
            }
        }
        let mut explored = Vec::new();
        let mut query = self
            .db
            .prepare("SELECT scene, player, mask FROM explored")?;
        let rows = query.query_map([], |r| {
            let scene = SceneId(r.get::<_, i64>(0)? as u64);
            Ok((scene, PlayerId(r.get(1)?), r.get::<_, Vec<u8>>(2)?))
        })?;
        for row in rows {
            let (scene, player, bytes) = row?;
            if let Ok(runs) = postcard::from_bytes(&bytes) {
                explored.push((scene, player, runs));
            }
        }
        let text = |key: &str| meta::<String>(&self.db, key);
        Ok(SavedBoard {
            walls: all(&self.db, "walls")?,
            lights: all(&self.db, "lights")?,
            explored,
            scenes: all(&self.db, "scenes")?,
            fogs,
            tokens: all(&self.db, "tokens")?,
            marks: all(&self.db, "marks")?,
            encounters: all(&self.db, "encounters")?,
            library: text("token_library")?
                .map(|json| serde_json::from_str(&json).map_err(|_| StoreError::NotARoom))
                .transpose()?
                .unwrap_or_default(),
            active: meta::<i64>(&self.db, "active_scene")?.map(|id| SceneId(id as u64)),
            // Um combate ilegível não pode impedir a sala de abrir.
            combat: text("combat")?.and_then(|t| serde_json::from_str(&t).ok()),
            life_rule: text("life_rule")?
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default(),
        })
    }

    /// Grava tudo ou nada.
    pub fn save_board(&mut self, rows: &[BoardRow]) -> Result<()> {
        let tx = self.db.transaction()?;
        let set = |key: &str, value: &dyn rusqlite::ToSql| {
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
        };
        let unset = |key: &str| tx.execute("DELETE FROM meta WHERE key = ?1", [key]);
        let drop = |table: &str, id: u64| {
            tx.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id as i64])
        };
        for row in rows {
            match row {
                BoardRow::Scene(s) => tx.execute(
                    "INSERT INTO scenes (id, body) VALUES (?1, ?2)
                     ON CONFLICT (id) DO UPDATE SET body = excluded.body",
                    params![s.id.0 as i64, json(s)],
                )?,
                BoardRow::NoScene(id) => {
                    let key = id.0 as i64;
                    tx.execute("DELETE FROM tokens WHERE scene = ?1", [key])?;
                    tx.execute("DELETE FROM marks WHERE scene = ?1", [key])?;
                    tx.execute("DELETE FROM walls WHERE scene = ?1", [key])?;
                    tx.execute("DELETE FROM lights WHERE scene = ?1", [key])?;
                    tx.execute("DELETE FROM explored WHERE scene = ?1", [key])?;
                    tx.execute(
                        "DELETE FROM meta WHERE key = 'active_scene' AND value = ?1",
                        [key],
                    )?;
                    drop("scenes", id.0)?
                }
                BoardRow::Fog(id, fog) => {
                    let bytes = postcard::to_stdvec(&fog.runs()).expect("a névoa sempre serializa");
                    tx.execute(
                        "UPDATE scenes SET fog = ?2 WHERE id = ?1",
                        params![id.0 as i64, bytes],
                    )?
                }
                BoardRow::Token(t) => tx.execute(
                    "INSERT OR REPLACE INTO tokens (id, scene, body) VALUES (?1, ?2, ?3)",
                    params![t.id.0 as i64, t.scene.0 as i64, json(t)],
                )?,
                BoardRow::NoToken(id) => drop("tokens", id.0)?,
                BoardRow::Mark(m) => tx.execute(
                    "INSERT OR REPLACE INTO marks (id, scene, body) VALUES (?1, ?2, ?3)",
                    params![m.id.0 as i64, m.scene.0 as i64, json(m)],
                )?,
                BoardRow::NoMark(id) => drop("marks", id.0)?,
                BoardRow::Encounter(e) => tx.execute(
                    "INSERT OR REPLACE INTO encounters (id, body) VALUES (?1, ?2)",
                    params![e.id.0 as i64, json(e)],
                )?,
                BoardRow::NoEncounter(id) => drop("encounters", id.0)?,
                BoardRow::TokenLibrary(library) => set("token_library", &json(library))?,
                BoardRow::Active(Some(id)) => set("active_scene", &(id.0 as i64))?,
                BoardRow::Active(None) => unset("active_scene")?,
                BoardRow::Combat(Some(c)) => set("combat", &json(c))?,
                BoardRow::Combat(None) => unset("combat")?,
                BoardRow::LifeRule(rule) => set("life_rule", &json(rule))?,
                BoardRow::Wall(w) => tx.execute(
                    "INSERT OR REPLACE INTO walls (id, scene, body) VALUES (?1, ?2, ?3)",
                    params![w.id.0 as i64, w.scene.0 as i64, json(w)],
                )?,
                BoardRow::NoWall(id) => drop("walls", id.0)?,
                BoardRow::Light(l) => tx.execute(
                    "INSERT OR REPLACE INTO lights (id, scene, body) VALUES (?1, ?2, ?3)",
                    params![l.id.0 as i64, l.scene.0 as i64, json(l)],
                )?,
                BoardRow::NoLight(id) => drop("lights", id.0)?,
                BoardRow::Explored(scene, player, mask) => tx.execute(
                    "INSERT OR REPLACE INTO explored (scene, player, mask) VALUES (?1, ?2, ?3)",
                    params![
                        scene.0 as i64,
                        player.0,
                        postcard::to_stdvec(&mask.runs()).expect("a névoa sempre serializa")
                    ],
                )?,
                BoardRow::NoExplored(scene) => {
                    tx.execute("DELETE FROM explored WHERE scene = ?1", [scene.0 as i64])?
                }
            };
        }
        Ok(tx.commit()?)
    }
}

fn from_json<T: serde::de::DeserializeOwned>(row: &Row, column: usize) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(e)))
}

fn integrity(db: &Connection) -> Result<()> {
    let verdict: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if verdict == "ok" {
        Ok(())
    } else {
        Err(StoreError::NotARoom)
    }
}

/// Apaga os arquivos de trabalho, dê certo ou não.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = self.0.as_os_str().to_owned();
            path.push(suffix);
            let _ = fs::remove_file(path);
        }
    }
}

/// Traz uma sala exportada como sala nova. O arquivo é tratado como suspeito: nada dele é
/// usado direto. Cada linha é lida, conferida e gravada em uma sala criada aqui.
/// Nenhuma sala existente é tocada.
pub fn import_room(dir: &Path, file: &Path) -> Result<Imported> {
    let why = |text: &str| StoreError::Import(text.into());
    if fs::metadata(file)?.len() > MAX_IMPORT_BYTES {
        return Err(why("ele passa de 2 GB"));
    }
    fs::create_dir_all(dir)?;
    let tag = data_encoding::HEXLOWER.encode(&rand::random::<[u8; 8]>());
    let work = dir.join(format!("importando-{tag}"));
    fs::create_dir_all(&work)?;
    struct WorkDir(PathBuf);
    impl Drop for WorkDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let work = WorkDir(work);
    let copy = work.0.join(format!("origem.{EXTENSION}"));
    fs::copy(file, &copy)?;

    {
        let db = Connection::open_with_flags(&copy, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.pragma_update(None, "trusted_schema", false)?;
        check_header(&db)?;
        integrity(&db)?;
        let strange: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema
             WHERE type NOT IN ('table', 'index') OR sql LIKE 'CREATE VIRTUAL%'",
            [],
            |r| r.get(0),
        )?;
        if strange > 0 {
            return Err(why("ele tem partes que uma sala não tem"));
        }
    }
    let source = Store::open(&copy)?;

    let name = source.name()?;
    let mut name =
        clean_name(&name, MAX_ROOM_NAME_CHARS).ok_or_else(|| why("o nome é inválido"))?;
    let key = source.key()?;
    let mut renewed = false;
    for listing in list_rooms(dir)? {
        renewed |= match Connection::open_with_flags(
            &listing.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(StoreError::from)
        .and_then(|db| {
            db.busy_timeout(Duration::ZERO)?;
            meta::<[u8; 32]>(&db, "key")
        }) {
            Ok(other) => other == Some(key),
            // Aberta agora: não dá para saber, e dois convites iguais seriam um problema.
            Err(StoreError::InUse) => true,
            Err(_) => false,
        };
    }
    if renewed {
        let short: String = name.chars().take(MAX_ROOM_NAME_CHARS - 12).collect();
        name = format!("{} (importada)", short.trim_end());
    }

    let built = Temporary(work.0.join("nova"));
    let mut target = Store::create_at(built.0.clone(), &name)?;
    if !renewed {
        target.set_meta("key", key)?;
        target.set_meta("token", source.token()?)?;
    }
    source.copy_checked(&mut target)?;
    // Fechar junta tudo em um arquivo só.
    drop(target);
    drop(source);
    let path = folders::reserve(dir, &name, EXTENSION)?;
    if let Err(e) = folders::rename(&built.0, &path) {
        let _ = fs::remove_file(path);
        return Err(e.into());
    }
    Ok(Imported {
        path,
        name,
        renewed,
    })
}

impl Store {
    fn copy_checked(&self, target: &mut Store) -> Result<()> {
        let bad = |what: &str| StoreError::Import(format!("{what} fora do que uma sala aceita"));
        target.db.execute_batch("BEGIN")?;
        for player in self.players()? {
            if clean_name(&player.name, MAX_NAME_CHARS).as_deref() != Some(&player.name) {
                return Err(bad("um jogador está"));
            }
            target.save_player(player.id, &player.name)?;
            if player.removed {
                target.set_removed(player.id, true)?;
            }
        }
        let mut query = self.db.prepare(
            "SELECT at, from_id, from_name, audience, to_id, to_name, body FROM chat ORDER BY seq",
        )?;
        for entry in query.query_map([], read_entry)? {
            let entry = entry?;
            if !entry_fits(&entry) {
                return Err(bad("uma mensagem está"));
            }
            target.append(&entry)?;
        }
        target.db.execute_batch("COMMIT")?;

        let docs = self.docs()?;
        let mut titles = std::collections::HashSet::new();
        for doc in &docs {
            let fits = docs::clean_title(&doc.title).as_deref() == Some(&doc.title)
                && docs::clean_folder(&doc.folder).as_deref() == Ok(&doc.folder)
                && docs::clean_body(&doc.body).as_deref() == Ok(&doc.body)
                && titles.insert(doc.title.to_lowercase());
            if !fits {
                return Err(bad("um documento está"));
            }
        }
        if docs.len() > docs::MAX_DOCS {
            return Err(bad("a quantidade de documentos está"));
        }
        target.put_docs(&docs.iter().collect::<Vec<_>>())?;
        let styles = self.folder_styles()?;
        if styles.iter().any(|(path, style)| {
            path.is_empty()
                || path.chars().count() > docs::MAX_FOLDER
                || style.icon.len() > 64
                || !style.icon.is_ascii()
        }) {
            return Err(bad("um ícone de pasta está"));
        }
        target.save_folder_styles(&styles)?;
        for id in self.image_ids()? {
            let bytes = self.image(id)?.unwrap_or_default();
            // Mapas podem ser maiores que as imagens dos documentos.
            if docs::check_image(&bytes).is_err() && scene::check_map(&bytes).is_err() {
                return Err(bad("uma imagem está"));
            }
            target.put_image(id, &bytes)?;
        }

        let mut templates = std::collections::HashMap::new();
        for text in self.templates()? {
            let template = Template::parse(&text).map_err(|e| StoreError::Import(e.to_string()))?;
            target.put_template(&template)?;
            templates.insert(template.reference(), template);
        }
        if let Some(system) = self.system()? {
            if system.len() > 40 {
                return Err(bad("o sistema da mesa está"));
            }
            target.set_system(&system)?;
        }
        let mut ids = std::collections::HashSet::new();
        for mut sheet in self.sheets()? {
            let template = templates
                .get(&sheet.sheet.template)
                .ok_or_else(|| bad("o modelo de uma ficha está"))?;
            sheet.sheet = sheet
                .sheet
                .sanitized(template)
                .map_err(|_| bad("uma ficha está"))?;
            if !ids.insert(sheet.sheet.id) {
                return Err(bad("uma ficha está"));
            }
            target.put_sheet(&sheet)?;
        }
        for proposal in self.proposals()? {
            if !ids.contains(&proposal.sheet) || proposal.changes.len() > MAX_CHANGES {
                return Err(bad("uma proposta de ficha está"));
            }
            target.put_proposal(&proposal)?;
        }
        if !crate::table::copy_pieces(self, target)? {
            return Err(bad("uma tabela, macro ou baralho está"));
        }
        if !crate::table::copy_sounds(self, target)? {
            return Err(bad("um som está"));
        }
        self.copy_board(target)
    }

    fn copy_board(&self, target: &mut Store) -> Result<()> {
        let bad = |what: &str| StoreError::Import(format!("{what} fora do que uma sala aceita"));
        let board = self.board()?;
        let count = |scene: SceneId| board.tokens.iter().filter(|t| t.scene == scene).count();
        let built = |scene: SceneId| board.walls.iter().filter(|w| w.scene == scene).count();
        let shining = |scene: SceneId| board.lights.iter().filter(|l| l.scene == scene).count();
        let drawn = |scene: SceneId| board.marks.iter().filter(|m| m.scene == scene).count();
        let mut rows = Vec::new();
        let mut fogs = Vec::new();
        let mut known = std::collections::HashSet::new();
        for scene in &board.scenes {
            if !scene.fits()
                || !known.insert(scene.id)
                || count(scene.id) > scene::MAX_TOKENS
                || drawn(scene.id) > scene::MAX_MARKS
                || built(scene.id) > light::MAX_WALLS
                || shining(scene.id) > light::MAX_LIGHTS
            {
                return Err(bad("uma cena está"));
            }
            if let Some(map) = scene.map {
                let size = self.image(map)?.and_then(|b| scene::check_map(&b).ok());
                if size != Some((scene.width, scene.height)) {
                    return Err(bad("o mapa de uma cena está"));
                }
            }
            rows.push(BoardRow::Scene(scene));
            if let Some(runs) = board.fogs.get(&scene.id) {
                let fog = Fog::from_runs(scene.width, scene.height, runs);
                fogs.push((
                    scene.id,
                    fog.ok_or_else(|| bad("a névoa de uma cena está"))?,
                ));
            }
        }
        if board.scenes.len() > scene::MAX_SCENES || board.encounters.len() > scene::MAX_ENCOUNTERS
        {
            return Err(bad("a quantidade de cenas ou encontros está"));
        }
        for wall in &board.walls {
            if !wall.fits() || !known.contains(&wall.scene) {
                return Err(bad("uma parede está"));
            }
            rows.push(BoardRow::Wall(wall));
        }
        for light in &board.lights {
            if !light.glow.fits() || !known.contains(&light.scene) {
                return Err(bad("uma luz está"));
            }
            rows.push(BoardRow::Light(light));
        }
        let mut explored = Vec::new();
        for (scene, player, runs) in &board.explored {
            let scene = board.scenes.iter().find(|s| s.id == *scene);
            let mask = scene.and_then(|s| Fog::from_runs(s.width, s.height, runs));
            // Não faz falta: o jogador só explora de novo.
            if let (Some(scene), Some(mask)) = (scene, mask) {
                explored.push((scene.id, *player, mask));
            }
        }
        rows.extend(
            explored
                .iter()
                .map(|(s, p, mask)| BoardRow::Explored(*s, *p, mask)),
        );
        rows.extend(fogs.iter().map(|(id, fog)| BoardRow::Fog(*id, fog)));
        for token in &board.tokens {
            if !token.fits() || !known.contains(&token.scene) {
                return Err(bad("um token está"));
            }
            rows.push(BoardRow::Token(token));
        }
        for mark in &board.marks {
            let same = mark.shape.clone().cleaned().as_ref() == Some(&mark.shape);
            if !same || !known.contains(&mark.scene) {
                return Err(bad("um desenho está"));
            }
            rows.push(BoardRow::Mark(mark));
        }
        for encounter in &board.encounters {
            if !encounter.fits() {
                return Err(bad("um encontro está"));
            }
            rows.push(BoardRow::Encounter(encounter));
        }
        if board
            .library
            .presets
            .values()
            .any(|p| p.seed.count != 1 || !p.seed.fits())
        {
            return Err(bad("um token personalizado está"));
        }
        rows.push(BoardRow::TokenLibrary(&board.library));
        if let Some(combat) = &board.combat {
            if combat.fighters.len() > scene::MAX_TOKENS {
                return Err(bad("o combate está"));
            }
            rows.push(BoardRow::Combat(Some(combat)));
        }
        rows.push(BoardRow::Active(board.active));
        rows.push(BoardRow::LifeRule(board.life_rule));
        target.save_board(&rows)
    }
}

/// Limites que toda mensagem gravada pela mesa respeita.
fn entry_fits(entry: &ChatEntry) -> bool {
    let name = |n: &str| n.chars().count() <= MAX_NAME_CHARS;
    let names = name(&entry.from_name)
        && match &entry.audience {
            Audience::Whisper { to_name, .. } => name(to_name),
            _ => true,
        };
    names
        && match &entry.body {
            Body::Text(text) => text.chars().count() <= MAX_TEXT_CHARS,
            Body::Drawn { title, lines } => {
                let long: usize = lines.iter().map(|l| l.chars().count()).sum();
                title.chars().count() <= MAX_TEXT_CHARS
                    && lines.len() <= 10
                    && long <= 10 * MAX_TEXT_CHARS
            }
            Body::Roll(roll) => {
                let dice: usize = roll
                    .terms
                    .iter()
                    .map(|t| match t {
                        RolledTerm::Dice { dice, .. } => dice.len(),
                        RolledTerm::Flat(_) => 0,
                    })
                    .sum();
                roll.expr.chars().count() <= 2 * MAX_INPUT_CHARS
                    && roll.terms.len() <= MAX_TERMS
                    && dice <= MAX_DICE as usize
                    && roll
                        .label
                        .as_ref()
                        .is_none_or(|l| l.chars().count() <= MAX_TEXT_CHARS)
            }
        }
}

/// Mesma regra de [`ChatEntry::visible_to`]. ?1: é o mestre; ?2: chave do jogador.
const VISIBLE: &str = "(?1 OR audience = 0 OR (audience = 2 AND (from_id = ?2 OR to_id = ?2)))";

fn blob(id: &PersonId) -> Option<[u8; 32]> {
    match id {
        PersonId::Gm => None,
        PersonId::Player(p) => Some(p.0),
    }
}

fn person(id: Option<[u8; 32]>) -> PersonId {
    id.map_or(PersonId::Gm, |id| PersonId::Player(PlayerId(id)))
}

fn read_entry(row: &Row) -> rusqlite::Result<ChatEntry> {
    let audience = match row.get::<_, i64>(3)? {
        0 => Audience::Everyone,
        2 => Audience::Whisper {
            to: person(row.get(4)?),
            to_name: row.get(5)?,
        },
        // Valor desconhecido nunca vira público.
        _ => Audience::GmOnly,
    };
    let body: Body = from_json(row, 6)?;
    Ok(ChatEntry {
        at: row.get(0)?,
        from: person(row.get(1)?),
        from_name: row.get(2)?,
        audience,
        body,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::dice::Expr;

    fn say(n: i64, from: PersonId, audience: Audience) -> ChatEntry {
        ChatEntry {
            at: n,
            from,
            from_name: "Zé".into(),
            audience,
            body: Body::Text(format!("mensagem {n}")),
        }
    }

    #[test]
    fn a_room_survives_closing_and_reopening() {
        let dir = tempdir().unwrap();
        let store = Store::create(dir.path(), "  Mina  Perdida ").unwrap();
        let (path, key, token) = (
            store.path().to_owned(),
            store.key().unwrap(),
            store.token().unwrap(),
        );
        let ana = PlayerId([1; 32]);
        store.save_player(ana, "Ana").unwrap();
        let mut roll = say(2, PersonId::Gm, Audience::GmOnly);
        roll.body = Body::Roll(Expr::parse("2d6+3").unwrap().roll(&mut rand::rng()));
        let entries = [say(1, PersonId::Player(ana), Audience::Everyone), roll];
        entries.iter().for_each(|e| store.append(e).unwrap());
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.name().unwrap(), "Mina Perdida");
        assert_eq!((store.key().unwrap(), store.token().unwrap()), (key, token));
        assert_eq!(store.visible(PersonId::Gm, 0, 10).unwrap(), entries);
        assert_eq!(
            store.players().unwrap(),
            [KnownPlayer {
                id: ana,
                name: "Ana".into(),
                removed: false
            }]
        );
        store.renew_token().unwrap();
        assert_ne!(store.token().unwrap(), token);
    }

    #[test]
    fn sql_visibility_matches_the_model() {
        let dir = tempdir().unwrap();
        let store = Store::create(dir.path(), "x").unwrap();
        let people: Vec<PersonId> = std::iter::once(PersonId::Gm)
            .chain((1..=3).map(|n| PersonId::Player(PlayerId([n; 32]))))
            .collect();
        let mut all = Vec::new();
        for &from in &people {
            for audience in [Audience::Everyone, Audience::GmOnly] {
                all.push(say(all.len() as i64, from, audience));
            }
            for &to in people.iter().filter(|p| **p != from) {
                let whisper = Audience::Whisper {
                    to,
                    to_name: "y".into(),
                };
                all.push(say(all.len() as i64, from, whisper));
            }
        }
        all.iter().for_each(|e| store.append(e).unwrap());
        for &viewer in &people {
            let expected: Vec<_> = all
                .iter()
                .filter(|e| e.visible_to(viewer))
                .cloned()
                .collect();
            assert_eq!(store.visible(viewer, 0, 1000).unwrap(), expected);
            assert_eq!(store.count_visible(viewer).unwrap(), expected.len() as u64);
            assert_eq!(store.visible(viewer, 2, 3).unwrap(), expected[2..5]);
        }
    }

    #[test]
    fn an_open_room_cannot_be_opened_or_deleted_elsewhere() {
        let dir = tempdir().unwrap();
        let store = Store::create(dir.path(), "x").unwrap();
        let path = store.path().to_owned();
        assert!(matches!(Store::open(&path), Err(StoreError::InUse)));
        assert!(matches!(delete_room(&path), Err(StoreError::InUse)));
        let rooms = list_rooms(dir.path()).unwrap();
        assert!(matches!(rooms[0].info, Err(StoreError::InUse)));
        drop(store);

        assert_eq!(
            list_rooms(dir.path()).unwrap()[0]
                .info
                .as_ref()
                .unwrap()
                .name,
            "x"
        );
        delete_room(&path).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn foreign_and_newer_files_are_refused_and_kept() {
        let dir = tempdir().unwrap();
        let fake = dir.path().join("a.mlroom");
        fs::write(
            &fake,
            "isto não é um banco de dados, só um texto qualquer".repeat(40),
        )
        .unwrap();
        assert!(matches!(Store::open(&fake), Err(StoreError::NotARoom)));
        let other = dir.path().join("b.txt");
        fs::write(&other, "x").unwrap();
        assert!(delete_room(&other).is_err() && other.exists());

        let store = Store::create(dir.path(), "x").unwrap();
        let path = store.path().to_owned();
        store
            .db
            .pragma_update(None, "user_version", SCHEMA + 1)
            .unwrap();
        drop(store);
        assert!(matches!(Store::open(&path), Err(StoreError::Newer)));
        assert_eq!(list_rooms(dir.path()).unwrap().len(), 2);
        assert!(matches!(
            Store::create(dir.path(), "  "),
            Err(StoreError::BadName)
        ));
    }

    /// Sala como a primeira versão do aplicativo criava.
    fn old_room(dir: &Path) -> PathBuf {
        let path = dir.join(format!("antiga.{EXTENSION}"));
        let db = Connection::open(&path).unwrap();
        Store::configure(&db).unwrap();
        db.execute_batch(SCHEMA_1).unwrap();
        let put = "INSERT INTO meta (key, value) VALUES (?1, ?2)";
        db.execute(put, params!["name", "Antiga"]).unwrap();
        db.execute(put, params!["key", [3u8; 32]]).unwrap();
        db.execute(put, params!["token", [4u8; 16]]).unwrap();
        db.execute(put, params!["last_opened", 5]).unwrap();
        // Uma rolagem gravada antes de existir o nome da rolagem.
        let body = r#"{"Roll":{"expr":"1d20","mode":"Normal","terms":[{"Dice":{"negative":false,"sides":20,"dice":[{"value":7,"kept":true}]}}],"total":7}}"#;
        db.execute(
            "INSERT INTO chat (at, from_name, audience, body) VALUES (1, 'Mestre', 0, ?1)",
            [body],
        )
        .unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        path
    }

    #[test]
    fn old_rooms_open_and_leave_a_copy_behind() {
        let dir = tempdir().unwrap();
        let path = old_room(dir.path());
        assert_eq!(
            list_rooms(dir.path()).unwrap()[0]
                .info
                .as_ref()
                .unwrap()
                .name,
            "Antiga"
        );
        let store = Store::open(&path).unwrap();
        assert_eq!(store.name().unwrap(), "Antiga");
        assert_eq!(store.key().unwrap(), [3; 32]);
        assert_eq!(store.visible(PersonId::Gm, 0, 9).unwrap().len(), 1);
        assert!(store.docs().unwrap().is_empty());
        drop(store);
        // Abrir de novo não faz outra cópia.
        drop(Store::open(&path).unwrap());
        let copies: Vec<_> = fs::read_dir(dir.path().join(COPIES_DIR))
            .unwrap()
            .map(|f| f.unwrap().path())
            .collect();
        assert_eq!(copies.len(), 1);
        let copy = Connection::open(&copies[0]).unwrap();
        let schema: i32 = copy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        let entries: i32 = copy
            .query_row("SELECT count(*) FROM chat", [], |r| r.get(0))
            .unwrap();
        assert_eq!((schema, entries), (1, 1));
        assert_eq!(list_rooms(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn rooms_from_the_older_versions_keep_everything() {
        let third = ["scenes", "tokens", "marks", "encounters"];
        let fourth = ["walls", "lights", "explored", "pieces", "sounds"];
        for schema in [2, 3] {
            let dir = tempdir().unwrap();
            let mut store = full_room(dir.path());
            // Como a terceira versão gravava: sem os campos de luz e visão.
            let scene = Scene::new("Covil", 0).unwrap();
            store.save_board(&[BoardRow::Scene(&scene)]).unwrap();
            let sql =
                "UPDATE scenes SET body = json_remove(body, '$.vision', '$.ambient', '$.shared')";
            store.db.execute(sql, []).unwrap();
            let (path, before) = (store.path().to_owned(), everything(&store));
            let newer = if schema == 2 { &third[..] } else { &[] };
            for table in newer.iter().chain(&fourth) {
                let sql = format!("DROP TABLE {table}");
                store.db.execute(&sql, []).unwrap();
            }
            store
                .db
                .pragma_update(None, "user_version", schema)
                .unwrap();
            drop(store);
            let store = Store::open(&path).unwrap();
            assert_eq!(everything(&store), before);
            let scenes = store.board().unwrap().scenes;
            assert_eq!(scenes, if schema == 3 { vec![scene] } else { vec![] });
            let copies = fs::read_dir(dir.path().join(COPIES_DIR)).unwrap();
            assert_eq!(copies.count(), 1);
        }
    }

    #[test]
    fn imported_boards_are_checked() {
        let (here, there) = (tempdir().unwrap(), tempdir().unwrap());
        let file = there.path().join("sala.moonlight");
        let mut store = full_room(here.path());
        let mut scene = Scene::new("Covil", 0).unwrap();
        let fog = Fog::new(scene.width, scene.height);
        store
            .save_board(&[
                BoardRow::Scene(&scene),
                BoardRow::Fog(scene.id, &fog),
                BoardRow::Active(Some(scene.id)),
            ])
            .unwrap();
        store.export(&file).unwrap();
        let good = import_room(&there.path().join("a"), &file).unwrap();
        let board = Store::open(&good.path).unwrap().board().unwrap();
        assert_eq!((&board.scenes[0], board.active), (&scene, Some(scene.id)));
        assert_eq!(board.fogs[&scene.id], fog.runs());
        scene.width = u32::MAX;
        store.save_board(&[BoardRow::Scene(&scene)]).unwrap();
        store.export(&file).unwrap();
        assert!(matches!(
            import_room(&there.path().join("b"), &file),
            Err(StoreError::Import(_))
        ));
    }

    #[test]
    fn without_a_copy_the_old_room_stays_as_it_was() {
        let dir = tempdir().unwrap();
        let path = old_room(dir.path());
        fs::write(dir.path().join(COPIES_DIR), "um arquivo no lugar da pasta").unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::Copy(_))));
        let db = Connection::open(&path).unwrap();
        let schema: i32 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(schema, 1);
    }

    fn full_room(dir: &Path) -> Store {
        let mut store = Store::create(dir, "Mina").unwrap();
        let ana = PlayerId([1; 32]);
        store.save_player(ana, "Ana").unwrap();
        store
            .append(&say(1, PersonId::Player(ana), Audience::Everyone))
            .unwrap();
        store
            .append(&say(2, PersonId::Gm, Audience::GmOnly))
            .unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0, 9, 0, 0, 0, 9]);
        store.put_image(ImageId(u64::MAX), &png).unwrap();
        let doc = Doc {
            id: DocId(u64::MAX - 1),
            title: "Vila".into(),
            folder: "Lugares".into(),
            body: format!("![m]({})", ImageId(u64::MAX).address()),
            access: Access::Players([ana].into()),
            updated: 9,
        };
        store.put_docs(&[&doc]).unwrap();
        let catalog = crate::sheet::catalog::Catalog::built_in();
        let template = catalog
            .latest(crate::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .clone();
        store.put_template(&template).unwrap();
        let sheet = Sheet::new("Lia", &template).unwrap();
        let id = sheet.id;
        store
            .put_sheet(&RoomSheet {
                sheet,
                owner: Some(ana),
                decided: None,
            })
            .unwrap();
        store
            .put_proposal(&Proposal {
                sheet: id,
                draft: u64::MAX,
                at: 3,
                changes: vec![Proposed {
                    change: crate::sheet::Change::Name("Lia II".into()),
                    base: None,
                }],
            })
            .unwrap();
        store
    }

    type Everything = (
        Vec<ChatEntry>,
        Vec<KnownPlayer>,
        Vec<Doc>,
        Vec<RoomSheet>,
        Vec<Proposal>,
        Option<Vec<u8>>,
    );

    fn everything(store: &Store) -> Everything {
        (
            store.visible(PersonId::Gm, 0, 99).unwrap(),
            store.players().unwrap(),
            store.docs().unwrap(),
            store.sheets().unwrap(),
            store.proposals().unwrap(),
            store.image(ImageId(u64::MAX)).unwrap(),
        )
    }

    #[test]
    fn an_exported_room_comes_back_whole() {
        let (here, there) = (tempdir().unwrap(), tempdir().unwrap());
        let store = full_room(here.path());
        let styles = docs::FolderStyles::from([(
            "Vila/Tesouros".into(),
            docs::FolderStyle {
                icon: "chest".into(),
                color: Some([96, 20, 208]),
            },
        )]);
        store.save_folder_styles(&styles).unwrap();
        let file = there.path().join("sala.moonlight");
        fs::write(&file, "uma cópia antiga").unwrap();
        store.export(&file).unwrap();
        assert_eq!(fs::read_dir(there.path()).unwrap().count(), 1);

        // Em outro computador: a mesma sala, com o mesmo convite.
        let elsewhere = there.path().join("rooms");
        let imported = import_room(&elsewhere, &file).unwrap();
        assert_eq!((imported.name.as_str(), imported.renewed), ("Mina", false));
        let copy = Store::open(&imported.path).unwrap();
        assert_eq!(copy.folder_styles().unwrap(), styles);
        assert_eq!(everything(&copy), everything(&store));
        assert_eq!(copy.key().unwrap(), store.key().unwrap());
        assert_eq!(copy.token().unwrap(), store.token().unwrap());

        // Onde a sala já existe, aberta ou fechada, a original fica intacta.
        for round in 0..2 {
            let again = import_room(&elsewhere, &file).unwrap();
            assert_eq!(again.name, "Mina (importada)");
            assert!(again.renewed && again.path != imported.path);
            let again = Store::open(&again.path).unwrap();
            assert_ne!(again.key().unwrap(), store.key().unwrap());
            assert_eq!(everything(&again), everything(&store));
            drop(again);
            if round == 0 {
                assert_eq!(copy.name().unwrap(), "Mina");
            }
        }
        drop(copy);
        let names = fs::read_dir(&elsewhere).unwrap();
        assert!(names.flatten().all(|f| f.path().extension().is_some()));
        assert_eq!(list_rooms(&elsewhere).unwrap().len(), 3);
    }

    #[test]
    fn bad_files_are_not_imported() {
        let dir = tempdir().unwrap();
        let rooms = dir.path().join("rooms");
        let store = full_room(dir.path());
        let file = dir.path().join("x.moonlight");
        let attempt = |change: &str| {
            store.export(&file).unwrap();
            Connection::open(&file)
                .unwrap()
                .execute_batch(change)
                .unwrap();
            let result = import_room(&rooms, &file);
            let left = fs::read_dir(&rooms).map_or(0, |d| d.count());
            assert_eq!(left, 0, "sobrou algo depois de {change}");
            result.unwrap_err()
        };
        for change in [
            "CREATE TRIGGER t AFTER INSERT ON chat BEGIN DELETE FROM docs; END",
            "CREATE VIEW v AS SELECT 1",
            "UPDATE docs SET title = '[[x]]'",
            "UPDATE docs SET folder = '/a/'",
            "UPDATE images SET bytes = x'00'",
            "UPDATE templates SET source = '{}'",
            "UPDATE sheets SET body = '{}'",
            "DELETE FROM templates",
            "DELETE FROM meta WHERE key = 'key'",
            "UPDATE players SET name = ''",
            "UPDATE proposals SET sheet = 1",
            "UPDATE chat SET body = '{\"Text\":\"' || hex(zeroblob(2000)) || '\"}'",
            "DROP TABLE images",
        ] {
            attempt(change);
        }
        assert!(matches!(
            attempt("PRAGMA user_version = 99"),
            StoreError::Newer
        ));
        assert!(matches!(
            attempt("PRAGMA application_id = 1"),
            StoreError::NotARoom
        ));
        fs::write(&file, "texto qualquer".repeat(400)).unwrap();
        assert!(import_room(&rooms, &file).is_err());
        // Um arquivo cortado no meio.
        store.export(&file).unwrap();
        let bytes = fs::read(&file).unwrap();
        fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
        assert!(import_room(&rooms, &file).is_err());
        assert_eq!(fs::read_dir(&rooms).unwrap().count(), 0);
    }
}
