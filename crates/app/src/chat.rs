//! Coluna da direita: conversa, dados e mensagem.

use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align, Align2, ComboBox, Frame, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers,
    Panel, Rect, Response, RichText, Role, ScrollArea, Sense, Shape, Stroke, TextEdit, TextStyle,
    Ui, WidgetInfo, vec2,
};
use moonlight_core::{
    dice::{Expr, MAX_INPUT_CHARS, Mode, Roll, RolledTerm},
    model::{Action, Audience, Body, ChatEntry, MAX_TEXT_CHARS, Person, PersonId},
};

use crate::{
    design::{self, Tokens, line, space},
    home::day_name,
    icons::{Icon, die_outline},
    widgets::{Btn, Kind, avatar, bold, empty_state, inline_icon, message, segmented},
};

const QUICK_DICE: [u32; 7] = [4, 6, 8, 10, 12, 20, 100];
/// Mensagens seguidas da mesma pessoa ficam juntas dentro deste intervalo.
const GROUP_MS: i64 = 5 * 60 * 1000;
/// Acima disso, os dados viram texto em vez de desenho.
const MAX_DRAWN_DICE: usize = 20;
/// Em painel mais baixo que isto, a conversa ganha o espaço da linha de expressão;
/// `/r 2d6+3` continua valendo no campo de mensagem.
const SHORT: f32 = 520.0;
const FADE: Duration = Duration::from_millis(140);

#[derive(Default)]
pub struct Chat {
    entries: Vec<ChatEntry>,
    /// Posição da primeira mensagem no histórico completo da sala.
    first: u64,
    /// Alturas já medidas: só o que está visível é montado a cada quadro.
    heights: Vec<Option<f32>>,
    measured_for: (f32, f32, f32),
    /// Chegada da última mensagem, para ela surgir com suavidade.
    arrived: Option<Instant>,
    text: String,
    whisper_to: Option<PersonId>,
    expr: String,
    pub mode: Mode,
    pub secret: bool,
    error: Option<String>,
}

pub enum ChatAction {
    Send(Action),
    LoadOlder(u64),
}

/// Quem está olhando a conversa e o que pode fazer agora.
pub struct Viewer<'a> {
    pub you: PersonId,
    pub people: &'a [Person],
    pub connected: bool,
}

impl Chat {
    pub fn push(&mut self, entry: ChatEntry) {
        self.entries.push(entry);
        self.heights.push(None);
        self.arrived = Some(Instant::now());
    }

    pub fn history(&mut self, reset: bool, start: u64, entries: Vec<ChatEntry>) {
        if reset {
            self.entries.clear();
            self.first = start;
        }
        self.entries.extend(entries);
        self.heights = vec![None; self.entries.len()];
    }

    pub fn prepend(&mut self, start: u64, mut older: Vec<ChatEntry>) {
        older.append(&mut self.entries);
        self.entries = older;
        self.first = start;
        self.heights = vec![None; self.entries.len()];
    }

