//! Fichas: valores preenchidos, contas e mudanças. O que cada ficha tem vem do
//! [`Template`]; aqui nada conhece um sistema de RPG específico.

pub mod catalog;
pub mod formula;
pub mod template;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    dice::Expr,
    model::{clean_name, is_deceptive},
};
use formula::{Formula, Lookup};
use template::{Field, Kind, List, RollTemplate, Template};

pub const MAX_SHEET_NAME: usize = 60;
pub const MAX_ROWS: usize = 200;
/// Tamanho de uma ficha inteira, em JSON.
pub const MAX_SHEET_BYTES: usize = 192 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SheetId(pub u64);

impl SheetId {
    pub fn random() -> Self {
        Self(rand::random())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TemplateRef {
    pub id: String,
    pub version: u32,
}

impl Template {
    pub fn reference(&self) -> TemplateRef {
        TemplateRef {
            id: self.id.clone(),
            version: self.version,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    Number(i64),
    Text(String),
    Flag(bool),
}

impl Value {
    fn number(&self) -> i64 {
        match self {
            Self::Number(n) => *n,
            Self::Flag(on) => i64::from(*on),
            Self::Text(_) => 0,
        }
    }
}

pub type Values = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: u32,
    pub cells: Values,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    pub id: SheetId,
    pub name: String,
    pub template: TemplateRef,
    /// Só o que foi preenchido; o resto vale o padrão do modelo.
    pub values: Values,
    pub lists: BTreeMap<String, Vec<Row>>,
}

/// Uma mudança pequena, para duas pessoas editarem campos diferentes sem se atropelar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Name(String),
    Field {
        field: String,
        value: Value,
    },
    Cell {
        list: String,
        row: u32,
        column: String,
        value: Value,
    },
    /// Cria a linha ou troca o conteúdo dela.
    PutRow {
        list: String,
        row: u32,
        cells: Values,
    },
    RemoveRow {
        list: String,
        row: u32,
    },
}

impl Change {
    /// Se as duas mexem no mesmo lugar.
    pub fn same_place(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Name(_), Self::Name(_)) => true,
            (Self::Field { field: a, .. }, Self::Field { field: b, .. }) => a == b,
            (
                Self::Cell {
                    list: l1,
                    row: r1,
                    column: c1,
                    ..
                },
                Self::Cell {
                    list: l2,
                    row: r2,
                    column: c2,
                    ..
                },
            ) => (l1, r1, c1) == (l2, r2, c2),
            _ => {
                self.row().is_some()
                    && self.row() == other.row()
                    && !self.is_cell()
                    && !other.is_cell()
            }
        }
    }

    pub fn row(&self) -> Option<(&str, u32)> {
        match self {
            Self::Cell { list, row, .. }
            | Self::PutRow { list, row, .. }
            | Self::RemoveRow { list, row } => Some((list, *row)),
            _ => None,
        }
    }

    pub fn is_cell(&self) -> bool {
        matches!(self, Self::Cell { .. })
    }
}

