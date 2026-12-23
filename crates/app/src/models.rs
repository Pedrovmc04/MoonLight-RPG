//! Editor visual de modelos de ficha. Mexe no arquivo do modelo e mostra a ficha pronta ao
//! lado; quem diz se o modelo vale é sempre o núcleo, com a mesma conferência de um
//! arquivo que vem de fora.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{
    ComboBox, DragValue, Label, Popup, PopupCloseBehavior, RichText, ScrollArea, TextEdit, Ui, vec2,
};
use moonlight_core::folders::{self, Folders};
use moonlight_core::{
    docs::fold,
    sheet::{
        Sheet,
        catalog::Catalog,
        formula::RESERVED,
        template::{
            Choice, FORMAT, Order, PanelEntry, RawCombat, RawField, RawKind, RawList, RawRowRoll,
            RawSection, RawTemplate, Template, Width,
        },
    },
};

use crate::{
    design::{COLUMN, Tokens, space},
    desk::{left, row},
    icons::Icon,
    native::{self, Picker},
    sheet_view::{self, Rights, SheetView},
    widgets::{Btn, Kind, bold, confirm, field, message, segmented, title},
};

/// Mudanças seguidas dentro deste tempo voltam juntas no Desfazer.
const TYPING: Duration = Duration::from_millis(900);
const MAX_UNDO: usize = 60;
/// Abaixo desta largura, a prévia fica em outra página.
const SIDE_BY_SIDE: f32 = 820.0;
const DRAFT: &str = "rascunho.txt";
const NAME: usize = 60;
const HELP: usize = 300;
const FORMULA: usize = 400;

const KINDS: [(RawKind, &str); 8] = [
    (RawKind::Numero, "Número"),
    (RawKind::Texto, "Texto curto"),
    (RawKind::Longo, "Texto longo"),
    (RawKind::Marca, "Sim ou não"),
    (RawKind::Escolha, "Escolha"),
    (RawKind::Dados, "Dados"),
    (RawKind::Calculo, "Conta"),
    (RawKind::Teste, "Teste com treino"),
];

fn kind_name(kind: RawKind) -> &'static str {
    let found = KINDS.iter().find(|(k, _)| *k == kind);
    found.map_or("", |(_, name)| name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Part {
    #[default]
    Fields,
    Combat,
    About,
    Preview,
}

/// Campo aberto: seção, se é coluna da lista, e posição.
type Spot = (usize, bool, usize);

struct Draft {
    raw: RawTemplate,
    /// Como estava ao abrir ou no último salvamento.
    saved: RawTemplate,
    /// Nomes internos que as fichas já usam: não mudam mais.
    fixed: HashSet<String>,
    undo: Vec<RawTemplate>,
    changed: Option<Instant>,
    part: Part,
    section: Option<usize>,
    open: Option<Spot>,
    /// O que está errado, na versão atual.
    problem: Option<String>,
    /// A última versão que valeu, para a prévia não piscar.
    preview: Option<(Arc<Template>, Sheet)>,
    view: SheetView,
    rolled: Option<String>,
}

pub struct Models {
    pub catalog: Arc<Catalog>,
    pub folders: Folders,
    /// O rascunho fica com as preferências: ainda não é um modelo.
    drafts: PathBuf,
    draft: Option<Draft>,
    leaving: bool,
    importing: Option<Picker>,
    exporting: Option<(Picker, String)>,
    good: Option<String>,
    error: Option<String>,
}

/// Todos os nomes internos do modelo.
fn ids(raw: &RawTemplate) -> HashSet<String> {
    let mut all = HashSet::new();
    for section in &raw.secoes {
        all.extend(section.campos.iter().map(|f| f.id.clone()));
        if let Some(list) = &section.lista {
            all.insert(list.id.clone());
            all.extend(list.colunas.iter().map(|f| f.id.clone()));
        }
    }
    all
}

fn slug(name: &str, joint: char, empty: &str) -> String {
    let mut out = String::new();
    for c in fold(name).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with(joint) {
            out.push(joint);
        }
    }
    out.truncate(28);
    let out = out.trim_end_matches(joint);
    if out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.into()
    } else {
        format!("{empty}{}{out}", if out.is_empty() { "" } else { "_" })
    }
}

fn unique(base: String, taken: impl Fn(&str) -> bool, joint: char) -> String {
    if !taken(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let next = format!("{base}{joint}{n}");
        if !taken(&next) {
            return next;
        }
        n += 1;
    }
}

fn new_id(raw: &RawTemplate, name: &str, own: Option<&str>) -> String {
    let all = ids(raw);
    let taken = |id: &str| (all.contains(id) && Some(id) != own) || RESERVED.contains(&id);
    unique(slug(name, '_', "campo"), taken, '_')
}

/// Troca um nome interno em uma conta ou rolagem, só como palavra inteira.
fn swap(text: &mut String, old: &str, new: &str) {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find(word) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
        out.push_str(if &rest[..end] == old {
            new
        } else {
            &rest[..end]
        });
        rest = &rest[end..];
    }
    out.push_str(rest);
    *text = out;
}

fn rename(raw: &mut RawTemplate, old: &str, new: &str) {
    let exact = |id: &mut String| {
        if id == old {
            *id = new.into();
        }
    };
    let fix = |f: &mut RawField| {
        exact(&mut f.id);
        f.maximo.iter_mut().chain(&mut f.destaque).for_each(exact);
        for text in [&mut f.formula, &mut f.bonus, &mut f.rolagem] {
            text.iter_mut().for_each(|t| swap(t, old, new));
        }
    };
    for section in &mut raw.secoes {
        section.campos.iter_mut().for_each(fix);
        if let Some(list) = &mut section.lista {
            exact(&mut list.id);
            list.colunas.iter_mut().for_each(fix);
            for roll in &mut list.rolagens {
                swap(&mut roll.rolagem, old, new);
                roll.se.iter_mut().for_each(|t| swap(t, old, new));
            }
        }
    }
    raw.painel.iter_mut().for_each(|e| exact(&mut e.field));
    if let Some(c) = &mut raw.combate {
        for id in [
            &mut c.iniciativa,
            &mut c.desempate,
            &mut c.vida,
            &mut c.vida_temp,
        ] {
            id.iter_mut().for_each(exact);
        }
    }
}

