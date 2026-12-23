//! Onde fica o que a pessoa cria: uma pasta em Documentos, com nomes que ela reconhece.
//!
//! Documentos pode estar no OneDrive ou em outro disco. Por isso nada é sobrescrito, cada
//! cópia é conferida antes de valer, e um arquivo preso por outro programa ganha tempo.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub mod documents;

use crate::{
    library,
    store::{self, EXTENSION, StoreError},
};

/// Folga para o caminho inteiro caber no Windows.
const MAX_NAME: usize = 80;
/// Lembra a pasta e o que já foi copiado para ela.
const MEMORY: &str = "arquivos.json";
const PARTIAL: &str = "parcial";

/// Nome de arquivo aceito pelo Windows.
pub fn safe_name(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '-'
            } else {
                c
            }
        })
        .take(MAX_NAME)
        .collect();
    let plain = plain.trim().trim_end_matches(['.', ' ']);
    if plain.chars().all(|c| c == '.' || c == ' ') {
        return "sem nome".into();
    }
    // Nomes de dispositivo não servem nem com extensão.
    let first = plain.split('.').next().unwrap_or_default().trim_end();
    let first = first.to_uppercase();
    let numbered = first.strip_prefix("COM").or(first.strip_prefix("LPT"));
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&first.as_str())
        || numbered.is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n));
    if device {
        format!("_{plain}")
    } else {
        plain.into()
    }
}

/// O arquivo já tem este nome, talvez com o número que separa homônimos.
pub fn is_named(path: &Path, name: &str) -> bool {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let (stem, name) = (stem.to_lowercase(), safe_name(name).to_lowercase());
    stem.strip_prefix(&name).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix(" (")
                .and_then(|r| r.strip_suffix(')'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn candidates(dir: &Path, name: &str, extension: &str) -> impl Iterator<Item = PathBuf> {
    let (dir, name, extension) = (dir.to_owned(), safe_name(name), extension.to_owned());
    (1..10_000).map(move |n| match n {
        1 => dir.join(format!("{name}.{extension}")),
        n => dir.join(format!("{name} ({n}).{extension}")),
    })
}

/// Cria um arquivo vazio com este nome, ou com um número se o nome já tem dono.
pub fn reserve(dir: &Path, name: &str, extension: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    for path in candidates(dir, name, extension) {
        // Apagar uma sala preserva seus documentos locais. Outra sala de mesmo
        // nome deve ganhar uma pasta própria.
        if extension == EXTENSION && documents::directory(&path).exists() {
            continue;
        }
        match fs::File::create_new(&path) {
            Ok(_) => return Ok(path),
            // Uma pasta com esse nome também responde “acesso negado”.
            Err(_) if path.exists() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Troca de lugar, com paciência: o OneDrive e o antivírus seguram arquivos novos por um
/// instante.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(_) if tries < 6 && from.exists() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Grava por inteiro ou não mexe no que havia.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let done = (|| {
        let mut file = fs::File::create(&temp)?;
        io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        rename(&temp, path)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&temp);
    }
    done
}

/// O que aconteceu, em palavras, e o que dá para fazer.
pub fn explain(e: &io::Error) -> String {
    const OTHER: &str = "Você pode escolher outra pasta em Configurações, Arquivos.";
    let in_use = matches!(e.raw_os_error(), Some(32 | 33));
    let cloud = matches!(e.raw_os_error(), Some(358..=398));
    match e.kind() {
        _ if in_use => {
            "O arquivo está sendo usado por outro programa. Espere um pouco e tente de novo.".into()
        }
        _ if cloud => "Este arquivo está só na nuvem, e o OneDrive não o trouxe. Confira a internet e o OneDrive.".into(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => format!(
            "O Windows não deixou gravar nesta pasta. Pode ser falta de permissão, o “Acesso controlado a pastas” ou outro programa usando o arquivo. {OTHER}"
        ),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            format!("Não há espaço livre no disco. Libere espaço e tente de novo. {OTHER}")
        }
        io::ErrorKind::NotFound => format!(
            "A pasta ou o arquivo não foi encontrado. O disco pode estar desconectado. {OTHER}"
        ),
        _ => format!("Falha ao acessar o disco: {e}"),
    }
}

/// As pastas do que a pessoa cria.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub root: PathBuf,
}

impl Folders {
    pub fn rooms(&self) -> PathBuf {
        self.root.join("Mesas")
    }

    pub fn sheets(&self) -> PathBuf {
        self.root.join("Fichas")
    }

    pub fn templates(&self) -> PathBuf {
        self.root.join("Modelos")
    }

    pub fn exports(&self) -> PathBuf {
        self.root.join("Exportações")
    }

    /// Confere se dá para gravar, criando a pasta se faltar.
    pub fn check(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let probe = self
            .root
            .join(format!("teste-{:08x}.tmp", rand::random::<u32>()));
        fs::write(&probe, b"MoonLight-RPG")?;
        fs::remove_file(probe)
    }

    /// Quantas salas há nela.
    pub fn count(&self) -> usize {
        files(&self.rooms(), EXTENSION).map_or(0, |f| f.len())
    }

    fn empty(&self) -> bool {
        fs::read_dir(&self.root).is_ok_and(|mut d| d.next().is_none())
    }
}

/// Arquivos de uma pasta com esta extensão. Pasta que não existe é pasta vazia.
fn files(dir: &Path, extension: &str) -> io::Result<Vec<PathBuf>> {
    let read = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        read => read?,
    };
    let mut found = Vec::new();
    for file in read {
        let path = file?.path();
        let right = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension));
        if right && path.is_file() {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// Uma cópia combinada. O destino é anotado antes de copiar: se faltar luz no meio, a
/// próxima vez sabe que aquele arquivo já é o desta cópia.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Move {
    #[serde(rename = "para")]
    to: PathBuf,
    #[serde(rename = "pronto")]
    done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    /// Pasta escolhida pela pessoa; sem ela, vale a de Documentos.
    #[serde(rename = "pasta")]
    chosen: Option<PathBuf>,
    /// Última pasta usada, para o caso de Documentos mudar de lugar.
    #[serde(rename = "ultima")]
    last: Option<PathBuf>,
    #[serde(rename = "trazidos")]
    brought: BTreeMap<String, Move>,
    /// Aviso sobre a cópia, até a pessoa fechar.
    #[serde(rename = "aviso")]
    notice: Option<Brought>,
}

/// O que veio da pasta antiga.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brought {
    #[serde(rename = "salas")]
    pub rooms: usize,
    #[serde(rename = "fichas")]
    pub sheets: usize,
    #[serde(rename = "modelos")]
    pub templates: usize,
    /// De onde vieram. Os originais continuam lá.
    #[serde(rename = "de")]
    pub from: Vec<PathBuf>,
}

