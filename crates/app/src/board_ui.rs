//! O que fica em volta do mapa: ferramentas, barra de cenas e tokens, e painéis.

use std::{fs, path::Path};

use eframe::egui::{
    Align, ComboBox, DragValue, Frame, Key, Label, Layout, Panel, Popup, PopupCloseBehavior, Rect,
    RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind, Ui, UiBuilder, vec2,
};
use moonlight_core::{
    light::{Ambient, Glow, Light, MAX_REACH, Sight, Wall, WallId, WallKind},
    model::{Action, PersonId, PlayerId},
    scene::{
        AreaKind, Condition, FighterView, GridKind, Life, LifeRule, LifeView, Look, MAX_MAP_BYTES,
        MAX_NAME, PresetKind, Pt, Scale, Scene, SceneId, Seed, Shape, Size, Token, TokenId,
        TokenView, Unit,
    },
    table::GmError,
};

use crate::{
    board::{Ask, Board, Brush, Context, Tool},
    combat::next_label,
    design::{Tokens, radius, space},
    dock::Tab,
    icons::Icon,
    map::rgb,
    native::Picker,
    portrait::{self, Studio},
    widgets::{
        Btn, Kind, bold, confirm, decimal, dialog, dialog_buttons, field, inline_icon, segmented,
    },
};

/// Cores de tokens e desenhos.
const INKS: [([u8; 3], &str); 8] = [
    ([0xB0, 0x3A, 0x3A], "Vermelho"),
    ([0xD9, 0x7A, 0x1E], "Laranja"),
    ([0xE0, 0xB8, 0x2E], "Amarelo"),
    ([0x3E, 0x8E, 0x4E], "Verde"),
    ([0x2F, 0x6F, 0xC4], "Azul"),
    ([0x7B, 0x4F, 0xB5], "Roxo"),
    ([0x6B, 0x72, 0x80], "Cinza"),
    ([0x1E, 0x22, 0x2B], "Preto"),
];
pub const SIDE_PANEL: f32 = 268.0;
/// Altura da linha do turno em janela pequena.
const STRIP: f32 = 50.0;

/// Como o próximo desenho ou pincel vai sair.
pub struct Paint {
    pub color: [u8; 3],
    pub secret: bool,
    pub reveal: bool,
    /// Diâmetro do pincel da névoa, em casas.
    pub brush: f32,
    /// Portas novas nascem secretas.
    pub secret_door: bool,
    pub glow: Glow,
}

/// Alcances em décimos de casa.
const GLOWS: [(&str, u16, u16); 4] = [
    ("Vela", 10, 20),
    ("Tocha", 40, 80),
    ("Lampião", 60, 120),
    ("Clarão", 120, 240),
];

impl Default for Paint {
    fn default() -> Self {
        Self {
            color: INKS[4].0,
            secret: false,
            reveal: true,
            brush: 3.0,
            secret_door: false,
            glow: Glow {
                bright: GLOWS[1].1,
                dim: GLOWS[1].2,
            },
        }
    }
}

#[derive(Default)]
pub struct Forms {
    pub editing: Option<TokenId>,
    pub removing: Vec<TokenId>,
    pub text: Option<(Pt, String)>,
    naming_scene: Option<String>,
    configuring: bool,
    deleting: Option<Scene>,
    unmapping: Option<Scene>,
    unwalling: Option<Scene>,
    light: Option<(Light, Light)>,
    /// Cópia em edição e o original de quando ela foi feita.
    scene: Option<(Scene, Scene)>,
    token: Option<(Token, Token)>,
    picker: Option<(SceneId, Picker)>,
    portrait: Option<(TokenId, Studio)>,
    damage: i32,
    condition: String,
    turns: u32,
    own_bar: Option<bool>,
    /// Última cena trazida à vista na barra.
    chip: Option<SceneId>,
}

fn small(text: impl Into<String>, t: &Tokens) -> RichText {
    RichText::new(text).small().color(t.muted)
}

fn life_text(life: &LifeView) -> Option<String> {
    match life {
        LifeView::Unknown => None,
        LifeView::Bar(0) => Some("Caído".into()),
        LifeView::Bar(n) if *n > 5 => Some("Pouco ou nada ferido".into()),
        LifeView::Bar(_) => Some("Bem ferido".into()),
        LifeView::Number(l) => {
            let temp = if l.temp > 0 {
                format!(", mais {} temporária", l.temp)
            } else {
                String::new()
            };
            Some(format!("Vida {} de {}{temp}", l.now, l.max))
        }
    }
}

fn condition_text(c: &Condition) -> String {
    match c.turns {
        None => c.name.clone(),
        Some(1) => format!("{}, 1 turno", c.name),
        Some(n) => format!("{}, {n} turnos", c.name),
    }
}

pub fn token_card(ui: &mut Ui, t: &Tokens, token: &TokenView) {
    ui.label(bold(token.name.as_deref().unwrap_or("Criatura")));
    if let Some(life) = life_text(&token.life) {
        ui.label(life);
    }
    for c in &token.conditions {
        ui.label(RichText::new(condition_text(c)).color(t.warn));
    }
    if token.hidden {
        ui.label(small("Oculto dos jogadores", t));
    }
}

fn inks(ui: &mut Ui, t: &Tokens, color: &mut [u8; 3]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        for (ink, name) in INKS {
            let side = (ui.spacing().interact_size.y * 0.75).round();
            let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
            ui.painter()
                .rect_filled(rect.shrink(2.0), radius::M, rgb(ink));
            if *color == ink {
                let edge = Stroke::new(2.0, t.accent_text);
                ui.painter()
                    .rect_stroke(rect, radius::M, edge, StrokeKind::Inside);
            }
            response.widget_info(|| {
                eframe::egui::WidgetInfo::selected(
                    eframe::egui::Role::RadioButton,
                    true,
                    *color == ink,
                    name,
                )
            });
            if response.on_hover_text(name).clicked() {
                *color = ink;
            }
        }
    });
}

/// Painel por cima do mapa, que segura os cliques.
fn floating<R>(ui: &mut Ui, t: &Tokens, area: Rect, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = if id == "toolbar" { space::XS } else { space::S };
    let builder = UiBuilder::new()
        .max_rect(area)
        .id_salt(id)
        .sense(Sense::click_and_drag());
    ui.scope_builder(builder, |ui| {
        Frame::new()
            .fill(t.surface)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(radius::L)
            .inner_margin(margin)
            .show(ui, add)
            .inner
    })
    .inner
}