/// O que não combina com o tipo novo sai, senão o modelo não vale.
fn change_kind(f: &mut RawField, kind: RawKind) {
    let old = std::mem::take(f);
    let calc = matches!(kind, RawKind::Calculo | RawKind::Teste);
    *f = RawField {
        id: old.id,
        nome: old.nome,
        tipo: kind,
        detalhe: old.detalhe,
        ajuda: old.ajuda,
        oculto: old.oculto,
        resumo: old.resumo,
        formula: calc.then(|| old.formula.unwrap_or("0".into())),
        rolagem: old.rolagem,
        ..Default::default()
    };
    match kind {
        RawKind::Escolha => {
            f.opcoes = [("Primeira", 0), ("Segunda", 1)]
                .map(|(name, value)| Choice {
                    name: name.into(),
                    value,
                })
                .into();
        }
        RawKind::Teste => {
            f.bonus = Some("1".into());
            f.niveis = Some(1);
        }
        _ => {}
    }
}

/// O que dá para citar em uma conta.
struct Names {
    /// Nome interno, nome na ficha, tipo, se tem rolagem, se tem máximo.
    fields: Vec<(String, String, RawKind, bool, bool)>,
    /// Lista, item, coluna, nome e tipo.
    columns: Vec<(String, String, String, String, RawKind)>,
}

impl Names {
    fn of(raw: &RawTemplate) -> Self {
        let fields = raw.secoes.iter().flat_map(|s| &s.campos).map(|f| {
            let (roll, most) = (f.rolagem.is_some(), f.maximo.is_some());
            (f.id.clone(), f.nome.clone(), f.tipo, roll, most)
        });
        let lists = raw.secoes.iter().filter_map(|s| s.lista.as_ref());
        let columns = lists.flat_map(|l| {
            l.colunas.iter().map(|c| {
                let (list, item) = (l.id.clone(), l.item.clone());
                (list, item, c.id.clone(), c.nome.clone(), c.tipo)
            })
        });
        Self {
            fields: fields.collect(),
            columns: columns.collect(),
        }
    }
}

fn numeric(kind: RawKind) -> bool {
    !matches!(kind, RawKind::Texto | RawKind::Longo | RawKind::Dados)
}

fn small(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
}

fn optional(ui: &mut Ui, label: &str, value: &mut Option<String>, hint: &str) {
    ui.label(label);
    let mut text = value.clone().unwrap_or_default();
    if field(ui, &mut text, hint, FORMULA).changed() {
        *value = (!text.is_empty()).then_some(text);
    }
}

fn number(ui: &mut Ui, label: &str, value: &mut Option<i64>, default: i64) {
    ui.horizontal(|ui| {
        let mut n = value.unwrap_or(default);
        if ui.add(DragValue::new(&mut n)).changed() {
            *value = Some(n);
        }
        ui.label(label);
    });
}

fn choose<'a>(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<String>,
    none: &str,
    options: impl Iterator<Item = (&'a str, &'a str)>,
) {
    ui.label(label);
    let options: Vec<_> = options.collect();
    let shown = value.as_ref().map_or(none.to_owned(), |id| {
        let found = options.iter().find(|(o, _)| o == id);
        found.map_or(id.clone(), |(_, name)| (*name).to_owned())
    });
    ComboBox::from_id_salt(label)
        .selected_text(shown)
        .width(ui.available_width().min(320.0))
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, none);
            for (id, name) in options {
                ui.selectable_value(value, Some(id.to_owned()), name);
            }
        });
}

/// Uma conta ou, com `dice`, uma rolagem com contas entre chaves.
fn formula(
    ui: &mut Ui,
    t: &Tokens,
    label: &str,
    value: &mut Option<String>,
    names: &Names,
    list: Option<&str>,
    dice: bool,
) {
    ui.push_id(label, |ui| {
        optional(
            ui,
            label,
            value,
            if dice {
                "1d20 + {forca}"
            } else {
                "2 * forca + 10"
            },
        );
        let button = Btn::new(Kind::Ghost, "Inserir")
            .icon(Icon::Plus)
            .show(ui, t);
        Popup::menu(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.set_width(240.0);
                let mut put = |ui: &mut Ui, id: &str, name: &str, wrap: bool| {
                    if ui
                        .push_id(id, |ui| Btn::new(Kind::Ghost, name).show(ui, t))
                        .inner
                        .clicked()
                    {
                        let text = value.get_or_insert_default();
                        if !text.is_empty() && !text.ends_with(' ') {
                            text.push(' ');
                        }
                        text.push_str(&if wrap { format!("{{{id}}}") } else { id.into() });
                    }
                };
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    if !dice {
                        for (text, name) in [
                            ("se(a > b, 1, 0)", "Se, então, senão"),
                            ("min(a, b)", "O menor"),
                            ("max(a, b)", "O maior"),
                            ("escolha(n, 1, 2, 3)", "Escolher pelo número"),
                        ] {
                            put(ui, text, name, false);
                        }
                        ui.separator();
                    }
                    for (own, _, id, name, kind) in &names.columns {
                        if Some(own.as_str()) == list
                            && (numeric(*kind) || (dice && *kind == RawKind::Dados))
                        {
                            put(ui, id, name, dice);
                        }
                    }
                    for (id, name, kind, ..) in &names.fields {
                        if numeric(*kind) || (dice && *kind == RawKind::Dados) {
                            put(ui, id, name, dice);
                        }
                    }
                    if !dice {
                        for (own, item, id, name, kind) in &names.columns {
                            if numeric(*kind) {
                                let text = format!("soma({own}.{id})");
                                put(ui, &text, &format!("Soma: {name} de cada {item}"), false);
                            }
                        }
                    }
                });
            });
    });
}

