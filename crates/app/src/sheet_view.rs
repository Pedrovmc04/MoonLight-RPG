//! Desenha qualquer ficha a partir do modelo dela. Usada na mesa e em “Minhas fichas”.
//! A tela nunca muda a ficha: devolve o que a pessoa pediu.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, ComboBox, DragValue, Frame, Label, Layout, Margin, Rect, Response,
    RichText, Role, Sense, Stroke, TextEdit, TextStyle, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use moonlight_core::{
    dice::MAX_INPUT_CHARS,
    library::new_row,
    sheet::{
        Change, Computed, MAX_ROWS, MAX_SHEET_NAME, RollRef, Row, Sheet, Value, default_value,
        row_title, show_number, show_value,
        template::{Field, Kind, List, Section, Template, Width},
    },
};

use crate::{
    design::{self, Tokens, line, radius, space},
    icons::{self, Icon},
    widgets::{Btn, bold, focus_ring, inline_icon},
};

/// Texto parado por este tempo já é salvo, mesmo com o cursor no campo.
const TYPING: Duration = Duration::from_millis(1200);
/// Espera pela confirmação do mestre antes de voltar ao valor antigo.
const CONFIRM: Duration = Duration::from_secs(4);
/// Abaixo desta largura, as meias seções ficam uma sob a outra.
const TWO_COLUMNS: f32 = 640.0;

/// Lugar da ficha que está sendo editado.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Place {
    Name,
    Field(String),
    Cell(String, u32, String),
}

impl Place {
    fn change(&self, value: Value) -> Change {
        match self {
            Self::Name => Change::Name(match value {
                Value::Text(text) => text,
                _ => String::new(),
            }),
            Self::Field(field) => Change::Field {
                field: field.clone(),
                value,
            },
            Self::Cell(list, row, column) => Change::Cell {
                list: list.clone(),
                row: *row,
                column: column.clone(),
                value,
            },
        }
    }
}

struct Edit {
    value: Value,
    touched: Instant,
    /// Já pedido ao mestre, esperando a ficha voltar mudada.
    sent: bool,
}

/// O que a pessoa pediu ao mexer na ficha.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Change(Change),
    Roll(RollRef),
}

#[derive(Default)]
pub struct SheetView {
    computed: Option<(Sheet, Computed)>,
    edits: HashMap<Place, Edit>,
    open_rows: HashSet<(String, u32)>,
    asks: Vec<Ask>,
}

#[derive(Clone, Copy)]
pub struct Rights {
    pub edit: bool,
    pub roll: bool,
}

struct Pen<'a> {
    t: &'a Tokens,
    sheet: &'a Sheet,
    template: &'a Template,
    computed: &'a Computed,
    rights: Rights,
    edits: &'a mut HashMap<Place, Edit>,
    open_rows: &'a mut HashSet<(String, u32)>,
    asks: &'a mut Vec<Ask>,
}

/// Número com sinal, com o menos tipográfico.
pub fn signed(n: i64) -> String {
    if n < 0 {
        format!("−{}", n.unsigned_abs())
    } else {
        format!("+{n}")
    }
}

