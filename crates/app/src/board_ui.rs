//! O que fica em volta do mapa: ferramentas, barra de cenas e tokens, e painéis.

use std::{fs, path::Path};

use eframe::egui::{
    Align, ComboBox, DragValue, Frame, Key, Label, Layout, Panel, Popup, PopupCloseBehavior, Rect,
    RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind, Ui, UiBuilder, vec2,
};
use moonlight_core::{
    docs::MAX_IMAGE_BYTES,
    model::{Action, PersonId, PlayerId},
    scene::{
        AreaKind, CONDITIONS, Condition, FighterView, GridKind, Life, LifeRule, LifeView, Look,
        MAX_MAP_BYTES, MAX_NAME, Pt, Scene, SceneId, Seed, Shape, Size, Token, TokenId, TokenView,
        Unit,
    },
    table::GmError,
};

use crate::{
    board::{Ask, Board, Brush, Context, Tool},
    design::{Tokens, radius, space},
    dock::Tab,
    icons::Icon,
    map::rgb,
    native::{Ask as FileAsk, Picker},
    widgets::{Btn, Kind, bold, confirm, dialog, dialog_buttons, field, inline_icon, segmented},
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
pub const SIDE_PANEL: f32 = 272.0;
/// Altura da linha do turno em janela pequena.
const STRIP: f32 = 50.0;

/// Como o próximo desenho ou pincel vai sair.
pub struct Paint {
    pub color: [u8; 3],
    pub secret: bool,
    pub reveal: bool,
    /// Diâmetro do pincel da névoa, em casas.
    pub brush: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            color: INKS[4].0,
            secret: false,
            reveal: true,
            brush: 3.0,
        }
    }
}

enum Pick {
    Map(SceneId),
    Portrait(TokenId),
}