/// O formulário de um campo. Devolve o nome novo quando ele muda.
fn field_form(
    ui: &mut Ui,
    t: &Tokens,
    f: &mut RawField,
    fixed: bool,
    list: Option<&str>,
    names: &Names,
) -> bool {
    ui.label(bold("Nome"));
    let renamed = field(ui, &mut f.nome, "Nome na ficha", NAME).changed();
    small(ui, t, &format!("Nas contas, ele se chama {}.", f.id));
    ui.label("Tipo");
    let mut kind = f.tipo;
    ComboBox::from_id_salt("kind")
        .selected_text(kind_name(kind))
        .width(200.0)
        .show_ui(ui, |ui| {
            for (k, name) in KINDS {
                if list.is_none() || k != RawKind::Teste {
                    ui.selectable_value(&mut kind, k, name);
                }
            }
        });
    if kind != f.tipo {
        change_kind(f, kind);
    }
    if fixed {
        small(
            ui,
            t,
            "Trocar o tipo pode apagar este valor das fichas ao atualizar.",
        );
    }
    match f.tipo {
        RawKind::Numero => {
            number(ui, "menor valor", &mut f.min, 0);
            number(ui, "maior valor", &mut f.max, 9999);
            let least = 0.clamp(f.min.unwrap_or(0).min(9999), f.max.unwrap_or(9999).max(0));
            number(ui, "valor inicial", &mut f.padrao, least);
            if list.is_none() {
                let own = f.id.clone();
                let others = || {
                    let all = names.fields.iter();
                    let all = all.filter(|(id, _, kind, ..)| numeric(*kind) && *id != own);
                    all.map(|(id, name, ..)| (id.as_str(), name.as_str()))
                };
                choose(
                    ui,
                    "Máximo mostrado ao lado",
                    &mut f.maximo,
                    "Nenhum",
                    others(),
                );
                choose(
                    ui,
                    "Conta em destaque",
                    &mut f.destaque,
                    "Nenhuma",
                    others(),
                );
            }
        }
        RawKind::Marca => {
            let mut on = f.padrao.unwrap_or(0) != 0;
            if ui.checkbox(&mut on, "Começa marcado").changed() {
                f.padrao = Some(on.into());
            }
        }
        RawKind::Escolha => options(ui, t, f),
        RawKind::Calculo | RawKind::Teste => {
            formula(ui, t, "Conta", &mut f.formula, names, list, false);
            if f.tipo == RawKind::Teste {
                formula(
                    ui,
                    t,
                    "Bônus por nível de treino",
                    &mut f.bonus,
                    names,
                    list,
                    false,
                );
                let mut levels = f.niveis.unwrap_or(1);
                ui.horizontal(|ui| {
                    ui.add(DragValue::new(&mut levels).range(1..=4));
                    ui.label("níveis de treino");
                });
                if Some(levels) != f.niveis {
                    f.niveis = Some(levels);
                    if !f.nomes.is_empty() {
                        f.nomes.resize(usize::from(levels) + 1, "Nível".into());
                    }
                }
                let mut named = !f.nomes.is_empty();
                if ui.checkbox(&mut named, "Dar nome a cada nível").changed() {
                    let all = (0..=levels).map(|n| format!("Nível {n}"));
                    f.nomes = if named { all.collect() } else { Vec::new() };
                }
                for (i, name) in f.nomes.iter_mut().enumerate() {
                    ui.push_id(i, |ui| field(ui, name, "Nome do nível", NAME));
                }
            }
        }
        RawKind::Texto | RawKind::Longo | RawKind::Dados => {}
    }
    if matches!(f.tipo, RawKind::Numero | RawKind::Calculo) {
        let mut places = f.casas.unwrap_or(0);
        ui.horizontal(|ui| {
            if ui.add(DragValue::new(&mut places).range(0..=3)).changed() {
                f.casas = (places > 0).then_some(places);
            }
            ui.label("casas depois da vírgula");
        });
    }
    if list.is_none() {
        formula(
            ui,
            t,
            "Rolagem ao clicar",
            &mut f.rolagem,
            names,
            None,
            true,
        );
    } else {
        ui.checkbox(&mut f.resumo, "Mostrar com a linha fechada");
    }
    ui.label("Detalhe ao lado do nome");
    field(ui, &mut f.detalhe, "Opcional", NAME);
    ui.label("Ajuda ao passar o mouse");
    field(ui, &mut f.ajuda, "Opcional", HELP);
    ui.checkbox(&mut f.oculto, "Escondido: só as contas usam");
    renamed && !fixed
}

fn options(ui: &mut Ui, t: &Tokens, f: &mut RawField) {
    ui.label("Opções e o valor de cada uma nas contas");
    let mut gone = None;
    let few = f.opcoes.len() <= 2;
    let default = f.padrao.or(f.opcoes.first().map(|o| o.value));
    for (i, option) in f.opcoes.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            row(ui, t, |ui| {
                let remove = Btn::icon_only(Icon::Close, "Tirar opção").enabled(!few);
                if remove.show(ui, t).clicked() && !few {
                    gone = Some(i);
                }
                let before = option.value;
                if ui.add(DragValue::new(&mut option.value)).changed() && default == Some(before) {
                    f.padrao = Some(option.value);
                }
                if ui.radio(default == Some(before), "inicial").clicked() {
                    f.padrao = Some(option.value);
                }
                left(ui, |ui| {
                    field(ui, &mut option.name, "Nome da opção", NAME);
                });
            });
        });
    }
    if let Some(i) = gone {
        let old = f.opcoes.remove(i);
        f.padrao = f.padrao.filter(|p| *p != old.value);
    }
    if Btn::new(Kind::Ghost, "Mais uma opção")
        .icon(Icon::Plus)
        .show(ui, t)
        .clicked()
    {
        let most = f.opcoes.iter().map(|o| o.value).max().unwrap_or(-1);
        f.opcoes.push(Choice {
            name: format!("Opção {}", f.opcoes.len() + 1),
            value: most + 1,
        });
    }
}

/// O que fazer com um item de uma lista em ordem.
#[derive(Clone, Copy)]
enum Shift {
    Up,
    Down,
    Delete,
}

fn shift_buttons(ui: &mut Ui, t: &Tokens, at: usize, count: usize, delete: &str) -> Option<Shift> {
    ui.horizontal_wrapped(|ui| {
        let mut chosen = None;
        for (name, shift, on) in [
            ("Subir", Shift::Up, at > 0),
            ("Descer", Shift::Down, at + 1 < count),
            (delete, Shift::Delete, true),
        ] {
            if Btn::new(Kind::Ghost, name)
                .enabled(on)
                .show(ui, t)
                .clicked()
                && on
            {
                chosen = Some(shift);
            }
        }
        chosen
    })
    .inner
}

/// Devolve onde o item ficou.
fn apply_shift<T>(items: &mut Vec<T>, at: usize, shift: Shift) -> Option<usize> {
    let to = match shift {
        Shift::Up => at.checked_sub(1)?,
        Shift::Down => (at + 1 < items.len()).then_some(at + 1)?,
        Shift::Delete => {
            items.remove(at);
            return None;
        }
    };
    items.swap(at, to);
    Some(to)
}

