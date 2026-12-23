//! Combate, encontros e biblioteca do SRD nas barras laterais da mesa.

use std::collections::HashMap;

use eframe::egui::{
    Align, DragValue, Label, Layout, Popup, RichText, ScrollArea, Sense, Shape, Stroke, Ui, vec2,
};
use moonlight_core::{
    docs::fold,
    model::Action,
    scene::{CombatView, EncounterId, LifeView, Look, MAX_COUNT, MAX_NAME, Seed, Size, TokenId},
    srd::{Monster, Spell, srd},
};

use crate::{
    board::{Ask, Board, Context, Dragged},
    board_ui::{numbers_form, roll_label},
    design::{self, COLUMN, Tokens, line, space},
    dock::Tab,
    icons::{Icon, die_outline},
    images::Images,
    markdown::Page,
    sheet_view,
    widgets::{Btn, Kind, bold, empty_state, field, message, title},
};

/// O que o botão que passa a vez faz agora.
pub fn next_label(combat: &CombatView) -> &'static str {
    match combat.round {
        0 => "Começar",
        _ if combat.waiting => "Começar rodada",
        _ => "Próximo turno",
    }
}

#[derive(Default)]
pub struct Extras {
    grouped: Grouped,
    initiative: HashMap<TokenId, i32>,
    last_turn: Option<TokenId>,
    monster_search: String,
    spell_search: String,
    /// Resultado da última busca.
    found: Vec<u16>,
    found_for: Option<(String, bool)>,
    page: Page,
    /// Encontro em edição; sem número, é novo.
    draft: Option<Draft>,
}

struct Grouped(bool);

impl Default for Grouped {
    fn default() -> Self {
        Self(true)
    }
}

struct Draft {
    id: Option<EncounterId>,
    name: String,
    seeds: Vec<Seed>,
}

fn challenge(monster: &Monster) -> String {
    format!(
        "ND {}, {}",
        monster.challenge,
        monster.size.name().to_lowercase()
    )
}

fn level(spell: &Spell) -> String {
    match spell.level {
        0 => format!("Truque, {}", spell.school),
        n => format!("Nível {n}, {}", spell.school),
    }
}

/// A iniciativa usa o mesmo contorno do d20 da conversa, inclusive quando é editável.
fn initiative_die(
    ui: &mut Ui,
    t: &Tokens,
    turn: bool,
    height: f32,
    number: impl FnOnce(&mut Ui) -> eframe::egui::Rect,
) {
    ui.scope(|ui| {
        let die = ui.painter().add(Shape::Noop);
        let (fill, edge, ink) = if turn {
            (t.accent, t.accent, t.on_accent)
        } else {
            (t.surface, t.muted, t.text)
        };
        ui.visuals_mut().button_frame = false;
        if !ui.memory(|m| m.has_focus(ui.next_auto_id())) {
            ui.visuals_mut().override_text_color = Some(ink);
        }
        ui.style_mut().drag_value_text_style = design::strong();
        ui.spacing_mut().interact_size.y = height;
        let rect = number(ui);
        ui.painter().set(
            die,
            Shape::convex_polygon(
                die_outline(20, rect.center(), height * 0.45),
                fill,
                Stroke::new(line::THIN, edge),
            ),
        );
    });
}

fn vitality(ui: &mut Ui, t: &Tokens, life: LifeView) {
    let Some(portion) = life.part() else { return };
    ui.horizontal(|ui| {
        if let LifeView::Number(l) = life {
            let value = format!("{} / {}", l.now, l.max);
            ui.add(Label::new(RichText::new(value).small().color(t.muted)).wrap())
                .on_hover_text("Vida");
        }
        let width = ui.available_width();
        if width >= space::L {
            sheet_view::bar(ui, t, portion, width);
        }
    });
}

