//! “Minhas fichas”: as fichas do jogador, um arquivo para cada, no computador dele.
//!
//! Uma ficha ligada a uma sala guarda a última versão recebida do mestre e, à parte, o
//! que o jogador mudou fora da sessão. Essas mudanças viram uma proposta na volta.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    folders,
    sheet::{
        Change, MAX_SHEET_BYTES, Row, Sheet, SheetError, SheetId, Value,
        template::{MAX_BYTES, Template, TemplateError},
    },
    store::now_ms,
};

const FORMAT: u32 = 1;
const MAX_FILE: u64 = (4 * MAX_SHEET_BYTES + 2 * MAX_BYTES) as u64;
/// Mudanças em uma proposta.
pub const MAX_CHANGES: usize = 2000;

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error("A ficha não foi salva. {}", folders::explain(.0))]
    Io(#[from] io::Error),
    #[error("Este arquivo de ficha está danificado.")]
    Damaged,
    #[error("Esta ficha foi salva por uma versão mais nova do MoonLight-RPG.")]
    Newer,
    #[error(transparent)]
    Sheet(#[from] SheetError),
    #[error(transparent)]
    Template(#[from] TemplateError),
    #[error("São mudanças demais. Entre na sala antes de continuar.")]
    TooManyChanges,
}

type Result<T, E = LibraryError> = std::result::Result<T, E>;

/// Sala de onde a ficha veio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub host: [u8; 32],
    pub room: String,
}

/// Mudança feita fora da sala, com o valor que havia antes dela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposed {
    pub change: Change,
    pub base: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Muda a cada edição, para uma resposta antiga não apagar uma edição nova.
    pub id: u64,
    pub changes: Vec<Proposed>,
}

#[derive(Serialize, Deserialize)]
struct File {
    format: u32,
    sheet: Sheet,
    template: String,
    origin: Option<Origin>,
    draft: Option<Draft>,
    updated: i64,
}

#[derive(Debug, Clone)]
pub struct LocalSheet {
    /// Última versão combinada com o mestre, ou a única, se não há sala.
    sheet: Sheet,
    pub template: Arc<Template>,
    pub origin: Option<Origin>,
    pub draft: Option<Draft>,
    pub updated: i64,
    path: PathBuf,
    /// O disco recusou a última mudança; ela está só na memória.
    unsaved: bool,
}

impl LocalSheet {
    /// Como o jogador vê: com as mudanças que ainda esperam o mestre.
    pub fn shown(&self) -> Sheet {
        let mut sheet = self.sheet.clone();
        for proposed in self.draft.iter().flat_map(|d| &d.changes) {
            // O mestre pode ter apagado a linha enquanto isso.
            let _ = sheet.apply(&self.template, proposed.change.clone());
        }
        sheet
    }

    /// A mesma ficha tem a mesma sala e o mesmo número, seja qual for o arquivo.
    fn key(&self) -> Key {
        (self.origin.as_ref().map(|o| o.host), self.sheet.id)
    }

    pub fn id(&self) -> SheetId {
        self.sheet.id
    }

    pub fn is_from(&self, host: &[u8; 32]) -> bool {
        self.origin.as_ref().is_some_and(|o| o.host == *host)
    }