impl Draft {
    fn new(raw: RawTemplate, saved: RawTemplate, fixed: HashSet<String>) -> Self {
        let mut draft = Self {
            raw,
            saved,
            fixed,
            undo: Vec::new(),
            changed: None,
            part: Part::default(),
            section: Some(0),
            open: None,
            problem: None,
            preview: None,
            view: SheetView::default(),
            rolled: None,
        };
        draft.check();
        draft
    }

    fn dirty(&self) -> bool {
        self.raw != self.saved
    }

    fn check(&mut self) {
        let mut raw = self.raw.clone();
        if raw.id.is_empty() {
            // O de verdade sai do nome, ao salvar.
            raw.id = "novo".into();
        }
        let template = match Template::parse(&raw.text()) {
            Ok(template) => template,
            Err(e) => {
                self.problem = Some(e.to_string());
                return;
            }
        };
        self.problem = None;
        let old = self.preview.take();
        let kept = old.and_then(|(old, sheet)| Some(sheet.converted(&old, &template).ok()?.0));
        let sheet = kept.or_else(|| Sheet::new("Ficha de teste", &template).ok());
        // As contas guardadas eram do modelo de antes.
        self.view = SheetView::default();
        self.preview = sheet.map(|sheet| (Arc::new(template), sheet));
    }

    /// Guarda o passo e confere de novo, se algo mudou neste quadro.
    fn settle(&mut self, before: RawTemplate) {
        if before == self.raw {
            return;
        }
        if self.changed.is_none_or(|at| at.elapsed() > TYPING) {
            self.undo.push(before);
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
        }
        self.changed = Some(Instant::now());
        self.check();
    }

    fn undo(&mut self) {
        if let Some(raw) = self.undo.pop() {
            self.raw = raw;
            self.changed = None;
            self.open = None;
            self.check();
        }
    }