/// Qual rolagem da ficha.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RollRef {
    Field(String),
    Row { list: String, row: u32, roll: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum SheetError {
    #[error("Escolha um nome de 1 a {MAX_SHEET_NAME} caracteres para a ficha.")]
    BadName,
    #[error("Esse campo não existe na ficha.")]
    UnknownField,
    #[error("O valor de “{0}” não é válido.")]
    BadValue(String),
    #[error("Essa linha não existe mais na ficha.")]
    UnknownRow,
    #[error("A lista chegou ao limite de {MAX_ROWS} linhas.")]
    TooManyRows,
    #[error("A ficha passou do tamanho máximo.")]
    TooBig,
    #[error("Não há o que rolar em “{0}”. Preencha os dados primeiro.")]
    NothingToRoll(String),
    #[error("Esta ficha é de outro modelo.")]
    WrongTemplate,
}

type Result<T, E = SheetError> = std::result::Result<T, E>;

/// Valor de fábrica do campo. Contas não guardam valor.
pub fn default_value(kind: &Kind) -> Option<Value> {
    Some(match kind {
        Kind::Number { default, .. } | Kind::Choice { default, .. } => Value::Number(*default),
        Kind::Text { .. } | Kind::Dice => Value::Text(String::new()),
        Kind::Check { default } => Value::Flag(*default),
        Kind::Test { .. } => Value::Number(0),
        Kind::Calc { .. } => return None,
    })
}

/// Confere o valor contra o modelo e devolve a forma limpa.
fn check_value(field: &Field, value: Value) -> Result<Value> {
    let bad = || SheetError::BadValue(field.name.clone());
    match (&field.kind, value) {
        (Kind::Number { min, max, .. }, Value::Number(n)) if (*min..=*max).contains(&n) => {
            Ok(Value::Number(n))
        }
        (Kind::Choice { options, .. }, Value::Number(n))
            if options.iter().any(|o| o.value == n) =>
        {
            Ok(Value::Number(n))
        }
        (Kind::Test { levels, .. }, Value::Number(n)) if (0..=i64::from(*levels)).contains(&n) => {
            Ok(Value::Number(n))
        }
        (Kind::Check { .. }, Value::Flag(on)) => Ok(Value::Flag(on)),
        (Kind::Text { limit, long }, Value::Text(text)) => {
            let text: String = text
                .chars()
                .filter(|c| (*long && *c == '\n') || !is_deceptive(*c))
                .collect();
            if text.chars().count() > *limit {
                return Err(bad());
            }
            Ok(Value::Text(text))
        }
        (Kind::Dice, Value::Text(text)) if text.trim().is_empty() => Ok(Value::Text(String::new())),
        (Kind::Dice, Value::Text(text)) => {
            let expr = Expr::parse(&text).map_err(|_| bad())?;
            if expr.mode() != crate::dice::Mode::Normal {
                return Err(bad());
            }
            Ok(Value::Text(expr.to_string()))
        }
        _ => Err(bad()),
    }
}

fn check_cells(list: &List, cells: Values) -> Result<Values> {
    cells
        .into_iter()
        .map(|(id, value)| {
            let column = list.column(&id).ok_or(SheetError::UnknownField)?;
            Ok((id, check_value(column, value)?))
        })
        .collect()
}

impl Sheet {
    pub fn new(name: &str, template: &Template) -> Result<Self> {
        Ok(Self {
            id: SheetId::random(),
            name: clean_name(name, MAX_SHEET_NAME).ok_or(SheetError::BadName)?,
            template: template.reference(),
            values: Values::new(),
            lists: BTreeMap::new(),
        })
    }

    pub fn value(&self, field: &Field) -> Option<Value> {
        self.values
            .get(&field.id)
            .cloned()
            .or_else(|| default_value(&field.kind))
    }

    pub fn rows(&self, list: &str) -> &[Row] {
        self.lists.get(list).map_or(&[], Vec::as_slice)
    }

    pub fn row(&self, list: &str, id: u32) -> Option<&Row> {
        self.rows(list).iter().find(|r| r.id == id)
    }

    /// Valida e aplica. Em erro, a ficha fica como estava.
    pub fn apply(&mut self, template: &Template, change: Change) -> Result<()> {
        if self.template != template.reference() {
            return Err(SheetError::WrongTemplate);
        }
        let before = self.clone();
        let result = self.apply_unchecked_size(template, change);
        if result.is_ok() && self.bytes() <= MAX_SHEET_BYTES {
            return Ok(());
        }
        *self = before;
        result.and(Err(SheetError::TooBig))
    }

    fn apply_unchecked_size(&mut self, template: &Template, change: Change) -> Result<()> {
        let find = |id: &str| template.list(id).ok_or(SheetError::UnknownField);
        match change {
            Change::Name(name) => {
                self.name = clean_name(&name, MAX_SHEET_NAME).ok_or(SheetError::BadName)?;
            }
            Change::Field { field, value } => {
                let spec = template.field(&field).ok_or(SheetError::UnknownField)?;
                self.values.insert(field, check_value(spec, value)?);
            }
            Change::Cell {
                list,
                row,
                column,
                value,
            } => {
                let spec = find(&list)?.column(&column);
                let value = check_value(spec.ok_or(SheetError::UnknownField)?, value)?;
                let rows = self.lists.get_mut(&list).into_iter().flatten();
                let row = rows.into_iter().find(|r| r.id == row);
                row.ok_or(SheetError::UnknownRow)?
                    .cells
                    .insert(column, value);
            }
            Change::PutRow { list, row, cells } => {
                let cells = check_cells(find(&list)?, cells)?;
                let rows = self.lists.entry(list).or_default();
                match rows.iter().position(|r| r.id == row) {
                    Some(at) => rows[at].cells = cells,
                    None if rows.len() >= MAX_ROWS => return Err(SheetError::TooManyRows),
                    None => rows.push(Row { id: row, cells }),
                }
            }
            Change::RemoveRow { list, row } => {
                find(&list)?;
                let rows = self.lists.get_mut(&list).ok_or(SheetError::UnknownRow)?;
                let before = rows.len();
                rows.retain(|r| r.id != row);
                if rows.len() == before {
                    return Err(SheetError::UnknownRow);
                }
            }
        }
        Ok(())
    }

    fn bytes(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |v| v.len())
    }

    /// Reconstrói uma ficha vinda de fora: só passa o que o modelo aceita.
    pub fn sanitized(self, template: &Template) -> Result<Self> {
        let mut clean = Self {
            id: self.id,
            name: clean_name(&self.name, MAX_SHEET_NAME).ok_or(SheetError::BadName)?,
            template: template.reference(),
            values: Values::new(),
            lists: BTreeMap::new(),
        };
        for (id, value) in self.values {
            if let Some(field) = template.field(&id)
                && let Ok(value) = check_value(field, value)
            {
                clean.values.insert(id, value);
            }
        }
        for (id, rows) in self.lists {
            let Some(list) = template.list(&id) else {
                continue;
            };
            let mut kept: Vec<Row> = Vec::new();
            for row in rows.into_iter().take(MAX_ROWS) {
                if kept.iter().any(|r| r.id == row.id) {
                    continue;
                }
                let cells = row.cells.into_iter().filter_map(|(id, value)| {
                    let value = check_value(list.column(&id)?, value).ok()?;
                    Some((id, value))
                });
                kept.push(Row {
                    id: row.id,
                    cells: cells.collect(),
                });
            }
            clean.lists.insert(id, kept);
        }
        if clean.bytes() > MAX_SHEET_BYTES {
            return Err(SheetError::TooBig);
        }
        Ok(clean)
    }

    /// A mesma ficha em outro modelo, em geral uma versão mais nova do seu, e o nome do
    /// que ela perde. Nada muda até alguém guardar o resultado.
    pub fn converted(&self, old: &Template, new: &Template) -> Result<(Self, Vec<String>)> {
        let next = self.clone().sanitized(new)?;
        let mut lost = Vec::new();
        for field in old.fields() {
            if let Some(value) = self.values.get(&field.id)
                && Some(value) != default_value(&field.kind).as_ref()
                && next.values.get(&field.id) != Some(value)
            {
                lost.push(field.name.clone());
            }
        }
        for list in old.lists() {
            let (rows, kept) = (self.rows(&list.id), next.rows(&list.id));
            for column in &list.columns {
                let gone = |row: &Row| {
                    let value = row.cells.get(&column.id);
                    let now = kept.iter().find(|r| r.id == row.id);
                    value.is_some()
                        && value != default_value(&column.kind).as_ref()
                        && now.and_then(|r| r.cells.get(&column.id)) != value
                };
                if rows.iter().any(gone) {
                    lost.push(format!("{} de cada {}", column.name, list.item));
                }
            }
        }
        Ok((next, lost))
    }

    /// O que a mudança troca: o valor atual daquele lugar.
    pub fn current(&self, template: &Template, change: &Change) -> Option<Value> {
        match change {
            Change::Name(_) => Some(Value::Text(self.name.clone())),
            Change::Field { field, .. } => self.value(template.field(field)?),
            Change::Cell {
                list, row, column, ..
            } => {
                let spec = template.list(list)?.column(column)?;
                let row = self.row(list, *row)?;
                row.cells
                    .get(column)
                    .cloned()
                    .or_else(|| default_value(&spec.kind))
            }
            Change::PutRow { .. } | Change::RemoveRow { .. } => None,
        }
    }

    /// Monta a rolagem pedida: nome e expressão de dados.
    pub fn roll(&self, template: &Template, which: &RollRef) -> Result<(String, String)> {
        let computed = Computed::new(template, self);
        let (label, text) = match which {
            RollRef::Field(id) => {
                let field = template.field(id).ok_or(SheetError::UnknownField)?;
                let roll = field.roll.as_ref().ok_or(SheetError::UnknownField)?;
                (field.name.clone(), computed.render(self, None, roll))
            }
            RollRef::Row { list, row, roll } => {
                let list = template.list(list).ok_or(SheetError::UnknownField)?;
                let index = self.rows(&list.id).iter().position(|r| r.id == *row);
                let index = index.ok_or(SheetError::UnknownRow)?;
                let roll = list
                    .rolls
                    .get(usize::from(*roll))
                    .ok_or(SheetError::UnknownField)?;
                let title = row_title(list, &self.rows(&list.id)[index]);
                (
                    format!("{title}, {}", roll.name.to_lowercase()),
                    computed.render(self, Some((list, index)), &roll.roll),
                )
            }
        };
        match text {
            Some(text) => Ok((format!("{}: {label}", self.name), text)),
            None => Err(SheetError::NothingToRoll(label)),
        }
    }
}

