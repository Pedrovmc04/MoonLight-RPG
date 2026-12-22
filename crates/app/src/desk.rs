//! Aba de sorteios: tabelas, macros e baralhos. A mesa decide o que cada um recebe; aqui
//! só se mostra e se pede.

use std::collections::BTreeMap;

use eframe::egui::{
    Align, ComboBox, DragValue, Key, Label, Layout, Panel, RichText, ScrollArea, TextEdit, Ui, vec2,
};
use moonlight_core::{
    model::{Action, PersonId},
    pieces::{
        Card, Deck, DeckId, DeckView, Desk, MAX_CARD_TEXT, MAX_CARDS, MAX_DRAW, MAX_NAME,
        MAX_ROW_TEXT, MAX_WEIGHT, Macro, MacroId, MacroKind, RandomTable, TableId, TableRow,
        french_cards,
    },
    sheet::{RollRef, SheetId, row_title},
};

use crate::{
    board::{Ask, Context},
    design::{COLUMN, Tokens, space},
    icons::Icon,
    sheets::Sheets,
    widgets::{Btn, Kind, bold, confirm, empty_state, field, message, segmented, title},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Part {
    #[default]
    Tables,
    Macros,
    Decks,
}

struct DeckDraft {
    id: Option<DeckId>,
    name: String,
    open: bool,
    /// Uma carta por linha.
    cards: String,
}

enum Doomed {
    Table(TableId, String),
    Macro(MacroId, String),
    Deck(DeckId, String),
    Gather(DeckId, String),
}

#[derive(Default)]
pub struct DeskView {
    pub desk: Desk,
    decks: BTreeMap<DeckId, DeckView>,
    part: Part,
    secret: bool,
    table: Option<RandomTable>,
    edited: Option<Macro>,
    deck: Option<DeckDraft>,
    /// Quantas cartas de cada vez.
    count: u32,
    /// Para quem o mestre dá as cartas.
    to: Vec<PersonId>,
    doomed: Option<Doomed>,
}

fn hint(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
}

/// `Nome: texto` em cada linha.
fn read_cards(text: &str) -> Vec<Card> {
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let cards = lines.map(|line| {
        let (name, text) = line.split_once(':').unwrap_or((line, ""));
        Card {
            name: name.trim().into(),
            text: text.trim().into(),
        }
    });
    cards.collect()
}

fn write_cards(cards: &[Card]) -> String {
    let lines = cards.iter().map(|c| match c.text.as_str() {
        "" => c.name.clone(),
        text => format!("{}: {}", c.name, text.replace('\n', " ")),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Tudo que se rola em uma ficha, com o nome de cada rolagem.
fn rolls_of(sheets: &Sheets, id: SheetId) -> Vec<(RollRef, String)> {
    let Some(room) = sheets.all.get(&id) else {
        return Vec::new();
    };
    let Some(template) = sheets.templates.get(&room.sheet.template) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for section in &template.sections {
        for f in section.fields.iter().filter(|f| f.roll.is_some()) {
            all.push((RollRef::Field(f.id.clone()), f.name.clone()));
        }
        let Some(list) = &section.list else { continue };
        for row in room.sheet.rows(&list.id) {
            for (i, roll) in list.rolls.iter().enumerate() {
                let which = RollRef::Row {
                    list: list.id.clone(),
                    row: row.id,
                    roll: i as u8,
                };
                all.push((which, format!("{}: {}", row_title(list, row), roll.name)));
            }
        }
    }
    all
}

impl DeskView {
    pub fn received(&mut self, desk: Desk) {
        self.decks.retain(|id, _| desk.decks.contains(id));
        self.desk = desk;
    }

    pub fn deck(&mut self, view: DeckView) {
        self.decks.insert(view.id, view);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Botões das macros, embaixo da conversa.
    pub fn bar(&self, ui: &mut Ui, t: &Tokens, connected: bool) -> Option<Action> {
        if self.desk.macros.is_empty() {
            return None;
        }
        let mut run = None;
        Panel::bottom("macros")
            .show_separator_line(false)
            .frame(
                eframe::egui::Frame::new().inner_margin(eframe::egui::Margin {
                    top: space::S as i8,
                    ..Default::default()
                }),
            )
            .show(ui, |ui| {
                ScrollArea::vertical().max_height(84.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                        for m in &self.desk.macros {
                            let icon = if m.secret { Icon::Secret } else { Icon::Macro };
                            let go = Btn::new(Kind::Secondary, &m.name).icon(icon);
                            let go = ui.push_id(m.id, |ui| go.enabled(connected).show(ui, t));
                            if go.inner.clicked() {
                                run = Some(Action::RunMacro(m.id));
                            }
                        }
                    });
                });
            });
        run
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            if self.table.is_some() {
                self.table_form(ui, t, cx, &mut out);
            } else if self.edited.is_some() {
                self.macro_form(ui, t, cx, &mut out);
            } else if self.deck.is_some() {
                self.deck_form(ui, t, cx, &mut out);
            } else {
                ui.label(title("Sorteios"));
                let parts = [
                    (Part::Tables, "Tabelas", "Tab."),
                    (Part::Macros, "Macros", "Macros"),
                    (Part::Decks, "Baralhos", "Bar."),
                ];
                segmented(ui, t, &mut self.part, &parts);
                ui.add_space(space::S);
                match self.part {
                    Part::Tables => self.tables(ui, t, cx, &mut out),
                    Part::Macros => self.macros(ui, t, cx, &mut out),
                    Part::Decks => self.all_decks(ui, t, cx, &mut out),
                }
            }
            ui.add_space(space::XXL);
        });
        self.ask(ui, t, cx, &mut out);
        out
    }

    fn ask(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(doomed) = &self.doomed else { return };
        let (name, detail, yes) = match doomed {
            Doomed::Table(_, name) => (
                name,
                "Outras tabelas que levam a esta param de sortear nela.",
                "Apagar tabela",
            ),
            Doomed::Macro(_, name) => (name, "O botão sai da conversa.", "Apagar macro"),
            Doomed::Deck(_, name) => (
                name,
                "As cartas nas mãos dos jogadores também somem.",
                "Apagar baralho",
            ),
            Doomed::Gather(_, name) => (
                name,
                "Todas as cartas, inclusive as das mãos, voltam para o monte.",
                "Recolher tudo",
            ),
        };
        let heading = match doomed {
            Doomed::Gather(..) => format!("Recolher “{name}”?"),
            _ => format!("Apagar “{name}”?"),
        };
        let Some(answer) = confirm(ui.ctx(), t, &heading, detail, yes) else {
            return;
        };
        if answer {
            match doomed {
                Doomed::Table(id, _) => {
                    cx.gm(out, |t| t.delete_table(*id));
                }
                Doomed::Macro(id, _) => out.push(Ask::Act(Action::DeleteMacro(*id))),
                Doomed::Deck(id, _) => {
                    cx.gm(out, |t| t.delete_deck(*id));
                }
                Doomed::Gather(id, _) => {
                    cx.gm(out, |t| {
                        t.handle_deck(*id, Deck::gather, "Recolheu e embaralhou")
                    });
                }
            }
        }
        self.doomed = None;
    }

    fn tables(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        if gm {
            ui.horizontal_wrapped(|ui| {
                let new = Btn::new(Kind::Primary, "Nova tabela").icon(Icon::Plus);
                if new.show(ui, t).clicked() {
                    let mut table = RandomTable::new();
                    table.rows = vec![blank_row()];
                    self.table = Some(table);
                }
                ui.checkbox(&mut self.secret, "Só eu vejo o resultado");
            });
            ui.add_space(space::S);
        }
        if self.desk.tables.is_empty() {
            let text = if gm {
                "Encontros, tesouros, nomes: escreva as linhas e sorteie com um clique."
            } else {
                "O mestre ainda não abriu nenhuma tabela para vocês."
            };
            empty_state(ui, t, Icon::Table, "Nenhuma tabela", text);
            return;
        }
        for (id, name) in self.desk.tables.clone() {
            ui.push_id(id, |ui| {
                row(ui, t, |ui| {
                    if gm {
                        if Btn::icon_only(Icon::Trash, "Apagar tabela")
                            .show(ui, t)
                            .clicked()
                        {
                            self.doomed = Some(Doomed::Table(id, name.clone()));
                        }
                        if Btn::icon_only(Icon::Pencil, "Editar tabela")
                            .show(ui, t)
                            .clicked()
                        {
                            self.table = cx
                                .host
                                .and_then(|h| h.table(|t| t.random_table(id).cloned()));
                        }
                    }
                    let roll = main_action(ui, Icon::Die, "Sortear");
                    if roll.enabled(cx.connected).show(ui, t).clicked() {
                        let secret = gm && self.secret;
                        out.push(Ask::Act(Action::RollTable { table: id, secret }));
                    }
                    left(ui, |ui| {
                        ui.add(Label::new(bold(&name)).truncate());
                    });
                });
            });
        }
    }

    fn table_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(table) = &mut self.table else { return };
        ui.label(title("Tabela"));
        field(ui, &mut table.name, "Nome da tabela", MAX_NAME);
        ui.checkbox(&mut table.open, "Os jogadores também podem sortear");
        hint(
            ui,
            t,
            "O peso diz quantas vezes a linha conta no sorteio. Escreva {2d6} no texto para rolar na hora.",
        );
        ui.add_space(space::S);
        let total: u64 = table.rows.iter().map(|r| u64::from(r.weight)).sum();
        let others: Vec<_> = self
            .desk
            .tables
            .iter()
            .filter(|(id, _)| *id != table.id)
            .collect();
        let (mut gone, mut add) = (None, false);
        let last = table.rows.len().saturating_sub(1);
        for (i, line) in table.rows.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                row(ui, t, |ui| {
                    if Btn::icon_only(Icon::Close, "Tirar linha")
                        .show(ui, t)
                        .clicked()
                    {
                        gone = Some(i);
                    }
                    if !others.is_empty() {
                        let name = |id| {
                            others
                                .iter()
                                .find(|(o, _)| *o == id)
                                .map(|(_, n)| n.as_str())
                        };
                        let shown = line
                            .sub
                            .map_or("Nada mais", |id| name(id).unwrap_or("Apagada"));
                        ComboBox::from_id_salt("sub")
                            .selected_text(shown)
                            .width(110.0)
                            .truncate()
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut line.sub, None, "Nada mais");
                                for (id, name) in &others {
                                    ui.selectable_value(&mut line.sub, Some(*id), name);
                                }
                            })
                            .response
                            .on_hover_text("Sortear também em outra tabela");
                    }
                    left(ui, |ui| {
                        let height = ui.spacing().interact_size.y;
                        let part = f64::from(line.weight) * 100.0 / total.max(1) as f64;
                        let weight = DragValue::new(&mut line.weight).range(1..=MAX_WEIGHT);
                        ui.add_sized([40.0, height], weight)
                            .on_hover_text(format!("Peso. Sai em {part:.0}% das vezes."));
                        let entry = field(ui, &mut line.text, "O que acontece", MAX_ROW_TEXT);
                        let enter = ui.input(|i| i.key_pressed(Key::Enter));
                        add |= i == last && entry.lost_focus() && enter;
                    });
                });
            });
        }
        if let Some(i) = gone {
            table.rows.remove(i);
        }
        add |= Btn::new(Kind::Ghost, "Mais uma linha")
            .icon(Icon::Plus)
            .show(ui, t)
            .clicked();
        if add {
            table.rows.push(blank_row());
        }
        ui.add_space(space::S);
        match save_or_cancel(ui, t) {
            Some(true) => {
                let mut ready = table.clone();
                // Linhas em branco no fim são só sobra de quem estava escrevendo.
                while ready
                    .rows
                    .last()
                    .is_some_and(|r| r.text.trim().is_empty() && r.sub.is_none())
                {
                    ready.rows.pop();
                }
                if cx.gm(out, |t| t.save_table(ready)).is_some() {
                    self.table = None;
                }
            }
            Some(false) => self.table = None,
            None => {}
        }
    }

    fn macros(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        let new = Btn::new(Kind::Primary, "Nova macro").icon(Icon::Plus);
        if new.enabled(cx.connected).show(ui, t).clicked() {
            self.edited = Some(Macro {
                id: MacroId::random(),
                name: String::new(),
                owner: None,
                shared: false,
                secret: false,
                does: MacroKind::Dice("1d20".into()),
            });
        }
        ui.add_space(space::S);
        if self.desk.macros.is_empty() {
            let text = "Um botão embaixo da conversa que faz a rolagem que você mais usa.";
            empty_state(ui, t, Icon::Macro, "Nenhuma macro", text);
            return;
        }
        for m in self.desk.macros.clone() {
            // As que o mestre dividiu chegam sem dizer o que fazem.
            let mine = gm || m.owner.is_some();
            ui.push_id(m.id, |ui| {
                row(ui, t, |ui| {
                    if mine {
                        if Btn::icon_only(Icon::Trash, "Apagar macro")
                            .show(ui, t)
                            .clicked()
                        {
                            self.doomed = Some(Doomed::Macro(m.id, m.name.clone()));
                        }
                        if Btn::icon_only(Icon::Pencil, "Editar macro")
                            .show(ui, t)
                            .clicked()
                        {
                            self.edited = Some(m.clone());
                        }
                    }
                    let run = main_action(ui, Icon::Macro, "Usar");
                    if run.enabled(cx.connected).show(ui, t).clicked() {
                        out.push(Ask::Act(Action::RunMacro(m.id)));
                    }
                    left(ui, |ui| {
                        let note = if mine {
                            self.describe(&m, cx)
                        } else {
                            "do mestre".into()
                        };
                        ui.add(Label::new(bold(&m.name)).truncate());
                        ui.add(Label::new(RichText::new(note).color(t.muted)).truncate());
                    });
                });
            });
        }
    }

    fn describe(&self, m: &Macro, cx: &Context) -> String {
        match &m.does {
            MacroKind::Dice(expr) => expr.clone(),
            MacroKind::Table(id) => {
                let table = self.desk.tables.iter().find(|(t, _)| t == id);
                table.map_or("tabela apagada".into(), |(_, n)| format!("tabela {n}"))
            }
            MacroKind::Sheet { sheet, roll } => {
                let name = cx.sheets.name(*sheet).unwrap_or("ficha apagada");
                let rolls = rolls_of(cx.sheets, *sheet);
                let roll = rolls.into_iter().find(|(r, _)| r == roll);
                format!(
                    "{name}, {}",
                    roll.map_or("rolagem apagada".into(), |(_, n)| n)
                )
            }
        }
    }

    fn macro_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(m) = &mut self.edited else { return };
        ui.label(title("Macro"));
        field(ui, &mut m.name, "Nome do botão", MAX_NAME);
        ui.label(bold("O que ela rola"));
        let sort = |m: &MacroKind| match m {
            MacroKind::Dice(_) => 0,
            MacroKind::Sheet { .. } => 1,
            MacroKind::Table(_) => 2,
        };
        let mut kind = sort(&m.does);
        let kinds = [
            (0, "Dados", "Dados"),
            (1, "Ficha", "Ficha"),
            (2, "Tabela", "Tab."),
        ];
        segmented(ui, t, &mut kind, &kinds);
        let mut problem = None;
        if kind != sort(&m.does) {
            let sheet = cx.sheets.all.keys().find_map(|id| {
                let (roll, _) = rolls_of(cx.sheets, *id).into_iter().next()?;
                Some(MacroKind::Sheet { sheet: *id, roll })
            });
            let table = self
                .desk
                .tables
                .first()
                .map(|(id, _)| MacroKind::Table(*id));
            match (kind, sheet, table) {
                (0, ..) => m.does = MacroKind::Dice("1d20".into()),
                (1, Some(sheet), _) => m.does = sheet,
                (2, _, Some(table)) => m.does = table,
                (1, ..) => problem = Some("Não há ficha com rolagens nesta sala."),
                _ => problem = Some("Não há tabela para sortear nesta sala."),
            }
        }
        if let Some(text) = problem {
            out.push(Ask::Notice(text.into()));
        }
        let wide = ui.available_width().min(320.0);
        match &mut m.does {
            MacroKind::Dice(expr) => {
                field(ui, expr, "Rolagem, como 2d6+3", 100);
            }
            MacroKind::Table(id) => {
                let name = self.desk.tables.iter().find(|(t, _)| t == id);
                ComboBox::from_id_salt("table")
                    .selected_text(name.map_or("Escolha", |(_, n)| n))
                    .width(wide)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for (table, name) in &self.desk.tables {
                            ui.selectable_value(id, *table, name);
                        }
                    });
            }
            MacroKind::Sheet { sheet, roll } => {
                let before = *sheet;
                ComboBox::from_id_salt("sheet")
                    .selected_text(cx.sheets.name(*sheet).unwrap_or("Escolha a ficha"))
                    .width(wide)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for (id, room) in &cx.sheets.all {
                            ui.selectable_value(sheet, *id, &room.sheet.name);
                        }
                    });
                let rolls = rolls_of(cx.sheets, *sheet);
                if *sheet != before
                    && !rolls.iter().any(|(r, _)| r == roll)
                    && let Some((first, _)) = rolls.first()
                {
                    *roll = first.clone();
                }
                let name = rolls.iter().find(|(r, _)| r == roll);
                ComboBox::from_id_salt("roll")
                    .selected_text(name.map_or("Escolha a rolagem", |(_, n)| n))
                    .width(wide)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for (which, name) in &rolls {
                            ui.selectable_value(roll, which.clone(), name);
                        }
                    });
            }
        }
        if cx.host.is_some() {
            ui.checkbox(&mut m.secret, "Só eu vejo o resultado");
            if !m.secret && !matches!(m.does, MacroKind::Sheet { .. }) {
                ui.checkbox(&mut m.shared, "Os jogadores também têm este botão");
            }
        }
        ui.add_space(space::S);
        match save_or_cancel(ui, t) {
            Some(true) => {
                let problem = if m.name.trim().is_empty() {
                    Some("Dê um nome à macro.".to_owned())
                } else if let MacroKind::Dice(expr) = &m.does {
                    let parsed = moonlight_core::dice::Expr::parse(expr);
                    parsed.err().map(|e| e.to_string())
                } else {
                    None
                };
                match problem {
                    Some(text) => out.push(Ask::Notice(text)),
                    None => {
                        out.push(Ask::Act(Action::SaveMacro(m.clone())));
                        self.edited = None;
                    }
                }
            }
            Some(false) => self.edited = None,
            None => {}
        }
    }

    fn all_decks(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        self.count = self.count.clamp(1, MAX_DRAW);
        if gm {
            let new = Btn::new(Kind::Primary, "Novo baralho").icon(Icon::Plus);
            if new.show(ui, t).clicked() {
                self.deck = Some(DeckDraft {
                    id: None,
                    name: String::new(),
                    open: true,
                    cards: String::new(),
                });
            }
        }
        if self.decks.is_empty() {
            let text = if gm {
                "Destino, tesouros ou cartas comuns. Cada mão só aparece para o dono."
            } else {
                "O mestre ainda não abriu nenhum baralho para vocês."
            };
            empty_state(ui, t, Icon::Cards, "Nenhum baralho", text);
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Cartas por vez");
            ui.add(DragValue::new(&mut self.count).range(1..=MAX_DRAW));
        });
        for deck in self.decks.values().cloned().collect::<Vec<_>>() {
            ui.push_id(deck.id, |ui| self.one_deck(ui, t, &deck, cx, out));
        }
    }

    fn one_deck(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        deck: &DeckView,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let gm = cx.host.is_some();
        let id = deck.id;
        t.raised_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                if gm {
                    if Btn::icon_only(Icon::Trash, "Apagar baralho")
                        .show(ui, t)
                        .clicked()
                    {
                        self.doomed = Some(Doomed::Deck(id, deck.name.clone()));
                    }
                    if Btn::icon_only(Icon::Pencil, "Editar baralho")
                        .show(ui, t)
                        .clicked()
                    {
                        let full = cx.host.and_then(|h| h.table(|t| t.deck(id).cloned()));
                        self.deck = full.map(|d| DeckDraft {
                            id: Some(id),
                            name: d.name,
                            open: d.open,
                            cards: write_cards(&d.cards),
                        });
                    }
                }
                left(ui, |ui| {
                    ui.add(Label::new(bold(&deck.name)).truncate());
                });
            });
            let text = format!("{} no monte, {} no descarte", deck.left, deck.discarded);
            hint(ui, t, &text);
            for (who, n) in &deck.others {
                let name = cx.people.iter().find(|p| p.id == *who);
                let name = name.map_or("Jogador", |p| p.name.as_str());
                let cards = if *n == 1 { "carta" } else { "cartas" };
                hint(ui, t, &format!("{name} tem {n} {cards} na mão"));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                if gm || deck.open {
                    let draw = Btn::new(Kind::Secondary, "Comprar").icon(Icon::Cards);
                    if draw
                        .enabled(cx.connected && deck.left > 0)
                        .show(ui, t)
                        .clicked()
                    {
                        let count = self.count;
                        out.push(Ask::Act(Action::DrawCards { deck: id, count }));
                    }
                }
                if !gm {
                    return;
                }
                let give = Btn::new(Kind::Secondary, "Dar cartas")
                    .icon(Icon::People)
                    .show(ui, t);
                eframe::egui::Popup::menu(&give)
                    .close_behavior(eframe::egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_style(ui.ctx().global_style());
                        self.give(ui, t, id, cx, out);
                    });
                if Btn::new(Kind::Ghost, "Embaralhar").show(ui, t).clicked() {
                    cx.gm(out, |t| t.handle_deck(id, Deck::shuffle, "Embaralhou"));
                }
                let back = Btn::new(Kind::Ghost, "Juntar descarte").enabled(deck.discarded > 0);
                if back.show(ui, t).clicked() {
                    let done = "Juntou o descarte e embaralhou";
                    cx.gm(out, |t| t.handle_deck(id, Deck::recycle, done));
                }
                if Btn::new(Kind::Ghost, "Recolher tudo").show(ui, t).clicked() {
                    self.doomed = Some(Doomed::Gather(id, deck.name.clone()));
                }
            });
            if deck.hand.is_empty() {
                return;
            }
            ui.separator();
            ui.label(bold("Sua mão"));
            hint(ui, t, "Só você vê estas cartas.");
            for (card, face) in &deck.hand {
                ui.push_id(card, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(Label::new(bold(&face.name)));
                        for (name, show) in [("Mostrar", true), ("Descartar", false)] {
                            let play = Btn::new(Kind::Ghost, name).enabled(cx.connected);
                            if play.show(ui, t).clicked() {
                                out.push(Ask::Act(Action::PlayCard {
                                    deck: id,
                                    card: *card,
                                    show,
                                }));
                            }
                        }
                    });
                    if !face.text.is_empty() {
                        ui.add(Label::new(&face.text).wrap());
                    }
                });
            }
        });
    }

    fn give(&mut self, ui: &mut Ui, t: &Tokens, id: DeckId, cx: &Context, out: &mut Vec<Ask>) {
        ui.set_width(220.0);
        let players: Vec<_> = cx
            .people
            .iter()
            .filter(|p| p.id != PersonId::Gm && !p.removed)
            .collect();
        if players.is_empty() {
            hint(ui, t, "Nenhum jogador entrou ainda.");
            return;
        }
        for p in players {
            let mut on = self.to.contains(&p.id);
            if ui.checkbox(&mut on, &p.name).changed() {
                self.to.retain(|x| *x != p.id);
                if on {
                    self.to.push(p.id);
                }
            }
        }
        let label = format!("Dar {} a cada um", self.count);
        let go = Btn::new(Kind::Primary, &label).enabled(!self.to.is_empty());
        if go.show(ui, t).clicked() && !self.to.is_empty() {
            let (to, count) = (self.to.clone(), self.count);
            if cx.gm(out, |t| t.deal(id, &to, count)).is_some() {
                self.to.clear();
                ui.close();
            }
        }
    }

    fn deck_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(draft) = &mut self.deck else { return };
        ui.label(title("Baralho"));
        field(ui, &mut draft.name, "Nome do baralho", MAX_NAME);
        ui.checkbox(&mut draft.open, "Os jogadores compram sozinhos");
        ui.label(bold("Cartas"));
        hint(
            ui,
            t,
            "Uma por linha. Depois de dois pontos vem o texto da carta.",
        );
        let entry = TextEdit::multiline(&mut draft.cards)
            .hint_text("A Torre: algo que parecia firme desaba")
            .char_limit(MAX_CARDS * (MAX_NAME + MAX_CARD_TEXT + 3))
            .desired_rows(12)
            .desired_width(f32::INFINITY);
        let entry = ui.add(entry);
        ui.ctx()
            .accesskit_node_builder(entry.id, |node| node.set_label("Cartas, uma por linha"));
        let cards = read_cards(&draft.cards);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} cartas", cards.len())).color(t.muted));
            if cards.is_empty()
                && Btn::new(Kind::Ghost, "Usar as 52 cartas comuns")
                    .show(ui, t)
                    .clicked()
            {
                draft.cards = write_cards(&french_cards());
                if draft.name.is_empty() {
                    draft.name = "Cartas comuns".into();
                }
            }
        });
        if draft.id.is_some() {
            message(
                ui,
                Icon::Alert,
                t.warn,
                "Mudar as cartas recolhe as mãos e embaralha tudo.",
            );
        }
        ui.add_space(space::S);
        match save_or_cancel(ui, t) {
            Some(true) => {
                let (id, name, open) = (draft.id, draft.name.clone(), draft.open);
                if cx
                    .gm(out, |t| t.write_deck(id, &name, open, cards))
                    .is_some()
                {
                    self.deck = None;
                }
            }
            Some(false) => self.deck = None,
            None => {}
        }
    }
}

