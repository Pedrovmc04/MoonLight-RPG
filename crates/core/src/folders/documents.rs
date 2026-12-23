//! Arquivos locais do mestre, ao lado da sala. Não passam pela rede nem pelo SQLite.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use super::{copy_file, explain, reserve, safe_name};
use crate::docs;

pub type Listing = BTreeMap<String, Vec<String>>;

pub fn directory(room: &Path) -> PathBuf {
    room.with_extension("").join("Documentos")
}

pub fn supported(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "pdf" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "avif"
        )
    })
}

pub fn valid_folder(folder: &str) -> bool {
    folder.is_empty()
        || (folder.chars().count() <= docs::MAX_FOLDER
            && folder.split('/').all(|part| safe_name(part) == part))
}

// Não seguir atalhos ou junções que levem para fora da pasta da mesa.
fn checked_dir(parent: &Path, name: &str, create: bool) -> io::Result<PathBuf> {
    let path = parent.join(name);
    if create {
        match fs::create_dir(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_dir() || fs::canonicalize(&path)?.parent() != Some(&fs::canonicalize(parent)?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

fn destination(root: &Path, folder: &str, create: bool) -> io::Result<PathBuf> {
    if !valid_folder(folder) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let table = root.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = table.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let stem = table
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let table = checked_dir(parent, stem, create)?;
    let mut path = checked_dir(&table, "Documentos", create)?;
    for part in folder.split('/').filter(|p| !p.is_empty()) {
        path = checked_dir(&path, part, create)?;
    }
    Ok(path)
}

/// Na primeira escolha de imagem a mesa ainda pode não ter anexos.
pub fn prepare(room: &Path) -> io::Result<PathBuf> {
    destination(&directory(room), "", true)
}

pub fn create_folder(root: &Path, folder: &str) -> Result<(), String> {
    if !valid_folder(folder) || folder.is_empty() {
        return Err("Use um nome válido de pasta do Windows.".into());
    }
    let (parent, name) = folder.rsplit_once('/').unwrap_or(("", folder));
    let parent = destination(root, parent, true).map_err(|e| explain(&e))?;
    fs::create_dir(parent.join(name)).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => "Já existe uma pasta ou arquivo com esse nome.".into(),
        _ => explain(&e),
    })
}

pub fn import(root: &Path, folder: &str, source: &Path) -> Result<PathBuf, String> {
    if !source.is_file() || !supported(source) {
        return Err("Escolha uma imagem ou um PDF.".into());
    }
    let dir = destination(root, folder, true).map_err(|e| explain(&e))?;
    let name = source.file_stem().unwrap_or_default().to_string_lossy();
    let ext = source.extension().unwrap_or_default().to_string_lossy();
    let target = reserve(&dir, &name, &ext).map_err(|e| explain(&e))?;
    if let Err(error) = copy_file(source, &target) {
        let _ = fs::remove_file(target);
        return Err(error);
    }
    Ok(target)
}

pub fn file(root: &Path, folder: &str, name: &str) -> io::Result<PathBuf> {
    if Path::new(name).file_name() != Some(name.as_ref()) || !supported(Path::new(name)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = destination(root, folder, false)?.join(name);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

pub fn delete_file(root: &Path, folder: &str, name: &str) -> Result<(), String> {
    let path = file(root, folder, name).map_err(|e| explain(&e))?;
    fs::remove_file(path).map_err(|e| explain(&e))
}

pub(crate) struct StagedFolder {
    original: PathBuf,
    staging: PathBuf,
}

impl StagedFolder {
    pub(crate) fn restore(self) -> Result<(), String> {
        let saved = self.staging.join("pasta");
        super::rename(&saved, &self.original).map_err(|e| {
            format!(
                "Os arquivos estão em “{}”. {}",
                saved.display(),
                explain(&e)
            )
        })?;
        let _ = fs::remove_dir(&self.staging);
        Ok(())
    }

    pub(crate) fn discard(self) -> Result<(), String> {
        fs::remove_dir_all(&self.staging).map_err(|e| {
            format!(
                "A pasta saiu da lista, mas sobraram arquivos em “{}”. {}",
                self.staging.display(),
                explain(&e)
            )
        })
    }
}

/// Retira a pasta da lista sem destruir os arquivos antes de gravar o banco.
pub(crate) fn stage_folder(root: &Path, folder: &str) -> io::Result<Option<StagedFolder>> {
    if folder.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let original = match destination(root, folder, false) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let canonical_root = fs::canonicalize(root)?;
    let canonical_folder = fs::canonicalize(&original)?;
    if canonical_folder.strip_prefix(canonical_root).ok() != Some(Path::new(folder)) {
        return Ok(None);
    }
    let table = root.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let staging = table.join(format!(
        ".documentos-excluidos-{:016x}",
        rand::random::<u64>()
    ));
    fs::create_dir(&staging)?;
    if let Err(e) = super::rename(&original, &staging.join("pasta")) {
        let _ = fs::remove_dir(&staging);
        return Err(e);
    }
    Ok(Some(StagedFolder { original, staging }))
}

/// Move dentro da mesma mesa. Reserva o nome antes de renomear para não
/// substituir um arquivo existente, inclusive se outra janela acabou de criá-lo.
pub fn move_file(root: &Path, from: &str, name: &str, to: &str) -> Result<(), String> {
    let source = file(root, from, name).map_err(|e| explain(&e))?;
    if from == to {
        return Ok(());
    }
    if !valid_folder(to) {
        return Err("Essa pasta não tem um nome válido no Windows.".into());
    }
    let dir = destination(root, to, true).map_err(|e| explain(&e))?;
    let target = dir.join(name);
    match fs::File::create_new(&target) {
        Ok(reservation) => drop(reservation),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "Já existe “{name}” nessa pasta. O arquivo ficou no lugar de origem."
            ));
        }
        Err(e) => return Err(explain(&e)),
    }
    if let Err(error) = super::rename(&source, &target) {
        let _ = fs::remove_file(&target);
        return Err(explain(&error));
    }
    Ok(())
}

pub fn list(root: &Path) -> io::Result<Listing> {
    let mut listing = Listing::new();
    match destination(root, "", false) {
        Ok(dir) => scan(&dir, "", &mut listing)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    Ok(listing)
}

fn scan(dir: &Path, folder: &str, listing: &mut Listing) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let sub = if folder.is_empty() {
                name.clone()
            } else {
                format!("{folder}/{name}")
            };
            if valid_folder(&sub)
                && let Ok(path) = checked_dir(dir, &name, false)
            {
                scan(&path, &sub, listing)?;
            }
        } else if kind.is_file() && supported(&entry.path()) {
            files.push(name);
        }
    }
    if !folder.is_empty() || !files.is_empty() {
        files.sort_by_cached_key(|name| docs::fold(name));
        listing.insert(folder.into(), files);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        folders::{Folders, copy_all},
        store::EXTENSION,
    };

    #[test]
    fn moving_files_never_replaces_another_copy_or_leaves_the_room() {
        let dir = tempfile::tempdir().unwrap();
        let root = directory(&dir.path().join("Vila.mlroom"));
        let name = "Diário.PDF";
        let original = dir.path().join(name);
        fs::write(&original, b"primeiro").unwrap();
        let source = import(&root, "", &original).unwrap();
        move_file(&root, "", name, "Pistas/Norte").unwrap();
        let target = file(&root, "Pistas/Norte", name).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&target).unwrap(), b"primeiro");
        fs::write(&source, b"outro").unwrap();
        assert!(move_file(&root, "", name, "Pistas/Norte").is_err());
        assert!(move_file(&root, "", name, "../fora").is_err());
        assert!(move_file(&root, "", "../Diário.PDF", "Pistas").is_err());
        assert_eq!(fs::read(&source).unwrap(), b"outro");
        assert_eq!(fs::read(&target).unwrap(), b"primeiro");
        move_file(&root, "", name, "").unwrap();
        move_file(&root, "", name, "Pistas").unwrap();
        move_file(&root, "Pistas/Norte", name, "").unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"primeiro");
        assert!(list(&root).unwrap()["Pistas/Norte"].is_empty());
        assert_eq!(fs::read(&original).unwrap(), b"primeiro");
    }

    #[test]
    fn local_only_keeps_originals_and_separates_tables() {
        let dir = tempfile::tempdir().unwrap();
        let from = Folders {
            root: dir.path().join("Origem"),
        };
        let room = reserve(&from.rooms(), "Mina", EXTENSION).unwrap();
        let root = directory(&room);
        assert!(list(&root).unwrap().is_empty() && !root.exists());
        create_folder(&root, "Vila/Mapas").unwrap();
        assert!(create_folder(&root, "Vila/Mapas").is_err());
        let source = dir.path().join("Baú.PDF");
        fs::write(&source, b"%PDF-1.7").unwrap();
        let first = import(&root, "Vila", &source).unwrap();
        let other = import(&root, "Vila", &source).unwrap();
        assert_ne!(first, other);
        assert_eq!(fs::read(&source).unwrap(), fs::read(&first).unwrap());
        assert_eq!(file(&root, "Vila", "Baú.PDF").unwrap(), first);
        assert_eq!(list(&root).unwrap()["Vila"].len(), 2);
        fs::remove_file(room).unwrap();
        let different = reserve(&from.rooms(), "Mina", EXTENSION).unwrap();
        assert_ne!(directory(&different), root);
        fs::remove_file(different).unwrap();
        let to = Folders {
            root: dir.path().join("Destino"),
        };
        copy_all(&from, &to, |_, _| {}).unwrap();
        let moved = list(&to.rooms().join("Mina/Documentos")).unwrap();
        assert!(moved["Vila/Mapas"].is_empty());
        assert_eq!(list(&root).unwrap(), moved);
    }

    #[test]
    fn ignores_other_formats_and_refuses_paths_outside_room() {
        let dir = tempfile::tempdir().unwrap();
        let root = directory(&dir.path().join("Vila.mlroom"));
        let image = dir.path().join("Mapa.jpg");
        fs::write(&image, b"jpg").unwrap();
        for folder in ["..", "x/../y", "/x", "C:/x", "x\\y", "NUL", "a."] {
            assert!(create_folder(&root, folder).is_err());
            assert!(import(&root, folder, &image).is_err());
        }
        assert!(!root.exists());
        let copy = import(&root, "", &image).unwrap();
        let bad = root.join("atalho.pdf.lnk");
        fs::write(&bad, b"").unwrap();
        assert!(import(&root, "", &bad).is_err());
        assert!(file(&root, "", "../Mapa.jpg").is_err());
        assert!(file(&root, "", "atalho.pdf.lnk").is_err());
        assert_eq!(list(&root).unwrap()[""], ["Mapa.jpg"]);
        assert_eq!(file(&root, "", "Mapa.jpg").unwrap(), copy);
    }
}