/// O primeiro texto da linha, ou o nome do item.
pub fn row_title(list: &List, row: &Row) -> String {
    let name = list
        .columns
        .iter()
        .find(|c| matches!(c.kind, Kind::Text { long: false, .. }))
        .and_then(|c| row.cells.get(&c.id));
    match name {
        Some(Value::Text(text)) if !text.trim().is_empty() => text.trim().to_owned(),
        _ => {
            let mut item = list.item.chars();
            item.next()
                .map(|c| c.to_uppercase().chain(item).collect())
                .unwrap_or_default()
        }
    }
}

/// Resultado de todas as contas de uma ficha.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Computed {
    fields: HashMap<String, i64>,
    /// Por lista, uma tabela por linha.
    rows: HashMap<String, Vec<HashMap<String, i64>>>,
}

/// Calcula sob demanda. O modelo já garantiu que não há ciclos.
struct Solver<'a> {
    template: &'a Template,
    sheet: &'a Sheet,
    done: std::cell::RefCell<HashMap<&'a str, i64>>,
}

struct RowScope<'a, 'b> {
    solver: &'b Solver<'a>,
    list: &'a List,
    row: &'a Row,
}

impl<'a> Solver<'a> {
    fn cell(&self, list: &'a List, row: &'a Row, column: &Field) -> i64 {
        match &column.kind {
            Kind::Calc { formula, .. } => formula.eval(&RowScope {
                solver: self,
                list,
                row,
            }),
            kind => row
                .cells
                .get(&column.id)
                .cloned()
                .or_else(|| default_value(kind))
                .map_or(0, |v| v.number()),
        }
    }
}

