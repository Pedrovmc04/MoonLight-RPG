//! Modelo de ficha: um arquivo JSON, separado do programa, que diz quais campos existem,
//! como são calculados e o que se rola. Um modelo é só dados: tudo é conferido ao ler.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::formula::{Dependency, Formula, RESERVED};
use crate::{dice::Expr, model::clean_name};

/// Versão do formato do arquivo, não do modelo.
pub const FORMAT: u32 = 2;
pub const MAX_BYTES: usize = 128 * 1024;
const MAX_SECTIONS: usize = 24;
const MAX_FIELDS: usize = 300;
const MAX_COLUMNS: usize = 24;
const MAX_NAME: usize = 60;
const MAX_HELP: usize = 300;
const MAX_CONDITIONS: usize = 40;
const MAX_ABOUT: usize = 2000;
/// Contas que dependem de contas, no máximo tantas vezes.
const MAX_CHAIN: usize = 32;
/// Maior número que um campo guarda.
pub const LIMIT: i64 = 1_000_000_000;
pub const SHORT_TEXT: usize = 120;
pub const LONG_TEXT: usize = 8000;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TemplateError {
    #[error("O modelo passa de {} KB.", MAX_BYTES / 1024)]
    TooBig,
    #[error("Este modelo foi feito para uma versão mais nova do MoonLight-RPG.")]
    Newer,
    #[error("O modelo não está no formato certo: {0}")]
    Json(String),
    #[error("Erro no modelo: {0}")]
    Invalid(String),
}

fn invalid<T>(text: impl Into<String>) -> Result<T, TemplateError> {
    Err(TemplateError::Invalid(text.into()))
}

/// Nome interno de campo: minúsculas sem acento, números e `_`.
pub fn is_id(text: &str) -> bool {
    text.len() <= 32
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Width {
    #[default]
    Inteira,
    Meia,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(rename = "nome")]
    pub name: String,
    #[serde(rename = "valor")]
    pub value: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Number {
        min: i64,
        max: i64,
        default: i64,
        /// Casas decimais ao mostrar: 1 guarda 25 e mostra 2,5.
        decimals: u8,
        /// Campo que guarda o máximo, mostrado ao lado.
        maximum: Option<String>,
        /// Conta mostrada em destaque acima do número.
        highlight: Option<String>,
    },
    Text {
        limit: usize,
        long: bool,
    },
    Check {
        default: bool,
    },
    Choice {
        options: Vec<Choice>,
        default: i64,
    },
    /// Uma expressão de dados, como `1d8+2`.
    Dice,
    Calc {
        formula: Formula,
        decimals: u8,
    },
    /// Valor com treino: `formula + nível * bonus`.
    Test {
        formula: Formula,
        bonus: Formula,
        levels: u8,
        /// Nome de cada nível, começando pelo zero. Vazio: “nível 1”, “nível 2”…
        names: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub help: String,
    pub kind: Kind,
    pub roll: Option<RollTemplate>,
    /// Não aparece sozinho: outro campo o mostra ou só as contas o usam.
    pub hidden: bool,
    /// Em listas, aparece com a linha fechada.
    pub summary: bool,
}

impl Field {
    /// Pode entrar em contas.
    fn is_numeric(&self) -> bool {
        !matches!(self.kind, Kind::Text { .. } | Kind::Dice)
    }

    fn formulas(&self) -> Vec<&Formula> {
        match &self.kind {
            Kind::Calc { formula, .. } => vec![formula],
            Kind::Test { formula, bonus, .. } => vec![formula, bonus],
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Value(Formula),
    Dice { field: String, critical: bool },
}

/// `1d20 + {forca}`: texto de dados com contas entre chaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollTemplate(Vec<Part>);

impl RollTemplate {
    fn parse(text: &str, is_dice: impl Fn(&str) -> bool) -> Result<Self, TemplateError> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some(end) = rest[start..].find('}').map(|e| start + e) else {
                return invalid(format!("falta “}}” em “{text}”"));
            };
            parts.push(Part::Literal(rest[..start].into()));
            let inner = rest[start + 1..end].trim();
            let (field, critical) = match inner.strip_suffix("|critico") {
                Some(field) => (field.trim(), true),
                None => (inner, false),
            };
            if is_dice(field) {
                if rest[..start].trim_end().ends_with('-') {
                    return invalid(format!("“{text}” subtrai dados de um campo"));
                }
                parts.push(Part::Dice {
                    field: field.into(),
                    critical,
                });
            } else if critical {
                return invalid(format!("“{field}” não é um campo de dados"));
            } else {
                let formula = Formula::parse(field)
                    .map_err(|e| TemplateError::Invalid(format!("em “{text}”, {e}")))?;
                parts.push(Part::Value(formula));
            }
            rest = &rest[end + 1..];
        }
        parts.push(Part::Literal(rest.into()));
        for part in &parts {
            if let Part::Literal(text) = part
                && !text.chars().all(|c| "0123456789d%+- ".contains(c))
            {
                return invalid(format!("“{text}” não é uma rolagem"));
            }
        }
        Ok(Self(parts))
    }

    fn formulas(&self) -> impl Iterator<Item = &Formula> {
        self.0.iter().filter_map(|p| match p {
            Part::Value(f) => Some(f),
            _ => None,
        })
    }

    /// Monta a expressão de dados. Parcelas que valem zero somem.
    /// `None` quando não sobra nada para rolar.
    pub fn render(
        &self,
        value: impl Fn(&Formula) -> i64,
        dice: impl Fn(&str) -> String,
    ) -> Option<String> {
        let mut out = String::new();
        for part in &self.0 {
            let text = match part {
                Part::Literal(text) => {
                    out.push_str(text);
                    continue;
                }
                Part::Value(formula) => match value(formula) {
                    0 => String::new(),
                    n => n.to_string(),
                },
                Part::Dice { field, critical } => {
                    let text = dice(field);
                    match Expr::parse(&text) {
                        Ok(e) if *critical => e.double_dice().map_or(text, |e| e.to_string()),
                        Ok(e) => e.to_string(),
                        Err(_) => String::new(),
                    }
                }
            };
            let end = out.trim_end().len();
            out.truncate(end);
            let sign = out.ends_with(['+', '-']).then(|| out.pop()).flatten();
            out.truncate(out.trim_end().len());
            if text.is_empty() {
                continue;
            }
            let (negative, size) = match text.strip_prefix('-') {
                Some(size) => (true, size),
                None => (false, text.as_str()),
            };
            if negative != (sign == Some('-')) {
                out.push('-');
            } else if !out.trim().is_empty() {
                out.push('+');
            }
            out.push_str(size);
        }
        let out = out.trim();
        (!out.is_empty()).then(|| out.to_owned())
    }
}

/// Botão de rolagem de cada linha de uma lista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRoll {
    pub name: String,
    pub roll: RollTemplate,
    /// Só aparece quando a conta não é zero.
    pub when: Option<Formula>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    pub id: String,
    /// Nome de uma linha, como “ataque”.
    pub item: String,
    pub columns: Vec<Field>,
    pub rolls: Vec<RowRoll>,
}