impl Brought {
    pub fn any(&self) -> bool {
        self.rooms + self.sheets + self.templates > 0
    }
}

/// O que o arquivo é, para saber como copiar e conferir.
#[derive(Clone, Copy, PartialEq)]
enum What {
    Room,
    Sheet,
    Template,
}

/// Memória da pasta em uso e das cópias feitas. Fica com as preferências, não com o
/// conteúdo.
#[derive(Debug, Clone)]
pub struct Place {
    file: PathBuf,
    default: PathBuf,
    notes: Notes,
    /// A memória estava ilegível: a pasta escolhida pode ter sido outra.
    pub forgot: bool,
}

impl Place {
    /// `default` é a pasta de Documentos do MoonLight.
    pub fn load(config: &Path, default: PathBuf) -> Self {
        let file = config.join(MEMORY);
        let mut forgot = false;
        let notes = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                forgot = true;
                let _ = fs::rename(&file, file.with_extension("json.bak"));
                Notes::default()
            }),
            Err(_) => Notes::default(),
        };
        Self {
            file,
            default,
            notes,
            forgot,
        }
    }

    fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        write(&self.file, &serde_json::to_vec_pretty(&self.notes)?)
    }

    pub fn folders(&self) -> Folders {
        let root = match (&self.notes.chosen, &self.notes.last) {
            (Some(chosen), _) => chosen,
            // Documentos mudou de lugar e o conteúdo ficou onde estava.
            (None, Some(last)) if !self.default.exists() && last.exists() => last,
            _ => &self.default,
        };
        Folders { root: root.clone() }
    }

    /// A pasta já foi usada e agora não está no lugar.
    pub fn missing(&self) -> bool {
        (self.notes.chosen.is_some() || self.notes.last.is_some()) && !self.folders().root.exists()
    }

    /// Anota a pasta em uso, depois que ela existe.
    pub fn remember(&mut self) -> io::Result<()> {
        let root = self.folders().root;
        if self.notes.last.as_ref() == Some(&root) || !root.exists() {
            return Ok(());
        }
        self.notes.last = Some(root);
        self.save()
    }

    pub fn notice(&self) -> Option<&Brought> {
        self.notes.notice.as_ref()
    }

    pub fn dismiss(&mut self) -> io::Result<()> {
        self.notes.notice = None;
        self.save()
    }

    pub fn choose(&mut self, root: PathBuf) -> io::Result<()> {
        let before = (self.notes.chosen.take(), self.notes.last.take());
        self.notes.chosen = (root != self.default).then(|| root.clone());
        self.notes.last = Some(root);
        self.save()
            .inspect_err(|_| (self.notes.chosen, self.notes.last) = before)
    }

    /// O que as pastas antigas têm e ainda não veio.
    fn pending(&self, old: &[PathBuf]) -> io::Result<Vec<(What, PathBuf)>> {
        let mut all = Vec::new();
        for dir in old {
            for (what, folder, extension) in [
                (What::Room, "rooms", EXTENSION),
                (What::Sheet, "fichas", "json"),
                (What::Template, "modelos", "json"),
                (What::Template, "modelos/antigos", "json"),
            ] {
                let found = files(&dir.join(folder), extension)?;
                all.extend(found.into_iter().map(|path| (what, path)));
            }
        }
        all.retain(|(_, path)| {
            !self
                .notes
                .brought
                .get(&name_of(path))
                .is_some_and(|m| m.done)
        });
        Ok(all)
    }

    pub fn has_pending(&self, old: &[PathBuf]) -> bool {
        // Se nem der para olhar, a cópia tenta e explica o motivo.
        self.pending(old).map_or(true, |p| !p.is_empty())
    }

    /// Copia o que existe nas pastas antigas. Cada cópia é conferida, e os originais ficam
    /// onde estão. Pode ser interrompida e repetida. Devolve o que não veio, com o motivo.
    pub fn bring(
        &mut self,
        old: &[PathBuf],
        mut step: impl FnMut(usize, usize),
    ) -> io::Result<Vec<String>> {
        let folders = self.folders();
        let pending = self.pending(old)?;
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        folders.check()?;
        let mut problems = Vec::new();
        for (at, (what, from)) in pending.iter().enumerate() {
            step(at + 1, pending.len());
            match self.bring_one(&folders, *what, from) {
                Ok(()) => {}
                // Sem espaço ou sem permissão, os outros também falhariam.
                Err(Failure::Folder(e)) => return Err(e),
                Err(Failure::File(why)) => problems.push(format!("{}: {why}", from.display())),
            }
        }
        self.notes.last = Some(folders.root);
        self.save()?;
        Ok(problems)
    }

    fn bring_one(&mut self, folders: &Folders, what: What, from: &Path) -> Result<(), Failure> {
        let key = name_of(from);
        let to = match self.notes.brought.get(&key) {
            // A cópia tinha ido para outra pasta: começa de novo nesta.
            Some(m) if m.to.starts_with(&folders.root) => m.to.clone(),
            _ => {
                let to = target(folders, what, from)?;
                let planned = Move {
                    to: to.clone(),
                    done: false,
                };
                self.notes.brought.insert(key.clone(), planned);
                self.save()?;
                to
            }
        };
        // Só recebe o nome final o que já foi conferido.
        if !to.exists() {
            let mut partial = to.as_os_str().to_owned();
            partial.push(format!(".{PARTIAL}"));
            let partial = PathBuf::from(partial);
            clear(&partial)?;
            let done = copy(what, from, &partial).and_then(|()| Ok(rename(&partial, &to)?));
            if done.is_err() {
                let _ = fs::remove_file(&partial);
            }
            done?;
        }
        if let Some(m) = self.notes.brought.get_mut(&key) {
            m.done = true;
        }
        let notice = self.notes.notice.get_or_insert_default();
        match what {
            What::Room => notice.rooms += 1,
            What::Sheet => notice.sheets += 1,
            What::Template => notice.templates += 1,
        }
        let base = from.ancestors().find(|a| {
            ["rooms", "fichas", "modelos"]
                .iter()
                .any(|n| a.file_name().is_some_and(|f| f == *n))
        });
        if let Some(base) = base.and_then(Path::parent)
            && !notice.from.iter().any(|f| f == base)
        {
            notice.from.push(base.into());
        }
        self.save()?;
        Ok(())
    }
}