impl SheetView {
    fn pen<'a>(
        &'a mut self,
        t: &'a Tokens,
        sheet: &'a Sheet,
        template: &'a Template,
        rights: Rights,
    ) -> Pen<'a> {
        if self.computed.as_ref().is_none_or(|(s, _)| s != sheet) {
            self.computed = Some((sheet.clone(), Computed::new(template, sheet)));
        }
        Pen {
            t,
            sheet,
            template,
            computed: &self.computed.as_ref().expect("calculada agora").1,
            rights,
            edits: &mut self.edits,
            open_rows: &mut self.open_rows,
            asks: &mut self.asks,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        sheet: &Sheet,
        template: &Template,
        rights: Rights,
    ) -> Vec<Ask> {
        let mut pen = self.pen(t, sheet, template, rights);
        pen.name(ui);
        let mut rest = template.sections.as_slice();
        while let Some(first) = rest.first() {
            let count = rest.iter().take_while(|s| s.width == first.width).count();
            let (group, after) = rest.split_at(count);
            rest = after;
            if first.width == Width::Meia && ui.available_width() >= TWO_COLUMNS {
                ui.columns(2, |columns| {
                    for section in group {
                        // Vai para a coluna mais curta.
                        let height = |i: usize| columns[i].min_rect().height();
                        let at = usize::from(height(1) < height(0));
                        pen.section(&mut columns[at], section);
                    }
                });
            } else {
                for section in group {
                    pen.section(ui, section);
                }
            }
        }
        if !template.credit.is_empty() {
            ui.add_space(space::M);
            let credit = RichText::new(&template.credit).small().color(t.muted);
            ui.add(Label::new(credit).wrap());
        }
        self.settle(ui.ctx());
        std::mem::take(&mut self.asks)
    }

    /// Valor editável de um campo, para o painel do mestre. Conta aparece só para leitura.
    pub fn show_field(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        sheet: &Sheet,
        template: &Template,
        field: &str,
        rights: Rights,
    ) -> Vec<Ask> {
        let mut pen = self.pen(t, sheet, template, rights);
        if let Some(field) = template.field(field) {
            pen.value(ui, field, None);
        }
        self.settle(ui.ctx());
        std::mem::take(&mut self.asks)
    }

    /// De 0 a 1, quanto resta de um campo que tem máximo.
    pub fn portion(&mut self, sheet: &Sheet, template: &Template, field: &str) -> Option<f32> {
        let Kind::Number {
            maximum: Some(max), ..
        } = &template.field(field)?.kind
        else {
            return None;
        };
        let max = Computed::new(template, sheet).get(max);
        let now = match sheet.value(template.field(field)?)? {
            Value::Number(n) => n,
            _ => return None,
        };
        (max > 0).then(|| (now as f32 / max as f32).clamp(0.0, 1.0))
    }

    /// Envia o que ficou parado e esquece o que o mestre não aceitou.
    fn settle(&mut self, ctx: &egui::Context) {
        for (place, edit) in &mut self.edits {
            if !edit.sent && edit.touched.elapsed() >= TYPING {
                edit.sent = true;
                edit.touched = Instant::now();
                self.asks
                    .push(Ask::Change(place.change(edit.value.clone())));
            }
        }
        self.edits
            .retain(|_, e| !e.sent || e.touched.elapsed() < CONFIRM);
        if !self.edits.is_empty() {
            ctx.request_repaint_after(TYPING);
        }
    }

    /// O que foi escrito e ainda não saiu daqui.
    pub fn flush(&mut self) -> Vec<Change> {
        let mut out = Vec::new();
        for (place, edit) in &mut self.edits {
            if !edit.sent {
                edit.sent = true;
                out.push(place.change(edit.value.clone()));
            }
        }
        out
    }
}