    pub fn whisper_to(&mut self, who: PersonId) {
        self.whisper_to = Some(who);
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, viewer: &Viewer) -> Option<ChatAction> {
        let mut action = None;
        let short = ui.available_height() < SHORT;
        Panel::bottom("composer")
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin {
                top: space::M as i8,
                ..Default::default()
            }))
            .show(ui, |ui| action = self.composer(ui, t, viewer, short));
        self.log(ui, t, viewer.you).or(action)
    }

    fn log(&mut self, ui: &mut Ui, t: &Tokens, you: PersonId) -> Option<ChatAction> {
        let mut action = None;
        let area = ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true);
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if you == PersonId::Gm && self.first > 0 {
                ui.vertical_centered(|ui| {
                    let older = Btn::new(Kind::Ghost, "Carregar mensagens anteriores");
                    if older.show(ui, t).clicked() {
                        action = Some(ChatAction::LoadOlder(self.first));
                    }
                });
            }
            if self.entries.is_empty() {
                ui.add_space(space::XXL);
                let hint = "Escreva uma mensagem ou role um dado abaixo.";
                empty_state(ui, t, Icon::Whisper, "A conversa começa aqui", hint);
            }
            let key = (
                ui.available_width(),
                ui.text_style_height(&TextStyle::Body),
                t.gap,
            );
            if self.measured_for != key {
                self.measured_for = key;
                self.heights.fill(None);
            }
            let fade = self.fade(ui);
            let last = self.entries.len().saturating_sub(1);
            let today = Local::now().date_naive();
            for i in 0..self.entries.len() {
                let entry = &self.entries[i];
                if let Some(h) = self.heights[i] {
                    let size = vec2(ui.available_width(), h);
                    if !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, size)) {
                        ui.allocate_space(size);
                        continue;
                    }
                }
                let when = local(entry.at);
                let before = i.checked_sub(1).map(|p| &self.entries[p]);
                let day = when.map(|w| w.date_naive());
                let new_day = day != before.and_then(|b| local(b.at)).map(|w| w.date_naive());
                let grouped = !new_day && before.is_some_and(|b| same_group(b, entry));
                let shown = ui.vertical(|ui| {
                    if i == last {
                        ui.set_opacity(fade);
                    }
                    if let Some(day) = day.filter(|_| new_day) {
                        ui.add_space(space::S);
                        ui.vertical_centered(|ui| {
                            let name = RichText::new(day_name(day, today)).small();
                            ui.label(name.color(t.muted));
                        });
                    }
                    show_entry(ui, t, entry, you, when, grouped);
                });
                self.heights[i] = Some(shown.response.rect.height());
            }
        });
        action
    }

    fn fade(&mut self, ui: &Ui) -> f32 {
        let Some(at) = self.arrived else { return 1.0 };
        let done = at.elapsed().as_secs_f32() / FADE.as_secs_f32();
        if done >= 1.0 || ui.style().animation_time == 0.0 {
            self.arrived = None;
            return 1.0;
        }
        ui.ctx().request_repaint();
        done
    }

    fn composer(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        viewer: &Viewer,
        short: bool,
    ) -> Option<ChatAction> {
        let gm = viewer.you == PersonId::Gm;
        let connected = viewer.connected;
        let mut send = None;
        ui.spacing_mut().item_spacing.y = t.gap;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let count = QUICK_DICE.len() as f32;
            let width = (ui.available_width() - space::XS * (count - 1.0)) / count;
            for sides in QUICK_DICE {
                if die_button(ui, t, sides, width, connected).clicked() {
                    let mode = if sides == 20 { self.mode } else { Mode::Normal };
                    send = self.roll(&format!("1d{sides}"), mode);
                }
            }
        });
        ui.horizontal(|ui| {
            let options = [
                (Mode::Normal, "Normal", "Normal"),
                (Mode::Advantage, "Vantagem", "Vant."),
                (Mode::Disadvantage, "Desvantagem", "Desv."),
            ];
            if !short {
                segmented(ui, t, &mut self.mode, &options);
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.secret_button(ui, t, gm);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    segmented(ui, t, &mut self.mode, &options);
                });
            });
        });
        if !short {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let roll = Btn::new(Kind::Secondary, "Rolar").enabled(connected);
                    let mut go = roll.show(ui, t).clicked();
                    self.secret_button(ui, t, gm);
                    let field = ui.add(
                        TextEdit::singleline(&mut self.expr)
                            .hint_text("2d6+3")
                            .char_limit(MAX_INPUT_CHARS)
                            .align(egui::Align2::LEFT_CENTER)
                            .min_size(vec2(0.0, ui.spacing().interact_size.y))
                            .desired_width(f32::INFINITY),
                    );
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        field.request_focus();
                        go |= connected;
                    }
                    if go {
                        send = self.roll(&self.expr.clone(), self.mode);
                    }
                });
            });
        }
        if gm && self.secret {
            note(ui, t, Icon::Secret, "Só você verá as próximas rolagens.");
        }
        if !short {
            ui.separator();
        }

        // Quem saiu deixa de ser destino, para o sussurro nunca virar mensagem pública.
        let target = self
            .whisper_to
            .map(|id| viewer.people.iter().find(|p| p.id == id && p.online));
        let gone = matches!(target, Some(None));
        let whispering = target.flatten().map(|p| p.name.as_str());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Para").color(t.muted));
            ComboBox::from_id_salt("whisper")
                .truncate()
                .width((ui.available_width() - space::XXL).min(180.0))
                .selected_text(match (gone, whispering) {
                    (true, _) => "Pessoa ausente",
                    (_, Some(name)) => name,
                    _ => "Todos",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.whisper_to, None, "Todos");
                    let others = |p: &&Person| p.online && p.id != viewer.you;
                    for p in viewer.people.iter().filter(others) {
                        ui.selectable_value(&mut self.whisper_to, Some(p.id), &p.name);
                    }
                });
        });
        if self.whisper_to.is_some() {
            let text = if gm || self.whisper_to == Some(PersonId::Gm) {
                "Sussurro: só vocês dois leem."
            } else {
                "Sussurro: só vocês dois e o mestre leem."
            };
            note(ui, t, Icon::Whisper, text);
        }

        // Enter envia; Shift+Enter quebra a linha.
        let side = ui.spacing().interact_size.y;
        ui.horizontal_top(|ui| {
            let width = ui.available_width() - side - ui.spacing().item_spacing.x;
            let field = ScrollArea::vertical()
                .max_height(side * 3.0)
                .max_width(width)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut self.text)
                            .hint_text("Mensagem ou /r 2d6+3")
                            .char_limit(MAX_TEXT_CHARS)
                            .desired_rows(1)
                            .min_size(vec2(0.0, side))
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(width)
                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
                    )
                })
                .inner;
            let enter =
                field.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            let ready = connected && !gone && !self.text.trim().is_empty();
            let name = if self.whisper_to.is_some() {
                "Sussurrar"
            } else {
                "Enviar"
            };
            let button = Btn::icon_only(Icon::Send, name)
                .kind(Kind::Secondary)
                .enabled(ready)
                .show(ui, t);
            if button.clicked() || (enter && ready) {
                send = self.submit();
                field.request_focus();
            }
            if field.changed() {
                self.error = None;
            }
        });
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        } else if !connected {
            message(ui, Icon::Alert, t.warn, "Sem conexão com o mestre.");
        }
        send.map(ChatAction::Send)
    }

    fn secret_button(&mut self, ui: &mut Ui, t: &Tokens, gm: bool) {
        let secret = Btn::icon_only(Icon::Secret, "Rolagem secreta").selected(self.secret);
        if gm && secret.show(ui, t).clicked() {
            self.secret = !self.secret;
        }
    }

    fn submit(&mut self) -> Option<Action> {
        let text = self.text.trim();
        let command = text
            .strip_prefix("/rolar ")
            .or_else(|| text.strip_prefix("/r "))
            .map(str::to_owned);
        let action = match command {
            Some(expr) => self.roll(&expr, Mode::Normal)?,
            None if text.starts_with('/') => {
                self.error = Some("Comando desconhecido. Use /r 2d6+3.".into());
                return None;
            }
            None => Action::Say {
                text: text.into(),
                to: self.whisper_to,
            },
        };
        self.text.clear();
        self.error = None;
        Some(action)
    }

    /// Confere aqui para avisar na hora; o mestre confere de novo e sorteia.
    fn roll(&mut self, expr: &str, mode: Mode) -> Option<Action> {
        let parsed = Expr::parse(expr).and_then(|e| match mode {
            Mode::Normal => Ok(e),
            _ => e.with_mode(mode),
        });
        match parsed {
            Ok(e) => {
                self.error = None;
                self.mode = Mode::Normal;
                let suffix = match e.mode() {
                    Mode::Normal => "",
                    Mode::Advantage => " vantagem",
                    Mode::Disadvantage => " desvantagem",
                };
                Some(Action::Roll {
                    expr: format!("{e}{suffix}"),
                    secret: self.secret,
                })
            }
            Err(e) => {
                self.error = Some(e.to_string());
                None
            }
        }
    }
}