impl Board {
    /// A aba inteira, quando há o que mostrar.
    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        Panel::bottom("scene-bar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.surface)
                    .inner_margin(vec2(space::S, space::XS)),
            )
            .show(ui, |ui| self.bar(ui, t, cx, &mut out));
        if self.scene.is_some() {
            let area = ui.available_rect_before_wrap();
            ui.scope(|ui| self.show_map(ui, t, cx, &mut out));
            self.overlays(ui, t, cx, area.shrink(space::S), &mut out);
        }
        self.dialogs(ui, t, cx, &mut out);
        out
    }

    fn overlays(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, area: Rect, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        let wide = area.width() > 660.0;
        let mut left = area;
        if wide {
            left.max.x -= SIDE_PANEL + space::S;
        }
        let mut below = area.top();
        let tools = ui.scope_builder(UiBuilder::new().max_rect(left).id_salt("tools"), |ui| {
            floating(ui, t, left, "toolbar", |ui| self.toolbar(ui, t, cx, out));
            if !matches!(self.tool, Tool::Select | Tool::Ping) {
                ui.add_space(space::XS);
                let rest = ui.available_rect_before_wrap();
                floating(ui, t, rest, "tool-options", |ui| {
                    self.tool_options(ui, t, cx, out);
                });
            }
        });
        let mut right = area;
        right.min.x = right.max.x - SIDE_PANEL.min(area.width());
        if !wide {
            below = tools.response.rect.bottom() + space::XS;
        }
        right.min.y = below;
        if self.combat.is_some() && !cx.combat_visible && !wide {
            // Em janela pequena, o turno vira uma linha embaixo e deixa o mapa à vista.
            let mut strip = area;
            strip.min.y = strip.max.y - STRIP;
            floating(ui, t, strip, "combat", |ui| self.turn_strip(ui, t, cx, out));
            right.max.y = strip.min.y - space::XS;
        } else if self.combat.is_some() && !cx.combat_visible {
            let shown = ui.scope_builder(UiBuilder::new().max_rect(right).id_salt("turn"), |ui| {
                floating(ui, t, right, "combat", |ui| {
                    ui.set_width(ui.available_width());
                    self.turn_box(ui, t, cx, out);
                });
            });
            right.min.y = shown.response.rect.bottom() + space::S;
        }
        if right.height() < 80.0 {
            return;
        }
        if gm && self.forms.configuring {
            floating(ui, t, right, "scene-form", |ui| {
                scrolled(ui, right.height(), |ui| self.scene_form(ui, t, cx, out));
            });
        } else if self.tool == Tool::Select && !self.selected.is_empty() {
            floating(ui, t, right, "inspector", |ui| {
                scrolled(ui, right.height(), |ui| self.inspector(ui, t, cx, out));
            });
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        ui.horizontal_wrapped(|ui| {
            // Na janela padrão, todas as ferramentas cabem em uma linha ao lado do painel.
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            let tool = |ui: &mut Ui, board: &mut Self, icon, name: &str, tool: Tool| {
                let on = std::mem::discriminant(&board.tool) == std::mem::discriminant(&tool);
                if Btn::icon_only(icon, name)
                    .selected(on)
                    .show(ui, t)
                    .clicked()
                {
                    board.turn_to(tool);
                }
            };
            tool(ui, self, Icon::Pointer, "Escolher e mover", Tool::Select);
            tool(ui, self, Icon::Ruler, "Régua", Tool::Ruler);
            let area = Tool::Area(AreaKind::Circle);
            tool(ui, self, Icon::Area, "Área de magia", area);
            tool(ui, self, Icon::Pencil, "Desenhar", Tool::Draw);
            tool(ui, self, Icon::Text, "Escrever no mapa", Tool::Text);
            tool(ui, self, Icon::Pin, "Sinalizar um ponto", Tool::Ping);
            if gm {
                tool(
                    ui,
                    self,
                    Icon::Fog,
                    "Névoa de guerra",
                    Tool::Fog(Brush::Round),
                );
                let wall = Tool::Wall(Some(WallKind::Wall));
                tool(ui, self, Icon::Wall, "Paredes e portas", wall);
                tool(ui, self, Icon::Lamp, "Luzes", Tool::Light);
                let back = Btn::icon_only(Icon::Undo, "Desfazer (Ctrl+Z)");
                if back.enabled(self.list.can_undo).show(ui, t).clicked() {
                    cx.gm(out, |t| t.undo());
                }
                let again = Btn::icon_only(Icon::Redo, "Refazer (Ctrl+Y)");
                if again.enabled(self.list.can_redo).show(ui, t).clicked() {
                    cx.gm(out, |t| t.redo());
                }
            }
            let fit = Btn::icon_only(Icon::Fit, "Ver o mapa inteiro");
            if fit.show(ui, t).clicked() {
                self.fit();
            }
            if let Some(name) = self.peeking.map(|id| self.token_name(id).to_owned()) {
                let label = format!("Vendo como {name}");
                let back = Btn::new(Kind::Primary, &label).icon(Icon::Eye).show(ui, t);
                if back.on_hover_text("Voltar à visão do mestre").clicked() {
                    self.peek(None, cx);
                }
            }
        });
    }

    fn tool_options(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let gm = cx.host.is_some();
        match self.tool {
            Tool::Ruler => {
                ui.label("Clique em cada parada. Dois cliques ou Esc para limpar.");
            }
            Tool::Area(kind) => {
                let mut chosen = kind;
                let kinds = [
                    (AreaKind::Circle, "Círculo", "Círc."),
                    (AreaKind::Cone, "Cone", "Cone"),
                    (AreaKind::Line, "Linha", "Linha"),
                    (AreaKind::Square, "Quadrado", "Quad."),
                ];
                segmented(ui, t, &mut chosen, &kinds);
                self.tool = Tool::Area(chosen);
            }
            Tool::Fog(brush) => {
                let scene = self.scene.as_ref().map(|s| (s.id, s.fog.is_some()));
                let Some((id, on)) = scene else { return };
                if !on {
                    ui.label("A névoa está desligada nesta cena.");
                    let turn = Btn::new(Kind::Secondary, "Ligar a névoa");
                    if turn.show(ui, t).clicked() {
                        self.set_fog(id, true, cx, out);
                    }
                    return;
                }
                let modes = [(true, "Revelar", "Revelar"), (false, "Cobrir", "Cobrir")];
                segmented(ui, t, &mut self.paint.reveal, &modes);
                let mut chosen = brush;
                let shapes = [
                    (Brush::Round, "Pincel", "Pinc."),
                    (Brush::Rect, "Retângulo", "Ret."),
                    (Brush::Circle, "Círculo", "Círc."),
                    (Brush::Polygon, "Polígono", "Políg."),
                ];
                segmented(ui, t, &mut chosen, &shapes);
                if chosen != brush {
                    self.turn_to(Tool::Fog(chosen));
                }
                if chosen == Brush::Round {
                    let size = Slider::new(&mut self.paint.brush, 0.5..=12.0).step_by(0.5);
                    ui.add(size.text("casas"));
                }
                if chosen == Brush::Polygon {
                    ui.label(small("Clique nos cantos e feche no primeiro.", t));
                }
                ui.horizontal_wrapped(|ui| {
                    for (name, open) in [("Revelar tudo", true), ("Cobrir tudo", false)] {
                        if Btn::new(Kind::Ghost, name).show(ui, t).clicked() {
                            cx.gm(out, |t| t.fill_fog(id, open));
                        }
                    }
                    if Btn::new(Kind::Ghost, "Desligar").show(ui, t).clicked() {
                        self.set_fog(id, false, cx, out);
                    }
                });
            }
            Tool::Wall(kind) => self.wall_options(ui, t, kind, cx, out),
            Tool::Light => self.light_options(ui, t, cx, out),
            _ => {}
        }
        if matches!(self.tool, Tool::Area(_) | Tool::Draw | Tool::Text) {
            inks(ui, t, &mut self.paint.color);
            if gm {
                ui.checkbox(&mut self.paint.secret, "Só eu vejo");
            }
        }
    }

    /// Lembra que sem a visão ligada as paredes e luzes não mudam nada.
    fn vision_hint(&self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(scene) = self.list.looking.and_then(|id| self.scene_named(id)) else {
            return;
        };
        if scene.vision {
            return;
        }
        ui.add(Label::new("A visão por token está desligada nesta cena.").wrap());
        let turn = Btn::new(Kind::Secondary, "Ligar a visão");
        if turn.show(ui, t).clicked() {
            let mut scene = scene.clone();
            scene.vision = true;
            cx.gm(out, |t| t.edit_scene(scene));
        }
    }

    fn scene_has_vision(&self) -> bool {
        let looking = self.list.looking.and_then(|id| self.scene_named(id));
        looking.is_some_and(|s| s.vision)
    }

    fn scene_named(&self, id: SceneId) -> Option<&Scene> {
        self.list.scenes.iter().find(|s| s.id == id)
    }

    fn wall_options(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        kind: Option<WallKind>,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let mut chosen = kind;
        let kinds = [
            (Some(WallKind::Wall), "Parede", "Par."),
            (Some(WallKind::Window), "Janela", "Jan."),
            (Some(WallKind::Door), "Porta", "Porta"),
            (None, "Escolher", "Esc."),
        ];
        segmented(ui, t, &mut chosen, &kinds);
        if chosen != kind {
            self.turn_to(Tool::Wall(chosen));
        }
        match chosen {
            Some(WallKind::Wall) => {
                let text = "Clique nos cantos e repita o último para terminar. Trace sobre o vão para fechá-lo. Arraste em diagonal para criar uma sala. Alt solta da grade.";
                ui.add(Label::new(small(text, t)).wrap());
            }
            Some(WallKind::Window) => {
                ui.label(small(
                    "Marque as duas pontas sobre a parede. Deixa ver, sem deixar passar.",
                    t,
                ));
            }
            Some(WallKind::Door) => {
                ui.label(small(
                    "Clique nas pontas do vão ou arraste sobre a parede.",
                    t,
                ));
                ui.checkbox(&mut self.paint.secret_door, "Secreta");
            }
            None => match self.wall.and_then(|id| self.walls.get(&id)).cloned() {
                Some(wall) => self.wall_form(ui, t, wall, cx, out),
                None => {
                    ui.label(small("Clique em uma parede, janela ou porta.", t));
                }
            },
        }
        self.vision_hint(ui, t, cx, out);
    }

    fn wall_form(&mut self, ui: &mut Ui, t: &Tokens, wall: Wall, cx: &Context, out: &mut Vec<Ask>) {
        let mut new = wall.clone();
        let kinds = [
            (WallKind::Wall, "Parede", "Par."),
            (WallKind::Window, "Janela", "Jan."),
            (WallKind::Door, "Porta", "Porta"),
        ];
        ui.separator();
        segmented(ui, t, &mut new.kind, &kinds);
        if new.kind == WallKind::Door {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut new.open, "Aberta");
                ui.checkbox(&mut new.locked, "Trancada");
                ui.checkbox(&mut new.secret, "Secreta");
            });
        }
        if Btn::new(Kind::Secondary, "Apagar")
            .icon(Icon::Trash)
            .show(ui, t)
            .clicked()
        {
            cx.gm(out, |t| t.delete_walls(&[wall.id]));
        } else if new != wall {
            cx.gm(out, |t| t.edit_walls(vec![new]));
        }
    }

    fn light_options(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let chosen = self.light_chosen.and_then(|id| self.lights.get(&id));
        let Some(now) = chosen.cloned() else {
            self.forms.light = None;
            let text = "Clique para pôr uma luz. Clique em uma luz para mudar, arraste para mover.";
            ui.add(Label::new(small(text, t)).wrap());
            self.glow_form(ui, t, None);
            self.vision_hint(ui, t, cx, out);
            return;
        };
        let stale =
            self.forms.light.as_ref().is_none_or(|(saved, draft)| {
                saved.id != now.id || (saved != &now && saved == draft)
            });
        if stale {
            self.forms.light = Some((now.clone(), now.clone()));
        }
        let Some((_, mut draft)) = self.forms.light.clone() else {
            return;
        };
        ui.checkbox(&mut draft.on, "Acesa");
        self.glow_form(ui, t, Some(&mut draft.glow));
        let remove = Btn::new(Kind::Secondary, "Apagar luz").icon(Icon::Trash);
        if remove.show(ui, t).clicked() {
            cx.gm(out, |t| t.delete_light(now.id));
            self.forms.light = None;
            return;
        }
        if let Some((_, saved)) = &mut self.forms.light {
            *saved = draft.clone();
        }
        let busy = ui.ctx().text_edit_focused() || ui.input(|i| i.pointer.any_down());
        if draft != now && !busy {
            self.paint.glow = draft.glow;
            cx.gm(out, |t| t.put_light(draft));
            self.forms.light = None;
        }
        self.vision_hint(ui, t, cx, out);
    }

    /// Alcance de uma luz, ou o da próxima a ser posta.
    fn glow_form(&mut self, ui: &mut Ui, t: &Tokens, glow: Option<&mut Glow>) {
        let scale = self.scene.as_ref().map(|s| s.scale);
        glow_fields(ui, t, scale, glow.unwrap_or(&mut self.paint.glow));
    }

    /// Mostra ao mestre só o que um token vê.
    pub fn peek(&mut self, id: Option<TokenId>, cx: &Context) {
        self.peeking = id;
        if let Some(host) = cx.host {
            host.table(|t| t.peek(id));
        }
    }

    fn set_fog(&self, id: SceneId, on: bool, cx: &Context, out: &mut Vec<Ask>) {
        if let Some(scene) = self.list.scenes.iter().find(|s| s.id == id) {
            let mut scene = scene.clone();
            scene.fogged = on;
            cx.gm(out, |t| t.edit_scene(scene));
        }
    }

    pub fn whose_turn(&self, gm: bool) -> String {
        let turn = self.combat.as_ref().and_then(|c| c.turn);
        match turn.and_then(|id| self.tokens.get(&id)) {
            Some(token) if token.mine && !gm => {
                format!("É a sua vez, {}", token.name.as_deref().unwrap_or("você"))
            }
            Some(token) => {
                format!("Vez de {}", token.name.as_deref().unwrap_or("uma criatura"))
            }
            None if self.combat.as_ref().is_some_and(|c| c.waiting) => "Rodada nova".into(),
            None => "Vez de alguém que você não vê".into(),
        }
    }

    /// O mesmo que `turn_box` em uma linha só. O que não cabe está na lista.
    fn turn_strip(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(combat) = self.combat.clone() else {
            return;
        };
        let gm = cx.host.is_some();
        let started = combat.round > 0;
        let turn = combat.turn.and_then(|id| self.tokens.get(&id));
        let my_turn = started && turn.is_some_and(|t| t.mine);
        let waiting = combat
            .fighters
            .iter()
            .find(|f| f.mine && f.initiative.is_none());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if gm {
                let label = next_label(&combat);
                if Btn::new(Kind::Primary, label).show(ui, t).clicked() {
                    cx.gm(out, |t| t.next_turn());
                }
            } else if let Some(fighter) = waiting {
                let label = roll_label(&combat.label);
                let roll = Btn::new(Kind::Primary, &label).icon(Icon::Die);
                if roll.enabled(cx.connected).show(ui, t).clicked() {
                    out.push(Ask::Act(Action::RollInitiative(fighter.token)));
                }
            } else if my_turn {
                let end = Btn::new(Kind::Primary, "Terminar turno");
                if end.enabled(cx.connected).show(ui, t).clicked() {
                    out.push(Ask::Act(Action::EndTurn));
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                inline_icon(ui, Icon::Swords, t.accent_text);
                let text = if started {
                    format!("{} (rodada {})", self.whose_turn(gm), combat.round)
                } else {
                    "Combate preparado".to_owned()
                };
                let label = Label::new(bold(text)).truncate().sense(Sense::click());
                if ui
                    .add(label)
                    .on_hover_text("Abrir a lista do combate")
                    .clicked()
                {
                    out.push(Ask::Open(Tab::Combat));
                }
            });
        });
    }

    /// Rodada, vez e os botões de quem pode usar.
    fn turn_box(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(combat) = self.combat.clone() else {
            return;
        };
        let gm = cx.host.is_some();
        let turn = combat.turn.and_then(|id| self.tokens.get(&id));
        ui.horizontal(|ui| {
            inline_icon(ui, Icon::Swords, t.accent_text);
            let heading = if combat.round == 0 {
                "Combate preparado".to_owned()
            } else {
                format!("Rodada {}", combat.round)
            };
            let list = ui.add(Label::new(bold(heading)).sense(Sense::click()));
            if list.on_hover_text("Abrir a lista do combate").clicked() {
                out.push(Ask::Open(Tab::Combat));
            }
        });
        if combat.round > 0 {
            ui.add(Label::new(self.whose_turn(gm)).wrap());
        }
        if gm {
            ui.horizontal_wrapped(|ui| {
                let label = next_label(&combat);
                if Btn::new(Kind::Primary, label).show(ui, t).clicked() {
                    cx.gm(out, |t| t.next_turn());
                }
                if combat.round > 0
                    && Btn::icon_only(Icon::Back, "Voltar um turno")
                        .show(ui, t)
                        .clicked()
                {
                    cx.gm(out, |t| t.previous_turn());
                }
                if Btn::icon_only(Icon::Swords, "Abrir a lista do combate")
                    .show(ui, t)
                    .clicked()
                {
                    out.push(Ask::Open(Tab::Combat));
                }
            });
            return;
        }
        let waiting = |f: &&FighterView| f.mine && f.initiative.is_none();
        for fighter in combat.fighters.iter().filter(waiting) {
            let name = fighter.name.as_deref().unwrap_or("seu token");
            ui.add(Label::new(name).truncate());
            let label = roll_label(&combat.label);
            let roll = Btn::new(Kind::Primary, &label).icon(Icon::Die);
            if roll.enabled(cx.connected).show(ui, t).clicked() {
                out.push(Ask::Act(Action::RollInitiative(fighter.token)));
            }
        }
        if turn.is_some_and(|t| t.mine) && combat.round > 0 {
            let end = Btn::new(Kind::Primary, "Terminar turno");
            if end.enabled(cx.connected).show(ui, t).clicked() {
                out.push(Ask::Act(Action::EndTurn));
            }
        }
    }

    fn inspector(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let ids: Vec<TokenId> = self.selected.iter().copied().collect();
        let Some(first) = ids.first().and_then(|id| self.tokens.get(id)).cloned() else {
            return;
        };
        let one = ids.len() == 1;
        let heading = if one {
            first.name.clone().unwrap_or_else(|| "Criatura".into())
        } else {
            format!("{} tokens", ids.len())
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Btn::icon_only(Icon::Close, "Soltar a seleção")
                    .show(ui, t)
                    .clicked()
                {
                    self.selected.clear();
                    self.forms.editing = None;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(bold(heading)).truncate());
                });
            });
        });
        if one {
            if cx.host.is_some() {
                ui.horizontal_wrapped(|ui| {
                    if let Some(life) = life_text(&first.life) {
                        ui.label(life);
                    }
                    if Btn::new(Kind::Secondary, "Simular")
                        .icon(Icon::Play)
                        .show(ui, t)
                        .on_hover_text("Simular personagem em uma cópia local da cena")
                        .clicked()
                    {
                        out.push(Ask::Simulate(first.id));
                    }
                });
            } else if let Some(life) = life_text(&first.life) {
                ui.label(life);
            }
            for c in &first.conditions {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(condition_text(c)).color(t.warn));
                    let label = format!("Tirar {}", c.name);
                    if cx.host.is_some()
                        && Btn::icon_only(Icon::Close, &label).show(ui, t).clicked()
                    {
                        cx.gm(out, |t| t.set_condition(&ids, c, false));
                    }
                });
            }
        }
        if cx.host.is_none() {
            if one
                && let Some(sheet) = first.sheet
                && Btn::new(Kind::Secondary, "Abrir ficha")
                    .show(ui, t)
                    .clicked()
            {
                out.push(Ask::Open(Tab::Sheet(sheet)));
            }
            return;
        }
        ui.horizontal(|ui| {
            let amount = DragValue::new(&mut self.forms.damage).range(0..=9999);
            let height = ui.spacing().interact_size.y;
            ui.add_sized([52.0, height], amount)
                .on_hover_text("Quantidade de dano ou cura");
            let n = self.forms.damage;
            for (name, kind, sign) in [("Dano", Kind::Danger, 1), ("Curar", Kind::Secondary, -1)] {
                if Btn::new(kind, name).enabled(n > 0).show(ui, t).clicked() && n > 0 {
                    let hits: Vec<_> = ids.iter().map(|id| (*id, n * sign)).collect();
                    if cx.gm(out, |t| t.hurt(&hits)).is_some() {
                        self.forms.damage = 0;
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
            self.condition_menu(ui, t, &ids, cx, out);
            let label = if first.hidden { "Mostrar" } else { "Ocultar" };
            let icon = if first.hidden {
                Icon::Eye
            } else {
                Icon::Secret
            };
            let hide = Btn::new(Kind::Secondary, label).icon(icon);
            if hide.show(ui, t).clicked() {
                cx.gm(out, |t| t.hide_tokens(&ids, !first.hidden));
            }
            let fighting = |id: &TokenId| {
                let combat = self.combat.as_ref();
                combat.is_some_and(|c| c.fighters.iter().any(|f| f.token == *id))
            };
            if !ids.iter().all(fighting) {
                let join = Btn::new(Kind::Secondary, "Pôr no combate").icon(Icon::Swords);
                if join.show(ui, t).clicked()
                    && let Some(scene) = &self.scene
                    && cx.gm(out, |t| t.join_combat(scene.id, &ids)).is_some()
                {
                    out.push(Ask::Open(Tab::Combat));
                }
            }
            let group = Btn::new(Kind::Secondary, "Salvar encontro").icon(Icon::Group);
            if !first.player && group.show(ui, t).clicked() {
                let name = format!("Encontro com {}", self.token_name(ids[0]));
                let name: String = name.chars().take(MAX_NAME).collect();
                let made = cx.gm(out, |t| {
                    let seeds = t.seeds_of(&ids);
                    t.save_encounter(None, &name, seeds)
                });
                if made.is_some() {
                    out.push(Ask::Good(format!("“{name}” foi para os encontros.")));
                    out.push(Ask::Open(Tab::Encounters));
                }
            }
            if one {
                if first.sheet.is_none()
                    && Btn::icon_only(Icon::Pawn, "Salvar como token personalizado")
                        .show(ui, t)
                        .clicked()
                    && let Some(seed) = cx
                        .host
                        .and_then(|h| h.table(|table| table.seeds_of(&ids).into_iter().next()))
                {
                    out.push(Ask::Customize(seed));
                }
                if let Some(sheet) = first.sheet {
                    if Btn::new(Kind::Secondary, "Abrir ficha")
                        .show(ui, t)
                        .clicked()
                    {
                        out.push(Ask::Open(Tab::Sheet(sheet)));
                    }
                } else if let Some(tab) = self.monster_tab(ids[0], cx)
                    && Btn::new(Kind::Secondary, "Descrição").show(ui, t).clicked()
                {
                    out.push(Ask::Open(tab));
                }
                if self.scene.is_some() && self.scene_has_vision() {
                    let on = self.peeking == Some(ids[0]);
                    let eyes = Btn::new(Kind::Secondary, "Ver como ele").icon(Icon::Eye);
                    if eyes.selected(on).show(ui, t).clicked() {
                        self.peek((!on).then_some(ids[0]), cx);
                    }
                }
                let editing = self.forms.editing == Some(ids[0]);
                let edit = Btn::new(Kind::Secondary, "Editar").icon(Icon::Pencil);
                if edit.selected(editing).show(ui, t).clicked() {
                    self.forms.editing = (!editing).then_some(ids[0]);
                }
            }
            let remove = Btn::icon_only(Icon::Trash, "Tirar da cena");
            if remove.show(ui, t).clicked() {
                self.forms.removing = ids.clone();
            }
        });
        if one && self.forms.editing == Some(ids[0]) {
            ui.separator();
            self.token_form(ui, t, ids[0], cx, out);
        }
    }

    fn condition_menu(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        ids: &[TokenId],
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let open = Btn::new(Kind::Secondary, "Condição")
            .icon(Icon::Plus)
            .show(ui, t);
        Popup::menu(&open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                // Os campos daqui precisam de contorno, que o menu tira.
                ui.set_style(ui.ctx().global_style());
                ui.set_width(230.0);
                let mut chosen = None;
                ui.horizontal(|ui| {
                    ui.label("Dura");
                    let turns = DragValue::new(&mut self.forms.turns).range(0..=1000);
                    ui.add(turns.custom_formatter(|n, _| {
                        if n == 0.0 {
                            "até tirar".into()
                        } else {
                            format!("{n} turnos")
                        }
                    }));
                });
                let custom = field(ui, &mut self.forms.condition, "Outra condição", MAX_NAME);
                if custom.lost_focus()
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !self.forms.condition.trim().is_empty()
                {
                    chosen = Some(self.forms.condition.trim().to_owned());
                    self.forms.condition.clear();
                }
                ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for name in &self.list.rules.conditions {
                        if Btn::new(Kind::Ghost, name).show(ui, t).clicked() {
                            chosen = Some(name.clone());
                        }
                    }
                });
                if let Some(name) = chosen {
                    let turns = (self.forms.turns > 0).then_some(self.forms.turns);
                    let condition = Condition { name, turns };
                    cx.gm(out, |t| t.set_condition(ids, &condition, true));
                    ui.close();
                }
            });
    }

    fn token_form(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        id: TokenId,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let Some(now) = cx.host.and_then(|h| h.table(|t| t.find_token(id).cloned())) else {
            return;
        };
        let stale = self
            .forms
            .token
            .as_ref()
            .is_none_or(|(saved, draft)| saved.id != id || (saved != &now && saved == draft));
        if stale {
            self.forms.token = Some((now.clone(), now));
        }
        let Some((_, draft)) = &mut self.forms.token else {
            return;
        };
        field(ui, &mut draft.name, "Nome", MAX_NAME);
        let player = match draft.sheet {
            Some(id) => cx.sheets.all.get(&id).and_then(|sheet| sheet.owner),
            None => draft.owner,
        };
        if player.is_none() {
            let current = PresetKind::resolve(draft.kind, draft.monster.as_deref());
            let mut kind = current;
            segmented(
                ui,
                t,
                &mut kind,
                &[
                    (PresetKind::Npc, "NPC", "NPC"),
                    (PresetKind::Monster, "Monstro / inimigo", "Inimigo"),
                ],
            );
            if kind != current {
                draft.kind = Some(kind);
            }
        }
        ui.checkbox(&mut draft.named, "Os jogadores leem o nome");
        ui.horizontal(|ui| {
            ui.label("Tamanho");
            ComboBox::from_id_salt("size")
                .selected_text(draft.size.name())
                .show_ui(ui, |ui| {
                    for size in Size::ALL {
                        ui.selectable_value(&mut draft.size, size, size.name());
                    }
                });
        });
        let free = self
            .forms
            .portrait
            .as_ref()
            .is_none_or(|(_, studio)| !studio.busy());
        if let Some(action) = look_form(ui, t, &mut draft.look, free) {
            let (target, studio) = self
                .forms
                .portrait
                .get_or_insert_with(|| (id, Studio::default()));
            *target = id;
            studio.start(action, draft.look, ui, cx, out);
        }
        ui.horizontal(|ui| {
            ui.label("Ficha");
            let name = draft.sheet.and_then(|s| cx.sheets.name(s));
            ComboBox::from_id_salt("sheet")
                .selected_text(name.unwrap_or("Nenhuma"))
                .width(130.0)
                .truncate()
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut draft.sheet, None, "Nenhuma");
                    for (id, room) in &cx.sheets.all {
                        ui.selectable_value(&mut draft.sheet, Some(*id), &room.sheet.name);
                    }
                });
        });
        if draft.sheet.is_some() {
            let text = "Vida, dono e iniciativa vêm da ficha.";
            ui.add(Label::new(small(text, t)).wrap());
        } else {
            ui.horizontal(|ui| {
                ui.label("De quem é");
                owner_box(ui, cx, &mut draft.owner);
            });
            numbers_form(ui, &mut draft.life, &mut draft.armor, &mut draft.initiative);
        }
        let scale = self.scene.as_ref().map(|s| s.scale);
        sight_form(ui, t, scale, &mut draft.sight, &mut draft.glow);
        self.save_token(ui, cx, out);
    }

    /// Grava quando a pessoa para de mexer, para cada mudança ser um passo do desfazer.
    fn save_token(&mut self, ui: &Ui, cx: &Context, out: &mut Vec<Ask>) {
        let busy = ui.ctx().text_edit_focused() || ui.input(|i| i.pointer.any_down());
        if let Some((saved, draft)) = &mut self.forms.token
            && saved != draft
            && !busy
        {
            let new = draft.clone();
            if cx.gm(out, |t| t.edit_token(new)).is_some() {
                self.forms.token = None;
            } else {
                *draft = saved.clone();
            }
        }
    }

    fn scene_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let looking = self.list.looking;
        let Some(now) = self
            .list
            .scenes
            .iter()
            .find(|s| Some(s.id) == looking)
            .cloned()
        else {
            self.forms.configuring = false;
            return;
        };
        let stale =
            self.forms.scene.as_ref().is_none_or(|(saved, draft)| {
                saved.id != now.id || (saved != &now && saved == draft)
            });
        if stale {
            self.forms.scene = Some((now.clone(), now.clone()));
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Btn::icon_only(Icon::Close, "Fechar").show(ui, t).clicked() {
                    self.forms.configuring = false;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(bold("Configurar cena"));
                });
            });
        });
        let Some((_, draft)) = &mut self.forms.scene else {
            return;
        };
        field(ui, &mut draft.name, "Nome da cena", MAX_NAME);
        ui.add(Label::new(small("Só você vê o nome.", t)).wrap());
        let mut pick = false;
        let mut clear = false;
        ui.horizontal_wrapped(|ui| {
            let label = if draft.map.is_some() {
                "Trocar mapa"
            } else {
                "Pôr mapa"
            };
            let map = Btn::new(Kind::Secondary, label).icon(Icon::Image);
            pick = map
                .enabled(self.forms.picker.is_none())
                .show(ui, t)
                .clicked();
            clear =
                draft.map.is_some() && Btn::new(Kind::Ghost, "Tirar mapa").show(ui, t).clicked();
        });
        ui.label(bold("Grade"));
        let kinds = [
            (GridKind::Square, "Quadrada"),
            (GridKind::HexRows, "Hexágonos em linhas"),
            (GridKind::HexColumns, "Hexágonos em colunas"),
            (GridKind::None, "Sem grade"),
        ];
        let now_kind = kinds.iter().find(|k| k.0 == draft.grid.kind);
        ComboBox::from_id_salt("grid")
            .selected_text(now_kind.map_or("", |k| k.1))
            .width(200.0)
            .show_ui(ui, |ui| {
                for (kind, name) in kinds {
                    ui.selectable_value(&mut draft.grid.kind, kind, name);
                }
            });
        let mut side = f64::from(draft.grid.cell) / 100.0;
        let mut across = f64::from(draft.width) / side;
        ui.horizontal(|ui| {
            let label = ui.label("Casa").id;
            let drag = DragValue::new(&mut side).speed(0.25).range(8.0..=1000.0);
            let drag = ui.add(decimal(drag.suffix(" pontos")));
            if drag.labelled_by(label).changed() {
                draft.grid.cell = (side * 100.0).round() as u32;
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Casas na largura").id;
            let drag = DragValue::new(&mut across).speed(0.1).range(1.0..=1000.0);
            if ui.add(decimal(drag)).labelled_by(label).changed() {
                let cell = f64::from(draft.width) / across * 100.0;
                draft.grid.cell = (cell.round() as u32).clamp(
                    moonlight_core::scene::Grid::MIN_CELL,
                    moonlight_core::scene::Grid::MAX_CELL,
                );
            }
        });
        ui.horizontal(|ui| {
            ui.label("Deslocar");
            for (value, name) in [
                (&mut draft.grid.dx, "Para o lado"),
                (&mut draft.grid.dy, "Para baixo"),
            ] {
                ui.add(DragValue::new(value).speed(0.3).range(-1000..=1000))
                    .on_hover_text(name);
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Uma casa mede").id;
            let mut size = f64::from(draft.scale.tenths) / 10.0;
            let drag = DragValue::new(&mut size).speed(0.1).range(0.1..=10_000.0);
            if ui.add(decimal(drag)).labelled_by(label).changed() {
                draft.scale.tenths = (size * 10.0).round() as u32;
            }
        });
        let units = [(Unit::Meters, "Metros", "m"), (Unit::Feet, "Pés", "pés")];
        let before = draft.scale.unit;
        segmented(ui, t, &mut draft.scale.unit, &units);
        if before != draft.scale.unit {
            // 1,5 m e 5 pés são a mesma casa nas duas formas de jogar.
            draft.scale.tenths = match (draft.scale.unit, draft.scale.tenths) {
                (Unit::Feet, 15) => 50,
                (Unit::Meters, 50) => 15,
                (_, n) => n,
            };
        }
        ui.checkbox(&mut draft.fogged, "Névoa de guerra");
        ui.separator();
        ui.label(bold("Luz e visão"));
        ui.checkbox(&mut draft.vision, "Cada um vê só o que o token dele vê");
        let mut forget = false;
        if draft.vision {
            ui.checkbox(&mut draft.shared, "O grupo divide o que vê");
            let lights = [
                (Ambient::Bright, "Claro", "Claro"),
                (Ambient::Dim, "Penumbra", "Penum."),
                (Ambient::Dark, "Escuro", "Escuro"),
            ];
            segmented(ui, t, &mut draft.ambient, &lights);
            let text = "Quem não tem token à vista vê só o que já explorou.";
            ui.add(Label::new(small(text, t)).wrap());
            let again = Btn::new(Kind::Ghost, "Esquecer o que foi explorado");
            forget = again.show(ui, t).clicked();
        }
        if !self.walls.is_empty() {
            let clear = Btn::new(Kind::Ghost, "Apagar todas as paredes");
            if clear.show(ui, t).clicked() {
                self.forms.unwalling = Some(now.clone());
            }
        }
        let busy = ui.ctx().text_edit_focused() || ui.input(|i| i.pointer.any_down());
        if let Some((saved, draft)) = &mut self.forms.scene
            && saved != draft
            && !busy
        {
            let new = draft.clone();
            if cx.gm(out, |t| t.edit_scene(new)).is_some() {
                self.forms.scene = None;
            } else {
                *draft = saved.clone();
            }
        }
        ui.separator();
        ui.label(bold("Vida das criaturas"));
        ui.add(Label::new(small("O que os jogadores veem, em todas as cenas.", t)).wrap());
        let mut rule = self.list.life_rule;
        let rules = [
            (LifeRule::Number, "Número", "Nº"),
            (LifeRule::Bar, "Barra", "Barra"),
            (LifeRule::Hidden, "Nada", "Nada"),
        ];
        segmented(ui, t, &mut rule, &rules);
        if rule != self.list.life_rule {
            cx.gm(out, |t| t.set_life_rule(rule));
        }
        if pick && let Some(host) = cx.host {
            self.forms.picker = Some((now.id, Picker::image(ui.ctx(), host, false)));
        }
        if clear {
            self.forms.unmapping = Some(now.clone());
        }
        if forget && cx.gm(out, |t| t.forget_explored(now.id)).is_some() {
            let text = "Os jogadores esqueceram o que exploraram nesta cena.";
            out.push(Ask::Good(text.into()));
        }
    }

    fn picked(&mut self, cx: &Context, out: &mut Vec<Ask>) {
        let Some((scene, picker)) = &self.forms.picker else {
            return;
        };
        let Some(answer) = picker.answer() else {
            return;
        };
        let id = *scene;
        self.forms.picker = None;
        if let Some(path) = answer
            && let Some(bytes) = read(&path, MAX_MAP_BYTES, out)
        {
            cx.gm(out, |t| t.set_map(id, Some(&bytes)));
            self.fit();
        }
    }

    /// Barra de baixo: cenas e tokens.
    fn bar(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        self.picked(cx, out);
        let gm = cx.host.is_some();
        let mut open = self.forms.own_bar.unwrap_or(true);
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            let (icon, name) = if open {
                (Icon::ChevronDown, "Recolher a barra")
            } else {
                (Icon::ChevronRight, "Abrir a barra")
            };
            if Btn::icon_only(icon, name).show(ui, t).clicked() {
                open = !open;
                self.forms.own_bar = Some(open);
            }
            if gm {
                self.scene_buttons(ui, t, cx, out);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if gm {
                    self.scene_chips(ui, t, open, cx, out);
                } else {
                    self.token_bar(ui, t, false);
                }
            });
        });
        if open && gm && !self.tokens.is_empty() {
            self.token_bar(ui, t, true);
        }
    }

    fn scene_buttons(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(id) = self.list.looking else {
            return;
        };
        if Btn::icon_only(Icon::Sliders, "Configurar cena")
            .selected(self.forms.configuring)
            .show(ui, t)
            .clicked()
        {
            self.forms.configuring = !self.forms.configuring;
        }
        let shown = self.list.active == Some(id);
        let (kind, icon, name) = if shown {
            (Kind::Secondary, Icon::Secret, "Esconder dos jogadores")
        } else {
            (Kind::Primary, Icon::Eye, "Mostrar aos jogadores")
        };
        let show = if ui.available_width() < 420.0 {
            Btn::icon_only(icon, name).selected(shown)
        } else {
            Btn::new(kind, name).icon(icon)
        };
        if show.show(ui, t).clicked() {
            cx.gm(out, |t| t.activate((!shown).then_some(id)));
        }
    }

    fn scene_chips(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        open: bool,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        if Btn::icon_only(Icon::Plus, "Nova cena")
            .show(ui, t)
            .clicked()
        {
            self.forms.naming_scene = Some(String::new());
        }
        let scenes = self.list.scenes.clone();
        let chips = ScrollArea::horizontal().id_salt("scenes");
        chips.show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            for scene in &scenes {
                let looking = self.list.looking == Some(scene.id);
                if !open && !looking {
                    continue;
                }
                let active = self.list.active == Some(scene.id);
                let mut chip = Btn::new(Kind::Ghost, &scene.name).selected(looking);
                if active {
                    chip = chip.icon(Icon::Eye);
                }
                let chip = ui.push_id(scene.id, |ui| chip.show(ui, t)).inner;
                if looking && self.forms.chip != Some(scene.id) {
                    self.forms.chip = Some(scene.id);
                    chip.scroll_to_me(None);
                }
                if chip.clicked() && !looking {
                    cx.gm(out, |t| t.look_at(Some(scene.id)));
                }
                chip.context_menu(|ui| {
                    for (name, later) in [
                        ("Mover para a esquerda", false),
                        ("Mover para a direita", true),
                    ] {
                        if Btn::new(Kind::Ghost, name).show(ui, t).clicked() {
                            cx.gm(out, |t| t.shift_scene(scene.id, later));
                            ui.close();
                        }
                    }
                    if Btn::new(Kind::Ghost, "Apagar cena").show(ui, t).clicked() {
                        self.forms.deleting = Some(scene.clone());
                        ui.close();
                    }
                });
            }
            if scenes.is_empty() {
                ui.label(RichText::new("Nenhuma cena ainda").color(t.muted));
            }
        });
    }

    fn token_bar(&mut self, ui: &mut Ui, t: &Tokens, gm: bool) {
        if !gm && !self.tokens.values().any(|token| token.mine) {
            let text = if self.scene.is_some() {
                "Você não tem token nesta cena"
            } else {
                "Nenhuma cena aberta"
            };
            ui.label(RichText::new(text).color(t.muted));
            return;
        }
        let mut focus = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            ScrollArea::horizontal().id_salt("tokens").show(ui, |ui| {
                for token in self.tokens.values().filter(|token| gm || token.mine) {
                    let (icon, color, role) = if token.player {
                        (Icon::Shield, t.accent_text, "Personagem de jogador")
                    } else if token.enemy {
                        (Icon::Monster, t.error, "Monstro ou inimigo")
                    } else {
                        (Icon::Person, t.warn, "NPC")
                    };
                    let name = token.name.as_deref().unwrap_or("Criatura");
                    let mut chip = Btn::new(Kind::Ghost, name)
                        .colored_icon(icon, color)
                        .selected(self.selected.contains(&token.id));
                    if token.hidden {
                        chip = chip.trailing(Icon::Secret);
                    }
                    let response = ui.push_id(token.id, |ui| chip.show(ui, t)).inner;
                    let hint = if token.hidden {
                        format!("{role} · Oculto dos jogadores")
                    } else {
                        role.into()
                    };
                    if response.on_hover_text(hint).clicked() {
                        focus = Some(token.id);
                    }
                }
            });
        });
        if let Some(id) = focus {
            self.look_at_token(id);
        }
    }

    fn new_token(&mut self, scene: SceneId, at: Pt, cx: &Context, out: &mut Vec<Ask>) {
        let seed = Seed {
            name: "Token".into(),
            count: 1,
            size: Size::Medium,
            look: Look::default(),
            life: None,
            armor: None,
            initiative: 0,
            monster: None,
            kind: None,
        };
        if let Some(ids) = cx.gm(out, |t| t.add_tokens(scene, &[seed], at, true)) {
            self.turn_to(Tool::Select);
            self.forms.configuring = false;
            self.forms.editing = ids.first().copied();
            self.selected = ids.into_iter().collect();
        }
    }

    pub fn menu(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let spot = self.spot;
        let gm = cx.host.is_some();
        let item = |ui: &mut Ui, name: &str| {
            let clicked = Btn::new(Kind::Ghost, name).show(ui, t).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if let Some(id) = spot.token.filter(|id| self.tokens.contains_key(id)) {
            ui.label(bold(self.token_name(id)));
            let mine = self.tokens[&id].mine;
            if mine && item(ui, "Escolher") {
                self.look_at_token(id);
            }
            if self.tokens[&id].sheet.is_some() && item(ui, "Abrir ficha") {
                self.open_token(id, cx, out);
            }
            if let Some(tab) = self.monster_tab(id, cx)
                && item(ui, "Abrir descrição")
            {
                out.push(Ask::Open(tab));
            }
            if gm {
                let hidden = self.tokens[&id].hidden;
                if item(ui, "Simular personagem") {
                    out.push(Ask::Simulate(id));
                }
                if item(ui, "Editar token") {
                    self.turn_to(Tool::Select);
                    self.selected = [id].into();
                    self.forms.configuring = false;
                    self.forms.editing = Some(id);
                }
                if item(
                    ui,
                    if hidden {
                        "Mostrar aos jogadores"
                    } else {
                        "Ocultar"
                    },
                ) {
                    cx.gm(out, |t| t.hide_tokens(&[id], !hidden));
                }
                if item(ui, "Tirar da cena") {
                    self.forms.removing = vec![id];
                }
            }
            ui.separator();
        }
        if let Some(mark) = spot.mark.and_then(|m| self.marks.get(&m)).cloned() {
            if matches!(mark.shape, Shape::Area { .. }) && item(ui, "Escolher quem está na área")
            {
                self.selected = self.inside(&mark.shape).into_iter().collect();
                self.turn_to(Tool::Select);
            }
            if mark.mine && item(ui, "Apagar desenho") {
                out.push(Ask::Act(Action::RemoveMark(mark.id)));
            }
            ui.separator();
        }
        if let Some(wall) = spot.wall.and_then(|w| self.walls.get(&w)).cloned()
            && (wall.kind == WallKind::Door || (gm && matches!(self.tool, Tool::Wall(_))))
        {
            self.wall_menu(wall, gm, item, ui, cx, out);
            ui.separator();
        }
        if item(ui, "Sinalizar aqui") {
            out.push(Ask::Act(Action::Ping(spot.at)));
        }
        if let Some(scene) = self.scene.as_ref().map(|s| s.id).filter(|_| gm) {
            if item(ui, "Novo token aqui") {
                self.new_token(scene, spot.at, cx, out);
            }
            if !self.marks.is_empty() && item(ui, "Apagar os desenhos à vista") {
                cx.gm(out, |t| t.clear_marks(scene));
            }
        }
        for (name, factor) in [("Aproximar", 1.5), ("Afastar", 1.0 / 1.5)] {
            if item(ui, name) {
                self.zoom(factor);
            }
        }
    }

    fn wall_menu(
        &mut self,
        wall: Wall,
        gm: bool,
        item: impl Fn(&mut Ui, &str) -> bool,
        ui: &mut Ui,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let id: WallId = wall.id;
        let mut new = wall.clone();
        if wall.kind == WallKind::Door {
            let name = if wall.open {
                "Fechar a porta"
            } else {
                "Abrir a porta"
            };
            if item(ui, name) {
                out.push(Ask::Act(Action::UseDoor(id)));
            }
            if !gm {
                return;
            }
            let lock = if wall.locked { "Destrancar" } else { "Trancar" };
            if item(ui, lock) {
                new.locked = !wall.locked;
            }
            let secret = if wall.secret {
                "Deixar de ser secreta"
            } else {
                "Tornar secreta"
            };
            if item(ui, secret) {
                new.secret = !wall.secret;
            }
        }
        if item(ui, "Apagar esta parede") {
            cx.gm(out, |t| t.delete_walls(&[id]));
        } else if new != wall {
            cx.gm(out, |t| t.edit_walls(vec![new]));
        }
    }

    pub fn dialogs(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        if let Some((id, studio)) = &mut self.forms.portrait
            && studio.busy()
            && let Some(image) = studio.show(ui, t, cx, out)
        {
            let target = *id;
            let changed = cx.gm(out, |table| {
                let mut token = table.find_token(target).cloned().ok_or(GmError::Scene(
                    moonlight_core::scene::SceneError::UnknownToken,
                ))?;
                token.look.image = Some(image);
                table.edit_token(token)
            });
            if changed.is_some()
                && let Some((saved, draft)) = &mut self.forms.token
                && draft.id == target
            {
                saved.look.image = Some(image);
                draft.look.image = Some(image);
            }
        }
        let ctx = ui.ctx();
        if let Some(name) = &mut self.forms.naming_scene {
            let (done, close) = ask_text(ui, t, "Nova cena", "Nome da cena", name, "Criar cena");
            if done {
                let name = name.clone();
                if cx.gm(out, |t| t.new_scene(&name)).is_some() {
                    self.forms.naming_scene = None;
                    self.forms.configuring = true;
                }
            } else if close {
                self.forms.naming_scene = None;
            }
        }
        if let Some((at, text)) = &mut self.forms.text {
            let (done, close) = ask_text(ui, t, "Escrever no mapa", "Texto", text, "Escrever");
            if done {
                let shape = Shape::Text {
                    at: *at,
                    text: text.clone(),
                };
                self.forms.text = None;
                self.add_mark(shape, out);
            } else if close {
                self.forms.text = None;
            }
        }
        if !self.forms.removing.is_empty() {
            let ids = std::mem::take(&mut self.forms.removing);
            // Dá para desfazer, então não pergunta.
            cx.gm(out, |t| t.delete_tokens(&ids));
        }
        if let Some(scene) = &self.forms.deleting {
            let heading = format!("Apagar “{}”?", scene.name);
            let detail = "O mapa, a névoa, as paredes, os tokens e os desenhos vão junto. As fichas continuam na sala. Dá para desfazer com Ctrl+Z até fechar a sala.";
            match confirm(ctx, t, &heading, detail, "Apagar cena") {
                Some(true) => {
                    let id = scene.id;
                    cx.gm(out, |t| t.delete_scene(id));
                    self.forms.deleting = None;
                }
                Some(false) => self.forms.deleting = None,
                None => {}
            }
        }
        if let Some(scene) = &self.forms.unmapping {
            let heading = format!("Tirar o mapa de “{}”?", scene.name);
            let detail = "Os tokens, as paredes e os desenhos ficam. Dá para desfazer com Ctrl+Z até fechar a sala.";
            if let Some(yes) = confirm(ctx, t, &heading, detail, "Tirar mapa") {
                let id = scene.id;
                if yes && cx.gm(out, |t| t.set_map(id, None)).is_some() {
                    out.push(Ask::Good(
                        "O mapa saiu da cena. Ctrl+Z traz de volta.".into(),
                    ));
                }
                self.forms.unmapping = None;
            }
        }
        if let Some(scene) = &self.forms.unwalling {
            let heading = format!("Apagar as paredes de “{}”?", scene.name);
            let detail = "Portas e janelas vão junto. Dá para desfazer com Ctrl+Z.";
            if let Some(yes) = confirm(ctx, t, &heading, detail, "Apagar paredes") {
                let id = scene.id;
                if yes {
                    cx.gm(out, |t| t.clear_walls(id));
                }
                self.forms.unwalling = None;
            }
        }
    }

    /// Convite para começar, quando o mestre não tem cena aberta.
    pub fn new_scene_button(&mut self, ui: &mut Ui, t: &Tokens) {
        let new = Btn::new(Kind::Primary, "Criar uma cena").icon(Icon::Map);
        if new.show(ui, t).clicked() {
            self.forms.naming_scene = Some(String::new());
        }
    }
}