impl Pen<'_> {
    fn name(&mut self, ui: &mut Ui) {
        let stored = Value::Text(self.sheet.name.clone());
        if !self.rights.edit {
            ui.add(Label::new(crate::widgets::title(&self.sheet.name)).wrap());
            return;
        }
        let label = ui.label(RichText::new("Nome").small().color(self.t.muted));
        self.text(
            ui,
            Place::Name,
            stored,
            MAX_SHEET_NAME,
            false,
            f32::INFINITY,
            Some(TextStyle::Heading),
        )
        .labelled_by(label.id);
    }

    fn section(&mut self, ui: &mut Ui, section: &Section) {
        let t = self.t;
        ui.push_id(&section.name, |ui| {
            Frame::new()
                .fill(t.surface)
                .corner_radius(radius::L)
                .inner_margin(Margin::same(space::M as i8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(bold(&section.name));
                    let wide = section.width == Width::Inteira;
                    self.fields(ui, &section.fields, None, wide);
                    if let Some(list) = &section.list {
                        self.list(ui, list);
                    }
                });
        });
    }

    fn fields(&mut self, ui: &mut Ui, fields: &[Field], row: Option<(&List, usize)>, wide: bool) {
        let visible: Vec<_> = fields.iter().filter(|f| !f.hidden).collect();
        let shape = |f: &Field| match &f.kind {
            Kind::Number {
                highlight: Some(_), ..
            } => 0,
            Kind::Text { long: true, .. } => 1,
            _ if wide => 2,
            _ => 3,
        };
        for run in visible.chunk_by(|a, b| shape(a) == shape(b)) {
            match shape(run[0]) {
                0 => self.grid(ui, run, 88.0, |pen, ui, f| pen.tile(ui, f)),
                1 => {
                    for field in run {
                        self.labelled(ui, field, row);
                    }
                }
                2 => self.grid(ui, run, 168.0, |pen, ui, f| pen.labelled(ui, f, row)),
                _ => {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for field in run {
                            self.line(ui, field, row);
                        }
                    });
                }
            }
        }
    }

    /// Células de mesma largura, quantas couberem.
    fn grid(
        &mut self,
        ui: &mut Ui,
        fields: &[&Field],
        least: f32,
        mut cell: impl FnMut(&mut Self, &mut Ui, &Field),
    ) {
        let gap = space::M;
        let room = ui.available_width();
        let count = (((room + gap) / (least + gap)) as usize).clamp(1, fields.len().max(1));
        let width = (room - gap * (count - 1) as f32) / count as f32;
        for row in fields.chunks(count) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for field in row {
                    ui.allocate_ui_with_layout(
                        vec2(width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width);
                            cell(self, ui, field);
                        },
                    );
                }
            });
        }
    }

    /// Nome em cima, valor embaixo.
    fn labelled(&mut self, ui: &mut Ui, field: &Field, row: Option<(&List, usize)>) {
        let t = self.t;
        ui.push_id(&field.id, |ui| {
            if matches!(field.kind, Kind::Check { .. }) {
                ui.add_space(ui.text_style_height(&TextStyle::Small) + ui.spacing().item_spacing.y);
                self.value(ui, field, row);
                return;
            }
            if self.rolls(field, row) {
                self.roll_line(ui, field);
                return;
            }
            let label = RichText::new(self.full_name(field)).small().color(t.muted);
            let label = ui.add(Label::new(label).truncate());
            if !field.help.is_empty() {
                label.on_hover_text(&field.help);
            }
            if row.is_some() || field.roll.is_none() {
                self.value(ui, field, row);
                return;
            }
            ui.horizontal(|ui| {
                self.die(ui, field, row);
                ui.vertical(|ui| self.value(ui, field, row));
            });
        });
    }

    /// Botão de rolagem de um valor que se edita: a linha não pode ser o botão.
    fn die(&mut self, ui: &mut Ui, field: &Field, row: Option<(&List, usize)>) {
        if row.is_some() || field.roll.is_none() || !self.rights.roll {
            return;
        }
        let label = format!("Rolar {}", self.full_name(field));
        if Btn::icon_only(Icon::Die, &label).show(ui, self.t).clicked() {
            self.asks.push(Ask::Roll(RollRef::Field(field.id.clone())));
        }
    }

    fn full_name(&self, field: &Field) -> String {
        if field.detail.is_empty() {
            field.name.clone()
        } else {
            format!("{} ({})", field.name, field.detail)
        }
    }

    fn rolls(&self, field: &Field, row: Option<(&List, usize)>) -> bool {
        let fixed = matches!(field.kind, Kind::Calc { .. } | Kind::Test { .. });
        fixed && row.is_none() && field.roll.is_some()
    }

    /// Nome à esquerda, valor à direita.
    fn line(&mut self, ui: &mut Ui, field: &Field, row: Option<(&List, usize)>) {
        ui.push_id(&field.id, |ui| {
            if self.rolls(field, row) {
                self.roll_line(ui, field);
                return;
            }
            let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                let wide = matches!(field.kind, Kind::Text { .. } | Kind::Choice { .. });
                if wide {
                    let width = ui.available_width() * 0.56;
                    ui.allocate_ui_with_layout(
                        vec2(width, size.y),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            self.value(ui, field, row);
                        },
                    );
                } else {
                    self.value(ui, field, row);
                }
                self.die(ui, field, row);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if !matches!(field.kind, Kind::Check { .. }) {
                        let label = ui.add(Label::new(self.full_name(field)).truncate());
                        if !field.help.is_empty() {
                            label.on_hover_text(&field.help);
                        }
                    }
                });
            });
        });
    }

    /// Perícia, resistência ou conta que se rola: a linha inteira é o botão.
    fn roll_line(&mut self, ui: &mut Ui, field: &Field) {
        let t = self.t;
        let height = ui.spacing().interact_size.y;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        // Sem a marca de proficiência, o texto se alinha ao das outras linhas.
        let mut left = rect.left() - space::S;
        if let Kind::Test { levels, .. } = &field.kind {
            let side = Rect::from_min_size(rect.min, vec2(height, height));
            left = side.right();
            self.level(ui, side, field, *levels);
        }
        let right = rect.right() + space::S;
        let area = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
        let total = self.computed.get(&field.id);
        let can = self.rights.roll;
        let sense = if can { Sense::click() } else { Sense::hover() };
        let response = ui.interact(area, ui.scope_id().with("roll"), sense);
        let label = format!("Rolar {} {}", self.full_name(field), signed(total));
        response.widget_info(|| {
            let role = if can { Role::Button } else { Role::Label };
            WidgetInfo::labeled(role, true, &label)
        });
        if can && response.hovered() {
            ui.painter().rect_filled(area, radius::M, t.hover);
        }
        focus_ring(ui, t, area, &response);
        let inner = area.shrink2(vec2(space::S, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
            ui.add(Label::new(bold(signed(total))).selectable(false));
            if can {
                let ink = if response.hovered() {
                    t.accent_text
                } else {
                    t.muted
                };
                inline_icon(ui, Icon::Die, ink);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(&field.name).truncate().selectable(false));
                if !field.detail.is_empty() {
                    let detail = RichText::new(&field.detail).small().color(t.muted);
                    ui.add(Label::new(detail).truncate().selectable(false));
                }
            });
        });
        if can {
            let tip = if field.help.is_empty() {
                &label
            } else {
                &field.help
            };
            if response.on_hover_text(tip).clicked() {
                self.asks.push(Ask::Roll(RollRef::Field(field.id.clone())));
            }
        }
    }

    /// Marca de treino: vazia, cheia ou com um anel a mais para especialização.
    fn level(&mut self, ui: &mut Ui, area: Rect, field: &Field, levels: u8) {
        let t = self.t;
        let place = Place::Field(field.id.clone());
        let now = match self.current(&place, self.sheet.value(field)) {
            Some(Value::Number(n)) => n,
            _ => 0,
        };
        let sense = if self.rights.edit {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(area, ui.scope_id().with("level"), sense);
        let state = show_value(Some(field), &Value::Number(now));
        let label = format!("{}: {state}", field.name);
        let role = if self.rights.edit {
            Role::CheckBox
        } else {
            Role::Label
        };
        response.widget_info(|| WidgetInfo::selected(role, self.rights.edit, now > 0, &label));
        let r = area.height() * 0.19;
        let ink = if response.hovered() {
            t.accent_text
        } else {
            t.muted
        };
        let painter = ui.painter();
        if now > 0 {
            painter.circle_filled(area.center(), r, t.accent_text);
        } else {
            painter.circle_stroke(area.center(), r, Stroke::new(1.5, ink));
        }
        if now > 1 {
            let ring = Stroke::new(1.5, t.accent_text);
            painter.circle_stroke(area.center(), r + 3.0, ring);
        }
        focus_ring(ui, t, area, &response);
        if response.on_hover_text(label).clicked() {
            let next = (now + 1) % (i64::from(levels) + 1);
            self.send(place, Value::Number(next));
        }
    }

    /// Atributo: o modificador grande rola; o valor fica embaixo.
    fn tile(&mut self, ui: &mut Ui, field: &Field) {
        let t = self.t;
        let Kind::Number {
            highlight: Some(main),
            ..
        } = &field.kind
        else {
            return;
        };
        ui.push_id(&field.id, |ui| {
            let frame = Frame::new()
                .fill(t.raised)
                .corner_radius(radius::M)
                .inner_margin(Margin::same(space::S as i8));
            frame.show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    ui.add(Label::new(RichText::new(&field.name).small()).truncate());
                    let total = signed(self.computed.get(main));
                    let rolls = self.template.field(main).is_some_and(|f| f.roll.is_some());
                    let can = rolls && self.rights.roll;
                    let height = ui.text_style_height(&design::number());
                    let size = vec2(ui.available_width(), height);
                    let sense = if can { Sense::click() } else { Sense::hover() };
                    let (rect, response) = ui.allocate_exact_size(size, sense);
                    let label = format!("Rolar {} {total}", field.name);
                    response.widget_info(|| {
                        let role = if can { Role::Button } else { Role::Label };
                        WidgetInfo::labeled(role, true, &label)
                    });
                    let hot = can && response.hovered();
                    if hot {
                        ui.painter().rect_filled(rect, radius::M, t.hover);
                    }
                    focus_ring(ui, t, rect, &response);
                    let font = design::number().resolve(ui.style());
                    let ink = if hot { t.accent_text } else { t.text };
                    ui.painter()
                        .text(rect.center(), Align2::CENTER_CENTER, total, font, ink);
                    if can && response.on_hover_text(label).clicked() {
                        self.asks.push(Ask::Roll(RollRef::Field(main.clone())));
                    }
                    self.value(ui, field, None);
                });
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, list: &List) {
        let t = self.t;
        let rows = self.sheet.rows(&list.id);
        for (i, row) in rows.iter().enumerate() {
            ui.push_id(row.id, |ui| self.row(ui, list, i, row));
        }
        if rows.is_empty() {
            let text = RichText::new("Nada por aqui ainda.").color(t.muted);
            ui.label(text);
        }
        if self.rights.edit && rows.len() < MAX_ROWS {
            let label = format!("Adicionar {}", list.item);
            let add = Btn::new(crate::widgets::Kind::Secondary, &label).icon(Icon::Plus);
            if add.show(ui, t).clicked() {
                let change = new_row(&list.id);
                if let Some((list, row)) = change.row() {
                    self.open_rows.insert((list.to_owned(), row));
                }
                self.asks.push(Ask::Change(change));
            }
        }
    }

    fn row(&mut self, ui: &mut Ui, list: &List, index: usize, row: &Row) {
        let t = self.t;
        let key = (list.id.clone(), row.id);
        let open = self.open_rows.contains(&key);
        let title = row_title(list, row);
        let frame = Frame::new()
            .fill(t.raised)
            .corner_radius(radius::M)
            .inner_margin(Margin::symmetric(space::S as i8, space::XS as i8));
        frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let height = ui.spacing().interact_size.y;
            let rolls = self.row_rolls(ui, list, index);
            let size = vec2(ui.available_width(), height);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                // Da direita para a esquerda, então ao contrário.
                for (at, name, expr) in rolls.iter().rev() {
                    let button = Btn::new(crate::widgets::Kind::Secondary, name).icon(Icon::Die);
                    let shown = button.enabled(self.rights.roll).show(ui, t);
                    if shown.on_hover_text(format!("{title}: {expr}")).clicked() {
                        self.asks.push(Ask::Roll(RollRef::Row {
                            list: list.id.clone(),
                            row: row.id,
                            roll: *at as u8,
                        }));
                    }
                }
                let area = ui.available_rect_before_wrap();
                let response = ui.interact(area, ui.scope_id().with("open"), Sense::click());
                let label = if open {
                    format!("Fechar {title}")
                } else {
                    format!("Abrir {title}")
                };
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, &label));
                if response.hovered() {
                    ui.painter().rect_filled(area, radius::M, t.hover);
                }
                focus_ring(ui, t, area, &response);
                let layout = Layout::left_to_right(Align::Center);
                ui.scope_builder(UiBuilder::new().max_rect(area).layout(layout), |ui| {
                    let icon = if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    };
                    inline_icon(ui, icon, t.muted);
                    // O nome ocupa até a metade; o resumo, o que sobrar.
                    ui.scope(|ui| {
                        ui.set_max_width(area.width() * 0.55);
                        ui.add(Label::new(bold(&title)).truncate().selectable(false));
                    });
                    let summary = RichText::new(self.summary(list, index, row)).color(t.muted);
                    ui.add(Label::new(summary).truncate().selectable(false));
                });
                if response.clicked() {
                    if open {
                        self.open_rows.remove(&key);
                    } else {
                        self.open_rows.insert(key.clone());
                    }
                }
            });
            if open {
                ui.add_space(space::XS);
                self.fields(ui, &list.columns, Some((list, index)), true);
                if self.rights.edit {
                    let label = format!("Apagar {}", list.item);
                    let remove = Btn::new(crate::widgets::Kind::Ghost, &label).icon(Icon::Trash);
                    if remove.show(ui, t).clicked() {
                        self.edits.retain(|place, _| match place {
                            Place::Cell(l, r, _) => (l, r) != (&key.0, &key.1),
                            _ => true,
                        });
                        self.asks.push(Ask::Change(Change::RemoveRow {
                            list: list.id.clone(),
                            row: row.id,
                        }));
                    }
                }
                ui.add_space(space::XS);
            }
        });
    }

    /// Rolagens que fazem sentido agora: posição, nome e expressão pronta.
    fn row_rolls(&self, _: &Ui, list: &List, index: usize) -> Vec<(usize, String, String)> {
        let at = Some((list.id.as_str(), index));
        let rolls = list.rolls.iter().enumerate();
        rolls
            .filter(|(_, r)| {
                r.when
                    .as_ref()
                    .is_none_or(|w| self.computed.eval(at, w) != 0)
            })
            .filter_map(|(i, r)| {
                let ready = self
                    .computed
                    .render(self.sheet, Some((list, index)), &r.roll)?;
                Some((i, r.name.clone(), ready))
            })
            .collect()
    }

    fn summary(&self, list: &List, index: usize, row: &Row) -> String {
        let mut parts = Vec::new();
        for column in list.columns.iter().filter(|c| c.summary) {
            let stored = row
                .cells
                .get(&column.id)
                .cloned()
                .or_else(|| default_value(&column.kind));
            let number = self.computed.cell(&list.id, index, &column.id);
            match (&column.kind, stored) {
                (Kind::Calc { decimals, .. }, _) => {
                    parts.push(format!(
                        "{} {}",
                        column.name,
                        show_number(number, *decimals)
                    ));
                }
                (Kind::Check { .. }, Some(Value::Flag(true))) => parts.push(column.name.clone()),
                (Kind::Check { .. }, _) => {}
                (Kind::Text { .. } | Kind::Dice, Some(Value::Text(text))) => {
                    let text = text.trim();
                    if !text.is_empty() {
                        parts.push(text.to_owned());
                    }
                }
                (_, Some(value)) => {
                    parts.push(format!(
                        "{} {}",
                        column.name,
                        show_value(Some(column), &value)
                    ));
                }
                _ => {}
            }
        }
        parts.join(", ")
    }

    fn stored(&self, field: &Field, row: Option<(&List, usize)>) -> Option<Value> {
        match row {
            None => self.sheet.value(field),
            Some((list, i)) => self
                .sheet
                .rows(&list.id)
                .get(i)?
                .cells
                .get(&field.id)
                .cloned()
                .or_else(|| default_value(&field.kind)),
        }
    }

    /// O que mostrar: a edição em andamento ou o valor da ficha.
    fn current(&mut self, place: &Place, stored: Option<Value>) -> Option<Value> {
        match self.edits.get(place) {
            Some(edit) if edit.sent && Some(&edit.value) == stored.as_ref() => {
                self.edits.remove(place);
                stored
            }
            Some(edit) => Some(edit.value.clone()),
            None => stored,
        }
    }

    fn send(&mut self, place: Place, value: Value) {
        self.asks.push(Ask::Change(place.change(value.clone())));
        self.edits.insert(
            place,
            Edit {
                value,
                touched: Instant::now(),
                sent: true,
            },
        );
    }

    /// Guarda o que está sendo mexido e envia quando a pessoa termina.
    fn track(&mut self, place: Place, value: Value, changed: bool, busy: bool) {
        if changed {
            let edit = Edit {
                value,
                touched: Instant::now(),
                sent: false,
            };
            self.edits.insert(place.clone(), edit);
        }
        if let Some(edit) = self.edits.get(&place)
            && !edit.sent
            && (!busy || edit.touched.elapsed() >= TYPING)
        {
            let value = edit.value.clone();
            self.send(place, value);
        }
    }

    fn value(&mut self, ui: &mut Ui, field: &Field, row: Option<(&List, usize)>) {
        let t = self.t;
        let place = match row {
            None => Place::Field(field.id.clone()),
            Some((list, i)) => {
                let Some(row) = self.sheet.rows(&list.id).get(i) else {
                    return;
                };
                Place::Cell(list.id.clone(), row.id, field.id.clone())
            }
        };
        let stored = self.stored(field, row);
        match &field.kind {
            Kind::Calc { decimals, .. } => {
                let n = match row {
                    None => self.computed.get(&field.id),
                    Some((list, i)) => self.computed.cell(&list.id, i, &field.id),
                };
                ui.label(bold(show_number(n, *decimals)));
            }
            Kind::Test { .. } => {
                let n = self.computed.get(&field.id);
                ui.label(bold(signed(n)));
            }
            Kind::Number { maximum, .. } => match maximum {
                None => self.number(ui, field, place, stored),
                Some(max) => {
                    let layout = if ui.layout().prefer_right_to_left() {
                        Layout::right_to_left(Align::Center)
                    } else {
                        Layout::left_to_right(Align::Center)
                    };
                    let size = vec2(0.0, ui.spacing().interact_size.y);
                    ui.allocate_ui_with_layout(size, layout, |ui| {
                        ui.spacing_mut().item_spacing.x = space::XS;
                        let slash = |ui: &mut Ui| {
                            ui.label(RichText::new("/").color(t.muted));
                        };
                        // A leitura é sempre “atual / máximo”, seja qual for o lado.
                        if ui.layout().prefer_right_to_left() {
                            self.maximum(ui, max);
                            slash(ui);
                            self.number(ui, field, place, stored);
                        } else {
                            self.number(ui, field, place, stored);
                            slash(ui);
                            self.maximum(ui, max);
                        }
                    });
                }
            },
            Kind::Check { .. } => {
                let mut on = self.current(&place, stored) == Some(Value::Flag(true));
                let check = egui::Checkbox::new(&mut on, &field.name);
                let shown = ui.add_enabled(self.rights.edit, check);
                if !field.help.is_empty() {
                    shown.clone().on_hover_text(&field.help);
                }
                if shown.changed() {
                    self.send(place, Value::Flag(on));
                }
            }
            Kind::Choice { options, .. } => {
                let now = match self.current(&place, stored) {
                    Some(Value::Number(n)) => n,
                    _ => 0,
                };
                let name = options
                    .iter()
                    .find(|o| o.value == now)
                    .map_or("", |o| o.name.as_str());
                if !self.rights.edit {
                    ui.add(Label::new(name).truncate());
                    return;
                }
                let mut chosen = now;
                ComboBox::from_id_salt("choice")
                    .truncate()
                    .width(ui.available_width())
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for option in options {
                            ui.selectable_value(&mut chosen, option.value, &option.name);
                        }
                    });
                if chosen != now {
                    self.send(place, Value::Number(chosen));
                }
            }
            Kind::Text { limit, long } => {
                let stored = stored.unwrap_or(Value::Text(String::new()));
                self.text(ui, place, stored, *limit, *long, f32::INFINITY, None);
            }
            Kind::Dice => {
                let stored = stored.unwrap_or(Value::Text(String::new()));
                self.text(ui, place, stored, MAX_INPUT_CHARS, false, 120.0, None);
            }
        }
    }

    fn maximum(&mut self, ui: &mut Ui, field: &str) {
        if let Some(field) = self.template.field(field) {
            ui.push_id("max", |ui| self.value(ui, field, None));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        ui: &mut Ui,
        place: Place,
        stored: Value,
        limit: usize,
        long: bool,
        width: f32,
        style: Option<TextStyle>,
    ) -> Response {
        let Some(Value::Text(mut text)) = self.current(&place, Some(stored)) else {
            return ui.label("");
        };
        if !self.rights.edit {
            let shown = if text.is_empty() { "—" } else { &text };
            return ui.add(Label::new(shown).wrap());
        }
        let edit = if long {
            TextEdit::multiline(&mut text).desired_rows(3)
        } else {
            TextEdit::singleline(&mut text)
        };
        let shown = ui.add(
            edit.id_salt("text")
                .font(style.unwrap_or(TextStyle::Body))
                .char_limit(limit)
                .align(Align2::LEFT_CENTER)
                .min_size(vec2(0.0, ui.spacing().interact_size.y))
                .desired_width(width.min(ui.available_width())),
        );
        self.track(place, Value::Text(text), shown.changed(), shown.has_focus());
        shown
    }

    fn number(&mut self, ui: &mut Ui, field: &Field, place: Place, stored: Option<Value>) {
        let Kind::Number {
            min, max, decimals, ..
        } = &field.kind
        else {
            return;
        };
        let (min, max, decimals) = (*min, *max, *decimals);
        let Some(Value::Number(now)) = self.current(&place, stored) else {
            return;
        };
        if !self.rights.edit {
            ui.label(bold(show_number(now, decimals)));
            return;
        }
        let unit = 10f64.powi(decimals.into());
        let mut value = now as f64 / unit;
        let speed = if max - min > 1000 { 1.0 } else { 0.08 };
        let drag = DragValue::new(&mut value)
            .speed(speed)
            .range(min as f64 / unit..=max as f64 / unit)
            .max_decimals(decimals.into())
            .update_while_editing(false)
            .min_size(vec2(44.0, ui.spacing().interact_size.y))
            .custom_formatter(move |n, _| show_number((n * unit).round() as i64, decimals))
            .custom_parser(move |text| parse_number(text, now as f64 / unit, min >= 0));
        let shown = ui.add(drag);
        let next = ((value * unit).round() as i64).clamp(min, max);
        let busy = shown.dragged() || shown.has_focus();
        self.track(place, Value::Number(next), shown.changed(), busy);
        let mut tip = String::new();
        if !field.help.is_empty() {
            tip = format!("{}\n", field.help);
        }
        if min >= 0 {
            tip += "Arraste ou clique para escrever. +5 soma e −5 tira.";
        } else {
            tip += "Arraste ou clique para escrever.";
        }
        shown.on_hover_text(format!("{}\n{tip}", field.name));
    }
}