fn note(ui: &mut Ui, t: &Tokens, icon: Icon, text: &str) {
    message(ui, icon, t.warn, RichText::new(text).small().color(t.muted));
}

fn local(at: i64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(at).map(|t| t.with_timezone(&Local))
}

fn same_group(a: &ChatEntry, b: &ChatEntry) -> bool {
    a.from == b.from
        && a.from_name == b.from_name
        && a.audience == b.audience
        && (0..GROUP_MS).contains(&(b.at - a.at))
}

/// Botão com a silhueta do dado e o número dentro.
fn die_button(ui: &mut Ui, t: &Tokens, sides: u32, width: f32, enabled: bool) -> Response {
    let mut font = design::strong().resolve(ui.style());
    font.size = (font.size * 0.86).min(width * 0.36);
    let height = (width * 1.05).max(ui.spacing().interact_size.y);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    let name = format!("d{sides}");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    let warm = ui.ctx().animate_bool_with_time(
        response.id,
        enabled && response.hovered(),
        ui.style().animation_time,
    );
    let fill = if response.is_pointer_button_down_on() {
        t.press
    } else {
        t.raised.lerp_to_gamma(t.hover, warm)
    };
    let ink = if enabled { t.text } else { t.muted };
    let edge = if !enabled {
        t.border
    } else if response.has_focus() {
        t.accent_text
    } else {
        t.muted.lerp_to_gamma(t.accent_text, warm)
    };
    let weight = if response.has_focus() {
        line::STRONG
    } else {
        line::THIN + 0.4 * warm
    };
    let r = width.min(height) / 2.0 - line::STRONG;
    ui.painter().add(Shape::convex_polygon(
        die_outline(sides, rect.center(), r * 0.92),
        fill,
        Stroke::new(weight, edge),
    ));
    let drop = if sides == 4 { r * 0.22 } else { 0.0 };
    let center = rect.center() + vec2(0.0, drop);
    ui.painter()
        .text(center, Align2::CENTER_CENTER, sides.to_string(), font, ink);
    response.on_hover_text(format!("Rolar 1{name}"))
}