impl Lookup for Solver<'_> {
    fn field(&self, id: &str) -> i64 {
        if let Some(n) = self.done.borrow().get(id) {
            return *n;
        }
        let Some(field) = self.template.field(id) else {
            return 0;
        };
        let stored = || self.sheet.value(field).map_or(0, |v| v.number());
        let n = match &field.kind {
            Kind::Calc { formula, .. } => formula.eval(self),
            Kind::Test { formula, bonus, .. } => formula
                .eval(self)
                .saturating_add(stored().saturating_mul(bonus.eval(self))),
            _ => stored(),
        };
        self.done.borrow_mut().insert(&field.id, n);
        n
    }

    fn sum(&self, list: &str, column: &str) -> i64 {
        let Some(list) = self.template.list(list) else {
            return 0;
        };
        let Some(column) = list.column(column) else {
            return 0;
        };
        self.sheet.rows(&list.id).iter().fold(0i64, |sum, row| {
            sum.saturating_add(self.cell(list, row, column))
        })
    }
}

impl Lookup for RowScope<'_, '_> {
    fn field(&self, id: &str) -> i64 {
        match self.list.column(id) {
            Some(column) => self.solver.cell(self.list, self.row, column),
            None => self.solver.field(id),
        }
    }

    fn sum(&self, list: &str, column: &str) -> i64 {
        self.solver.sum(list, column)
    }
}