    /// Grava, e o arquivo acompanha o nome da ficha. O antigo só sai depois.
    fn save(&mut self) -> Result<()> {
        self.unsaved = true;
        let bytes = self.bytes()?;
        let name = self.shown().name;
        if folders::is_named(&self.path, &name) {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?;
            }
            folders::write(&self.path, &bytes)?;
        } else {
            let dir = self.path.parent().unwrap_or(Path::new("."));
            let new = folders::reserve(dir, &name, "json")?;
            if let Err(e) = folders::write(&new, &bytes) {
                let _ = fs::remove_file(new);
                return Err(e.into());
            }
            let old = std::mem::replace(&mut self.path, new);
            // Se não sair agora, vira uma cópia velha, e a mais nova é a que vale.
            let _ = fs::remove_file(old);
        }
        self.unsaved = false;
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        let file = File {
            format: FORMAT,
            sheet: self.sheet.clone(),
            template: self.template.source.clone(),
            origin: self.origin.clone(),
            draft: self.draft.clone(),
            updated: self.updated,
        };
        Ok(serde_json::to_vec_pretty(&file).map_err(io::Error::from)?)
    }

    /// Edição fora da sala. Ficha sem sala muda direto; ligada a uma, vira proposta.
    pub fn edit(&mut self, change: Change) -> Result<()> {
        let mut next = self.clone();
        let mut shown = self.shown();
        let base = shown.current(&self.template, &change);
        shown.apply(&self.template, change.clone())?;
        if self.origin.is_none() {
            next.sheet = shown;
        } else {
            let draft = next.draft.get_or_insert_with(|| Draft {
                id: 0,
                changes: Vec::new(),
            });
            merge(&mut draft.changes, Proposed { change, base });
            draft.id = rand::random();
            if draft.changes.len() > MAX_CHANGES {
                return Err(LibraryError::TooManyChanges);
            }
            if draft.changes.is_empty() {
                next.draft = None;
            }
        }
        next.updated = now_ms();
        *self = next;
        // Se o disco recusar, a mudança continua aqui e é gravada na próxima chance.
        self.save()
    }
}

/// Junta a mudança às anteriores, guardando sempre o valor de antes da primeira.
fn merge(changes: &mut Vec<Proposed>, mut new: Proposed) {
    if let Change::Cell {
        list,
        row,
        column,
        value,
    } = &new.change
    {
        // A linha inteira já é nova: a célula entra nela.
        for old in changes.iter_mut() {
            if let Change::PutRow {
                list: l,
                row: r,
                cells,
            } = &mut old.change
                && (&*l, &*r) == (list, row)
            {
                cells.insert(column.clone(), value.clone());
                return;
            }
        }
    }
    if let Change::RemoveRow { list, row } = &new.change {
        let place = Some((list.as_str(), *row));
        let mut created_here = false;
        changes.retain(|old| {
            created_here |=
                matches!(old.change, Change::PutRow { .. }) && old.change.row() == place;
            old.change.row() != place
        });
        if created_here {
            return;
        }
    }
    if let Some(at) = changes
        .iter()
        .position(|o| o.change.same_place(&new.change))
    {
        new.base = changes.remove(at).base;
        let undone = match &new.change {
            Change::Name(name) => new.base == Some(Value::Text(name.clone())),
            Change::Field { value, .. } | Change::Cell { value, .. } => {
                new.base.as_ref() == Some(value)
            }
            _ => false,
        };
        if undone {
            return;
        }
        changes.insert(at, new);
    } else {
        changes.push(new);
    }
}

pub struct Library {
    dir: PathBuf,
    pub sheets: Vec<LocalSheet>,
    pub problems: Vec<String>,
}

type Key = (Option<[u8; 32]>, SheetId);