impl Extras {
    pub fn combat(&mut self, ui: &mut Ui, t: &Tokens, board: &mut Board, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        let gm = cx.host.is_some();
        let scene = board.scene.as_ref().map(|s| s.id);
        let Some(combat) = board.combat.clone() else {
            self.last_turn = None;
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                empty_state(
                    ui,
                    t,
                    Icon::Swords,
                    "Nenhum combate nesta cena",
                    if gm {
                        "Escolha quem entra e role a ordem dos turnos."
                    } else {
                        "Quando o mestre abrir um, a ordem aparece aqui."
                    },
                );
                if let Some(scene) = scene.filter(|_| gm) {
                    ui.vertical_centered(|ui| {
                        add_buttons(ui, t, board, cx, scene, &mut out);
                    });
                }
            });
            return out;
        };
        // A ordem pode ser longa. Mantenha a rodada e os controles sempre à vista.
        ui.scope(|ui| {
            if combat.round == 0 {
                ui.label(title("Preparação"));
            } else {
                ui.label(title(format!("Rodada {}", combat.round)));
                ui.add(Label::new(bold(board.whose_turn(gm)).color(t.accent_text)).truncate());
            }
            if let Some(scene) = scene.filter(|_| gm) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    let back =
                        Btn::icon_only(Icon::Previous, "Voltar um turno").enabled(combat.round > 0);
                    if back.show(ui, t).clicked() {
                        cx.gm(&mut out, |t| t.previous_turn());
                    }
                    let icon = if combat.round == 0 || combat.waiting {
                        Icon::Play
                    } else {
                        Icon::Next
                    };
                    let next = Btn::icon_only(icon, next_label(&combat)).kind(Kind::Primary);
                    if next.show(ui, t).clicked() {
                        cx.gm(&mut out, |t| t.next_turn());
                    }
                    let roll = Btn::icon_only(Icon::Die, "Rolar iniciativa").show(ui, t);
                    Popup::menu(&roll).show(|ui| {
                        ui.checkbox(&mut self.grouped.0, "Iguais rolam juntos");
                        for (label, players) in [("Rolar criaturas", false), ("Rolar todos", true)]
                        {
                            if Btn::new(Kind::Ghost, label).show(ui, t).clicked() {
                                cx.gm(&mut out, |t| t.roll_initiative(self.grouped.0, players));
                                ui.close();
                            }
                        }
                    });
                    let add = Btn::icon_only(Icon::Plus, "Adicionar ao combate").show(ui, t);
                    Popup::menu(&add).show(|ui| {
                        add_buttons(ui, t, board, cx, scene, &mut out);
                    });
                    let end = Btn::icon_only(Icon::Stop, "Encerrar combate").show(ui, t);
                    Popup::menu(&end).show(|ui| {
                        if Btn::new(Kind::Danger, "Encerrar combate")
                            .show(ui, t)
                            .clicked()
                        {
                            cx.gm(&mut out, |t| t.end_combat());
                            ui.close();
                        }
                    });
                });
            } else if combat.round > 0
                && combat
                    .turn
                    .is_some_and(|id| board.tokens.get(&id).is_some_and(|token| token.mine))
            {
                let end = Btn::new(Kind::Primary, "Terminar turno").enabled(cx.connected);
                if end.show(ui, t).clicked() {
                    out.push(Ask::Act(Action::EndTurn));
                }
            }
            if combat.waiting {
                let label = combat.label.to_lowercase();
                let text = if combat.fighters.iter().any(|f| f.initiative.is_none()) {
                    format!("Rodada nova: cada um rola {label} de novo.")
                } else {
                    "Rodada nova: todos já rolaram.".to_owned()
                };
                message(ui, Icon::Die, t.accent_text, text);
            }
        });
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for fighter in &combat.fighters {
                let id = fighter.token;
                let turn = combat.turn == Some(id);
                let card = ui.push_id(id, |ui| {
                    let mut frame = t.raised_frame().inner_margin(space::XS);
                    if turn {
                        frame = frame.fill(t.tint).stroke((line::THIN, t.accent_text));
                    }
                    frame.show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                        let height = ui.spacing().interact_size.y.max(space::XXL + space::XS);
                        let size = vec2(ui.available_width(), height);
                        let row = Layout::right_to_left(Align::Center);
                        ui.allocate_ui_with_layout(size, row, |ui| {
                            if gm {
                                ui.spacing_mut().interact_size.y = space::XL;
                                let remove = Btn::icon_only(Icon::Close, "Tirar do combate");
                                if remove.show(ui, t).clicked() {
                                    cx.gm(&mut out, |t| t.leave_combat(id));
                                }
                            } else if fighter.mine && fighter.initiative.is_none() {
                                let label = roll_label(&combat.label);
                                let roll = Btn::icon_only(Icon::Die, &label).kind(Kind::Primary);
                                if roll.enabled(cx.connected).show(ui, t).clicked() {
                                    out.push(Ask::Act(Action::RollInitiative(id)));
                                }
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                initiative_die(ui, t, turn, height, |ui| {
                                    if gm {
                                        self.initiative_box(
                                            ui,
                                            id,
                                            fighter.initiative,
                                            &combat.label,
                                            cx,
                                            &mut out,
                                        )
                                    } else {
                                        let n = fighter.initiative.map(|n| n.to_string());
                                        let text = bold(n.unwrap_or_else(|| "?".into()));
                                        ui.add_sized([height, height], Label::new(text)).rect
                                    }
                                });
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.spacing_mut().interact_size.y = 0.0;
                                    let name = fighter.name.as_deref().unwrap_or("Criatura");
                                    let text = if turn {
                                        bold(name).color(t.text)
                                    } else {
                                        RichText::new(name)
                                    };
                                    let label = Label::new(text).wrap().sense(Sense::click());
                                    if ui.add(label).on_hover_text("Localizar no mapa").clicked() {
                                        board.look_at_token(id);
                                    }
                                    if let Some(token) = board.tokens.get(&id) {
                                        vitality(ui, t, token.life);
                                    }
                                });
                            });
                        });
                        let conditions = board.tokens.get(&id).map(|t| &t.conditions);
                        for c in conditions.into_iter().flatten() {
                            let text = match c.turns {
                                Some(n) => format!("{} ({n})", c.name),
                                None => c.name.clone(),
                            };
                            ui.add(Label::new(RichText::new(text).small().color(t.warn)).wrap());
                        }
                    });
                });
                if turn && self.last_turn != combat.turn {
                    card.response.scroll_to_me(None);
                }
            }
        });
        self.last_turn = combat.turn;
        out
    }

    fn initiative_box(
        &mut self,
        ui: &mut Ui,
        id: TokenId,
        now: Option<i32>,
        name: &str,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) -> eframe::egui::Rect {
        let mut value = self
            .initiative
            .get(&id)
            .copied()
            .or(now)
            .unwrap_or_default();
        let empty = now.is_none() && !self.initiative.contains_key(&id);
        let drag = DragValue::new(&mut value).range(-99..=999);
        let drag =
            drag.custom_formatter(move |n, _| if empty { "?".into() } else { n.to_string() });
        let height = ui.spacing().interact_size.y;
        let r = ui
            .add_sized([height, height], drag)
            .on_hover_text(format!("{name}. Clique para escrever."));
        if r.changed() {
            self.initiative.insert(id, value);
        }
        if (r.lost_focus() || r.drag_stopped())
            && let Some(value) = self.initiative.remove(&id)
            && now != Some(value)
        {
            cx.gm(out, |t| t.set_initiative(id, Some(value)));
        }
        r.rect
    }

    pub fn encounters(&mut self, ui: &mut Ui, t: &Tokens, board: &Board, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        let scene = board.scene.as_ref().map(|s| s.id);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            if self.draft.is_some() {
                self.encounter_form(ui, t, cx, &mut out);
                return;
            }
            ui.label(title("Encontros"));
            let text = "Monte o grupo antes e solte tudo na cena de uma vez, oculto dos jogadores.";
            ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
            let new = Btn::new(Kind::Primary, "Novo encontro").icon(Icon::Plus);
            if new.show(ui, t).clicked() {
                self.draft = Some(Draft {
                    id: None,
                    name: String::new(),
                    seeds: Vec::new(),
                });
            }
            ui.add_space(space::S);
            for encounter in &board.list.encounters {
                ui.push_id(encounter.id, |ui| {
                    t.raised_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(bold(&encounter.name));
                        let seeds = encounter.seeds.iter();
                        let list: Vec<_> =
                            seeds.map(|s| format!("{} {}", s.count, s.name)).collect();
                        let list = RichText::new(list.join(", ")).color(t.muted);
                        ui.add(Label::new(list).wrap());
                        ui.horizontal_wrapped(|ui| {
                            let place = Btn::new(Kind::Secondary, "Soltar na cena")
                                .icon(Icon::Map)
                                .enabled(scene.is_some());
                            if place.show(ui, t).clicked()
                                && let Some(scene) = scene
                            {
                                let (id, at) = (encounter.id, board.middle());
                                if cx
                                    .gm(&mut out, |t| t.place_encounter(id, scene, at))
                                    .is_some()
                                {
                                    out.push(Ask::Good(format!(
                                        "“{}” está na cena, oculto dos jogadores.",
                                        encounter.name
                                    )));
                                }
                            }
                            if Btn::new(Kind::Ghost, "Editar").show(ui, t).clicked() {
                                self.draft = Some(Draft {
                                    id: Some(encounter.id),
                                    name: encounter.name.clone(),
                                    seeds: encounter.seeds.clone(),
                                });
                            }
                            if Btn::new(Kind::Ghost, "Apagar").show(ui, t).clicked() {
                                cx.gm(&mut out, |t| t.delete_encounter(encounter.id));
                            }
                        });
                    });
                });
            }
        });
        out
    }

    fn encounter_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        ui.label(title(if draft.id.is_some() {
            "Editar encontro"
        } else {
            "Novo encontro"
        }));
        field(ui, &mut draft.name, "Nome do encontro", MAX_NAME);
        ui.add_space(space::S);
        let mut remove = None;
        for (i, seed) in draft.seeds.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                t.raised_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(DragValue::new(&mut seed.count).range(1..=MAX_COUNT))
                            .on_hover_text("Quantos");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Btn::icon_only(Icon::Trash, "Tirar do encontro")
                                .show(ui, t)
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            field(ui, &mut seed.name, "Nome", MAX_NAME - 4);
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Tamanho");
                        eframe::egui::ComboBox::from_id_salt("size")
                            .selected_text(seed.size.name())
                            .show_ui(ui, |ui| {
                                for size in Size::ALL {
                                    ui.selectable_value(&mut seed.size, size, size.name());
                                }
                            });
                    });
                    numbers_form(ui, &mut seed.life, &mut seed.armor, &mut seed.initiative);
                });
            });
        }
        if let Some(i) = remove {
            draft.seeds.remove(i);
        }
        ui.horizontal_wrapped(|ui| {
            let new = Btn::new(Kind::Secondary, "Criatura própria").icon(Icon::Plus);
            if new.show(ui, t).clicked() {
                draft.seeds.push(Seed {
                    name: "Criatura".into(),
                    count: 1,
                    size: Size::Medium,
                    look: Look::default(),
                    life: Some(moonlight_core::scene::Life::full(10)),
                    armor: Some(10),
                    initiative: 0,
                    monster: None,
                    kind: Some(moonlight_core::scene::PresetKind::Monster),
                });
            }
            let open = Btn::icon_only(Icon::Monster, "Monstros");
            let hint = "Na biblioteca, use “Pôr no encontro”.";
            if open.show(ui, t).on_hover_text(hint).clicked() {
                out.push(Ask::Open(Tab::Library));
            }
        });
        ui.add_space(space::S);
        let ready = !draft.name.trim().is_empty() && !draft.seeds.is_empty();
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            let button = Btn::new(Kind::Primary, "Salvar encontro").enabled(ready);
            save = button.show(ui, t).clicked() && ready;
            cancel = Btn::new(Kind::Ghost, "Cancelar").show(ui, t).clicked();
        });
        if save {
            let mut seeds = draft.seeds.clone();
            for seed in &mut seeds {
                seed.name = seed.name.trim().to_owned();
            }
            let (id, name) = (draft.id, draft.name.clone());
            save = cx.gm(out, |t| t.save_encounter(id, &name, seeds)).is_some();
        }
        if save || cancel {
            self.draft = None;
        }
    }

    /// Lista com busca. O jogador só vê as magias: os números dos monstros são do mestre.
    pub fn library(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, spells: bool) -> Vec<Ask> {
        let mut out = Vec::new();
        let spells = spells || cx.host.is_none();
        let (query, hint) = if spells {
            (&mut self.spell_search, "Magia, escola ou classe (inglês)")
        } else {
            (&mut self.monster_search, "Monstro, tipo ou ND (inglês)")
        };
        field(ui, query, hint, 60);
        let key = (fold(query.trim()), spells);
        if self.found_for.as_ref() != Some(&key) {
            self.found = search(&key.0, spells);
            self.found_for = Some(key);
        }
        if self.found.is_empty() {
            ui.label(
                RichText::new("Nada encontrado. Os nomes estão em inglês, como no original.")
                    .color(t.muted),
            );
            return out;
        }
        let row = ui.spacing().interact_size.y;
        let rows = ScrollArea::vertical().auto_shrink(false);
        let found = std::mem::take(&mut self.found);
        rows.show_rows(ui, row, found.len(), |ui, range| {
            for at in found[range].iter().copied() {
                let (name, detail, tab) = if spells {
                    let spell = &srd().spells[usize::from(at)];
                    (&spell.name, level(spell), Tab::Spell(at))
                } else {
                    let monster = &srd().monsters[usize::from(at)];
                    (&monster.name, challenge(monster), Tab::Monster(at))
                };
                ui.push_id(at, |ui| {
                    let size = vec2(ui.available_width(), row);
                    let layout = Layout::right_to_left(Align::Center);
                    ui.allocate_ui_with_layout(size, layout, |ui| {
                        if !spells {
                            self.monster_buttons(ui, t, at, true, &mut out);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let sense = if spells {
                                Sense::click()
                            } else {
                                Sense::click_and_drag()
                            };
                            let (rect, line) = ui.allocate_exact_size(ui.available_size(), sense);
                            line.widget_info(|| {
                                eframe::egui::WidgetInfo::labeled(
                                    eframe::egui::Role::Button,
                                    true,
                                    name,
                                )
                            });
                            if line.hovered() {
                                ui.painter()
                                    .rect_filled(rect, crate::design::radius::M, t.hover);
                            }
                            crate::widgets::focus_ring(ui, t, rect, &line);
                            let inner = rect.shrink2(vec2(space::S, 0.0));
                            let inside = eframe::egui::UiBuilder::new()
                                .max_rect(inner)
                                .layout(Layout::left_to_right(Align::Center));
                            ui.scope_builder(inside, |ui| {
                                ui.add(Label::new(name).truncate().selectable(false));
                                let detail = RichText::new(detail).small().color(t.muted);
                                ui.add(Label::new(detail).truncate().selectable(false));
                            });
                            if line.clicked() {
                                out.push(Ask::Open(tab));
                            }
                            if !spells {
                                Dragged::source(&line, || {
                                    Dragged::Creature(srd().monsters[usize::from(at)].seed(1))
                                });
                                line.on_hover_text(
                                    "Clique para abrir. Arraste para a cena como token oculto.",
                                );
                            }
                        });
                    });
                });
            }
        });
        self.found = found;
        out
    }

    fn monster_buttons(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        at: u16,
        compact: bool,
        out: &mut Vec<Ask>,
    ) {
        let monster = &srd().monsters[usize::from(at)];
        let make = |icon, name| {
            if compact {
                Btn::icon_only(icon, name)
            } else {
                Btn::new(Kind::Secondary, name).icon(icon)
            }
        };
        if let Some(draft) = &mut self.draft
            && make(Icon::Group, "Pôr no encontro").show(ui, t).clicked()
        {
            let id = Some(&monster.id);
            match draft.seeds.iter_mut().find(|s| s.monster.as_ref() == id) {
                Some(seed) => seed.count = (seed.count + 1).min(MAX_COUNT),
                None => draft.seeds.push(monster.seed(1)),
            }
            out.push(Ask::Good(format!("{} entrou no encontro.", monster.name)));
        }
        if make(Icon::Pawn, "Criar token personalizado")
            .show(ui, t)
            .clicked()
        {
            out.push(Ask::Customize(monster.seed(1)));
        }
    }

    /// Descrição de um monstro ou de uma magia.
    pub fn entry(&mut self, ui: &mut Ui, t: &Tokens, tab: Tab, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        let (name, page, body) = match tab {
            Tab::Monster(at) if cx.host.is_some() => {
                let Some(m) = srd().monsters.get(usize::from(at)) else {
                    return out;
                };
                (&m.name, m.page, &m.text)
            }
            Tab::Spell(at) => {
                let Some(s) = srd().spells.get(usize::from(at)) else {
                    return out;
                };
                (&s.name, s.page, &s.text)
            }
            _ => return out,
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            if let Tab::Monster(at) = tab {
                let handle = ui.add(Label::new(title(name)).selectable(false).sense(Sense::drag()));
                Dragged::source(&handle, || Dragged::Creature(srd().monsters[usize::from(at)].seed(1)));
                handle.on_hover_text("Arraste para a cena como token oculto.");
                ui.horizontal_wrapped(|ui| {
                    self.monster_buttons(ui, t, at, false, &mut out);
                });
            } else {
                ui.label(title(name));
            }
            ui.add_space(space::S);
            // Estes textos não têm imagem nem link.
            ui.scope(|ui| self.page.show(ui, t, body, &mut Images::default(), &|_| true, false));
            ui.add_space(space::L);
            let credit = format!(
                "System Reference Document 5.2.1, página {page}, em inglês como no original. CC-BY-4.0; o crédito completo está em Configurações."
            );
            ui.add(Label::new(RichText::new(credit).small().color(t.muted)).wrap());
        });
        out
    }
}