/// Aceita vírgula e, em campo que não tem negativos, `+5` e `-5` como soma e subtração.
fn parse_number(text: &str, now: f64, relative: bool) -> Option<f64> {
    let text = text.trim().replace(',', ".").replace('−', "-");
    if relative && let Some(sign) = text.chars().next().filter(|c| "+-".contains(*c)) {
        let n: f64 = text[1..].trim().parse().ok()?;
        return Some(if sign == '+' { now + n } else { now - n });
    }
    text.parse().ok()
}

/// Uma mudança em palavras: onde, e o valor novo.
pub fn describe(change: &Change, sheet: &Sheet, template: &Template) -> (String, String) {
    let cells = |list: &List, cells: &moonlight_core::sheet::Values| {
        let columns = list.columns.iter();
        let parts: Vec<_> = columns
            .filter_map(|c| {
                let value = show_value(Some(c), cells.get(&c.id)?);
                Some(format!("{}: {value}", c.name))
            })
            .collect();
        parts.join("; ")
    };
    match change {
        Change::Name(name) => ("Nome".into(), name.clone()),
        Change::Field { field, value } => {
            let spec = template.field(field);
            let name = spec.map_or(field.as_str(), |f| &f.name);
            (name.to_owned(), show_value(spec, value))
        }
        Change::Cell {
            list,
            row,
            column,
            value,
        } => {
            let spec = template.list(list);
            let title = match (spec, sheet.row(list, *row)) {
                (Some(list), Some(row)) => row_title(list, row),
                _ => "linha apagada".into(),
            };
            let column = spec.and_then(|l| l.column(column));
            let name = column.map_or("", |c| &c.name);
            (format!("{title}, {name}"), show_value(column, value))
        }
        Change::PutRow { list, cells: c, .. } => match template.list(list) {
            Some(list) => {
                let row = Row {
                    id: 0,
                    cells: c.clone(),
                };
                let title = row_title(list, &row);
                (
                    format!("Novo em {}: {title}", section_of(template, list)),
                    cells(list, c),
                )
            }
            None => (list.clone(), String::new()),
        },
        Change::RemoveRow { list, row } => {
            let title = match (template.list(list), sheet.row(list, *row)) {
                (Some(list), Some(row)) => {
                    format!("{}: {}", section_of(template, list), row_title(list, row))
                }
                _ => "linha".into(),
            };
            (title, "apagar".into())
        }
    }
}