fn scrolled(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .max_height(height - 2.0 * space::S)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub fn look_form(ui: &mut Ui, t: &Tokens, look: &mut Look, free: bool) -> Option<portrait::Action> {
    let mut action = None;
    inks(ui, t, &mut look.color);
    ui.horizontal_wrapped(|ui| {
        let label = if look.image.is_some() {
            "Trocar"
        } else {
            "Pôr imagem"
        };
        let image = Btn::new(Kind::Secondary, label).icon(Icon::Image);
        if image
            .enabled(free)
            .show(ui, t)
            .on_hover_text("Escolher imagem para o retrato")
            .clicked()
        {
            action = Some(portrait::Action::Choose);
        }
        if look.image.is_some()
            && Btn::new(Kind::Secondary, "Enquadrar")
                .icon(Icon::Fit)
                .enabled(free)
                .show(ui, t)
                .clicked()
        {
            action = Some(portrait::Action::Adjust);
        }
        if look.image.is_some()
            && Btn::new(Kind::Ghost, "Tirar")
                .enabled(free)
                .show(ui, t)
                .clicked()
        {
            look.image = None;
        }
    });
    action
}

/// Vida, defesa e iniciativa de quem não tem ficha.
pub fn numbers_form(
    ui: &mut Ui,
    life: &mut Option<Life>,
    armor: &mut Option<i32>,
    initiative: &mut i32,
) {
    let mut has = life.is_some();
    if ui.checkbox(&mut has, "Tem vida").changed() {
        *life = has.then(|| Life::full(10));
    }
    if let Some(life) = life {
        ui.horizontal(|ui| {
            ui.add(DragValue::new(&mut life.now).range(0..=99_999))
                .on_hover_text("Vida atual");
            ui.label("de");
            ui.add(DragValue::new(&mut life.max).range(1..=99_999))
                .on_hover_text("Vida máxima");
            ui.label("temp.");
            ui.add(DragValue::new(&mut life.temp).range(0..=99_999))
                .on_hover_text("Vida temporária");
        });
    }
    ui.horizontal(|ui| {
        ui.label("Defesa");
        let mut value = armor.unwrap_or(0);
        if ui.add(DragValue::new(&mut value).range(0..=99)).changed() {
            *armor = (value > 0).then_some(value);
        }
        ui.label("Iniciativa");
        let drag = DragValue::new(initiative).range(-99..=99);
        ui.add(drag.custom_formatter(|n, _| format!("{n:+}")));
    });
}

/// Alcance em casas, com a medida da cena ao lado.
fn reach(ui: &mut Ui, t: &Tokens, name: &str, scale: Option<Scale>, tenths: &mut u16) -> bool {
    ui.horizontal(|ui| {
        let label = ui.label(name).id;
        let mut cells = f64::from(*tenths) / 10.0;
        let max = f64::from(MAX_REACH) / 10.0;
        let drag = DragValue::new(&mut cells).range(0.0..=max).speed(0.1);
        let drag = decimal(drag.suffix(" casas"));
        let changed = ui.add(drag).labelled_by(label).changed();
        if changed {
            *tenths = (cells * 10.0).round() as u16;
        }
        if let Some(scale) = scale.filter(|_| *tenths > 0) {
            ui.label(small(scale.show(cells), t));
        }
        changed
    })
    .inner
}

fn glow_fields(ui: &mut Ui, t: &Tokens, scale: Option<Scale>, glow: &mut Glow) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (name, bright, dim) in GLOWS {
            let on = (glow.bright, glow.dim) == (bright, dim);
            let preset = Btn::new(Kind::Ghost, name).selected(on);
            if preset.show(ui, t).clicked() {
                *glow = Glow { bright, dim };
            }
        }
    });
    if reach(ui, t, "Clara até", scale, &mut glow.bright) {
        glow.dim = glow.dim.max(glow.bright).max(1);
    }
    if reach(ui, t, "Fraca até", scale, &mut glow.dim) {
        glow.dim = glow.dim.max(1);
        glow.bright = glow.bright.min(glow.dim);
    }
}