fn show_entry(
    ui: &mut Ui,
    t: &Tokens,
    entry: &ChatEntry,
    you: PersonId,
    when: Option<DateTime<Local>>,
    grouped: bool,
) {
    let tag = match &entry.audience {
        Audience::Everyone => None,
        Audience::GmOnly => Some((Icon::Secret, "Rolagem secreta: só você vê".to_owned())),
        Audience::Whisper { to, .. } if *to == you => {
            Some((Icon::Whisper, "Sussurro para você".to_owned()))
        }
        Audience::Whisper { to_name, .. } => {
            Some((Icon::Whisper, format!("Sussurro para {to_name}")))
        }
    };
    let gm = entry.from == PersonId::Gm;
    let side = (ui.text_style_height(&TextStyle::Body) * 1.5).round();
    ui.add_space(if grouped {
        space::XS
    } else {
        t.gap + space::XS
    });
    ui.horizontal_top(|ui| {
        if grouped {
            ui.allocate_space(vec2(side, 0.0));
        } else {
            avatar(ui, t, &entry.from_name, gm, side);
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if !grouped {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if let Some(when) = when {
                        let time = RichText::new(when.format("%H:%M").to_string()).small();
                        ui.label(time.color(t.muted));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                        ui.add(Label::new(bold(&entry.from_name)).truncate());
                    });
                });
            }
            match (&entry.body, tag) {
                (Body::Text(text), None) => {
                    ui.add(Label::new(text).wrap());
                }
                (body, tag) => {
                    t.raised_frame().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if let Some((icon, tag)) = tag.filter(|_| !grouped) {
                            message(ui, icon, t.warn, RichText::new(tag).small().color(t.warn));
                        }
                        match body {
                            // O itálico marca o sussurro mesmo sem a cor.
                            Body::Text(text) => {
                                ui.add(Label::new(RichText::new(text).italics()).wrap());
                            }
                            Body::Roll(roll) => show_roll(ui, t, roll),
                            Body::Drawn { title, lines } => {
                                ui.add(Label::new(bold(title)).wrap());
                                for line in lines {
                                    ui.add(Label::new(line).wrap());
                                }
                            }
                        }
                    });
                }
            }
        });
    });
}