fn name_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Nome legível e livre para o que vem da pasta antiga.
fn target(folders: &Folders, what: What, from: &Path) -> Result<PathBuf, Failure> {
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    let (dir, name, extension) = match what {
        What::Room => {
            let info = store::room_info(from).map_err(|e| Failure::File(e.to_string()))?;
            (folders.rooms(), info.name, EXTENSION)
        }
        What::Sheet => {
            // A ilegível vem com o nome que tinha, para nada ficar para trás.
            let name = library::name_in(from).unwrap_or_else(|| stem.into_owned());
            (folders.sheets(), name, "json")
        }
        What::Template => {
            let old = from.parent().is_some_and(|p| p.ends_with("antigos"));
            let dir = folders.templates();
            let dir = if old { dir.join("antigos") } else { dir };
            (dir, stem.into_owned(), "json")
        }
    };
    fs::create_dir_all(&dir)?;
    candidates(&dir, &name, extension)
        .find(|path| !path.exists())
        .ok_or_else(|| Failure::Folder(io::ErrorKind::AlreadyExists.into()))
}

enum Failure {
    /// Só este arquivo.
    File(String),
    /// A pasta nova não aceita nada.
    Folder(io::Error),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Folder(e)
    }
}

fn copy(what: What, from: &Path, to: &Path) -> Result<(), Failure> {
    match what {
        What::Room => match store::copy_room(from, to) {
            Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::StorageFull => {
                Err(Failure::Folder(e))
            }
            done => done.map_err(|e| Failure::File(e.to_string())),
        },
        What::Sheet | What::Template => {
            let bytes = fs::read(from).map_err(|e| Failure::File(explain(&e)))?;
            write(to, &bytes)?;
            if fs::read(to)? == bytes {
                Ok(())
            } else {
                Err(Failure::File("a cópia saiu diferente do original".into()))
            }
        }
    }
}

/// Traz as preferências de outra pasta, sem trocar as que já existem aqui.
pub fn adopt_settings(old: &Path, config: &Path) -> io::Result<()> {
    for name in ["identity.key", "settings.json", "modelos/rascunho.txt"] {
        let (from, to) = (old.join(name), config.join(name));
        if to.exists() || !from.exists() {
            continue;
        }
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        write(&to, &fs::read(from)?)?;
    }
    Ok(())
}

/// O que há na pasta para onde a pessoa quer ir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Free,
    /// Já tem arquivos do MoonLight, com este número de salas.
    Taken(usize),
}