#[derive(Default)]
pub struct Forms {
    pub editing: Option<TokenId>,
    pub removing: Vec<TokenId>,
    pub text: Option<(Pt, String)>,
    naming_scene: Option<String>,
    configuring: bool,
    deleting: Option<Scene>,
    /// Cópia em edição e o original de quando ela foi feita.
    scene: Option<(Scene, Scene)>,
    token: Option<(Token, Token)>,
    picker: Option<(Pick, Picker)>,
    damage: i32,
    condition: String,
    turns: u32,
    own_bar: Option<bool>,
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
    let builder = UiBuilder::new()
        .max_rect(area)
        .id_salt(id)
        .sense(Sense::click_and_drag());
    ui.scope_builder(builder, |ui| {
        Frame::new()
            .fill(t.surface)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(radius::L)
            .inner_margin(space::S)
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
        if self.combat.is_some() && !wide {
            // Em janela pequena, o turno vira uma linha embaixo e deixa o mapa à vista.
            let mut strip = area;
            strip.min.y = strip.max.y - STRIP;
            floating(ui, t, strip, "combat", |ui| self.turn_strip(ui, t, cx, out));
            right.max.y = strip.min.y - space::XS;
        } else if self.combat.is_some() {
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
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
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
            _ => {}
        }
        if matches!(self.tool, Tool::Area(_) | Tool::Draw | Tool::Text) {
            inks(ui, t, &mut self.paint.color);
            if gm {
                ui.checkbox(&mut self.paint.secret, "Só eu vejo");
            }
        }
    }

    fn set_fog(&self, id: SceneId, on: bool, cx: &Context, out: &mut Vec<Ask>) {
        if let Some(scene) = self.list.scenes.iter().find(|s| s.id == id) {
            let mut scene = scene.clone();
            scene.fogged = on;
            cx.gm(out, |t| t.edit_scene(scene));
        }
    }

    fn whose_turn(&self, gm: bool) -> String {
        let turn = self.combat.as_ref().and_then(|c| c.turn);
        match turn.and_then(|id| self.tokens.get(&id)) {
            Some(token) if token.mine && !gm => {
                format!("É a sua vez, {}", token.name.as_deref().unwrap_or("você"))
            }
            Some(token) => {
                format!("Vez de {}", token.name.as_deref().unwrap_or("uma criatura"))
            }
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
                let label = if started {
                    "Próximo turno"
                } else {
                    "Começar"
                };
                if Btn::new(Kind::Primary, label).show(ui, t).clicked() {
                    cx.gm(out, |t| t.next_turn());
                }
            } else if let Some(fighter) = waiting {
                let roll = Btn::new(Kind::Primary, "Rolar iniciativa").icon(Icon::Die);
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
                    out.push(self.beside(Tab::Combat));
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
                out.push(self.beside(Tab::Combat));
            }
        });
        if combat.round > 0 {
            ui.add(Label::new(self.whose_turn(gm)).wrap());
        }
        if gm {
            ui.horizontal_wrapped(|ui| {
                let label = if combat.round == 0 {
                    "Começar"
                } else {
                    "Próximo turno"
                };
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
                if Btn::new(Kind::Ghost, "Lista").show(ui, t).clicked() {
                    out.push(self.beside(Tab::Combat));
                }
            });
            return;
        }
        let waiting = |f: &&FighterView| f.mine && f.initiative.is_none();
        for fighter in combat.fighters.iter().filter(waiting) {
            let name = fighter.name.as_deref().unwrap_or("seu token");
            ui.add(Label::new(name).truncate());
            let roll = Btn::new(Kind::Primary, "Rolar iniciativa").icon(Icon::Die);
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
            if let Some(life) = life_text(&first.life) {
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
                {
                    cx.gm(out, |t| t.join_combat(scene.id, &ids));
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
                    out.push(self.beside(Tab::Encounters));
                }
            }
            if one {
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
                    for name in CONDITIONS {
                        if Btn::new(Kind::Ghost, name).show(ui, t).clicked() {
                            chosen = Some(name.to_owned());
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
        let mut pick = false;
        field(ui, &mut draft.name, "Nome", MAX_NAME);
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
        look_form(
            ui,
            t,
            &mut draft.look,
            self.forms.picker.is_none(),
            &mut pick,
        );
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
        if pick {
            self.pick(ui, Pick::Portrait(id));
        }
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
            let drag = ui.add(drag.suffix(" pontos").max_decimals(2));
            if drag.labelled_by(label).changed() {
                draft.grid.cell = (side * 100.0).round() as u32;
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("Casas na largura").id;
            let drag = DragValue::new(&mut across).speed(0.1).range(1.0..=1000.0);
            if ui.add(drag.max_decimals(1)).labelled_by(label).changed() {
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
            if ui.add(drag.max_decimals(1)).labelled_by(label).changed() {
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
        if pick {
            self.pick(ui, Pick::Map(now.id));
        }
        if clear {
            cx.gm(out, |t| t.set_map(now.id, None));
        }
    }

    fn pick(&mut self, ui: &Ui, what: Pick) {
        let picker = Picker::new(
            ui.ctx(),
            FileAsk::Open,
            "Escolher imagem",
            "Imagens",
            "*.png;*.jpg;*.jpeg",
        );
        self.forms.picker = Some((what, picker));
    }

    fn picked(&mut self, cx: &Context, out: &mut Vec<Ask>) {
        let Some((what, picker)) = &self.forms.picker else {
            return;
        };
        let Some(answer) = picker.answer() else {
            return;
        };
        if let Some(path) = answer {
            match what {
                Pick::Map(id) => {
                    if let Some(bytes) = read(&path, MAX_MAP_BYTES, out) {
                        cx.gm(out, |t| t.set_map(*id, Some(&bytes)));
                        self.fit();
                    }
                }
                Pick::Portrait(id) => {
                    if let Some(bytes) = read(&path, MAX_IMAGE_BYTES, out) {
                        cx.gm(out, |t| {
                            let image = t.add_portrait(&bytes)?;
                            let token = t.find_token(*id).cloned();
                            let mut token = token.ok_or(GmError::Scene(
                                moonlight_core::scene::SceneError::UnknownToken,
                            ))?;
                            token.look.image = Some(image);
                            t.edit_token(token)
                        });
                    }
                }
            }
        }
        self.forms.picker = None;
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
                    self.own_tokens(ui, t);
                }
            });
        });
        if open && gm {
            self.token_bar(ui, t, cx, out);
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

    fn own_tokens(&mut self, ui: &mut Ui, t: &Tokens) {
        let own: Vec<_> = self
            .tokens
            .values()
            .filter(|t| t.mine)
            .map(|t| (t.id, t.name.clone().unwrap_or_default()))
            .collect();
        if own.is_empty() {
            let text = if self.scene.is_some() {
                "Você não tem token nesta cena"
            } else {
                "Nenhuma cena aberta"
            };
            ui.label(RichText::new(text).color(t.muted));
            return;
        }
        ScrollArea::horizontal().show(ui, |ui| {
            for (id, name) in own {
                let chosen = self.selected.contains(&id);
                let chip = Btn::new(Kind::Ghost, &name).icon(Icon::Person);
                if ui
                    .push_id(id, |ui| chip.selected(chosen).show(ui, t))
                    .inner
                    .clicked()
                {
                    self.look_at_token(id);
                }
            }
        });
    }

    fn token_bar(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(scene) = self.scene.as_ref().map(|s| s.id) else {
            return;
        };
        let middle = self.middle();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let new = Btn::new(Kind::Ghost, "Token").icon(Icon::Plus).show(ui, t);
            if new.on_hover_text("Token novo no meio da tela").clicked() {
                self.new_token(scene, middle, cx, out);
            }
            let sheets = Btn::new(Kind::Ghost, "Fichas")
                .icon(Icon::Person)
                .show(ui, t);
            Popup::menu(&sheets).show(|ui| {
                ui.set_max_width(260.0);
                let mut any = false;
                for (id, room) in &cx.sheets.all {
                    if self.sheet_tokens(*id) {
                        continue;
                    }
                    any = true;
                    if Btn::new(Kind::Ghost, &room.sheet.name)
                        .show(ui, t)
                        .clicked()
                    {
                        cx.gm(out, |t| t.add_sheet_token(scene, *id, middle));
                        ui.close();
                    }
                }
                if !any {
                    let text = "Todas as fichas da sala já estão nesta cena.";
                    ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
                }
            });
            for (icon, name, tab) in [
                (Icon::Group, "Encontros", Tab::Encounters),
                (Icon::Book, "Monstros", Tab::Library),
                (Icon::Swords, "Combate", Tab::Combat),
            ] {
                if Btn::new(Kind::Ghost, name).icon(icon).show(ui, t).clicked() {
                    out.push(self.beside(tab));
                }
            }
            ui.separator();
            let list = ScrollArea::horizontal().id_salt("tokens");
            list.show(ui, |ui| {
                let tokens: Vec<_> = self
                    .tokens
                    .values()
                    .map(|t| (t.id, t.name.clone().unwrap_or_default(), t.hidden))
                    .collect();
                for (id, name, hidden) in tokens {
                    let mut chip =
                        Btn::new(Kind::Ghost, &name).selected(self.selected.contains(&id));
                    if hidden {
                        chip = chip.icon(Icon::Secret);
                    }
                    if ui.push_id(id, |ui| chip.show(ui, t)).inner.clicked() {
                        self.look_at_token(id);
                    }
                }
            });
        });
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

    pub fn dialogs(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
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
            let detail = "O mapa, a névoa, os tokens e os desenhos dela somem de vez. As fichas continuam na sala.";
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

pub fn look_form(ui: &mut Ui, t: &Tokens, look: &mut Look, free: bool, pick: &mut bool) {
    inks(ui, t, &mut look.color);
    ui.horizontal_wrapped(|ui| {
        let label = if look.image.is_some() {
            "Trocar imagem"
        } else {
            "Pôr imagem"
        };
        let image = Btn::new(Kind::Secondary, label).icon(Icon::Image);
        *pick = image.enabled(free).show(ui, t).clicked() && free;
        if look.image.is_some() && Btn::new(Kind::Ghost, "Tirar").show(ui, t).clicked() {
            look.image = None;
        }
    });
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

fn read(path: &Path, limit: usize, out: &mut Vec<Ask>) -> Option<Vec<u8>> {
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