#[derive(Debug, PartialEq)]
enum Natural {
    Critical,
    Fumble,
}

/// 20 ou 1 natural no único d20 que valeu.
fn natural(roll: &Roll) -> Option<Natural> {
    let mut kept = roll.terms.iter().filter_map(|term| match term {
        RolledTerm::Dice {
            sides: 20,
            dice,
            negative: false,
        } => Some(dice),
        _ => None,
    });
    let dice = kept.next()?;
    let mut valid = dice.iter().filter(|d| d.kept);
    match (kept.next(), valid.next(), valid.next()) {
        (None, Some(die), None) if die.value == 20 => Some(Natural::Critical),
        (None, Some(die), None) if die.value == 1 => Some(Natural::Fumble),
        _ => None,
    }
}

fn show_roll(ui: &mut Ui, t: &Tokens, roll: &Roll) {
    let mode = match roll.mode {
        Mode::Normal => "",
        Mode::Advantage => " com vantagem",
        Mode::Disadvantage => " com desvantagem",
    };
    let natural = natural(roll);
    let ink = match natural {
        Some(Natural::Critical) => t.success,
        Some(Natural::Fumble) => t.error,
        None => t.text,
    };
    if let Some(label) = &roll.label {
        ui.add(Label::new(bold(label)).wrap());
    }
    ui.horizontal(|ui| {
        let total = RichText::new(roll.total.to_string()).text_style(design::number());
        ui.label(total.color(ink));
        let expr = RichText::new(format!("{}{mode}", roll.expr)).color(t.muted);
        let expr = Label::new(expr).wrap();
        let verdict = match natural {
            Some(Natural::Critical) => Some((Icon::Star, "Crítico!")),
            Some(Natural::Fumble) => Some((Icon::Alert, "Falha crítica")),
            None => None,
        };
        let Some((icon, text)) = verdict else {
            ui.add(expr);
            return;
        };
        ui.vertical(|ui| {
            ui.add(expr);
            ui.horizontal(|ui| {
                inline_icon(ui, icon, ink);
                ui.label(bold(text).color(ink));
            });
        });
    });
    show_dice(ui, t, roll);
}

/// Cada dado com o formato dele; o descartado aparece riscado.
fn show_dice(ui: &mut Ui, t: &Tokens, roll: &Roll) {
    let count: usize = roll
        .terms
        .iter()
        .map(|term| match term {
            RolledTerm::Dice { dice, .. } => dice.len(),
            RolledTerm::Flat(_) => 0,
        })
        .sum();
    if count == 0 {
        return;
    }
    if count > MAX_DRAWN_DICE {
        ui.add(Label::new(RichText::new(listed(roll)).small().color(t.muted)).wrap());
        return;
    }
    let side = (ui.text_style_height(&TextStyle::Body) * 1.6).round();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
        ui.spacing_mut().interact_size.y = side;
        for (i, term) in roll.terms.iter().enumerate() {
            let (negative, text) = match term {
                RolledTerm::Flat(n) => (*n < 0, Some(n.abs().to_string())),
                RolledTerm::Dice { negative, .. } => (*negative, None),
            };
            if i > 0 || negative {
                ui.label(RichText::new(if negative { "−" } else { "+" }).color(t.muted));
            }
            if let Some(text) = text {
                ui.label(text);
            }
            if let RolledTerm::Dice { dice, sides, .. } = term {
                for die in dice {
                    die_result(ui, t, *sides, die.value, die.kept, side);
                }
            }
        }
    });
}