/// Pasta do MoonLight dentro da que a pessoa escolheu, e se ela está livre.
pub fn destination(
    now: &Folders,
    picked: &Path,
    name: &str,
) -> Result<(Folders, Destination), String> {
    let ours = picked.file_name().is_some_and(|n| n == name) || picked.join("Mesas").is_dir();
    let root = if ours {
        picked.into()
    } else {
        picked.join(name)
    };
    let clean = |path: &Path| {
        let full = fs::canonicalize(path).unwrap_or_else(|_| path.into());
        PathBuf::from(full.to_string_lossy().to_lowercase())
    };
    // A pasta nova pode não existir ainda: vale a de fora dela.
    let there = if root.exists() {
        clean(&root)
    } else {
        clean(picked).join(name.to_lowercase())
    };
    let here = clean(&now.root);
    if there == here {
        return Err("Esta já é a pasta em uso.".into());
    }
    if there.starts_with(&here) || here.starts_with(&there) {
        return Err("Escolha uma pasta que não esteja dentro da atual.".into());
    }
    let folders = Folders { root };
    let state = if folders.root.exists() && !folders.empty() {
        Destination::Taken(folders.count())
    } else {
        Destination::Free
    };
    Ok((folders, state))
}

/// Copia tudo para a pasta nova. Ela só aparece com o nome final depois de conferida; se
/// já existia uma, ela muda de nome e continua ali. Devolve o novo nome dela.
pub fn copy_all(
    from: &Folders,
    to: &Folders,
    mut step: impl FnMut(usize, usize),
) -> Result<Option<PathBuf>, String> {
    let text = |e: io::Error| explain(&e);
    let (Some(parent), Some(name)) = (to.root.parent(), to.root.file_name()) else {
        return Err("Esta pasta não serve.".into());
    };
    let name = name.to_string_lossy();
    let work = parent.join(format!("{name}.{PARTIAL}"));
    fs::create_dir_all(parent).map_err(text)?;
    if work.exists() {
        // Sobra de uma cópia interrompida.
        fs::remove_dir_all(&work).map_err(text)?;
    }
    let done = (|| {
        let staging = Folders { root: work.clone() };
        staging.check().map_err(text)?;
        let mut all = Vec::new();
        walk(&from.root, &mut all, Some(&work)).map_err(text)?;
        for (at, path) in all.iter().enumerate() {
            step(at + 1, all.len());
            let inner = path.strip_prefix(&from.root).map_err(|e| e.to_string())?;
            let target = work.join(inner);
            if let Some(dir) = target.parent() {
                fs::create_dir_all(dir).map_err(text)?;
            }
            copy_file(path, &target).map_err(|why| format!("{}: {why}", inner.display()))?;
        }
        let aside = if to.root.exists() && !to.empty() {
            let aside = (1..)
                .map(|n| match n {
                    1 => parent.join(format!("{name} (anterior)")),
                    n => parent.join(format!("{name} (anterior {n})")),
                })
                .find(|path| !path.exists())
                .ok_or("Esta pasta não serve.")?;
            rename(&to.root, &aside).map_err(text)?;
            Some(aside)
        } else {
            if to.root.exists() {
                fs::remove_dir(&to.root).map_err(text)?;
            }
            None
        };
        if let Err(e) = rename(&work, &to.root) {
            // Desfaz, para nada ficar com nome trocado.
            if let Some(aside) = &aside {
                let _ = rename(aside, &to.root);
            }
            return Err(text(e));
        }
        Ok(aside)
    })();
    if done.is_err() {
        let _ = fs::remove_dir_all(&work);
    }
    done
}