impl Library {
    pub fn load(dir: &Path) -> Self {
        let mut library = Self {
            dir: dir.into(),
            sheets: Vec::new(),
            problems: Vec::new(),
        };
        let files = match fs::read_dir(dir) {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return library,
            Err(e) => {
                library.problems.push(format!("Minhas fichas: {e}"));
                return library;
            }
        };
        for path in files.flatten().map(|f| f.path()) {
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            match read(&path) {
                Ok(sheet) => library.sheets.push(sheet),
                Err(e) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    library.problems.push(format!("{name}: {e}"));
                }
            }
        }
        library.drop_twins();
        library.sort();
        library
    }

    /// Dois arquivos da mesma ficha, como os que o OneDrive cria em um conflito: vale o mais
    /// novo, e os dois ficam na pasta.
    fn drop_twins(&mut self) {
        self.sheets.sort_by_key(|s| std::cmp::Reverse(s.updated));
        let mut kept: Vec<LocalSheet> = Vec::new();
        for sheet in self.sheets.drain(..) {
            match kept.iter().find(|k| k.key() == sheet.key()) {
                Some(newer) => self.problems.push(format!(
                    "Há dois arquivos da mesma ficha. O programa usa o mais novo, “{}”, e não mexe em “{}”.",
                    file_name(&newer.path),
                    file_name(&sheet.path)
                )),
                None => kept.push(sheet),
            }
        }
        self.sheets = kept;
    }

    /// Tenta de novo o que o disco recusou. Devolve o primeiro erro.
    pub fn flush(&mut self) -> Result<()> {
        let mut done = Ok(());
        for sheet in self.sheets.iter_mut().filter(|s| s.unsaved) {
            let saved = sheet.save();
            done = done.and(saved);
        }
        done
    }

    /// Última chance ao fechar: guarda em outra pasta o que não entrou nesta. Na próxima
    /// abertura, volta como a versão mais nova da ficha.
    pub fn rescue(&self, dir: &Path) -> Result<()> {
        for sheet in self.sheets.iter().filter(|s| s.unsaved) {
            fs::create_dir_all(dir)?;
            let name = format!("resgate-{:016x}-{}.json", sheet.sheet.id.0, now_ms());
            folders::write(&dir.join(name), &sheet.bytes()?)?;
        }
        Ok(())
    }

    /// Passa a usar outra pasta, que já recebeu os arquivos. O que só estava na memória vai
    /// junto.
    pub fn move_to(&mut self, dir: &Path) -> Result<()> {
        let mut next = Self::load(dir);
        let mut alone = Vec::new();
        for old in self.sheets.drain(..).filter(|s| s.unsaved) {
            match next.sheets.iter_mut().find(|s| s.key() == old.key()) {
                Some(same) => {
                    let path = std::mem::take(&mut same.path);
                    *same = LocalSheet { path, ..old };
                }
                None => alone.push(old),
            }
        }
        *self = next;
        self.sort();
        let mut done = self.flush();
        for sheet in alone {
            done = done.and(self.add(sheet));
        }
        done
    }

    fn sort(&mut self) {
        self.sheets.sort_by_key(|s| s.shown().name.to_lowercase());
    }

    /// Ficha com arquivo novo. O nome vem de outra pessoa às vezes: nunca toma o lugar de um
    /// arquivo que já existe.
    fn add(&mut self, mut local: LocalSheet) -> Result<()> {
        let path = folders::reserve(&self.dir, &local.shown().name, "json")?;
        local.path.clone_from(&path);
        if let Err(e) = local.save() {
            let _ = fs::remove_file(path);
            return Err(e);
        }
        self.sheets.push(local);
        self.sort();
        Ok(())
    }

    /// Ficha nova, sem sala.
    pub fn create(&mut self, mut sheet: Sheet, template: Arc<Template>) -> Result<SheetId> {
        sheet.id = SheetId::random();
        let id = sheet.id;
        let local = LocalSheet {
            sheet: sheet.sanitized(&template)?,
            template,
            origin: None,
            draft: None,
            updated: now_ms(),
            path: PathBuf::new(),
            unsaved: true,
        };
        self.add(local)?;
        Ok(id)
    }

    /// Guarda a versão que o mestre mandou. O que o jogador mudou fora da sala continua
    /// à parte, esperando a resposta.
    pub fn sync(
        &mut self,
        host: [u8; 32],
        room: &str,
        sheet: &Sheet,
        template: &Arc<Template>,
    ) -> Result<()> {
        let origin = Some(Origin {
            host,
            room: room.into(),
        });
        if let Some(local) = self.find(&host, sheet.id) {
            if local.sheet == *sheet && local.origin == origin {
                return Ok(());
            }
            local.sheet = sheet.clone();
            local.template = template.clone();
            local.origin = origin;
            local.updated = now_ms();
            return local.save();
        }
        let local = LocalSheet {
            sheet: sheet.clone(),
            template: template.clone(),
            origin,
            draft: None,
            updated: now_ms(),
            path: PathBuf::new(),
            unsaved: true,
        };
        self.add(local)
    }

    pub fn find(&mut self, host: &[u8; 32], id: SheetId) -> Option<&mut LocalSheet> {
        self.sheets
            .iter_mut()
            .find(|s| s.sheet.id == id && s.is_from(host))
    }

    /// Propostas para enviar ao entrar nesta sala.
    pub fn drafts(&self, host: &[u8; 32]) -> Vec<(SheetId, Draft)> {
        self.sheets
            .iter()
            .filter(|s| s.is_from(host))
            .filter_map(|s| Some((s.sheet.id, s.draft.clone()?)))
            .collect()
    }

    /// O mestre respondeu. Se algo foi recusado, a versão do jogador vira uma cópia
    /// independente; devolve o nome dela.
    pub fn decided(
        &mut self,
        host: &[u8; 32],
        id: SheetId,
        draft: u64,
        refused: u32,
    ) -> Result<Option<String>> {
        let Some(local) = self.find(host, id) else {
            return Ok(None);
        };
        if local.draft.as_ref().is_none_or(|d| d.id != draft) {
            return Ok(None);
        }
        let mut copy = None;
        if refused > 0 {
            let mut mine = local.shown();
            let short: String = mine.name.chars().take(45).collect();
            mine.name = format!("{} (minha)", short.trim());
            let template = local.template.clone();
            copy = Some(mine.name.clone());
            // A cópia vem antes: se falhar, a proposta continua guardada.
            self.create(mine, template)?;
        }
        if let Some(local) = self.find(host, id) {
            local.draft = None;
            local.save()?;
        }
        Ok(copy)
    }

    /// Fichas que o mestre não tem mais viram fichas sem sala.
    pub fn keep_only(&mut self, host: &[u8; 32], present: &[SheetId]) -> Result<()> {
        let gone: Vec<_> = self
            .sheets
            .iter()
            .filter(|s| s.is_from(host) && !present.contains(&s.sheet.id))
            .map(|s| s.sheet.id)
            .collect();
        for id in gone {
            self.unlink(host, id)?;
        }
        Ok(())
    }

    pub fn unlink(&mut self, host: &[u8; 32], id: SheetId) -> Result<()> {
        let Some(local) = self.find(host, id) else {
            return Ok(());
        };
        local.sheet = local.shown();
        local.sheet.id = SheetId::random();
        (local.origin, local.draft) = (None, None);
        local.save()
    }

    pub fn delete(&mut self, at: usize) -> Result<()> {
        fs::remove_file(&self.sheets[at].path)?;
        self.sheets.remove(at);
        Ok(())
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Nome da ficha guardada neste arquivo.
pub(crate) fn name_in(path: &Path) -> Option<String> {
    Some(read(path).ok()?.shown().name)
}

fn read(path: &Path) -> Result<LocalSheet> {
    if fs::metadata(path)?.len() > MAX_FILE {
        return Err(LibraryError::Damaged);
    }
    let bytes = fs::read(path)?;
    let json: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| LibraryError::Damaged)?;
    if json["format"].as_u64().is_some_and(|f| f > FORMAT.into()) {
        return Err(LibraryError::Newer);
    }
    let file: File = serde_json::from_value(json).map_err(|_| LibraryError::Damaged)?;
    let template = Arc::new(Template::parse(&file.template)?);
    Ok(LocalSheet {
        sheet: file.sheet.sanitized(&template)?,
        template,
        origin: file.origin,
        draft: file.draft,
        updated: file.updated,
        path: path.into(),
        unsaved: false,
    })
}