    fn sections(&mut self, ui: &mut Ui, t: &Tokens) {
        let names = Names::of(&self.raw);
        let count = self.raw.secoes.len();
        let mut moved = None;
        for at in 0..count {
            ui.push_id(at, |ui| {
                t.raised_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let on = self.section == Some(at);
                    let icon = if on {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    };
                    let name = self.raw.secoes[at].nome.clone();
                    if Btn::new(Kind::Ghost, &name)
                        .icon(icon)
                        .show(ui, t)
                        .clicked()
                    {
                        self.section = (!on).then_some(at);
                        self.open = None;
                    }
                    if on {
                        moved = self.one_section(ui, t, at, &names).map(|s| (at, s));
                    }
                });
            });
        }
        if let Some((at, shift)) = moved {
            self.section = apply_shift(&mut self.raw.secoes, at, shift);
            self.open = None;
        }
        if Btn::new(Kind::Secondary, "Nova seção")
            .icon(Icon::Plus)
            .show(ui, t)
            .clicked()
        {
            self.raw.secoes.push(RawSection {
                nome: format!("Seção {}", count + 1),
                ..Default::default()
            });
            self.section = Some(count);
            self.open = None;
        }
    }

    fn one_section(&mut self, ui: &mut Ui, t: &Tokens, at: usize, names: &Names) -> Option<Shift> {
        let section = &mut self.raw.secoes[at];
        field(ui, &mut section.nome, "Nome da seção", NAME);
        let widths = [
            (Width::Inteira, "Largura inteira", "Inteira"),
            (Width::Meia, "Metade", "Metade"),
        ];
        segmented(ui, t, &mut section.largura, &widths);
        self.fields(ui, t, at, false, names);
        if Btn::new(Kind::Ghost, "Novo campo")
            .icon(Icon::Plus)
            .show(ui, t)
            .clicked()
        {
            let id = new_id(&self.raw, "Campo novo", None);
            let fields = &mut self.raw.secoes[at].campos;
            fields.push(RawField {
                id,
                nome: "Campo novo".into(),
                ..Default::default()
            });
            self.open = Some((at, false, fields.len() - 1));
        }
        ui.separator();
        if self.raw.secoes[at].lista.is_some() {
            self.list(ui, t, at, names);
        } else {
            let new = Btn::new(Kind::Ghost, "Pôr uma lista de linhas").icon(Icon::Table);
            let new = new.show(ui, t);
            if new.on_hover_text("Como ataques, itens ou magias").clicked() {
                let id = new_id(&self.raw, "Lista", None);
                let column = unique("nome".into(), |id| ids(&self.raw).contains(id), '_');
                self.raw.secoes[at].lista = Some(RawList {
                    id,
                    item: "item".into(),
                    colunas: vec![RawField {
                        id: column,
                        nome: "Nome".into(),
                        tipo: RawKind::Texto,
                        ..Default::default()
                    }],
                    rolagens: Vec::new(),
                });
            }
        }
        ui.separator();
        shift_buttons(ui, t, at, self.raw.secoes.len(), "Tirar seção")
    }

    /// Os campos da seção ou, com `column`, as colunas da lista dela.
    fn fields(&mut self, ui: &mut Ui, t: &Tokens, at: usize, column: bool, names: &Names) {
        let section = &mut self.raw.secoes[at];
        let list = section
            .lista
            .as_ref()
            .filter(|_| column)
            .map(|l| l.id.clone());
        let fields = match (&mut section.lista, column) {
            (Some(list), true) => &mut list.colunas,
            _ => &mut section.campos,
        };
        let count = fields.len();
        let (mut moved, mut renamed) = (None, None);
        for (i, f) in fields.iter_mut().enumerate() {
            ui.push_id((column, i), |ui| {
                let spot = Some((at, column, i));
                let on = self.open == spot;
                let label = format!("{}, {}", f.nome, kind_name(f.tipo).to_lowercase());
                let icon = if on { Icon::ChevronDown } else { Icon::Pencil };
                if Btn::new(Kind::Ghost, &label)
                    .icon(icon)
                    .selected(on)
                    .show(ui, t)
                    .clicked()
                {
                    self.open = spot.filter(|_| !on);
                }
                if !on {
                    return;
                }
                ui.indent("form", |ui| {
                    let fixed = self.fixed.contains(&f.id);
                    if field_form(ui, t, f, fixed, list.as_deref(), names) {
                        renamed = Some((f.id.clone(), f.nome.clone()));
                    }
                    moved = shift_buttons(ui, t, i, count, "Tirar campo").map(|s| (i, s));
                });
            });
        }
        if let Some((i, shift)) = moved {
            self.open = apply_shift(fields, i, shift).map(|to| (at, column, to));
        }
        if let Some((old, name)) = renamed {
            let new = new_id(&self.raw, &name, Some(&old));
            rename(&mut self.raw, &old, &new);
        }
    }

    fn list(&mut self, ui: &mut Ui, t: &Tokens, at: usize, names: &Names) {
        let Some(list) = &mut self.raw.secoes[at].lista else {
            return;
        };
        ui.label(bold("Lista"));
        ui.label("Nome de uma linha");
        field(ui, &mut list.item, "ataque, item, magia…", NAME);
        ui.label("Colunas");
        self.fields(ui, t, at, true, names);
        if Btn::new(Kind::Ghost, "Nova coluna")
            .icon(Icon::Plus)
            .show(ui, t)
            .clicked()
        {
            let id = new_id(&self.raw, "Coluna nova", None);
            if let Some(list) = &mut self.raw.secoes[at].lista {
                list.colunas.push(RawField {
                    id,
                    nome: "Coluna nova".into(),
                    ..Default::default()
                });
                self.open = Some((at, true, list.colunas.len() - 1));
            }
        }
        let Some(list) = &mut self.raw.secoes[at].lista else {
            return;
        };
        ui.label("Rolagens de cada linha");
        let mut gone = None;
        for (i, roll) in list.rolagens.iter_mut().enumerate() {
            ui.push_id(("roll", i), |ui| {
                ui.indent("roll", |ui| {
                    field(ui, &mut roll.nome, "Nome do botão", NAME);
                    let mut text = Some(roll.rolagem.clone());
                    formula(ui, t, "Rolagem", &mut text, names, Some(&list.id), true);
                    roll.rolagem = text.unwrap_or_default();
                    let when = "Só aparece se esta conta não for zero";
                    formula(ui, t, when, &mut roll.se, names, Some(&list.id), false);
                    if Btn::new(Kind::Ghost, "Tirar rolagem").show(ui, t).clicked() {
                        gone = Some(i);
                    }
                });
            });
        }
        if let Some(i) = gone {
            list.rolagens.remove(i);
        }
        ui.horizontal_wrapped(|ui| {
            let new = Btn::new(Kind::Ghost, "Nova rolagem").icon(Icon::Die);
            if list.rolagens.len() < 6 && new.show(ui, t).clicked() {
                list.rolagens.push(RawRowRoll {
                    nome: "Rolar".into(),
                    rolagem: "1d20".into(),
                    se: None,
                });
            }
        });
        if Btn::new(Kind::Ghost, "Tirar a lista").show(ui, t).clicked() {
            self.raw.secoes[at].lista = None;
            self.open = None;
        }
    }

    fn combat(&mut self, ui: &mut Ui, t: &Tokens) {
        let names = Names::of(&self.raw);
        let mut on = self.raw.combate.is_some();
        if ui
            .checkbox(&mut on, "Este modelo diz como é o combate")
            .changed()
        {
            self.raw.combate = on.then(RawCombat::default);
        }
        small(
            ui,
            t,
            "Vale para a mesa que escolher este modelo como sistema.",
        );
        let Some(c) = &mut self.raw.combate else {
            return;
        };
        let fields = |keep: fn(&(String, String, RawKind, bool, bool)) -> bool| {
            let all = names.fields.iter().filter(move |f| keep(f));
            all.map(|(id, name, ..)| (id.as_str(), name.as_str()))
        };
        let rolls = fields(|f| f.3);
        choose(
            ui,
            "Campo que rola a iniciativa",
            &mut c.iniciativa,
            "Nenhum",
            rolls,
        );
        let orders = [
            (Order::Maior, "Maior age primeiro", "Maior"),
            (Order::Menor, "Menor age primeiro", "Menor"),
        ];
        segmented(ui, t, &mut c.ordem, &orders);
        ui.checkbox(&mut c.cada_rodada, "Todos rolam de novo a cada rodada");
        choose(
            ui,
            "Desempate",
            &mut c.desempate,
            "Nenhum",
            fields(|f| numeric(f.2)),
        );
        optional(
            ui,
            "Quem não tem ficha rola",
            &mut c.criatura,
            "1d20 + {iniciativa}",
        );
        small(
            ui,
            t,
            "{iniciativa} é o ajuste escrito no token da criatura.",
        );
        choose(ui, "Vida", &mut c.vida, "Nenhuma", fields(|f| f.4));
        small(ui, t, "Precisa ser um número com máximo ao lado.");
        if c.vida.is_some() {
            let numbers = fields(|f| f.2 == RawKind::Numero);
            choose(ui, "Vida temporária", &mut c.vida_temp, "Nenhuma", numbers);
        } else {
            c.vida_temp = None;
        }
        ui.label("Condições, uma por linha");
        // O texto fica guardado à parte: uma linha vazia no meio da digitação não some.
        let id = ui.scope_id().with("conditions");
        let joined = c.condicoes.join("\n");
        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
        let lines = |text: &str| -> Vec<String> {
            let all = text.lines().map(str::trim).filter(|l| !l.is_empty());
            all.map(Into::into).collect()
        };
        if lines(&text) != c.condicoes {
            text = joined;
        }
        let area = TextEdit::multiline(&mut text)
            .desired_rows(4)
            .desired_width(f32::INFINITY);
        let area = ui.add(area);
        ui.ctx()
            .accesskit_node_builder(area.id, |node| node.set_label("Condições, uma por linha"));
        if area.changed() {
            c.condicoes = lines(&text);
        }
        ui.data_mut(|d| d.insert_temp(id, text));
    }

    fn about(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.label(bold("Nome do modelo"));
        field(ui, &mut self.raw.nome, "Como ele aparece nas listas", NAME);
        ui.label("Crédito, no fim de cada ficha");
        ui.add(
            TextEdit::multiline(&mut self.raw.credito)
                .char_limit(2000)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(space::M);
        ui.label(bold("Painel do mestre"));
        small(
            ui,
            t,
            "Até 8 valores de cada ficha para ver todos os personagens de uma vez.",
        );
        let names = Names::of(&self.raw);
        let mut gone = None;
        for (i, entry) in self.raw.painel.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                row(ui, t, |ui| {
                    if Btn::icon_only(Icon::Close, "Tirar do painel")
                        .show(ui, t)
                        .clicked()
                    {
                        gone = Some(i);
                    }
                    let shown = names.fields.iter().find(|f| f.0 == entry.field);
                    ComboBox::from_id_salt("panel")
                        .selected_text(shown.map_or("Escolha", |f| f.1.as_str()))
                        .width(140.0)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for (id, name, ..) in names.fields.iter().filter(|f| numeric(f.2)) {
                                ui.selectable_value(&mut entry.field, id.clone(), name);
                            }
                        });
                    left(ui, |ui| {
                        field(ui, &mut entry.name, "Nome no painel", NAME);
                    });
                });
            });
        }
        if let Some(i) = gone {
            self.raw.painel.remove(i);
        }
        let first = names.fields.iter().find(|f| numeric(f.2));
        if self.raw.painel.len() < 8
            && let Some(first) = first
            && Btn::new(Kind::Ghost, "Mais um valor")
                .icon(Icon::Plus)
                .show(ui, t)
                .clicked()
        {
            self.raw.painel.push(PanelEntry {
                name: first.1.clone(),
                field: first.0.clone(),
            });
        }
    }

    fn show_preview(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.label(bold("Prévia"));
        small(ui, t, "Preencha e role à vontade: nada daqui é salvo.");
        if self.problem.is_some() {
            message(
                ui,
                Icon::Alert,
                t.warn,
                "Mostrando a última versão que funcionou.",
            );
        }
        if let Some(rolled) = &self.rolled {
            message(ui, Icon::Die, t.accent_text, rolled);
        }
        let Some((template, sheet)) = &mut self.preview else {
            return;
        };
        let rights = Rights {
            edit: true,
            roll: true,
        };
        for ask in self.view.show(ui, t, sheet, template, rights) {
            match ask {
                sheet_view::Ask::Change(change) => {
                    let mut next = sheet.clone();
                    self.rolled = match next.apply(template, change) {
                        Ok(()) => None,
                        Err(e) => Some(e.to_string()),
                    };
                    if self.rolled.is_none() {
                        *sheet = next;
                    }
                }
                sheet_view::Ask::Roll(which) => {
                    self.rolled = Some(match sheet.roll(template, &which) {
                        Ok((label, dice)) => format!("{label}: rolaria {dice}"),
                        Err(e) => e.to_string(),
                    });
                }
            }
        }
    }

    fn form(&mut self, ui: &mut Ui, t: &Tokens) {
        match self.part {
            Part::Fields => self.sections(ui, t),
            Part::Combat => self.combat(ui, t),
            Part::About => self.about(ui, t),
            Part::Preview => self.show_preview(ui, t),
        }
    }
}