/// Todos os arquivos, sem os restos de trabalho nem os auxiliares do SQLite, que entram
/// junto com a sala.
fn walk(dir: &Path, out: &mut Vec<PathBuf>, destination: Option<&Path>) -> io::Result<()> {
    let read = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        read => read?,
    };
    for entry in read {
        let entry = entry?;
        let (path, kind) = (entry.path(), entry.file_type()?);
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() {
            if !name.starts_with("importando-") {
                // Pastas de documentos podem existir antes do primeiro arquivo.
                let child = destination.map(|d| d.join(&name));
                if let Some(to) = &child {
                    fs::create_dir_all(to)?;
                }
                walk(&path, out, child.as_deref())?;
            }
        } else if kind.is_file() {
            let helper = [".tmp", ".parcial", "-wal", "-shm", "-journal"];
            if !helper.iter().any(|h| name.ends_with(h)) {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if from.extension().is_some_and(|e| e == EXTENSION) {
        match store::copy_room(from, to) {
            Ok(()) => return Ok(()),
            // Danificada ou de versão mais nova: vai como está.
            Err(StoreError::NotARoom | StoreError::Newer) => {
                clear(to).map_err(|e| explain(&e))?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    fs::copy(from, to).map_err(|e| explain(&e))?;
    if same(from, to).map_err(|e| explain(&e))? {
        Ok(())
    } else {
        Err("a cópia saiu diferente do original".into())
    }
}

fn same(a: &Path, b: &Path) -> io::Result<bool> {
    use io::Read;
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    const PIECE: u64 = 1 << 20;
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    let (mut x, mut y) = (Vec::new(), Vec::new());
    loop {
        x.clear();
        y.clear();
        a.by_ref().take(PIECE).read_to_end(&mut x)?;
        b.by_ref().take(PIECE).read_to_end(&mut y)?;
        if x != y {
            return Ok(false);
        }
        if x.is_empty() {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rusqlite::Connection;
    use tempfile::{TempDir, tempdir};

    use super::*;
    use crate::{
        library::Library,
        sheet::{Change, Sheet, catalog::Catalog, template::Template},
        store::{Store, list_rooms, twins},
    };

    const NAME: &str = "MoonLight-RPG";

    fn template() -> Arc<Template> {
        Catalog::built_in().newest()[0].clone()
    }

    /// Um computador com arquivos da versão anterior e uma pasta Documentos com acentos.
    struct Pc {
        dir: TempDir,
    }

    impl Pc {
        fn new() -> Self {
            Self {
                dir: tempdir().unwrap(),
            }
        }

        fn config(&self) -> PathBuf {
            self.dir.path().join("AppData")
        }

        fn documents(&self) -> PathBuf {
            self.dir
                .path()
                .join("OneDrive – José")
                .join("Área de Documentos")
        }

        fn place(&self) -> Place {
            Place::load(&self.config(), self.documents().join(NAME))
        }

        /// Duas salas homônimas, uma ficha, um modelo e a versão antiga dele.
        fn old_files(&self) {
            let rooms = self.config().join("rooms");
            for (file, text) in [("8adb", "um"), ("ce41", "dois")] {
                let store = Store::create(&rooms, "A Mina: parte 1").unwrap();
                store.set_system(text).unwrap();
                let path = store.path().to_owned();
                drop(store);
                fs::rename(path, rooms.join(format!("{file}.{EXTENSION}"))).unwrap();
            }
            let mut library = Library::load(&self.config().join("fichas"));
            let t = template();
            library
                .create(Sheet::new("Lia", &t).unwrap(), t.clone())
                .unwrap();
            let models = self.config().join("modelos");
            fs::create_dir_all(models.join("antigos")).unwrap();
            fs::write(models.join("meu-v2.json"), "{}").unwrap();
            fs::write(models.join("antigos/meu-v1.json"), "{}").unwrap();
            fs::write(models.join("rascunho.txt"), "x").unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<_> = fs::read_dir(dir)
            .map(|d| {
                d.map(|f| f.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        all.sort();
        all
    }

    /// Conteúdo de todos os arquivos, para provar que nada mudou.
    fn picture(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        walk(dir, &mut all, None).unwrap();
        all.sort();
        let read = |p: PathBuf| (p.clone(), fs::read(p).unwrap());
        all.into_iter().map(read).collect()
    }

    #[test]
    fn names_are_readable_and_safe() {
        for (name, file) in [
            ("A Mina: parte 1/2", "A Mina- parte 1-2"),
            ("  Zé Bigode. ", "Zé Bigode"),
            ("...", "sem nome"),
            ("", "sem nome"),
            ("con", "_con"),
            ("Lpt1.txt", "_Lpt1.txt"),
            ("COM10", "COM10"),
            ("Dr. Conrado", "Dr. Conrado"),
            ("a\nb", "a-b"),
        ] {
            assert_eq!(safe_name(name), file);
        }
        assert_eq!(safe_name(&"ã".repeat(200)).chars().count(), MAX_NAME);
        assert!(is_named(Path::new("x/lia (12).json"), "Lia"));
        assert!(!is_named(Path::new("x/Lia (minha).json"), "Lia"));
        assert!(!is_named(Path::new("x/Lia Folhaverde.json"), "Lia"));

        let dir = tempdir().unwrap();
        let first = reserve(dir.path(), "Lia", "json").unwrap();
        fs::write(&first, "minha").unwrap();
        let second = reserve(dir.path(), "LIA", "json").unwrap();
        assert_eq!(second.file_name().unwrap(), "LIA (2).json");
        assert_eq!(fs::read(first).unwrap(), b"minha");
    }

    #[test]
    fn old_files_are_copied_once_and_kept() {
        let pc = Pc::new();
        pc.old_files();
        let old = [pc.config()];
        let before = picture(&pc.config());
        let mut place = pc.place();
        assert!(!place.missing());
        assert!(
            !pc.documents().exists(),
            "a pasta nasce na primeira gravação"
        );
        assert!(place.has_pending(&old));
        assert!(place.bring(&old, |_, _| {}).unwrap().is_empty());

        let folders = place.folders();
        assert_eq!(folders.root, pc.documents().join(NAME));
        assert_eq!(
            names(&folders.rooms()),
            ["A Mina- parte 1 (2).mlroom", "A Mina- parte 1.mlroom"]
        );
        assert_eq!(names(&folders.sheets()), ["Lia.json"]);
        assert_eq!(names(&folders.templates()), ["antigos", "meu-v2.json"]);
        let rooms = list_rooms(&folders.rooms()).unwrap();
        assert!(
            rooms
                .iter()
                .all(|r| r.info.as_ref().unwrap().name == "A Mina: parte 1")
        );
        assert_eq!(Library::load(&folders.sheets()).sheets.len(), 1);
        for (path, bytes) in before {
            assert_eq!(fs::read(&path).unwrap(), bytes, "{}", path.display());
        }

        // Repetir não duplica, nem traz de volta o que a pessoa apagou depois.
        fs::remove_file(folders.sheets().join("Lia.json")).unwrap();
        let mut again = pc.place();
        assert!(!again.has_pending(&old));
        again.bring(&old, |_, _| {}).unwrap();
        assert!(names(&folders.sheets()).is_empty());
        let notice = again.notice().unwrap();
        assert_eq!((notice.rooms, notice.sheets, notice.templates), (2, 1, 2));
        assert_eq!(notice.from, [pc.config()]);
        again.dismiss().unwrap();
        assert!(pc.place().notice().is_none());
    }

    #[test]
    fn an_interrupted_copy_continues_without_duplicates() {
        // Para em cada ponto do caminho, como uma queda de energia.
        for stop in 1..=5 {
            let pc = Pc::new();
            pc.old_files();
            let old = [pc.config()];
            let cut = std::panic::catch_unwind(|| {
                pc.place()
                    .bring(&old, |at, _| assert!(at != stop, "queda"))
                    .unwrap();
            });
            assert!(cut.is_err());
            // Um arquivo pela metade e outro pronto que não chegou a ser anotado.
            let mut place = pc.place();
            fs::create_dir_all(place.folders().rooms()).unwrap();
            for (n, m) in place.notes.brought.values_mut().enumerate() {
                if n == 0 {
                    m.done = false;
                }
            }
            let (_, next) = place.pending(&old).unwrap().pop().unwrap();
            let half = place.folders().root.join("Fichas/Lia.json.parcial");
            fs::create_dir_all(half.parent().unwrap()).unwrap();
            if !half.with_extension("").exists() {
                fs::write(half, "metade").unwrap();
            }
            assert!(next.exists());
            assert!(place.bring(&old, |_, _| {}).unwrap().is_empty());
            let folders = place.folders();
            assert_eq!(names(&folders.rooms()).len(), 2, "parou em {stop}");
            assert_eq!(names(&folders.sheets()), ["Lia.json"]);
            assert_eq!(names(&folders.templates()), ["antigos", "meu-v2.json"]);
            assert_eq!(names(&folders.templates().join("antigos")), ["meu-v1.json"]);
        }
    }

    #[test]
    fn a_room_in_use_or_damaged_waits_and_the_rest_comes() {
        let pc = Pc::new();
        pc.old_files();
        let old = [pc.config()];
        let busy = Store::open(&pc.config().join("rooms/8adb.mlroom")).unwrap();
        fs::write(pc.config().join("rooms/ruim.mlroom"), "não é uma sala").unwrap();
        let mut place = pc.place();
        let problems = place.bring(&old, |_, _| {}).unwrap();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("aberta em outra janela"));
        assert_eq!(names(&place.folders().rooms()).len(), 1);
        drop(busy);
        fs::remove_file(pc.config().join("rooms/ruim.mlroom")).unwrap();
        assert!(place.bring(&old, |_, _| {}).unwrap().is_empty());
        assert_eq!(names(&place.folders().rooms()).len(), 2);
    }

    /// A versão anterior usava WAL: o fim da conversa podia estar no arquivo auxiliar.
    #[test]
    fn what_was_in_the_side_file_comes_along() {
        let pc = Pc::new();
        let rooms = pc.config().join("rooms");
        let store = Store::create(&rooms, "Mina").unwrap();
        let path = store.path().to_owned();
        drop(store);
        let live = Connection::open(&path).unwrap();
        live.pragma_update(None, "journal_mode", "WAL").unwrap();
        live.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        live.execute("INSERT INTO meta VALUES ('system', 'exemplo-minimo')", [])
            .unwrap();
        // Como depois de o programa cair: o auxiliar ficou para trás.
        let crashed = rooms.join("caiu.mlroom");
        fs::copy(&path, &crashed).unwrap();
        fs::copy(rooms.join("Mina.mlroom-wal"), rooms.join("caiu.mlroom-wal")).unwrap();
        drop(live);
        fs::remove_file(path).unwrap();

        let mut place = pc.place();
        assert!(place.bring(&[pc.config()], |_, _| {}).unwrap().is_empty());
        let copy = Store::open(&place.folders().rooms().join("Mina.mlroom")).unwrap();
        assert_eq!(copy.system().unwrap().as_deref(), Some("exemplo-minimo"));
    }

    /// Outro programa segura o arquivo sem dividir, como um antivírus ou o OneDrive.
    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_is_explained_and_waits() {
        use std::os::windows::fs::OpenOptionsExt;
        let pc = Pc::new();
        pc.old_files();
        let old = [pc.config()];
        let hold = |path: PathBuf| {
            fs::File::options()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap()
        };
        let rooms = pc.config().join("rooms");
        let held = hold(rooms.join("8adb.mlroom"));
        let mut place = pc.place();
        let problems = place.bring(&old, |_, _| {}).unwrap();
        assert!(
            problems.len() == 1 && problems[0].contains("outro programa"),
            "{problems:?}"
        );
        let shown = list_rooms(&rooms).unwrap();
        let errors = shown.iter().filter_map(|r| r.info.as_ref().err());
        assert!(
            errors
                .map(|e| e.to_string())
                .all(|e| e.contains("outro programa"))
        );
        drop(held);
        assert!(place.bring(&old, |_, _| {}).unwrap().is_empty());
        assert_eq!(place.folders().count(), 2);

        // Uma ficha presa guarda a mudança na memória e grava depois.
        let sheets = place.folders().sheets();
        let mut library = Library::load(&sheets);
        let held = hold(sheets.join("Lia.json"));
        let t = library.sheets[0].template.clone();
        let mut change = None;
        for field in t.fields() {
            let now = library.sheets[0].shown();
            if let Some(crate::sheet::Value::Text(_)) = now.value(field) {
                change = Some(Change::Field {
                    field: field.id.clone(),
                    value: crate::sheet::Value::Text("novo".into()),
                });
                break;
            }
        }
        let e = library.sheets[0].edit(change.unwrap()).unwrap_err();
        assert!(
            e.to_string().contains("outro programa") || e.to_string().contains("não deixou"),
            "{e}"
        );
        let kept = library.sheets[0].shown();
        drop(held);
        library.flush().unwrap();
        assert_eq!(Library::load(&sheets).sheets[0].shown(), kept);
        assert_eq!(names(&sheets), ["Lia.json"]);
    }

    /// Um arquivo no lugar da pasta impede a gravação, como a falta de permissão.
    #[test]
    fn a_folder_that_refuses_files_loses_nothing() {
        let pc = Pc::new();
        pc.old_files();
        let old = [pc.config()];
        fs::create_dir_all(pc.documents().parent().unwrap()).unwrap();
        fs::write(pc.documents(), "não é uma pasta").unwrap();
        let before = picture(&pc.config().join("rooms"));
        let mut place = pc.place();
        assert!(place.bring(&old, |_, _| {}).is_err());
        assert_eq!(picture(&pc.config().join("rooms")), before);

        // Outra pasta resolve, e o que faltava vem.
        let (to, state) = destination(&place.folders(), pc.dir.path(), NAME).unwrap();
        assert_eq!(state, Destination::Free);
        place.choose(to.root.clone()).unwrap();
        assert!(place.bring(&old, |_, _| {}).unwrap().is_empty());
        assert_eq!(pc.place().folders(), to);
        assert_eq!(to.count(), 2);
    }

    #[test]
    fn errors_say_what_to_do() {
        for (kind, word) in [
            (io::ErrorKind::PermissionDenied, "não deixou"),
            (io::ErrorKind::StorageFull, "espaço"),
            (io::ErrorKind::NotFound, "desconectado"),
        ] {
            let text = explain(&kind.into());
            assert!(
                text.contains(word) && text.contains("Configurações"),
                "{text}"
            );
        }
        assert!(explain(&io::Error::from_raw_os_error(32)).contains("outro programa"));
        assert!(explain(&io::Error::from_raw_os_error(362)).contains("OneDrive"));
    }

    #[test]
    fn a_sheet_file_follows_its_name() {
        let dir = tempdir().unwrap();
        let t = template();
        let mut library = Library::load(dir.path());
        for _ in 0..2 {
            library
                .create(Sheet::new("Lia", &t).unwrap(), t.clone())
                .unwrap();
        }
        assert_eq!(names(dir.path()), ["Lia (2).json", "Lia.json"]);
        let rename = |name: &str| Change::Name(name.into());
        library.sheets[1].edit(rename("Tomé: o ferreiro")).unwrap();
        library.sheets[0].edit(rename("Tomé: o ferreiro")).unwrap();
        assert_eq!(
            names(dir.path()),
            ["Tomé- o ferreiro (2).json", "Tomé- o ferreiro.json"]
        );
        assert_eq!(Library::load(dir.path()).sheets.len(), 2);

        // Cópia de conflito do OneDrive: a mais nova vale, e nada é apagado.
        let conflict = dir.path().join("Tomé- o ferreiro-PC.json");
        fs::copy(dir.path().join("Tomé- o ferreiro.json"), &conflict).unwrap();
        let again = Library::load(dir.path());
        assert_eq!((again.sheets.len(), again.problems.len()), (2, 1));
        assert!(conflict.exists());
    }

    #[test]
    fn a_sheet_the_disk_refused_is_not_lost() {
        let dir = tempdir().unwrap();
        let place = dir.path().join("Fichas");
        let t = template();
        let mut library = Library::load(&place);
        library
            .create(Sheet::new("Lia", &t).unwrap(), t.clone())
            .unwrap();
        // A pasta some e um arquivo toma o lugar: gravar falha.
        fs::remove_dir_all(&place).unwrap();
        fs::write(&place, "").unwrap();
        assert!(library.sheets[0].edit(Change::Name("Nova".into())).is_err());
        assert_eq!(library.sheets[0].shown().name, "Nova");
        assert!(library.flush().is_err());

        let rescue = dir.path().join("resgate");
        library.rescue(&rescue).unwrap();
        assert_eq!(Library::load(&rescue).sheets[0].shown().name, "Nova");

        let other = dir.path().join("Outra");
        library.move_to(&other).unwrap();
        assert_eq!(names(&other), ["Nova.json"]);
        assert_eq!(Library::load(&other).sheets[0].shown().name, "Nova");
    }

    #[test]
    fn a_room_is_one_file_and_conflict_copies_are_noticed() {
        let dir = tempdir().unwrap();
        let store = Store::create(dir.path(), "Mina").unwrap();
        store.set_system("exemplo-minimo").unwrap();
        let room = store.path().to_owned();
        // Com a sala aberta, o arquivo sozinho já tem tudo: é o que a nuvem leva.
        let conflict = dir.path().join("Mina-PC-DA-SALA.mlroom");
        fs::copy(&room, &conflict).unwrap();
        assert!(matches!(Store::open(&room), Err(StoreError::InUse)));
        drop(store);
        assert_eq!(
            names(dir.path()).len(),
            2,
            "sem auxiliares: {:?}",
            names(dir.path())
        );
        let copy = Store::open(&conflict).unwrap();
        assert_eq!(copy.system().unwrap().as_deref(), Some("exemplo-minimo"));
        drop(copy);
        let rooms = list_rooms(dir.path()).unwrap();
        assert_eq!(twins(&rooms).len(), 1);
        assert_eq!(twins(&rooms)[0].len(), 2);
    }

    #[test]
    fn changing_folders_copies_everything_and_checks() {
        let pc = Pc::new();
        pc.old_files();
        let mut place = pc.place();
        place.bring(&[pc.config()], |_, _| {}).unwrap();
        let from = place.folders();
        fs::create_dir_all(from.exports()).unwrap();
        fs::write(from.exports().join("minha.txt"), "x").unwrap();
        fs::write(from.rooms().join("ruim.mlroom"), "não é sala").unwrap();

        assert!(destination(&from, &from.root, NAME).is_err());
        assert!(destination(&from, &from.rooms(), NAME).is_err());
        assert!(destination(&from, from.root.parent().unwrap(), NAME).is_err());

        let disk = pc.dir.path().join("Disco D");
        let (to, state) = destination(&from, &disk, NAME).unwrap();
        assert_eq!((&to.root, state), (&disk.join(NAME), Destination::Free));

        // Uma sala aberta em outra janela impede a troca, e nada fica pela metade.
        let room = list_rooms(&from.rooms()).unwrap().remove(0).path;
        let busy = Store::open(&room).unwrap();
        let why = copy_all(&from, &to, |_, _| {}).unwrap_err();
        assert!(why.contains("aberta em outra janela"), "{why}");
        assert!(names(&disk).is_empty());
        drop(busy);

        // Restos de uma troca interrompida não atrapalham.
        fs::create_dir_all(disk.join("MoonLight-RPG.parcial/Mesas")).unwrap();
        assert_eq!(copy_all(&from, &to, |_, _| {}).unwrap(), None);
        place.choose(to.root.clone()).unwrap();
        assert_eq!(names(&disk), [NAME]);
        assert_eq!(to.count(), from.count());
        assert_eq!(names(&to.sheets()), ["Lia.json"]);
        assert!(to.exports().join("minha.txt").exists());
        assert_eq!(pc.place().folders(), to);
        assert!(!pc.place().has_pending(&[pc.config()]));

        // Voltar: a pasta que estava lá é guardada com outro nome.
        let (back, state) = destination(&to, from.root.parent().unwrap(), NAME).unwrap();
        assert_eq!(state, Destination::Taken(3));
        let aside = copy_all(&to, &back, |_, _| {}).unwrap().unwrap();
        assert!(aside.join("Fichas/Lia.json").exists());
        assert_eq!(names(&back.sheets()), ["Lia.json"]);
    }

    #[test]
    fn settings_come_once_and_never_replace() {
        let pc = Pc::new();
        let old = pc.dir.path().join("dados");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("identity.key"), [7; 32]).unwrap();
        fs::write(old.join("settings.json"), "antigas").unwrap();
        adopt_settings(&old, &pc.config()).unwrap();
        fs::write(pc.config().join("settings.json"), "novas").unwrap();
        adopt_settings(&old, &pc.config()).unwrap();
        let read = |name| fs::read(pc.config().join(name)).unwrap();
        assert_eq!(read("identity.key"), [7; 32]);
        assert_eq!(read("settings.json"), b"novas");
        assert_eq!(fs::read(old.join("settings.json")).unwrap(), b"antigas");
    }

    #[test]
    fn documents_that_move_or_vanish_are_noticed() {
        let pc = Pc::new();
        pc.old_files();
        let mut place = pc.place();
        place.bring(&[pc.config()], |_, _| {}).unwrap();
        let used = place.folders();
        // O Windows passou a apontar Documentos para outro lugar, vazio.
        let elsewhere = pc.dir.path().join("Outro").join(NAME);
        let moved = Place::load(&pc.config(), elsewhere.clone());
        assert_eq!(moved.folders(), used);
        // A pasta sumiu, como um disco externo desligado.
        fs::rename(pc.documents(), pc.dir.path().join("fora")).unwrap();
        assert!(pc.place().missing());
    }
}