/// Linha nova com identificador sorteado.
pub fn new_row(list: &str) -> Change {
    let row = Row {
        id: rand::random(),
        cells: Default::default(),
    };
    Change::PutRow {
        list: list.into(),
        row: row.id,
        cells: row.cells,
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::sheet::catalog::Catalog;

    const HOST: [u8; 32] = [7; 32];

    fn template() -> Arc<Template> {
        Catalog::built_in()
            .latest(crate::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .clone()
    }

    fn number(field: &str, n: i64) -> Change {
        Change::Field {
            field: field.into(),
            value: Value::Number(n),
        }
    }

    fn get(sheet: &Sheet, field: &str) -> Option<Value> {
        sheet.value(template().field(field).unwrap())
    }

    #[test]
    fn offline_edits_wait_for_the_gm() {
        let dir = tempdir().unwrap();
        let t = template();
        let mut library = Library::load(dir.path());
        let sheet = Sheet::new("Lia", &t).unwrap();
        library.sync(HOST, "Mina", &sheet, &t).unwrap();

        let local = library.find(&HOST, sheet.id).unwrap();
        local.edit(number("for", 14)).unwrap();
        local.edit(number("for", 16)).unwrap();
        local.edit(number("des", 12)).unwrap();
        local.edit(number("des", 10)).unwrap();
        assert!(local.edit(number("for", 99)).is_err());

        // Sobrevive ao fechamento; voltar ao valor de antes não é mudança.
        let mut library = Library::load(dir.path());
        assert!(library.problems.is_empty());
        let (_, draft) = library.drafts(&HOST).remove(0);
        assert_eq!(
            draft.changes,
            [Proposed {
                change: number("for", 16),
                base: Some(Value::Number(10))
            }]
        );

        // O mestre mexe em outra coisa: as duas versões convivem.
        let mut from_gm = sheet.clone();
        from_gm.apply(&t, number("vida", 3)).unwrap();
        library.sync(HOST, "Mina", &from_gm, &t).unwrap();
        let local = library.find(&HOST, sheet.id).unwrap();
        assert_eq!(get(&local.shown(), "for"), Some(Value::Number(16)));
        assert_eq!(get(&local.shown(), "vida"), Some(Value::Number(3)));

        // Resposta a uma versão antiga da proposta não vale.
        library.decided(&HOST, sheet.id, draft.id ^ 1, 1).unwrap();
        assert_eq!(library.drafts(&HOST).len(), 1);
        let copy = library.decided(&HOST, sheet.id, draft.id, 1).unwrap();
        assert_eq!(copy.as_deref(), Some("Lia (minha)"));
        assert!(library.drafts(&HOST).is_empty());
        assert_eq!(library.sheets.len(), 2);
        let kept = library.sheets.iter().find(|s| s.origin.is_none()).unwrap();
        assert_eq!(get(&kept.shown(), "for"), Some(Value::Number(16)));
        let room = library.find(&HOST, sheet.id).unwrap();
        assert_eq!(get(&room.shown(), "for"), Some(Value::Number(10)));
    }

    #[test]
    fn row_edits_are_merged() {
        let dir = tempdir().unwrap();
        let t = template();
        let mut library = Library::load(dir.path());
        let mut sheet = Sheet::new("Lia", &t).unwrap();
        let old = new_row("itens");
        sheet.apply(&t, old.clone()).unwrap();
        let old = old.row().unwrap().1;
        library.sync(HOST, "Mina", &sheet, &t).unwrap();
        let local = library.find(&HOST, sheet.id).unwrap();
        let cell = |row, n| Change::Cell {
            list: "itens".into(),
            row,
            column: "quantidade".into(),
            value: Value::Number(n),
        };
        let remove = |row| Change::RemoveRow {
            list: "itens".into(),
            row,
        };
        let added = new_row("itens");
        let row = added.row().unwrap().1;
        local.edit(added).unwrap();
        local.edit(cell(row, 5)).unwrap();
        assert_eq!(local.draft.as_ref().unwrap().changes.len(), 1);
        local.edit(remove(row)).unwrap();
        assert_eq!(local.draft, None, "criar e apagar não deixa rastro");

        local.edit(cell(old, 7)).unwrap();
        local.edit(remove(old)).unwrap();
        let changes = &local.draft.as_ref().unwrap().changes;
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].change, remove(old));
        assert!(local.shown().rows("itens").is_empty());
    }

    #[test]
    fn one_host_cannot_reach_sheets_of_another() {
        let dir = tempdir().unwrap();
        let t = template();
        let mut library = Library::load(dir.path());
        let sheet = Sheet::new("Lia", &t).unwrap();
        library.sync(HOST, "Mina", &sheet, &t).unwrap();
        let mut fake = sheet.clone();
        fake.name = "Trocada".into();
        library.sync([9; 32], "Outra", &fake, &t).unwrap();
        library.keep_only(&[9; 32], &[]).unwrap();
        let library_again = Library::load(dir.path());
        let mut names: Vec<_> = library_again
            .sheets
            .iter()
            .map(|s| s.shown().name)
            .collect();
        names.sort();
        assert_eq!(names, ["Lia", "Trocada"]);
        assert!(library_again.sheets.iter().any(|s| s.is_from(&HOST)));
    }

    #[test]
    fn damaged_files_are_reported_and_kept() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("x.json"), "{").unwrap();
        fs::write(dir.path().join("y.json"), r#"{"format":9}"#).unwrap();
        let library = Library::load(dir.path());
        assert_eq!((library.sheets.len(), library.problems.len()), (0, 2));
        assert!(library.problems.iter().any(|p| p.contains("mais nova")));
        assert!(dir.path().join("x.json").exists());
    }
}