fn blank() -> RawTemplate {
    RawTemplate {
        formato: FORMAT,
        id: String::new(),
        versao: 1,
        nome: "Meu sistema".into(),
        secoes: vec![RawSection {
            nome: "Atributos".into(),
            campos: vec![RawField {
                id: "forca".into(),
                nome: "Força".into(),
                rolagem: Some("1d20 + {forca}".into()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// Os modelos mudaram: as salas abertas precisam saber.
    pub changed: bool,
}

impl Models {
    pub fn new(folders: Folders, drafts: PathBuf) -> Self {
        let mut models = Self {
            catalog: Arc::new(Catalog::load(&folders.templates())),
            folders,
            drafts,
            draft: None,
            leaving: false,
            importing: None,
            exporting: None,
            good: None,
            error: None,
        };
        if let Some(raw) = fs::read_to_string(models.drafts.join(DRAFT))
            .ok()
            .and_then(|text| serde_json::from_str::<RawTemplate>(&text).ok())
        {
            let saved = models.saved(&raw.id);
            let fixed = saved.as_ref().map(ids).unwrap_or_default();
            models.draft = Some(Draft::new(raw, saved.unwrap_or_default(), fixed));
        }
        models
    }

    /// Os modelos estão em outra pasta, ou chegaram outros. O rascunho continua aberto.
    pub fn move_to(&mut self, folders: Folders) {
        self.catalog = Arc::new(Catalog::load(&folders.templates()));
        self.folders = folders;
    }

    pub fn editing(&self) -> bool {
        self.draft.is_some()
    }

    fn saved(&self, id: &str) -> Option<RawTemplate> {
        RawTemplate::read(&self.catalog.latest(id)?.source).ok()
    }

    /// O que ainda não foi salvo espera a próxima vez que o aplicativo abrir.
    pub fn keep_draft(&self) {
        let file = self.drafts.join(DRAFT);
        let kept = match &self.draft {
            Some(draft) if draft.dirty() => {
                fs::create_dir_all(&self.drafts).and_then(|()| fs::write(&file, draft.raw.text()))
            }
            _ if file.exists() => fs::remove_file(&file),
            _ => Ok(()),
        };
        // Fechando o aplicativo não há mais onde avisar.
        let _ = kept;
    }

    fn built_in(id: &str) -> bool {
        Catalog::built_in().latest(id).is_some()
    }

    /// Grava uma versão nova. As fichas antigas continuam na versão delas.
    fn write(&mut self, mut raw: RawTemplate) -> Result<RawTemplate, String> {
        if raw.id.is_empty() {
            let taken = |id: &str| self.catalog.latest(id).is_some();
            raw.id = unique(slug(&raw.nome, '-', "modelo"), taken, '-');
        }
        let before = self.catalog.latest(&raw.id).map(|t| t.version);
        raw.versao = before.map_or(1, |v| v + 1);
        let dir = self.folders.templates();
        // Um arquivo que o catálogo não conseguiu ler também não é substituído.
        while dir
            .join(format!("{}-v{}.json", raw.id, raw.versao))
            .exists()
        {
            raw.versao += 1;
        }
        raw.formato = FORMAT;
        let text = raw.text();
        Template::parse(&text).map_err(|e| e.to_string())?;
        let name = |version: u32| format!("{}-v{version}.json", raw.id);
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(&dir)?;
            folders::write(&dir.join(name(raw.versao)), text.as_bytes())?;
            // A versão de antes sai do caminho, mas continua guardada.
            if let Some(old) = before.map(name)
                && dir.join(&old).exists()
            {
                let place = dir.join("antigos");
                fs::create_dir_all(&place)?;
                folders::rename(&dir.join(&old), &place.join(old))?;
            }
            Ok(())
        };
        write().map_err(|e| format!("O modelo não foi salvo. {}", folders::explain(&e)))?;
        self.catalog = Arc::new(Catalog::load(&self.folders.templates()));
        Ok(raw)
    }

    fn import(&mut self, path: &Path) -> Result<String, String> {
        let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > moonlight_core::sheet::template::MAX_BYTES as u64 {
            let e = moonlight_core::sheet::template::TemplateError::TooBig;
            return Err(e.to_string());
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut raw = RawTemplate::read(&text).map_err(|e| e.to_string())?;
        let name = raw.nome.clone();
        if let Some(mine) = self.saved(&raw.id) {
            if mine == raw {
                return Ok(format!("“{name}” já estava aqui, igual."));
            }
            // Um arquivo de fora nunca toma o lugar de um modelo que já existe.
            raw.id = String::new();
            raw.nome = format!(
                "{} (importado)",
                name.chars().take(NAME - 12).collect::<String>()
            );
        }
        let done = self.write(raw)?;
        Ok(format!("“{}” entrou nos seus modelos.", done.nome))
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(answer) = self.importing.as_ref().and_then(Picker::answer) {
            self.importing = None;
            if let Some(path) = answer {
                match self.import(&path) {
                    Ok(text) => (self.good, self.error, changed) = (Some(text), None, true),
                    Err(e) => self.error = Some(format!("O modelo não entrou. {e}")),
                }
            }
        }
        if let Some((picker, text)) = &self.exporting
            && let Some(answer) = picker.answer()
        {
            match answer.map(|path| fs::write(path, text)) {
                Some(Ok(())) => self.good = Some("O modelo foi salvo no arquivo.".into()),
                Some(Err(e)) => {
                    self.error = Some(format!("O arquivo não foi salvo. {}", folders::explain(&e)))
                }
                None => {}
            }
            self.exporting = None;
        }
        changed
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens) -> Shown {
        let mut changed = self.poll();
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        }
        if let Some(good) = &self.good {
            message(ui, Icon::Check, t.success, good);
        }
        if self.draft.is_some() {
            changed |= self.editor(ui, t);
        } else {
            ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.list(ui, t));
        }
        Shown { changed }
    }

    fn list(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.set_max_width(COLUMN.min(ui.available_width()));
        ui.label(title("Modelos de ficha"));
        small(
            ui,
            t,
            "Cada modelo diz o que a ficha tem, o que ela calcula e o que se rola. Mudar um modelo cria uma versão nova: as fichas prontas ficam como estão até você atualizar cada uma.",
        );
        ui.horizontal_wrapped(|ui| {
            if Btn::new(Kind::Primary, "Novo modelo")
                .icon(Icon::Plus)
                .show(ui, t)
                .clicked()
            {
                self.open(blank(), blank(), HashSet::new());
            }
            let import = Btn::new(Kind::Secondary, "Importar").enabled(self.importing.is_none());
            if import.show(ui, t).clicked() && self.importing.is_none() {
                self.importing = Some(Picker::new(
                    ui.ctx(),
                    native::Ask::Import,
                    "Importar modelo de ficha",
                    "Modelo de ficha",
                    "*.json",
                ));
            }
        });
        ui.add_space(space::S);
        let all: Vec<_> = self.catalog.newest().into_iter().cloned().collect();
        for template in all {
            ui.push_id(&template.id, |ui| {
                t.raised_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let own = !Self::built_in(&template.id);
                    ui.add(Label::new(bold(&template.name)).truncate());
                    let from = if own { "seu" } else { "vem com o programa" };
                    let fields = template.fields().count();
                    small(
                        ui,
                        t,
                        &format!("{from}, versão {}, {fields} campos", template.version),
                    );
                    ui.horizontal_wrapped(|ui| self.buttons(ui, t, &template, own));
                });
            });
        }
        for problem in &self.catalog.problems {
            message(
                ui,
                Icon::Alert,
                t.warn,
                RichText::new(problem).color(t.muted),
            );
        }
        ui.add_space(space::XXL);
    }

    fn buttons(&mut self, ui: &mut Ui, t: &Tokens, template: &Template, own: bool) {
        let Ok(raw) = RawTemplate::read(&template.source) else {
            return;
        };
        if own
            && Btn::new(Kind::Secondary, "Editar")
                .icon(Icon::Pencil)
                .show(ui, t)
                .clicked()
        {
            self.open(raw.clone(), raw.clone(), ids(&raw));
        }
        let copy = if own { Kind::Ghost } else { Kind::Secondary };
        if Btn::new(copy, "Fazer uma cópia")
            .icon(Icon::Copy)
            .show(ui, t)
            .clicked()
        {
            let fixed = ids(&raw);
            let mut new = raw.clone();
            new.id = String::new();
            new.nome = format!(
                "{} (cópia)",
                raw.nome.chars().take(NAME - 8).collect::<String>()
            );
            self.open(new.clone(), new, fixed);
        }
        let export = Btn::new(Kind::Ghost, "Exportar").enabled(self.exporting.is_none());
        if export.show(ui, t).clicked() && self.exporting.is_none() {
            let picker = Picker::new(
                ui.ctx(),
                native::Ask::Save(
                    format!("{}.json", folders::safe_name(&template.name)),
                    self.folders.exports(),
                ),
                "Exportar modelo de ficha",
                "Modelo de ficha",
                "*.json",
            );
            self.exporting = Some((picker, template.source.clone()));
        }
    }

    fn open(&mut self, raw: RawTemplate, saved: RawTemplate, fixed: HashSet<String>) {
        (self.good, self.error) = (None, None);
        self.draft = Some(Draft::new(raw, saved, fixed));
    }

    fn editor(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let Some(draft) = &mut self.draft else {
            return false;
        };
        let before = draft.raw.clone();
        let wide = ui.available_width() >= SIDE_BY_SIDE;
        let (mut save, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.add(Label::new(title(&draft.raw.nome)).truncate());
        });
        ui.horizontal_wrapped(|ui| {
            let new = draft.raw.id.is_empty();
            let ready = draft.problem.is_none() && (new || draft.dirty());
            save = Btn::new(Kind::Primary, "Salvar")
                .enabled(ready)
                .show(ui, t)
                .clicked()
                && ready;
            let undo = Btn::new(Kind::Ghost, "Desfazer").icon(Icon::Undo);
            if undo.enabled(!draft.undo.is_empty()).show(ui, t).clicked() {
                draft.undo();
            }
            close = Btn::new(Kind::Ghost, "Fechar").show(ui, t).clicked();
        });
        match &draft.problem {
            Some(problem) => message(ui, Icon::Alert, t.error, problem),
            None if draft.dirty() || draft.raw.id.is_empty() => {
                message(
                    ui,
                    Icon::Check,
                    t.success,
                    "Tudo certo com o modelo. Falta salvar.",
                );
            }
            None => message(ui, Icon::Check, t.success, "Salvo."),
        }
        let mut parts = vec![
            (Part::Fields, "Campos", "Campos"),
            (Part::Combat, "Combate", "Comb."),
            (Part::About, "Nome e painel", "Nome"),
        ];
        if !wide {
            parts.push((Part::Preview, "Prévia", "Ver"));
        } else if draft.part == Part::Preview {
            draft.part = Part::Fields;
        }
        segmented(ui, t, &mut draft.part, &parts);
        ui.add_space(space::S);
        // Desfazer já conferiu; o que vem agora é o que a pessoa escreveu.
        let before = if draft.changed.is_none() {
            draft.raw.clone()
        } else {
            before
        };
        if wide {
            let size = ui.available_size();
            ui.columns(2, |columns| {
                for (i, ui) in columns.iter_mut().enumerate() {
                    let area = ScrollArea::vertical().id_salt(i).auto_shrink(false);
                    area.max_height(size.y).show(ui, |ui| {
                        ui.set_max_width(ui.available_width() - space::S);
                        if i == 0 {
                            draft.form(ui, t);
                        } else {
                            draft.show_preview(ui, t);
                        }
                        ui.add_space(space::XXL);
                    });
                }
            });
        } else {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, t.gap);
                draft.form(ui, t);
                ui.add_space(space::XXL);
            });
        }
        draft.settle(before);
        if save {
            let raw = draft.raw.clone();
            match self.write(raw) {
                Ok(raw) => {
                    if let Some(draft) = &mut self.draft {
                        draft.fixed = ids(&raw);
                        draft.raw = raw.clone();
                        draft.saved = raw;
                        draft.check();
                    }
                    self.error = None;
                    return true;
                }
                Err(e) => self.error = Some(e),
            }
        }
        let dirty = self.draft.as_ref().is_some_and(Draft::dirty);
        if close && !dirty {
            self.draft = None;
        }
        self.leaving |= close && dirty;
        if self.leaving {
            let detail = "O que você mudou desde o último salvamento some.";
            if let Some(yes) = confirm(
                ui.ctx(),
                t,
                "Fechar sem salvar?",
                detail,
                "Fechar sem salvar",
            ) {
                self.leaving = false;
                if yes {
                    self.draft = None;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_label_and_the_formulas_follow_the_name() {
        let mut raw = blank();
        raw.id = "teste".into();
        raw.secoes[0].campos.push(RawField {
            id: "forca_2".into(),
            nome: "Dobro".into(),
            tipo: RawKind::Calculo,
            formula: Some("forca * 2 + max(forca, 1)".into()),
            ..Default::default()
        });
        assert_eq!(new_id(&raw, "Força", None), "forca_3");
        assert_eq!(new_id(&raw, "Força", Some("forca")), "forca");
        assert_eq!(new_id(&raw, "Máx.!", None), "max_2");
        assert_eq!(new_id(&raw, "3 vidas", None), "campo_3_vidas");
        assert_eq!(new_id(&raw, "", None), "campo");
        rename(&mut raw, "forca", "vigor");
        let fields = &raw.secoes[0].campos;
        assert_eq!(fields[0].rolagem.as_deref(), Some("1d20 + {vigor}"));
        assert_eq!(fields[1].id, "forca_2");
        assert_eq!(
            fields[1].formula.as_deref(),
            Some("vigor * 2 + max(vigor, 1)")
        );
        Template::parse(&raw.text()).unwrap();
    }

    #[test]
    fn every_kind_starts_valid() {
        for (kind, name) in KINDS {
            let mut raw = blank();
            raw.id = "teste".into();
            change_kind(&mut raw.secoes[0].campos[0], kind);
            raw.secoes[0].campos[0].rolagem = None;
            let read = Template::parse(&raw.text());
            assert!(read.is_ok(), "{name}: {:?}", read.err());
        }
    }

    #[test]
    fn saving_makes_versions_and_importing_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let folders = Folders {
            root: dir.path().into(),
        };
        let folder = folders.templates();
        let drafts = dir.path().join("rascunhos");
        let mut models = Models::new(folders.clone(), drafts.clone());
        let first = models.write(blank()).unwrap();
        assert_eq!((first.id.as_str(), first.versao), ("meu-sistema", 1));
        let mut next = first.clone();
        next.secoes[0].nome = "Corpo".into();
        assert_eq!(models.write(next).unwrap().versao, 2);
        assert!(folder.join("meu-sistema-v2.json").exists());
        assert!(folder.join("antigos/meu-sistema-v1.json").exists());
        assert!(models.catalog.problems.is_empty());

        let file = dir.path().join("de-fora.json");
        fs::write(&file, first.text()).unwrap();
        models.import(&file).unwrap();
        assert_eq!(models.catalog.latest("meu-sistema").unwrap().version, 2);
        assert!(models.catalog.latest("meu-sistema-importado").is_some());
        fs::write(&file, "{}").unwrap();
        assert!(models.import(&file).is_err());

        // O rascunho volta quando o aplicativo abre de novo.
        let raw = models.saved("meu-sistema").unwrap();
        let mut changed = raw.clone();
        changed.nome = "Sem salvar".into();
        models.open(changed, raw, HashSet::new());
        models.keep_draft();
        let mut again = Models::new(folders.clone(), drafts.clone());
        let draft = again.draft.take().unwrap();
        assert!(draft.dirty() && draft.raw.nome == "Sem salvar");
        assert!(draft.fixed.contains("forca"));
        again.keep_draft();
        assert!(!drafts.join(DRAFT).exists());
    }
}