fn die_result(ui: &mut Ui, t: &Tokens, sides: u32, value: u32, kept: bool, side: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let ink = if kept { t.text } else { t.muted };
    let edge = if kept { t.muted } else { t.border };
    let r = side / 2.0 - line::THIN;
    ui.painter().add(Shape::convex_polygon(
        die_outline(sides, rect.center(), r * 0.9),
        if kept { t.bg } else { t.raised },
        Stroke::new(line::THIN, edge),
    ));
    let mut font = design::strong().resolve(ui.style());
    font.size = side * if value > 99 { 0.36 } else { 0.48 };
    let center = rect.center() + vec2(0.0, if sides == 4 { r * 0.2 } else { 0.0 });
    ui.painter()
        .text(center, Align2::CENTER_CENTER, value.to_string(), font, ink);
    if !kept {
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_top()],
            Stroke::new(line::STRONG, t.muted),
        );
    }
    let state = if kept { "" } else { ", descartado" };
    let name = format!("d{sides}: {value}{state}");
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    response.on_hover_text(name);
}

/// `4, 2 + 3`, para rolagens com muitos dados.
fn listed(roll: &Roll) -> String {
    let mut text = String::new();
    for (i, term) in roll.terms.iter().enumerate() {
        let (negative, value) = match term {
            RolledTerm::Flat(n) => (*n < 0, n.abs().to_string()),
            RolledTerm::Dice { negative, dice, .. } => {
                let values: Vec<_> = dice.iter().map(|d| d.value.to_string()).collect();
                (*negative, format!("[{}]", values.join(", ")))
            }
        };
        text += match (i, negative) {
            (0, false) => "",
            (0, true) => "−",
            (_, false) => " + ",
            (_, true) => " − ",
        };
        text += &value;
    }
    text
}

#[cfg(test)]
mod tests {
    use moonlight_core::{dice::Die, model::PlayerId};

    use super::*;

    fn d20(values: &[(u32, bool)]) -> RolledTerm {
        RolledTerm::Dice {
            negative: false,
            sides: 20,
            dice: values
                .iter()
                .map(|&(value, kept)| Die { value, kept })
                .collect(),
        }
    }

    fn roll(terms: Vec<RolledTerm>) -> Roll {
        Roll {
            expr: String::new(),
            mode: Mode::Normal,
            terms,
            total: 0,
            label: None,
        }
    }

    #[test]
    fn criticals_look_only_at_the_die_that_counts() {
        let of = |terms| natural(&roll(terms));
        assert_eq!(
            of(vec![d20(&[(20, true)]), RolledTerm::Flat(5)]),
            Some(Natural::Critical)
        );
        assert_eq!(of(vec![d20(&[(1, true)])]), Some(Natural::Fumble));
        assert_eq!(of(vec![d20(&[(20, false), (7, true)])]), None);
        assert_eq!(
            of(vec![d20(&[(1, false), (20, true)])]),
            Some(Natural::Critical)
        );
        assert_eq!(of(vec![d20(&[(20, true), (20, true)])]), None);
        assert_eq!(of(vec![RolledTerm::Flat(20)]), None);
    }

    #[test]
    fn messages_group_by_person_audience_and_time() {
        let ana = PersonId::Player(PlayerId([1; 32]));
        let entry = |from, at, audience| ChatEntry {
            at,
            from,
            from_name: "x".into(),
            audience,
            body: Body::Text(String::new()),
        };
        let first = entry(ana, 0, Audience::Everyone);
        assert!(same_group(&first, &entry(ana, 1000, Audience::Everyone)));
        assert!(!same_group(
            &first,
            &entry(ana, GROUP_MS, Audience::Everyone)
        ));
        assert!(!same_group(
            &first,
            &entry(PersonId::Gm, 1000, Audience::Everyone)
        ));
        // Um sussurro nunca se junta a uma mensagem pública.
        assert!(!same_group(&first, &entry(ana, 1000, Audience::GmOnly)));
    }
}