/// Valores já prontos servem para as expressões das rolagens.
struct Ready<'a> {
    computed: &'a Computed,
    row: Option<&'a HashMap<String, i64>>,
}

impl Lookup for Ready<'_> {
    fn field(&self, id: &str) -> i64 {
        self.row
            .and_then(|r| r.get(id))
            .or_else(|| self.computed.fields.get(id))
            .copied()
            .unwrap_or(0)
    }

    fn sum(&self, list: &str, column: &str) -> i64 {
        let rows = self.computed.rows.get(list).into_iter().flatten();
        rows.filter_map(|r| r.get(column))
            .fold(0i64, |a, b| a.saturating_add(*b))
    }
}

impl Computed {
    pub fn new(template: &Template, sheet: &Sheet) -> Self {
        let solver = Solver {
            template,
            sheet,
            done: Default::default(),
        };
        let fields = template
            .fields()
            .map(|f| (f.id.clone(), solver.field(&f.id)))
            .collect();
        let rows = template
            .lists()
            .map(|list| {
                let rows = sheet.rows(&list.id).iter().map(|row| {
                    let cells = list.columns.iter();
                    cells
                        .map(|c| (c.id.clone(), solver.cell(list, row, c)))
                        .collect()
                });
                (list.id.clone(), rows.collect())
            })
            .collect();
        Self { fields, rows }
    }

    pub fn get(&self, id: &str) -> i64 {
        self.fields.get(id).copied().unwrap_or(0)
    }

    /// `row` é a posição da linha, não o identificador.
    pub fn cell(&self, list: &str, row: usize, column: &str) -> i64 {
        self.rows
            .get(list)
            .and_then(|rows| rows.get(row)?.get(column))
            .copied()
            .unwrap_or(0)
    }

    pub fn eval(&self, row: Option<(&str, usize)>, formula: &Formula) -> i64 {
        formula.eval(&Ready {
            computed: self,
            row: row.and_then(|(list, i)| self.rows.get(list)?.get(i)),
        })
    }

    /// Expressão de dados pronta, com os valores desta ficha.
    pub fn render(
        &self,
        sheet: &Sheet,
        row: Option<(&List, usize)>,
        roll: &RollTemplate,
    ) -> Option<String> {
        let cells = row.and_then(|(list, i)| sheet.rows(&list.id).get(i));
        let dice = |id: &str| {
            let value = cells
                .and_then(|r| r.cells.get(id))
                .or_else(|| sheet.values.get(id));
            match value {
                Some(Value::Text(text)) => text.clone(),
                _ => String::new(),
            }
        };
        roll.render(|f| self.eval(row.map(|(l, i)| (l.id.as_str(), i)), f), dice)
    }
}

/// Número com as casas do campo: 25 com uma casa é “2,5”.
pub fn show_number(n: i64, decimals: u8) -> String {
    if decimals == 0 {
        return n.to_string();
    }
    let unit = 10u64.pow(decimals.into());
    let (whole, part) = (n.unsigned_abs() / unit, n.unsigned_abs() % unit);
    let sign = if n < 0 { "-" } else { "" };
    if part == 0 {
        format!("{sign}{whole}")
    } else {
        let digits = format!("{part:0width$}", width = usize::from(decimals));
        format!("{sign}{whole},{}", digits.trim_end_matches('0'))
    }
}