fn search(text: &str, spells: bool) -> Vec<u16> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let matches = |all: String| {
        let all = fold(&all);
        words.iter().all(|w| all.contains(w))
    };
    let mut found: Vec<(bool, u16)> = Vec::new();
    let mut take = |at: usize, name: &str, all: String| {
        if matches(all) {
            // Quem começa com o que foi escrito vem antes.
            found.push((!fold(name).starts_with(text), at as u16));
        }
    };
    if spells {
        for (at, s) in srd().spells.iter().enumerate() {
            let all = format!("{} {} nível {} {}", s.name, s.school, s.level, s.classes);
            take(at, &s.name, all);
        }
    } else {
        for (at, m) in srd().monsters.iter().enumerate() {
            let all = format!("{} {} nd {}", m.name, m.kind, m.challenge);
            take(at, &m.name, all);
        }
    }
    found.sort();
    found.into_iter().map(|(_, at)| at).collect()
}

fn add_buttons(
    ui: &mut Ui,
    t: &Tokens,
    board: &Board,
    cx: &Context,
    scene: moonlight_core::scene::SceneId,
    out: &mut Vec<Ask>,
) {
    let fighting = |id: &TokenId| {
        let combat = board.combat.as_ref();
        combat.is_some_and(|c| c.fighters.iter().any(|f| f.token == *id))
    };
    let chosen: Vec<_> = board.selected.iter().copied().collect();
    let all: Vec<_> = board.tokens.keys().copied().collect();
    for (label, ids) in [("Adicionar seleção", chosen), ("Todos da cena", all)] {
        let ids: Vec<_> = ids.into_iter().filter(|id| !fighting(id)).collect();
        let add = Btn::new(Kind::Ghost, label).enabled(!ids.is_empty());
        if add.show(ui, t).clicked() && !ids.is_empty() {
            cx.gm(out, |t| t.join_combat(scene, &ids));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searching_the_library_puts_the_best_match_first() {
        let name = |at: &u16| srd().monsters[usize::from(*at)].name.as_str();
        let found = search("dragon", false);
        assert_eq!(name(&found[0]), "Dragon Turtle");
        assert!(found.len() > 40);
        assert_eq!(search("", false).len(), 330);
        assert!(search("giant undead", false).len() < 5);
        let fire = search("nivel 3 evocation wizard", true);
        assert!(
            fire.iter()
                .any(|at| srd().spells[usize::from(*at)].name == "Fireball")
        );
        assert!(search("nadaparecido", true).is_empty());
    }
}
