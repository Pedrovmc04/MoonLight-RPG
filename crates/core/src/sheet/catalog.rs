//! Modelos disponíveis: o que vem com o programa e os arquivos da pasta `modelos`.

use std::{collections::BTreeMap, fs, io, path::Path, sync::Arc};

use super::{TemplateRef, template::MAX_BYTES, template::Template};

/// A ficha da quinta edição também é um arquivo de dados, igual aos da pasta.
const FIFTH_EDITION: &str = include_str!("../../../../assets/modelos/quinta-edicao-2024.json");
const LUME: &str = include_str!("../../../../assets/modelos/lume.json");
/// Sistema das salas que nunca escolheram um.
pub const FIRST_SYSTEM: &str = "quinta-edicao-2024";
const MAX_FILES: usize = 100;

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    templates: BTreeMap<TemplateRef, Arc<Template>>,
    /// Arquivos que não puderam ser usados, com o motivo.
    pub problems: Vec<String>,
}

impl Catalog {
    pub fn built_in() -> Self {
        let mut catalog = Self::default();
        for source in [FIFTH_EDITION, LUME] {
            catalog.add(Template::parse(source).expect("os modelos embutidos são testados"));
        }
        catalog
    }

    /// Soma os modelos `*.json` da pasta. Um arquivo ruim não atrapalha os outros.
    pub fn load(dir: &Path) -> Self {
        let mut catalog = Self::built_in();
        let mut files: Vec<_> = match fs::read_dir(dir) {
            Ok(files) => files.flatten().map(|f| f.path()).collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return catalog,
            Err(e) => {
                catalog.problems.push(format!("Pasta de modelos: {e}"));
                return catalog;
            }
        };
        files.retain(|f| {
            f.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        });
        files.sort();
        for path in files.into_iter().take(MAX_FILES) {
            let read = || -> Result<Template, String> {
                let size = fs::metadata(&path).map_err(|e| e.to_string())?.len();
                if size > MAX_BYTES as u64 {
                    return Err(super::template::TemplateError::TooBig.to_string());
                }
                let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
                Template::parse(&text).map_err(|e| e.to_string())
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            match read() {
                Ok(t) => match catalog.templates.get(&t.reference()) {
                    Some(old) if old.source != t.source => catalog.problems.push(format!(
                        "{name}: já existe a versão {} deste modelo. Aumente o número da versão.",
                        t.version
                    )),
                    _ => catalog.add(t),
                },
                Err(e) => catalog.problems.push(format!("{name}: {e}")),
            }
        }
        catalog
    }

    pub fn add(&mut self, template: Template) {
        self.templates
            .insert(template.reference(), Arc::new(template));
    }

    pub fn get(&self, which: &TemplateRef) -> Option<&Arc<Template>> {
        self.templates.get(which)
    }

    /// A versão mais nova de um modelo.
    pub fn latest(&self, id: &str) -> Option<&Arc<Template>> {
        let mut all = self.templates.values().filter(|t| t.id == id);
        all.next_back()
    }

    /// A versão mais nova de cada modelo, para criar fichas.
    pub fn newest(&self) -> Vec<&Arc<Template>> {
        let mut newest: BTreeMap<&str, &Arc<Template>> = BTreeMap::new();
        // As referências já vêm em ordem de versão.
        for template in self.templates.values() {
            newest.insert(&template.id, template);
        }
        newest.into_values().collect()
    }
}