/// Texto de um valor para mostrar diferenças.
pub fn show_value(field: Option<&Field>, value: &Value) -> String {
    match (field.map(|f| &f.kind), value) {
        (_, Value::Text(text)) if text.is_empty() => "vazio".into(),
        (_, Value::Text(text)) => text.clone(),
        (_, Value::Flag(on)) => if *on { "sim" } else { "não" }.into(),
        (Some(Kind::Number { decimals, .. }), Value::Number(n)) => show_number(*n, *decimals),
        (Some(Kind::Choice { options, .. }), Value::Number(n)) => options
            .iter()
            .find(|o| o.value == *n)
            .map_or_else(|| n.to_string(), |o| o.name.clone()),
        (Some(Kind::Test { names, .. }), Value::Number(n)) => usize::try_from(*n)
            .ok()
            .and_then(|n| names.get(n).cloned())
            .unwrap_or_else(|| format!("nível {n}")),
        (_, Value::Number(n)) => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use catalog::Catalog;

    fn fifth() -> Arc<Template> {
        Catalog::built_in()
            .latest(crate::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .clone()
    }

    fn minimal() -> Template {
        Template::parse(include_str!(
            "../../../../assets/modelos/exemplo-minimo.json"
        ))
        .unwrap()
    }

    fn set(field: &str, n: i64) -> Change {
        Change::Field {
            field: field.into(),
            value: Value::Number(n),
        }
    }

    fn text(field: &str, text: &str) -> Change {
        Change::Field {
            field: field.into(),
            value: Value::Text(text.into()),
        }
    }

    fn filled(t: &Template, changes: impl IntoIterator<Item = Change>) -> Sheet {
        let mut sheet = Sheet::new("Lia", t).unwrap();
        for change in changes {
            sheet.apply(t, change).unwrap();
        }
        sheet
    }

    #[test]
    fn a_blank_fifth_edition_sheet_has_the_basic_numbers() {
        let t = fifth();
        let c = Computed::new(&t, &filled(&t, []));
        let got = [
            "mod_for",
            "defesa",
            "iniciativa",
            "proficiencia",
            "percepcao_passiva",
            "cd_magia",
        ]
        .map(|id| c.get(id));
        assert_eq!(got, [0, 10, 0, 2, 10, 0]);
        assert!(t.credit.contains("System Reference Document 5.2.1"));
    }

    #[test]
    fn fifth_edition_modifiers_and_proficiency() {
        let t = fifth();
        for (score, expected) in [
            (1, -5),
            (8, -1),
            (9, -1),
            (10, 0),
            (11, 0),
            (15, 2),
            (20, 5),
            (30, 10),
        ] {
            let c = Computed::new(&t, &filled(&t, [set("for", score)]));
            assert_eq!(c.get("mod_for"), expected, "Força {score}");
        }
        for (level, expected) in [
            (1, 2),
            (4, 2),
            (5, 3),
            (8, 3),
            (9, 4),
            (13, 5),
            (16, 5),
            (17, 6),
            (20, 6),
        ] {
            let c = Computed::new(&t, &filled(&t, [set("nivel", level)]));
            assert_eq!(c.get("proficiencia"), expected, "nível {level}");
        }
    }

    #[test]
    fn fifth_edition_skills_saves_and_passive_perception() {
        let t = fifth();
        // Nível 5, Sabedoria 14, com proficiência em Percepção e especialização em Furtividade.
        let sheet = filled(
            &t,
            [
                set("nivel", 5),
                set("sab", 14),
                set("des", 18),
                set("percepcao", 1),
                set("furtividade", 2),
                set("res_des", 1),
            ],
        );
        let c = Computed::new(&t, &sheet);
        let got = [
            "percepcao",
            "percepcao_passiva",
            "furtividade",
            "acrobacia",
            "res_des",
            "res_sab",
        ]
        .map(|id| c.get(id));
        assert_eq!(got, [5, 15, 10, 4, 7, 2]);
        let skills = t.sections.iter().find(|s| s.name == "Perícias").unwrap();
        assert_eq!(skills.fields.len(), 18);
    }

    #[test]
    fn fifth_edition_defense_follows_the_armor() {
        let t = fifth();
        let defense = |des, armor, limit, shield| {
            let mut sheet = filled(
                &t,
                [
                    set("des", des),
                    set("armadura", armor),
                    set("limite_des", limit),
                ],
            );
            sheet
                .apply(
                    &t,
                    Change::Field {
                        field: "escudo".into(),
                        value: Value::Flag(shield),
                    },
                )
                .unwrap();
            Computed::new(&t, &sheet).get("defesa")
        };
        assert_eq!(defense(16, 10, 99, false), 13);
        assert_eq!(defense(16, 14, 2, true), 18);
        assert_eq!(defense(8, 14, 2, false), 13);
        assert_eq!(
            defense(8, 18, 0, true),
            20,
            "armadura pesada ignora a penalidade"
        );
    }

    fn cells(cells: &[(&str, Value)]) -> Values {
        cells
            .iter()
            .map(|(k, v)| ((*k).into(), v.clone()))
            .collect()
    }

    #[test]
    fn fifth_edition_attacks_and_spells_roll() {
        let t = fifth();
        let sword = cells(&[
            ("ataque", Value::Text("Espada longa".into())),
            ("dano", Value::Text("1d8".into())),
            ("bonus_dano", Value::Number(1)),
        ]);
        let ray = cells(&[
            ("magia", Value::Text("Raio de Gelo".into())),
            ("rola_ataque", Value::Flag(true)),
            ("efeito", Value::Text("2d8".into())),
        ]);
        let put = |list: &str, row, cells| Change::PutRow {
            list: list.into(),
            row,
            cells,
        };
        let sheet = filled(
            &t,
            [
                set("nivel", 5),
                set("for", 16),
                set("int", 18),
                set("exaustao", 1),
                set("atributo_magia", 4),
                put("ataques", 1, sword),
                put("magias", 2, ray),
                put("ataques", 3, Values::new()),
            ],
        );
        let c = Computed::new(&t, &sheet);
        assert_eq!((c.get("cd_magia"), c.get("ataque_magia")), (15, 7));
        assert_eq!(c.cell("ataques", 0, "acerto"), 6);
        let row = |list: &str, row, roll| {
            let list = list.into();
            sheet.roll(&t, &RollRef::Row { list, row, roll })
        };
        let ok = |a: &str, b: &str| Ok((a.to_owned(), b.to_owned()));
        assert_eq!(
            row("ataques", 1, 0),
            ok("Lia: Espada longa, ataque", "1d20+6-2")
        );
        assert_eq!(row("ataques", 1, 1), ok("Lia: Espada longa, dano", "1d8+4"));
        assert_eq!(
            row("ataques", 1, 2),
            ok("Lia: Espada longa, crítico", "2d8+4")
        );
        assert_eq!(
            row("magias", 2, 0),
            ok("Lia: Raio de Gelo, ataque", "1d20+7-2")
        );
        assert_eq!(row("ataques", 3, 0), ok("Lia: Ataque, ataque", "1d20+6-2"));
        assert_eq!(row("ataques", 9, 0), Err(SheetError::UnknownRow));
        assert!(matches!(row("magias", 2, 9), Err(SheetError::UnknownField)));
        let field = |id: &str| sheet.roll(&t, &RollRef::Field(id.into())).unwrap().1;
        assert_eq!(field("atletismo"), "1d20+3-2");
        assert_eq!(field("res_des"), "1d20-2");
        assert_eq!(field("mod_int"), "1d20+4-2");
        let nothing = sheet.roll(&t, &RollRef::Field("morte".into())).unwrap();
        assert_eq!(nothing.1, "1d20-2");
    }

    #[test]
    fn fifth_edition_inventory_adds_up() {
        let t = fifth();
        let item = |row, n, kg10| Change::PutRow {
            list: "itens".into(),
            row,
            cells: cells(&[
                ("quantidade", Value::Number(n)),
                ("peso", Value::Number(kg10)),
            ]),
        };
        let c = Computed::new(&t, &filled(&t, [item(1, 3, 5), item(2, 1, 270)]));
        assert_eq!(show_number(c.get("carga"), 1), "28,5");
        assert_eq!(show_number(c.get("carga_max"), 1), "68");
    }

    #[test]
    fn a_second_system_works_without_touching_the_program() {
        let t = minimal();
        let mut sheet = filled(
            &t,
            [
                set("vigor", 3),
                set("correr", 2),
                text("oficio", "Ferreira"),
            ],
        );
        let c = Computed::new(&t, &sheet);
        assert_eq!((c.get("guarda"), c.get("correr")), (6, 7));
        assert_eq!(
            sheet.roll(&t, &RollRef::Field("correr".into())).unwrap(),
            ("Lia: Correr".into(), "2d6+7".into())
        );
        assert_eq!(
            sheet.apply(&t, set("vigor", 6)),
            Err(SheetError::BadValue("Vigor".into()))
        );
        assert_eq!(
            sheet.apply(&fifth(), set("for", 12)),
            Err(SheetError::WrongTemplate)
        );

        // Entra pela pasta de modelos, como faria qualquer pessoa.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), &t.source).unwrap();
        std::fs::write(dir.path().join("b.json"), "{}").unwrap();
        let catalog = Catalog::load(dir.path());
        let newest = catalog.newest();
        let ids: Vec<_> = newest.iter().map(|template| template.id.as_str()).collect();
        assert_eq!(ids, ["exemplo-minimo", "quinta-edicao-2024"]);
        assert_eq!(catalog.problems.len(), 1);
        std::fs::write(
            dir.path().join("c.json"),
            t.source.replace("\"versao\": 1", "\"versao\": 2"),
        )
        .unwrap();
        let catalog = Catalog::load(dir.path());
        assert_eq!(catalog.latest(&t.id).unwrap().version, 2);
        assert!(
            catalog.get(&t.reference()).is_some(),
            "a versão antiga continua servindo"
        );
    }

    #[test]
    fn bad_values_never_enter() {
        let t = fifth();
        let mut sheet = filled(&t, []);
        let before = sheet.clone();
        for bad in [
            set("for", 31),
            set("for", 0),
            set("mod_for", 5),
            set("nada", 5),
            set("furtividade", 3),
            set("limite_des", 7),
            text("for", "10"),
            text("classe", &"a".repeat(121)),
            text("dado_vida", "abc"),
            text("dado_vida", "1d20 vantagem"),
            Change::Name("  ".into()),
            Change::RemoveRow {
                list: "itens".into(),
                row: 1,
            },
        ] {
            assert!(sheet.apply(&t, bad.clone()).is_err(), "{bad:?}");
        }
        assert_eq!(sheet, before);
        for row in 0..MAX_ROWS as u32 {
            sheet
                .apply(
                    &t,
                    Change::PutRow {
                        list: "itens".into(),
                        row,
                        cells: Values::new(),
                    },
                )
                .unwrap();
        }
        assert_eq!(
            sheet.apply(
                &t,
                Change::PutRow {
                    list: "itens".into(),
                    row: 9999,
                    cells: Values::new()
                }
            ),
            Err(SheetError::TooManyRows)
        );
        let long = |row| Change::Cell {
            list: "itens".into(),
            row,
            column: "descricao_item".into(),
            value: Value::Text("a".repeat(8000)),
        };
        let full = (0..MAX_ROWS as u32).find_map(|row| sheet.apply(&t, long(row)).err());
        assert_eq!(full, Some(SheetError::TooBig));

        // De fora, o que não vale é descartado sem perder o resto.
        let mut foreign = filled(&t, [set("for", 12)]);
        foreign.values.insert("mod_for".into(), Value::Number(99));
        foreign.values.insert("des".into(), Value::Number(9999));
        foreign.lists.insert("nada".into(), Vec::new());
        let clean = foreign.sanitized(&t).unwrap();
        assert_eq!(clean.values.len(), 1);
        assert!(clean.lists.is_empty());
    }

    #[test]
    fn numbers_show_decimals_in_portuguese() {
        assert_eq!(show_number(25, 1), "2,5");
        assert_eq!(show_number(-5, 1), "-0,5");
        assert_eq!(show_number(105, 2), "1,05");
        assert_eq!(show_number(20, 1), "2");
    }
}