fn blank_row() -> TableRow {
    TableRow {
        weight: 1,
        text: String::new(),
        sub: None,
    }
}

/// Cartão de uma linha, montado da direita para a esquerda.
pub fn row(ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui)) {
    t.raised_frame().show(ui, |ui| {
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add);
    });
}

/// Botão principal de um cartão. Sem espaço, fica só o ícone, para o nome caber.
pub fn main_action<'a>(ui: &Ui, icon: Icon, name: &'a str) -> Btn<'a> {
    if ui.available_width() < 240.0 {
        Btn::icon_only(icon, name)
    } else {
        Btn::new(Kind::Secondary, name).icon(icon)
    }
}

pub fn left(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::left_to_right(Align::Center), add);
}

pub fn save_or_cancel(ui: &mut Ui, t: &Tokens) -> Option<bool> {
    ui.horizontal(|ui| {
        let yes = Btn::new(Kind::Primary, "Salvar").show(ui, t).clicked();
        let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
        if yes { Some(true) } else { no.then_some(false) }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_one_per_line() {
        let text = "A Torre: tudo desaba: rápido\n\n  O Louco  \n";
        let cards = read_cards(text);
        assert_eq!(cards.len(), 2);
        assert_eq!(
            (cards[0].name.as_str(), cards[0].text.as_str()),
            ("A Torre", "tudo desaba: rápido")
        );
        assert_eq!(cards[1].name, "O Louco");
        assert_eq!(read_cards(&write_cards(&cards)), cards);
        assert_eq!(read_cards(&write_cards(&french_cards())), french_cards());
    }
}