fn section_of<'a>(template: &'a Template, list: &List) -> &'a str {
    template
        .sections
        .iter()
        .find(|s| s.list.as_ref().is_some_and(|l| l.id == list.id))
        .map_or("", |s| &s.name)
}

/// Barra fina de quanto resta.
pub fn bar(ui: &mut Ui, t: &Tokens, portion: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, space::XS), Sense::hover());
    ui.painter().rect_filled(rect, line::STRONG, t.press);
    let mut full = rect;
    full.max.x = rect.left() + rect.width() * portion;
    let ink = match portion {
        p if p > 0.5 => t.success,
        p if p > 0.25 => t.warn,
        _ => t.error,
    };
    ui.painter().rect_filled(full, line::STRONG, ink);
}

/// Ícone usado onde a ficha aparece em listas.
pub fn mark(ui: &mut Ui, t: &Tokens, side: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    icons::paint(ui.painter(), rect, Icon::Person, t.muted);
}

#[cfg(test)]
mod tests {
    use moonlight_core::sheet::catalog::Catalog;

    use super::*;

    #[test]
    fn numbers_accept_commas_and_relative_changes() {
        assert_eq!(parse_number("2,5", 0.0, true), Some(2.5));
        assert_eq!(parse_number("+5", 10.0, true), Some(15.0));
        assert_eq!(parse_number("−7", 10.0, true), Some(3.0));
        assert_eq!(parse_number("-7", 10.0, false), Some(-7.0));
        assert_eq!(parse_number("oi", 10.0, true), None);
        assert_eq!((signed(-2), signed(0)), ("−2".into(), "+0".into()));
    }