fn sight_form(
    ui: &mut Ui,
    t: &Tokens,
    scale: Option<Scale>,
    sight: &mut Sight,
    glow: &mut Option<Glow>,
) {
    ui.separator();
    ui.label(bold("Luz e visão"));
    ui.checkbox(&mut sight.blind, "Não enxerga");
    if !sight.blind {
        reach(ui, t, "Vê no escuro até", scale, &mut sight.dark);
        reach(ui, t, "Vê no máximo até", scale, &mut sight.range);
        if sight.range == 0 {
            ui.label(small("Zero: até onde houver luz.", t));
        }
    }
    let mut has = glow.is_some();
    if ui.checkbox(&mut has, "Leva uma luz").changed() {
        *glow = has.then_some(Glow {
            bright: GLOWS[1].1,
            dim: GLOWS[1].2,
        });
    }
    if let Some(glow) = glow {
        glow_fields(ui, t, scale, glow);
    }
}

pub fn roll_label(initiative: &str) -> String {
    format!("Rolar {}", initiative.to_lowercase())
}

fn owner_box(ui: &mut Ui, cx: &Context, owner: &mut Option<PlayerId>) {
    let name = |id: PlayerId| {
        let mut people = cx.people.iter();
        let person = people.find(|p| p.id == PersonId::Player(id));
        person.map_or("Jogador", |p| p.name.as_str())
    };
    ComboBox::from_id_salt("owner")
        .selected_text(owner.map_or("Mestre", name))
        .width(110.0)
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(owner, None, "Mestre");
            for person in cx.people {
                if let PersonId::Player(id) = person.id {
                    ui.selectable_value(owner, Some(id), &person.name);
                }
            }
        });
}