impl List {
    pub fn column(&self, id: &str) -> Option<&Field> {
        self.columns.iter().find(|c| c.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub width: Width,
    pub fields: Vec<Field>,
    pub list: Option<List>,
}

/// O que o painel do mestre mostra de cada ficha.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelEntry {
    #[serde(rename = "nome")]
    pub name: String,
    #[serde(rename = "campo")]
    pub field: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub id: String,
    pub version: u32,
    pub name: String,
    pub credit: String,
    pub panel: Vec<PanelEntry>,
    pub combat: Combat,
    pub sections: Vec<Section>,
    /// O arquivo como veio, para guardar e enviar.
    pub source: String,
}

/// Como o combate funciona neste sistema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combat {
    /// Campo da ficha que rola a iniciativa, e o nome dela.
    pub initiative: Option<String>,
    pub label: String,
    /// O menor resultado age primeiro.
    pub low_first: bool,
    /// Todos rolam de novo a cada rodada.
    pub each_round: bool,
    /// Campo que desempata.
    pub tie: Option<String>,
    /// O que rola quem não tem ficha. `{iniciativa}` é o ajuste do token.
    pub creature: RollTemplate,
    pub life: Option<String>,
    pub temp: Option<String>,
    pub conditions: Vec<String>,
}

impl Default for Combat {
    /// Sem dizer nada, cada um usa o próprio ajuste, sem dados.
    fn default() -> Self {
        Self {
            initiative: None,
            label: "Iniciativa".into(),
            low_first: false,
            each_round: false,
            tie: None,
            creature: RollTemplate::parse("{iniciativa}", |_| false).expect("é só um campo"),
            life: None,
            temp: None,
            conditions: Vec::new(),
        }
    }
}

fn no(value: &bool) -> bool {
    !value
}

