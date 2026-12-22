//! Abas de combate, encontros prontos e biblioteca do SRD.

use std::collections::HashMap;

use eframe::egui::{Align, DragValue, Label, Layout, RichText, ScrollArea, Sense, Ui, vec2};
use moonlight_core::{
    docs::fold,
    model::Action,
    scene::{CombatView, EncounterId, Look, MAX_COUNT, MAX_NAME, Seed, Size, TokenId},
    srd::{Monster, Spell, srd},
};

use crate::{
    board::{Ask, Board, Context, Dragged},
    board_ui::{numbers_form, roll_label},
    design::{COLUMN, Tokens, space},
    dock::Tab,
    icons::Icon,
    images::Images,
    markdown::Page,
    widgets::{Btn, Kind, bold, empty_state, field, message, segmented, title},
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
    search: String,
    spells: bool,
    /// Resultado da última busca.
    found: Vec<u16>,
    found_for: Option<(String, bool)>,
    pages: HashMap<Tab, Page>,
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

impl Extras {
    pub fn combat(&mut self, ui: &mut Ui, t: &Tokens, board: &mut Board, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        let gm = cx.host.is_some();
        let scene = board.scene.as_ref().map(|s| s.id);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            let Some(combat) = board.combat.clone() else {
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
                return;
            };
            let heading = if combat.round == 0 {
                "Combate preparado".to_owned()
            } else {
                format!("Rodada {}", combat.round)
            };
            ui.label(title(heading));
            if let Some(scene) = scene.filter(|_| gm) {
                ui.horizontal_wrapped(|ui| {
                    if Btn::new(Kind::Primary, next_label(&combat))
                        .show(ui, t)
                        .clicked()
                    {
                        cx.gm(&mut out, |t| t.next_turn());
                    }
                    if combat.round > 0
                        && Btn::new(Kind::Secondary, "Voltar um").show(ui, t).clicked()
                    {
                        cx.gm(&mut out, |t| t.previous_turn());
                    }
                    if Btn::new(Kind::Ghost, "Encerrar").show(ui, t).clicked() {
                        cx.gm(&mut out, |t| t.end_combat());
                    }
                });
                ui.add_space(space::S);
                ui.horizontal_wrapped(|ui| {
                    let grouped = self.grouped.0;
                    for (label, players) in [("Rolar criaturas", false), ("Rolar todos", true)] {
                        let roll = Btn::new(Kind::Secondary, label).icon(Icon::Die);
                        if roll.show(ui, t).clicked() {
                            cx.gm(&mut out, |t| t.roll_initiative(grouped, players));
                        }
                    }
                    ui.checkbox(&mut self.grouped.0, "Iguais rolam juntos");
                });
                ui.horizontal_wrapped(|ui| add_buttons(ui, t, board, cx, scene, &mut out));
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
            ui.add_space(space::S);
            for fighter in &combat.fighters {
                let id = fighter.token;
                let turn = combat.turn == Some(id);
                ui.push_id(id, |ui| {
                    let frame = if turn {
                        t.raised_frame().fill(t.tint)
                    } else {
                        t.raised_frame()
                    };
                    frame.show(ui, |ui| {
                        let height = ui.spacing().interact_size.y;
                        let size = vec2(ui.available_width(), height);
                        let row = Layout::right_to_left(Align::Center);
                        ui.allocate_ui_with_layout(size, row, |ui| {
                            if gm {
                                let out_of = Btn::icon_only(Icon::Close, "Tirar do combate");
                                if out_of.show(ui, t).clicked() {
                                    cx.gm(&mut out, |t| t.leave_combat(id));
                                }
                            } else if fighter.mine && fighter.initiative.is_none() {
                                let label = roll_label(&combat.label);
                                let roll = Btn::new(Kind::Primary, &label);
                                if roll.icon(Icon::Die).show(ui, t).clicked() {
                                    out.push(Ask::Act(Action::RollInitiative(id)));
                                }
                            }
                            let token = board.tokens.get(&id);
                            if let Some(moonlight_core::scene::LifeView::Number(l)) =
                                token.map(|t| &t.life)
                            {
                                ui.label(
                                    RichText::new(format!("{} de {}", l.now, l.max)).color(t.muted),
                                )
                                .on_hover_text("Vida");
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                if gm {
                                    let now = fighter.initiative;
                                    self.initiative_box(ui, id, now, &combat.label, cx, &mut out);
                                } else {
                                    let n = fighter.initiative.map(|n| n.to_string());
                                    ui.add_sized(
                                        [36.0, height],
                                        Label::new(bold(n.unwrap_or_else(|| "?".into()))),
                                    );
                                }
                                let name = fighter.name.as_deref().unwrap_or("Criatura");
                                let text = if turn {
                                    bold(name).color(t.text)
                                } else {
                                    RichText::new(name)
                                };
                                let name = Label::new(text).truncate().sense(Sense::click());
                                if ui.add(name).clicked() {
                                    board.look_at_token(id);
                                }
                            });
                        });
                        let conditions = board.tokens.get(&id).map(|t| &t.conditions);
                        for c in conditions.into_iter().flatten() {
                            let text = match c.turns {
                                Some(n) => format!("{} ({n})", c.name),
                                None => c.name.clone(),
                            };
                            ui.label(RichText::new(text).small().color(t.warn));
                        }
                    });
                });
            }
        });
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
    ) {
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
            .add_sized([44.0, height], drag)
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
                });
            }
            let open = Btn::new(Kind::Secondary, "Da biblioteca").icon(Icon::Book);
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
    pub fn library(&mut self, ui: &mut Ui, t: &Tokens, board: &Board, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        let gm = cx.host.is_some();
        if gm {
            let kinds = [(false, "Monstros", "Monstros"), (true, "Magias", "Magias")];
            segmented(ui, t, &mut self.spells, &kinds);
        } else {
            self.spells = true;
        }
        let spells = self.spells;
        let hint = if spells {
            "Buscar por nome, escola ou classe, em inglês"
        } else {
            "Buscar por nome, tipo ou ND, em inglês"
        };
        field(ui, &mut self.search, hint, 60);
        let key = (fold(self.search.trim()), spells);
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
                            self.monster_buttons(ui, t, board, cx, at, true, &mut out);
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
                                ui.add(Label::new(name).selectable(false));
                                let detail = RichText::new(detail).small().color(t.muted);
                                ui.add(Label::new(detail).truncate().selectable(false));
                            });
                            if line.clicked() {
                                out.push(Ask::Open(tab));
                            }
                            if !spells {
                                line.dnd_set_drag_payload(Dragged(at));
                                if line.dragged() {
                                    ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::Grabbing);
                                }
                                line.on_hover_text("Clique para abrir. Arraste para a cena.");
                            }
                        });
                    });
                });
            }
        });
        self.found = found;
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn monster_buttons(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        board: &Board,
        cx: &Context,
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
        if let Some(scene) = &board.scene {
            let place = make(Icon::Plus, "Pôr na cena, oculto");
            if place.show(ui, t).clicked() {
                let (id, middle) = (scene.id, board.middle());
                let seeds = [monster.seed(1)];
                if cx
                    .gm(out, |t| t.add_tokens(id, &seeds, middle, true))
                    .is_some()
                {
                    let text = format!("{} está na cena, oculto dos jogadores.", monster.name);
                    out.push(Ask::Good(text));
                }
            }
        }
    }

    /// Descrição de um monstro ou de uma magia.
    pub fn entry(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        tab: Tab,
        board: &Board,
        cx: &Context,
    ) -> Vec<Ask> {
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
            ui.label(title(name));
            if let Tab::Monster(at) = tab {
                ui.horizontal_wrapped(|ui| {
                    self.monster_buttons(ui, t, board, cx, at, false, &mut out);
                });
            }
            ui.add_space(space::S);
            let page_view = self.pages.entry(tab).or_default();
            // Estes textos não têm imagem nem link.
            ui.scope(|ui| page_view.show(ui, t, body, &mut Images::default(), &|_| true, false));
            ui.add_space(space::L);
            let credit = format!(
                "System Reference Document 5.2.1, página {page}, em inglês como no original. CC-BY-4.0; o crédito completo está em Configurações."
            );
            ui.add(Label::new(RichText::new(credit).small().color(t.muted)).wrap());
        });
        out
    }

    /// Esquece as páginas de abas fechadas.
    pub fn keep(&mut self, open: impl Fn(Tab) -> bool) {
        self.pages.retain(|tab, _| open(*tab));
    }
}

pub fn entry_name(tab: Tab) -> Option<&'static str> {
    match tab {
        Tab::Monster(at) => srd().monsters.get(usize::from(at)).map(|m| &*m.name),
        Tab::Spell(at) => srd().spells.get(usize::from(at)).map(|s| &*s.name),
        _ => None,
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
    for (label, ids) in [
        ("Adicionar escolhidos", chosen),
        ("Adicionar todos da cena", all),
    ] {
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