    #[test]
    fn changes_are_described_in_words() {
        let catalog = Catalog::built_in();
        let template = catalog.latest("quinta-edicao-2024").unwrap().clone();
        let mut sheet = Sheet::new("Lia", &template).unwrap();
        let change = Change::Field {
            field: "limite_des".into(),
            value: Value::Number(0),
        };
        assert_eq!(
            describe(&change, &sheet, &template),
            ("Destreza na defesa".into(), "Nenhuma (pesada)".into())
        );
        let row = new_row("ataques");
        let id = row.row().unwrap().1;
        sheet.apply(&template, row).unwrap();
        let name = Change::Cell {
            list: "ataques".into(),
            row: id,
            column: "ataque".into(),
            value: Value::Text("Arco".into()),
        };
        sheet.apply(&template, name).unwrap();
        let gone = Change::RemoveRow {
            list: "ataques".into(),
            row: id,
        };
        assert_eq!(describe(&gone, &sheet, &template).0, "Ataques: Arco");
    }

    #[test]
    fn typing_is_sent_once_and_flushed_on_exit() {
        let mut view = SheetView::default();
        let place = Place::Field("anotacoes".into());
        view.edits.insert(
            place,
            Edit {
                value: Value::Text("oi".into()),
                touched: Instant::now(),
                sent: false,
            },
        );
        assert_eq!(view.flush().len(), 1);
        assert_eq!(view.flush().len(), 0);
    }
}