fn ask_text(
    ui: &Ui,
    t: &Tokens,
    heading: &str,
    hint: &str,
    text: &mut String,
    yes: &str,
) -> (bool, bool) {
    let (done, close) = dialog(ui.ctx(), "scene-text", heading, |ui| {
        let entry = field(ui, text, hint, MAX_NAME);
        if !ui.ctx().text_edit_focused() {
            entry.request_focus();
        }
        let ready = !text.trim().is_empty();
        let enter = entry.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        dialog_buttons(ui, |ui| {
            let yes = Btn::new(Kind::Primary, yes).enabled(ready).show(ui, t);
            let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t);
            (ready && (yes.clicked() || enter), no.clicked())
        })
    });
    (done.0, done.1 || close)
}

pub fn read(path: &Path, limit: usize, out: &mut Vec<Ask>) -> Option<Vec<u8>> {
    let size = fs::metadata(path).map(|m| m.len());
    let bytes = match size {
        Ok(size) if size > limit as u64 => {
            let text = format!("A imagem passa de {} MB.", limit / 1024 / 1024);
            out.push(Ask::Notice(text));
            return None;
        }
        Ok(_) => fs::read(path),
        Err(e) => Err(e),
    };
    bytes
        .map_err(|e| out.push(Ask::Notice(format!("A imagem não pôde ser aberta. {e}"))))
        .ok()
}