/// O modelo como está no arquivo. O editor mexe nele; quem confere é [`Template::parse`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawTemplate {
    pub formato: u32,
    pub id: String,
    pub versao: u32,
    pub nome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub credito: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub painel: Vec<PanelEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combate: Option<RawCombat>,
    pub secoes: Vec<RawSection>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Maior,
    Menor,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCombat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iniciativa: Option<String>,
    #[serde(default)]
    pub ordem: Order,
    #[serde(default, skip_serializing_if = "no")]
    pub cada_rodada: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desempate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criatura: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vida: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vida_temp: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub condicoes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSection {
    pub nome: String,
    #[serde(default)]
    pub largura: Width,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub campos: Vec<RawField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lista: Option<RawList>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawList {
    pub id: String,
    pub item: String,
    pub colunas: Vec<RawField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rolagens: Vec<RawRowRoll>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRowRoll {
    pub nome: String,
    pub rolagem: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub se: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RawKind {
    #[default]
    Numero,
    Texto,
    Longo,
    Marca,
    Escolha,
    Dados,
    Calculo,
    Teste,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawField {
    pub id: String,
    pub nome: String,
    pub tipo: RawKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detalhe: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ajuda: String,
    #[serde(default, skip_serializing_if = "no")]
    pub oculto: bool,
    #[serde(default, skip_serializing_if = "no")]
    pub resumo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padrao: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub casas: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destaque: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opcoes: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub niveis: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nomes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolagem: Option<String>,
}

impl RawTemplate {
    pub fn read(source: &str) -> Result<Self, TemplateError> {
        // Só mexe no que já passou por todas as conferências.
        Template::parse(source)?;
        let source = source.trim_start_matches('\u{FEFF}');
        serde_json::from_str(source).map_err(|e| TemplateError::Json(e.to_string()))
    }

    pub fn text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("o modelo sempre serializa");
        text.push('\n');
        text
    }
}

#[derive(Deserialize)]
struct FormatOnly {
    formato: u32,
}

fn formula(owner: &str, text: Option<&str>) -> Result<Formula, TemplateError> {
    let Some(text) = text else {
        return invalid(format!("“{owner}” precisa de uma conta"));
    };
    Formula::parse(text).map_err(|e| TemplateError::Invalid(format!("em “{owner}”, {e}")))
}

fn short(what: &str, text: &str, max: usize) -> Result<(), TemplateError> {
    if text.trim().is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        invalid(format!("{what} precisa ter de 1 a {max} caracteres"))
    } else {
        Ok(())
    }
}

/// Lê os campos sem as rolagens, que dependem de saber quais são de dados.
fn read_fields(raw: &[RawField], column: bool) -> Result<Vec<Field>, TemplateError> {
    raw.iter()
        .map(|f| {
            let id = f.id.as_str();
            if !is_id(id) || RESERVED.contains(&id) {
                return invalid(format!("“{id}” não pode ser nome de campo"));
            }
            short(&format!("o nome de “{id}”"), &f.nome, MAX_NAME)?;
            if f.detalhe.chars().count() > MAX_NAME || f.ajuda.chars().count() > MAX_HELP {
                return invalid(format!("os textos de “{id}” são longos demais"));
            }
            let decimals = f.casas.unwrap_or(0);
            if decimals > 3 {
                return invalid(format!("“{id}” pede mais de 3 casas"));
            }
            let used = [
                (
                    "min, max ou maximo",
                    f.min.is_some() || f.max.is_some() || f.maximo.is_some(),
                    f.tipo == RawKind::Numero,
                ),
                (
                    "formula",
                    f.formula.is_some(),
                    matches!(f.tipo, RawKind::Calculo | RawKind::Teste),
                ),
                (
                    "bonus, niveis ou nomes",
                    f.bonus.is_some() || f.niveis.is_some() || !f.nomes.is_empty(),
                    f.tipo == RawKind::Teste,
                ),
                ("opcoes", !f.opcoes.is_empty(), f.tipo == RawKind::Escolha),
            ];
            if let Some((what, ..)) = used.iter().find(|(_, used, allowed)| *used && !allowed) {
                return invalid(format!("“{id}” não aceita {what}"));
            }
            let kind = match f.tipo {
                RawKind::Numero => {
                    let (min, max) = (f.min.unwrap_or(0), f.max.unwrap_or(9999));
                    let default = f.padrao.unwrap_or(0.clamp(min.min(max), max));
                    if min < -LIMIT || max > LIMIT || !(min..=max).contains(&default) {
                        return invalid(format!("os limites de “{id}” não fecham"));
                    }
                    Kind::Number {
                        min,
                        max,
                        default,
                        decimals,
                        maximum: f.maximo.clone(),
                        highlight: f.destaque.clone(),
                    }
                }
                RawKind::Texto => Kind::Text {
                    limit: SHORT_TEXT,
                    long: false,
                },
                RawKind::Longo => Kind::Text {
                    limit: LONG_TEXT,
                    long: true,
                },
                RawKind::Marca => Kind::Check {
                    default: f.padrao.unwrap_or(0) != 0,
                },
                RawKind::Escolha => {
                    let mut seen = HashSet::new();
                    if !(2..=40).contains(&f.opcoes.len()) {
                        return invalid(format!("“{id}” precisa de 2 a 40 opções"));
                    }
                    for option in &f.opcoes {
                        short(&format!("cada opção de “{id}”"), &option.name, MAX_NAME)?;
                        if !seen.insert(option.value) || option.value.abs() > LIMIT {
                            return invalid(format!("“{id}” tem valores de opção inválidos"));
                        }
                    }
                    let default = f.padrao.unwrap_or(f.opcoes[0].value);
                    if !seen.contains(&default) {
                        return invalid(format!("o padrão de “{id}” não é uma opção"));
                    }
                    Kind::Choice {
                        options: f.opcoes.clone(),
                        default,
                    }
                }
                RawKind::Dados => Kind::Dice,
                RawKind::Calculo => Kind::Calc {
                    formula: formula(id, f.formula.as_deref())?,
                    decimals,
                },
                RawKind::Teste if column => {
                    return invalid(format!("“{id}” não pode ser um teste dentro de uma lista"));
                }
                RawKind::Teste => {
                    let levels = f.niveis.unwrap_or(1);
                    if !(1..=4).contains(&levels) {
                        return invalid(format!("“{id}” precisa de 1 a 4 níveis"));
                    }
                    if !f.nomes.is_empty() && f.nomes.len() != usize::from(levels) + 1 {
                        return invalid(format!(
                            "“{id}” precisa de {} nomes de nível, contando o zero",
                            levels + 1
                        ));
                    }
                    for name in &f.nomes {
                        short(&format!("cada nível de “{id}”"), name, MAX_NAME)?;
                    }
                    Kind::Test {
                        formula: formula(id, f.formula.as_deref())?,
                        bonus: formula(id, f.bonus.as_deref())?,
                        levels,
                        names: f.nomes.clone(),
                    }
                }
            };
            if column && (f.maximo.is_some() || f.destaque.is_some() || f.rolagem.is_some()) {
                return invalid(format!(
                    "a coluna “{id}” usa algo que só vale fora de listas"
                ));
            }
            Ok(Field {
                id: id.into(),
                name: f.nome.clone(),
                detail: f.detalhe.clone(),
                help: f.ajuda.clone(),
                kind,
                roll: None,
                hidden: f.oculto,
                summary: f.resumo,
            })
        })
        .collect()
}

impl Template {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        if source.len() > MAX_BYTES {
            return Err(TemplateError::TooBig);
        }
        let source = source.trim_start_matches('\u{FEFF}');
        let json = |e: serde_json::Error| TemplateError::Json(e.to_string());
        // Um formato futuro pode ter campos desconhecidos; o aviso certo vem antes.
        let format: FormatOnly = serde_json::from_str(source).map_err(json)?;
        if format.formato > FORMAT {
            return Err(TemplateError::Newer);
        }
        let raw: RawTemplate = serde_json::from_str(source).map_err(json)?;
        if raw.formato == 0 || raw.versao == 0 {
            return invalid("formato e versao começam em 1");
        }
        if raw.formato == 1 && raw.combate.is_some() {
            return invalid("“combate” precisa do formato 2");
        }
        let id_ok = !raw.id.is_empty()
            && raw.id.len() <= 40
            && raw
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return invalid("o id do modelo usa só minúsculas, números e hífen");
        }
        short("o nome do modelo", &raw.nome, MAX_NAME)?;
        if raw.credito.chars().count() > MAX_ABOUT {
            return invalid("o crédito é longo demais");
        }
        if !(1..=MAX_SECTIONS).contains(&raw.secoes.len()) {
            return invalid(format!("use de 1 a {MAX_SECTIONS} seções"));
        }

        let mut sections = Vec::new();
        for section in &raw.secoes {
            short("o nome de cada seção", &section.nome, MAX_NAME)?;
            let list = match &section.lista {
                None => None,
                Some(list) => {
                    if !is_id(&list.id) || RESERVED.contains(&list.id.as_str()) {
                        return invalid(format!("“{}” não pode ser nome de lista", list.id));
                    }
                    short("o nome do item da lista", &list.item, MAX_NAME)?;
                    if !(1..=MAX_COLUMNS).contains(&list.colunas.len()) || list.rolagens.len() > 6 {
                        return invalid(format!("a lista “{}” é grande demais", list.id));
                    }
                    Some(List {
                        id: list.id.clone(),
                        item: list.item.clone(),
                        columns: read_fields(&list.colunas, true)?,
                        rolls: Vec::new(),
                    })
                }
            };
            sections.push(Section {
                name: section.nome.clone(),
                width: section.largura,
                fields: read_fields(&section.campos, false)?,
                list,
            });
        }
        let mut template = Self {
            id: raw.id,
            version: raw.versao,
            name: raw.nome,
            credit: raw.credito,
            panel: raw.painel,
            combat: Combat::default(),
            sections,
            source: source.to_owned(),
        };
        template.check_names()?;
        template.read_rolls(&raw.secoes)?;
        template.check_references()?;
        template.combat = template.read_combat(raw.combate)?;
        Ok(template)
    }

    fn read_combat(&self, raw: Option<RawCombat>) -> Result<Combat, TemplateError> {
        // Sem a parte de combate, vale o que os nomes dos campos dizem.
        let raw = raw.unwrap_or_else(|| {
            let rolls = self.field("iniciativa").filter(|f| f.roll.is_some());
            let life = self.panel.iter().map(|e| &e.field).find(|id| {
                let kind = self.field(id).map(|f| &f.kind);
                matches!(
                    kind,
                    Some(Kind::Number {
                        maximum: Some(_),
                        ..
                    })
                )
            });
            let temp = life.map(|id| format!("{id}_temp"));
            RawCombat {
                iniciativa: rolls.map(|f| f.id.clone()),
                desempate: rolls.map(|f| f.id.clone()),
                vida: life.cloned(),
                vida_temp: temp.filter(|id| {
                    let kind = self.field(id).map(|f| &f.kind);
                    matches!(kind, Some(Kind::Number { .. }))
                }),
                ..Default::default()
            }
        });
        let known = |id: &str| match self.field(id) {
            Some(field) => Ok(field),
            None => invalid(format!("o combate usa o campo “{id}”, que não existe")),
        };
        let mut combat = Combat {
            low_first: raw.ordem == Order::Menor,
            each_round: raw.cada_rodada,
            ..Default::default()
        };
        if let Some(id) = &raw.iniciativa {
            let field = known(id)?;
            if field.roll.is_none() {
                return invalid(format!(
                    "“{id}” precisa de uma rolagem para ser a iniciativa"
                ));
            }
            combat.label = field.name.clone();
        }
        if let Some(id) = &raw.desempate
            && !known(id)?.is_numeric()
        {
            return invalid(format!("“{id}” não é um número e não desempata"));
        }
        if let Some(id) = &raw.vida
            && !matches!(
                known(id)?.kind,
                Kind::Number {
                    maximum: Some(_),
                    decimals: 0,
                    ..
                }
            )
        {
            return invalid(format!("a vida, “{id}”, precisa ser um número com máximo"));
        }
        if let Some(id) = &raw.vida_temp
            && (raw.vida.is_none() || !matches!(known(id)?.kind, Kind::Number { decimals: 0, .. }))
        {
            return invalid(format!("“{id}” não serve de vida temporária"));
        }
        if let Some(text) = &raw.criatura {
            combat.creature = RollTemplate::parse(text, |_| false)?;
            for formula in combat.creature.formulas() {
                let mut strange = None;
                formula.dependencies(&mut |dep| {
                    if dep != Dependency::Field("iniciativa") {
                        strange = Some(());
                    }
                });
                if strange.is_some() {
                    return invalid("a rolagem das criaturas só conhece “iniciativa”");
                }
            }
            let text = combat.creature.render(|_| 1, |_| String::new());
            if let Err(e) = Expr::parse(&text.unwrap_or_default()) {
                return invalid(format!("a rolagem das criaturas não funciona: {e}"));
            }
        }
        if raw.condicoes.len() > MAX_CONDITIONS {
            return invalid(format!("use no máximo {MAX_CONDITIONS} condições"));
        }
        for (i, name) in raw.condicoes.iter().enumerate() {
            let clean = clean_name(name, MAX_NAME);
            if clean.as_ref() != Some(name) || raw.condicoes[..i].contains(name) {
                return invalid(format!("a condição “{name}” é inválida ou repetida"));
            }
        }
        combat.initiative = raw.iniciativa;
        combat.tie = raw.desempate;
        combat.life = raw.vida;
        combat.temp = raw.vida_temp;
        combat.conditions = raw.condicoes;
        Ok(combat)
    }

    fn check_names(&self) -> Result<(), TemplateError> {
        if self.fields().count() > MAX_FIELDS {
            return invalid(format!("use no máximo {MAX_FIELDS} campos"));
        }
        let mut names = HashSet::new();
        let top = self.fields().map(|f| &f.id);
        for id in top.chain(self.lists().map(|l| &l.id)) {
            if !names.insert(id) {
                return invalid(format!("“{id}” aparece duas vezes"));
            }
        }
        for list in self.lists() {
            let mut columns = HashSet::new();
            for column in &list.columns {
                if names.contains(&column.id) || !columns.insert(&column.id) {
                    return invalid(format!("“{}” aparece duas vezes", column.id));
                }
            }
        }
        Ok(())
    }

    fn read_rolls(&mut self, raw: &[RawSection]) -> Result<(), TemplateError> {
        let dice: HashSet<String> = self
            .fields()
            .filter(|f| f.kind == Kind::Dice)
            .map(|f| f.id.clone())
            .collect();
        for (section, raw) in self.sections.iter_mut().zip(raw) {
            for (field, raw) in section.fields.iter_mut().zip(&raw.campos) {
                if let Some(text) = &raw.rolagem {
                    field.roll = Some(RollTemplate::parse(text, |id| dice.contains(id))?);
                }
            }
            if let (Some(list), Some(raw)) = (&mut section.list, &raw.lista) {
                for roll in &raw.rolagens {
                    short("o nome de cada rolagem", &roll.nome, MAX_NAME)?;
                    let is_dice = |id: &str| {
                        dice.contains(id) || list.column(id).is_some_and(|c| c.kind == Kind::Dice)
                    };
                    list.rolls.push(RowRoll {
                        name: roll.nome.clone(),
                        roll: RollTemplate::parse(&roll.rolagem, is_dice)?,
                        when: roll
                            .se
                            .as_deref()
                            .map(|text| formula(&roll.nome, Some(text)))
                            .transpose()?,
                    });
                }
            }
        }
        // Com valores comuns, cada rolagem precisa ser uma expressão de dados válida.
        let lists = self.lists().flat_map(|l| l.rolls.iter().map(|r| &r.roll));
        for roll in self.fields().filter_map(|f| f.roll.as_ref()).chain(lists) {
            let text = roll.render(|_| 1, |_| "1d6".into()).unwrap_or_default();
            if let Err(e) = Expr::parse(&text) {
                return invalid(format!("a rolagem “{text}” não funciona: {e}"));
            }
        }
        Ok(())
    }

    /// Confere se tudo que é citado existe e se nenhuma conta depende dela mesma.
    fn check_references(&self) -> Result<(), TemplateError> {
        let known = |list: Option<&List>, dep: Dependency| {
            let field = match dep {
                Dependency::Field(id) => list.and_then(|l| l.column(id)).or_else(|| self.field(id)),
                Dependency::Column(l, c) => self.list(l).and_then(|l| l.column(c)),
            };
            match field {
                Some(f) if f.is_numeric() => Ok(()),
                Some(f) => invalid(format!("“{}” não é um número", f.id)),
                None => invalid(match dep {
                    Dependency::Field(id) => format!("o campo “{id}” não existe"),
                    Dependency::Column(l, c) => format!("a coluna “{l}.{c}” não existe"),
                }),
            }
        };
        let check = |list: Option<&List>, formula: &Formula| {
            let mut result = Ok(());
            formula.dependencies(&mut |dep| {
                if result.is_ok() {
                    result = known(list, dep);
                }
            });
            result
        };
        for field in self.fields() {
            let rolls = field.roll.iter().flat_map(RollTemplate::formulas);
            for formula in field.formulas().into_iter().chain(rolls) {
                check(None, formula)?;
            }
            if let Kind::Number {
                maximum, highlight, ..
            } = &field.kind
            {
                for id in maximum.iter().chain(highlight) {
                    known(None, Dependency::Field(id))?;
                }
            }
        }
        for list in self.lists() {
            for formula in list.columns.iter().flat_map(Field::formulas) {
                check(Some(list), formula)?;
            }
            for roll in &list.rolls {
                for formula in roll.roll.formulas().chain(&roll.when) {
                    check(Some(list), formula)?;
                }
            }
        }
        if self.panel.len() > 8 {
            return invalid("o painel aceita até 8 valores");
        }
        for entry in &self.panel {
            short("o nome de cada valor do painel", &entry.name, MAX_NAME)?;
            known(None, Dependency::Field(&entry.field))?;
        }

        let mut depths = HashMap::new();
        for field in self.fields() {
            self.depth(None, field, &mut depths)?;
        }
        for list in self.lists() {
            for column in &list.columns {
                self.depth(Some(list), column, &mut depths)?;
            }
        }
        Ok(())
    }

    /// Quantas contas em cadeia este campo exige. `None` no mapa: ainda em visita.
    fn depth<'a>(
        &'a self,
        list: Option<&'a List>,
        field: &'a Field,
        done: &mut HashMap<*const Field, Option<usize>>,
    ) -> Result<usize, TemplateError> {
        let key = std::ptr::from_ref(field);
        match done.get(&key) {
            Some(Some(depth)) => return Ok(*depth),
            Some(None) => return invalid(format!("“{}” depende dele mesmo", field.id)),
            None => {}
        }
        done.insert(key, None);
        let mut next: Vec<(Option<&List>, &Field)> = Vec::new();
        for formula in field.formulas() {
            formula.dependencies(&mut |dep| match dep {
                Dependency::Field(id) => {
                    let column = list.and_then(|l| l.column(id)).map(|c| (list, c));
                    next.extend(column.or_else(|| self.field(id).map(|f| (None, f))));
                }
                Dependency::Column(l, c) => {
                    let list = self.list(l);
                    next.extend(list.and_then(|l| l.column(c)).map(|c| (list, c)));
                }
            });
        }
        let mut depth = 0;
        for (list, field) in next {
            // A própria visita também para aqui, antes de gastar a pilha.
            depth = depth.max(self.depth(list, field, done)? + 1);
        }
        if depth > MAX_CHAIN {
            return invalid(format!("“{}” depende de contas demais", field.id));
        }
        done.insert(key, Some(depth));
        Ok(depth)
    }

    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.sections.iter().flat_map(|s| &s.fields)
    }

    pub fn lists(&self) -> impl Iterator<Item = &List> {
        self.sections.iter().filter_map(|s| s.list.as_ref())
    }

    pub fn field(&self, id: &str) -> Option<&Field> {
        self.fields().find(|f| f.id == id)
    }

    pub fn list(&self, id: &str) -> Option<&List> {
        self.lists().find(|l| l.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(fields: &str, extra: &str) -> Result<Template, TemplateError> {
        Template::parse(&format!(
            r#"{{"formato":1,"id":"t","versao":1,"nome":"T","secoes":[{{"nome":"S","campos":[{fields}]{extra}}}]}}"#
        ))
    }

    fn calc(id: &str, formula: &str) -> String {
        format!(r#"{{"id":"{id}","nome":"x","tipo":"calculo","formula":"{formula}"}}"#)
    }

    #[track_caller]
    fn fails(result: Result<Template, TemplateError>, why: &str) {
        let text = result.expect_err("deveria falhar").to_string();
        assert!(text.contains(why), "{text}");
    }

    #[test]
    fn refuses_what_does_not_fit() {
        fails(Template::parse("{"), "formato certo");
        fails(Template::parse(&" ".repeat(MAX_BYTES + 1)), "KB");
        fails(
            Template::parse(r#"{"formato":3,"novidade":1}"#),
            "mais nova",
        );
        fails(with(&calc("a", "b + 1"), ""), "não existe");
        fails(with(&calc("max", "1"), ""), "nome de campo");
        fails(with(&calc("a", "exec(1, 2)"), ""), "função");
        fails(
            with(&[calc("a", "1"), calc("a", "2")].join(","), ""),
            "duas vezes",
        );
        fails(
            with(r#"{"id":"a","nome":"x","tipo":"numero","script":"1"}"#, ""),
            "unknown field",
        );
        fails(
            with(
                r#"{"id":"a","nome":"x","tipo":"numero","min":5,"max":1}"#,
                "",
            ),
            "limites",
        );
        fails(
            with(
                r#"{"id":"a","nome":"x","tipo":"texto","rolagem":"1d20+{a}"}"#,
                "",
            ),
            "não é um número",
        );
        fails(
            with(
                r#"{"id":"a","nome":"x","tipo":"numero","rolagem":"abc{a}"}"#,
                "",
            ),
            "rolagem",
        );
        fails(
            with(
                r#"{"id":"a","nome":"x","tipo":"numero","rolagem":"900d6+{a}"}"#,
                "",
            ),
            "não funciona",
        );
    }

    #[test]
    fn refuses_calculations_that_depend_on_themselves() {
        fails(with(&calc("a", "a + 1"), ""), "dele mesmo");
        let ring = [calc("a", "b"), calc("b", "c"), calc("c", "a")].join(",");
        fails(with(&ring, ""), "dele mesmo");
        // Passando por uma lista também.
        let list = format!(
            r#","lista":{{"id":"l","item":"i","colunas":[{}]}}"#,
            calc("c", "a")
        );
        fails(with(&calc("a", "soma(l.c)"), &list), "dele mesmo");

        let chain = |n: usize| {
            (0..n)
                .map(|i| {
                    calc(
                        &format!("a{i}"),
                        &if i == 0 {
                            "1".into()
                        } else {
                            format!("a{}", i - 1)
                        },
                    )
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        assert!(with(&chain(20), "").is_ok());
        fails(with(&chain(80), ""), "contas demais");
    }

    #[test]
    fn rolls_join_signs_and_drop_zeros() {
        let dice = |id: &str| id == "dano";
        let show = |text: &str, value: i64, damage: &str| {
            RollTemplate::parse(text, dice)
                .unwrap()
                .render(|_| value, |_| damage.into())
        };
        assert_eq!(show("1d20 + {x}", 5, "").unwrap(), "1d20+5");
        assert_eq!(show("1d20 + {x}", -2, "").unwrap(), "1d20-2");
        assert_eq!(show("1d20 - {x}", -2, "").unwrap(), "1d20+2");
        assert_eq!(show("1d20 + {x} - {x}", 0, "").unwrap(), "1d20");
        assert_eq!(show("{dano} + {x}", 3, "2d6").unwrap(), "2d6+3");
        assert_eq!(
            show("{dano|critico} + {x}", 3, "1d8+2d6+1").unwrap(),
            "2d8+4d6+1+3"
        );
        assert_eq!(show("{dano} + {x}", 3, "").unwrap(), "3");
        assert_eq!(show("{dano}", 3, ""), None);
        assert!(RollTemplate::parse("1d20 - {dano}", dice).is_err());
        assert!(RollTemplate::parse("1d20 + {x", dice).is_err());
    }

    #[test]
    fn combat_rules_come_from_the_file() {
        let combat = |rules: &str| {
            let text = r#"{"formato":2,"id":"t","versao":1,"nome":"T","combate":{RULES},"secoes":[{"nome":"S","campos":[
                {"id":"pressa","nome":"Pressa","tipo":"numero","rolagem":"1d6 + {pressa}"},
                {"id":"nota","nome":"Nota","tipo":"texto"},
                {"id":"vigor","nome":"Vigor","tipo":"numero","maximo":"pressa"}]}]}"#;
            Template::parse(&text.replace("RULES", rules))
        };
        let good = combat(
            r#""iniciativa":"pressa","ordem":"menor","cada_rodada":true,"criatura":"2d4 - {iniciativa}","vida":"vigor","condicoes":["Zonzo"]"#,
        );
        let rules = good.unwrap().combat;
        assert!(rules.low_first && rules.each_round);
        assert_eq!((&*rules.label, rules.conditions.len()), ("Pressa", 1));
        fails(combat(r#""iniciativa":"nada""#), "não existe");
        fails(combat(r#""iniciativa":"nota""#), "rolagem");
        fails(combat(r#""vida":"pressa""#), "máximo");
        fails(combat(r#""desempate":"nota""#), "desempata");
        fails(combat(r#""criatura":"1d20 + {pressa}""#), "só conhece");
        fails(combat(r#""condicoes":["A","A"]"#), "repetida");
    }

    #[test]
    fn the_file_survives_the_editor() {
        for source in [
            include_str!("../../../../assets/modelos/quinta-edicao-2024.json"),
            include_str!("../../../../assets/modelos/lume.json"),
            include_str!("../../../../assets/modelos/exemplo-minimo.json"),
        ] {
            let raw = RawTemplate::read(source).unwrap();
            let again = Template::parse(&raw.text()).unwrap();
            let mut first = Template::parse(source).unwrap();
            first.source = again.source.clone();
            assert_eq!(first, again);
        }
    }
}
