//! Fichas dentro da mesa: a aba de cada uma, as propostas dos jogadores e o painel do mestre.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use eframe::egui::{self, Align, ComboBox, Id, Key, Label, Layout, RichText, ScrollArea, Ui, vec2};
use moonlight_core::{
    dice::Mode,
    model::{Action, Person, PersonId, PlayerId},
    protocol::TemplateInfo,
    sheet::{MAX_SHEET_NAME, SheetId, TemplateRef, show_value, template::Template},
    store::{Proposal, RoomSheet},
};

use crate::{
    design::{COLUMN, Tokens, space},
    icons::Icon,
    sheet_view::{Ask, Rights, SheetView, bar, describe},
    widgets::{
        Btn, Kind, bold, confirm, dialog, dialog_buttons, empty_state, field, message, segmented,
        title,
    },
};

/// O que a tela pede à mesa.
pub enum Request {
    Act(Action),
    /// Só o mestre.
    Assign(SheetId, Option<PlayerId>),
    Token(SheetId),
    Delete(SheetId),
    Decide(SheetId, u64, Vec<bool>),
    Open(SheetId),
    /// Saber o que se perde antes de trocar de modelo.
    Compare(SheetId, TemplateInfo),
    /// Passar a ficha para este modelo.
    Move(SheetId, String),
}

/// Uma troca de modelo esperando a resposta do mestre.
pub struct Moving {
    pub sheet: SheetId,
    pub to: TemplateInfo,
    pub lost: Vec<String>,
}

pub struct Context<'a> {
    pub gm: bool,
    pub connected: bool,
    pub people: &'a [Person],
    /// Vantagem ou desvantagem da próxima rolagem, a mesma da conversa.
    pub mode: &'a mut Mode,
    pub secret: bool,
    /// Para o jogador: há mudanças de fora da sala esperando o mestre.
    pub waiting: &'a [SheetId],
}

#[derive(Default)]
pub struct Sheets {
    pub all: BTreeMap<SheetId, RoomSheet>,
    pub templates: HashMap<TemplateRef, Arc<Template>>,
    pub offered: Vec<TemplateInfo>,
    proposals: Vec<Proposal>,
    views: HashMap<SheetId, SheetView>,
    /// O painel tem campos próprios, para não disputar com a aba da ficha.
    panel: HashMap<(SheetId, String), SheetView>,
    choices: HashMap<u64, Vec<bool>>,
    deleting: Option<SheetId>,
    pub moving: Option<Moving>,
}

fn player_name(people: &[Person], id: PlayerId) -> &str {
    let person = people.iter().find(|p| p.id == PersonId::Player(id));
    person.map_or("Jogador", |p| p.name.as_str())
}

impl Sheets {
    pub fn received(&mut self, sheet: RoomSheet) {
        self.all.insert(sheet.sheet.id, sheet);
    }

    pub fn gone(&mut self, id: SheetId) {
        self.all.remove(&id);
        self.views.remove(&id);
        self.panel.retain(|(sheet, _), _| *sheet != id);
    }

    pub fn keep_only(&mut self, present: &[SheetId]) {
        self.all.retain(|id, _| present.contains(id));
        self.views.retain(|id, _| present.contains(id));
        self.panel.retain(|(id, _), _| present.contains(id));
    }

    pub fn proposals(&mut self, proposals: Vec<Proposal>) {
        self.choices
            .retain(|draft, _| proposals.iter().any(|p| p.draft == *draft));
        self.proposals = proposals;
    }

    pub fn has_proposal(&self, id: SheetId) -> bool {
        self.proposals.iter().any(|p| p.sheet == id)
    }

    pub fn name(&self, id: SheetId) -> Option<&str> {
        self.all.get(&id).map(|s| s.sheet.name.as_str())
    }

    /// O que foi escrito em fichas que não estão à vista, ou em todas.
    pub fn flush(&mut self, visible: impl Fn(SheetId) -> bool, panel: bool) -> Vec<Action> {
        let mut out = Vec::new();
        let hidden = self.views.iter_mut().filter(|(id, _)| !visible(**id));
        let views = hidden.map(|(id, v)| (*id, v)).chain(
            self.panel
                .iter_mut()
                .filter(|_| !panel)
                .map(|((id, _), v)| (*id, v)),
        );
        for (sheet, view) in views {
            out.extend(
                view.flush()
                    .into_iter()
                    .map(|change| Action::EditSheet { sheet, change }),
            );
        }
        out
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, id: SheetId, cx: &mut Context) -> Vec<Request> {
        let mut out = Vec::new();
        let Some((room, template)) = self
            .all
            .get(&id)
            .cloned()
            .and_then(|s| Some((s.clone(), self.templates.get(&s.sheet.template)?.clone())))
        else {
            ui.add_space(space::XXL);
            empty_state(
                ui,
                t,
                Icon::Person,
                "Abrindo a ficha",
                "Ela aparece quando a sala responder.",
            );
            return out;
        };
        self.bar(ui, t, &room, &template, cx, &mut out);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let width = (COLUMN + 80.0).min(ui.available_width());
            let side = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    ui.set_max_width(width);
                    if cx.gm {
                        self.review(ui, t, &room, &template, cx, &mut out);
                    } else if cx.waiting.contains(&id) {
                        let text = "O que você mudou fora da sala espera a resposta do mestre.";
                        message(ui, Icon::Alert, t.warn, RichText::new(text).color(t.muted));
                    }
                    let rights = Rights {
                        edit: cx.connected,
                        roll: cx.connected,
                    };
                    let view = self.views.entry(id).or_default();
                    let asks = view.show(ui, t, &room.sheet, &template, rights);
                    act_on(asks, id, cx, &mut out);
                    ui.add_space(space::XXL);
                });
            });
        });
        self.ask_delete(ui, t, cx, &mut out);
        self.ask_move(ui, t, cx, &mut out);
        out
    }

    fn bar(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        room: &RoomSheet,
        template: &Template,
        cx: &mut Context,
        out: &mut Vec<Request>,
    ) {
        let id = room.sheet.id;
        // Em uma divisão estreita, o nome do modelo fica em uma linha própria.
        let narrow = ui.available_width() < 480.0;
        let name = Label::new(RichText::new(&template.name).color(t.muted)).truncate();
        let reference = &room.sheet.template;
        let newer = self.offered.iter().find(|o| {
            cx.gm && o.reference.id == reference.id && o.reference.version > reference.version
        });
        if let Some(newer) = newer {
            ui.horizontal_wrapped(|ui| {
                message(
                    ui,
                    Icon::Alert,
                    t.warn,
                    "O modelo desta ficha tem uma versão nova.",
                );
                if Btn::new(Kind::Secondary, "Atualizar ficha")
                    .show(ui, t)
                    .clicked()
                {
                    out.push(Request::Compare(id, newer.clone()));
                }
            });
        }
        let name = if narrow {
            ui.add(name);
            None
        } else {
            Some(name)
        };
        ui.horizontal_wrapped(|ui| {
            if let Some(name) = name {
                ui.add(name);
            }
            let options = [
                (Mode::Normal, "Normal", "Normal"),
                (Mode::Advantage, "Vantagem", "Vant."),
                (Mode::Disadvantage, "Desvantagem", "Desv."),
            ];
            // Vantagem é do d20: em um sistema sem ele, a escolha só atrapalha.
            if template.source.contains("d20") {
                segmented(ui, t, cx.mode, &options);
            }
            if cx.secret {
                ui.label(RichText::new("Rolagem secreta ligada").color(t.warn));
            }
            if !cx.gm {
                return;
            }
            if Btn::icon_only(Icon::Pawn, "Personalizar token da ficha")
                .show(ui, t)
                .clicked()
            {
                out.push(Request::Token(id));
            }
            let mut owner = room.owner;
            let name = |o: Option<PlayerId>| {
                o.map_or("Do mestre".to_owned(), |o| {
                    format!("De {}", player_name(cx.people, o))
                })
            };
            ComboBox::from_id_salt(("owner", id))
                .truncate()
                .width(150.0)
                .selected_text(name(owner))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut owner, None, name(None));
                    for person in cx.people.iter().filter(|p| !p.removed) {
                        if let PersonId::Player(p) = person.id {
                            ui.selectable_value(&mut owner, Some(p), name(Some(p)));
                        }
                    }
                });
            if owner != room.owner {
                out.push(Request::Assign(id, owner));
            }
            let others = self
                .offered
                .iter()
                .filter(|o| o.reference.id != reference.id);
            ComboBox::from_id_salt(("template", id))
                .selected_text("Trocar modelo")
                .width(130.0)
                .show_ui(ui, |ui| {
                    for other in others {
                        if ui.selectable_label(false, &other.name).clicked() {
                            out.push(Request::Compare(id, other.clone()));
                        }
                    }
                });
            let delete = Btn::icon_only(Icon::Trash, "Apagar ficha");
            if delete.show(ui, t).clicked() {
                self.deleting = Some(id);
            }
        });
        ui.add_space(space::XS);
    }

    fn ask_delete(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Request>) {
        let Some(id) = self.deleting.filter(|_| cx.gm) else {
            return;
        };
        let name = self.name(id).unwrap_or("ficha").to_owned();
        let heading = format!("Apagar “{name}”?");
        let detail = "A ficha sai da sala para sempre. Se for de um jogador, ele continua com a cópia que está no computador dele.";
        if let Some(yes) = confirm(ui.ctx(), t, &heading, detail, "Apagar ficha") {
            self.deleting = None;
            if yes {
                out.push(Request::Delete(id));
            }
        }
    }

    fn ask_move(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Request>) {
        let Some(moving) = self.moving.as_ref().filter(|_| cx.gm) else {
            return;
        };
        let name = self.name(moving.sheet).unwrap_or("ficha").to_owned();
        let room = self.all.get(&moving.sheet);
        let same = room.is_some_and(|s| s.sheet.template.id == moving.to.reference.id);
        let heading = if same {
            format!("Atualizar “{name}” para a versão nova do modelo?")
        } else {
            format!("Passar “{name}” para “{}”?", moving.to.name)
        };
        let action = if same { "Atualizar" } else { "Passar ficha" };
        let detail = if moving.lost.is_empty() {
            "Tudo que está preenchido continua.".to_owned()
        } else {
            let some = moving.lost.iter().take(12).cloned().collect::<Vec<_>>();
            let more = moving.lost.len() - some.len();
            let more = if more > 0 {
                format!(" e mais {more}")
            } else {
                String::new()
            };
            format!(
                "Estes valores não existem no modelo novo e somem: {}{more}.",
                some.join(", ")
            )
        };
        if let Some(yes) = confirm(ui.ctx(), t, &heading, &detail, action) {
            let moving = self.moving.take();
            if let Some(moving) = moving.filter(|_| yes) {
                out.push(Request::Move(moving.sheet, moving.to.reference.id));
            }
        }
    }

    /// Diferenças entre a ficha da sala e o que o jogador fez fora dela.
    fn review(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        room: &RoomSheet,
        template: &Template,
        cx: &Context,
        out: &mut Vec<Request>,
    ) {
        let sheet = &room.sheet;
        let Some(proposal) = self.proposals.iter().find(|p| p.sheet == sheet.id) else {
            return;
        };
        let choices = self
            .choices
            .entry(proposal.draft)
            .or_insert_with(|| vec![true; proposal.changes.len()]);
        choices.resize(proposal.changes.len(), true);
        let who = room
            .owner
            .map_or("O jogador", |o| player_name(cx.people, o));
        t.raised_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            message(
                ui,
                Icon::Alert,
                t.warn,
                bold(format!("{who} mudou esta ficha fora da sala")),
            );
            let text =
                "Marque o que vale. O que ficar de fora volta para o jogador como uma cópia dele.";
            ui.label(RichText::new(text).color(t.muted));
            ScrollArea::vertical()
                .id_salt("changes")
                .max_height(260.0)
                .show(ui, |ui| {
                    for (i, proposed) in proposal.changes.iter().enumerate() {
                        let (place, new) = describe(&proposed.change, sheet, template);
                        let now = sheet.current(template, &proposed.change);
                        let spec = match &proposed.change {
                            moonlight_core::sheet::Change::Field { field, .. } => {
                                template.field(field)
                            }
                            moonlight_core::sheet::Change::Cell { list, column, .. } => {
                                template.list(list).and_then(|l| l.column(column))
                            }
                            _ => None,
                        };
                        let text = match &now {
                            Some(now) => {
                                format!("{place}: de {} para {new}", show_value(spec, now))
                            }
                            None if new.is_empty() => place,
                            None => format!("{place} ({new})"),
                        };
                        ui.push_id(i, |ui| ui.checkbox(&mut choices[i], text));
                        if now != proposed.base {
                            let base = proposed.base.as_ref();
                            let base = base.map_or("outra coisa".into(), |b| show_value(spec, b));
                            let text =
                                format!("Também mudou na sala: era {base} quando o jogador saiu.");
                            ui.horizontal(|ui| {
                                ui.add_space(space::XL);
                                let text = RichText::new(text).small().color(t.warn);
                                message(ui, Icon::Alert, t.warn, text);
                            });
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                let count = choices.iter().filter(|c| **c).count();
                let label = if count == choices.len() {
                    "Aceitar tudo".to_owned()
                } else {
                    format!("Aceitar {count} de {}", choices.len())
                };
                let accept = Btn::new(Kind::Primary, &label).enabled(count > 0);
                if accept.show(ui, t).clicked() && count > 0 {
                    out.push(Request::Decide(sheet.id, proposal.draft, choices.clone()));
                }
                if Btn::new(Kind::Secondary, "Recusar tudo")
                    .show(ui, t)
                    .clicked()
                {
                    let none = vec![false; choices.len()];
                    out.push(Request::Decide(sheet.id, proposal.draft, none));
                }
            });
        });
        ui.add_space(space::S);
    }

    /// Vida, defesa e percepção de todos em um só lugar. As colunas vêm dos modelos.
    pub fn party(&mut self, ui: &mut Ui, t: &Tokens, cx: &mut Context) -> Vec<Request> {
        let mut out = Vec::new();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.label(title("Painel do mestre"));
            let mut columns: Vec<String> = Vec::new();
            for room in self.all.values() {
                if let Some(template) = self.templates.get(&room.sheet.template) {
                    for entry in &template.panel {
                        if !columns.contains(&entry.name) {
                            columns.push(entry.name.clone());
                        }
                    }
                }
            }
            if self.all.is_empty() {
                let text = "Quando a sala tiver fichas, a vida, a defesa e a percepção passiva de todos aparecem aqui.";
                ui.label(RichText::new(text).color(t.muted));
                return;
            }
            let mut rooms: Vec<_> = self.all.values().cloned().collect();
            rooms.sort_by_key(|r| (r.owner.is_none(), r.sheet.name.to_lowercase()));
            for (group, mine) in [("Jogadores", false), ("Fichas do mestre", true)] {
                let rows: Vec<_> = rooms.iter().filter(|r| r.owner.is_none() == mine).collect();
                if rows.is_empty() {
                    continue;
                }
                ui.add_space(space::S);
                ui.label(bold(group));
                for room in rows {
                    ui.push_id(room.sheet.id, |ui| {
                        self.party_row(ui, t, room, &columns, cx, &mut out);
                    });
                }
            }
        });
        out
    }

    fn party_row(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        room: &RoomSheet,
        columns: &[String],
        cx: &mut Context,
        out: &mut Vec<Request>,
    ) {
        let sheet = &room.sheet;
        let Some(template) = self.templates.get(&sheet.template).cloned() else {
            return;
        };
        t.raised_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let layout = Layout::left_to_right(Align::Min).with_main_wrap(true);
            ui.with_layout(layout, |ui| {
                ui.spacing_mut().item_spacing.x = space::L;
                ui.allocate_ui_with_layout(vec2(180.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(180.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().interact_size.y = 0.0;
                    let name = RichText::new(&sheet.name)
                        .text_style(crate::design::strong())
                        .color(t.accent_text);
                    if ui.link(name).on_hover_text("Abrir a ficha").clicked() {
                        out.push(Request::Open(sheet.id));
                    }
                    let owner = room
                        .owner
                        .map_or("Sem jogador", |o| player_name(cx.people, o));
                    ui.label(RichText::new(owner).small().color(t.muted));
                });
                for column in columns {
                    let entry = template.panel.iter().find(|e| e.name == *column);
                    ui.allocate_ui_with_layout(
                        vec2(132.0, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(132.0);
                            ui.spacing_mut().item_spacing.y = space::XS;
                            ui.label(RichText::new(column).small().color(t.muted));
                            let Some(entry) = entry else {
                                ui.label("—");
                                return;
                            };
                            let key = (sheet.id, entry.field.clone());
                            let view = self.panel.entry(key).or_default();
                            let rights = Rights {
                                edit: true,
                                roll: true,
                            };
                            let asks = ui
                                .push_id(column, |ui| {
                                    view.show_field(ui, t, sheet, &template, &entry.field, rights)
                                })
                                .inner;
                            if let Some(portion) = view.portion(sheet, &template, &entry.field) {
                                bar(ui, t, portion, 120.0);
                            }
                            act_on(asks, sheet.id, cx, out);
                        },
                    );
                }
                if self.has_proposal(sheet.id) {
                    let review = Btn::new(Kind::Secondary, "Ver mudanças").icon(Icon::Alert);
                    if review.show(ui, t).clicked() {
                        out.push(Request::Open(sheet.id));
                    }
                }
            });
        });
    }
}

fn act_on(asks: Vec<Ask>, sheet: SheetId, cx: &mut Context, out: &mut Vec<Request>) {
    for ask in asks {
        out.push(Request::Act(match ask {
            Ask::Change(change) => Action::EditSheet { sheet, change },
            Ask::Roll(roll) => Action::RollSheet {
                sheet,
                roll,
                mode: std::mem::take(cx.mode),
                secret: cx.secret,
            },
        }));
    }
}

/// Janela para criar uma ficha, na mesa ou em “Minhas fichas”.
pub struct NewSheet {
    name: String,
    template: Option<TemplateRef>,
    owner: Option<PlayerId>,
    fresh: bool,
}

pub struct Wanted {
    pub name: String,
    pub template: TemplateRef,
    pub owner: Option<PlayerId>,
}

impl NewSheet {
    pub fn new() -> Self {
        Self {
            name: String::new(),
            template: None,
            owner: None,
            fresh: true,
        }
    }

    /// `people` só para o mestre, que escolhe o dono. `Some(None)` quando desistiu.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        t: &Tokens,
        offered: &[TemplateInfo],
        people: Option<&[Person]>,
    ) -> Option<Option<Wanted>> {
        // O modelo que vem com o programa é o primeiro a ser oferecido.
        let template = self
            .template
            .clone()
            .filter(|t| offered.iter().any(|o| o.reference == *t))
            .or_else(|| {
                let own = offered
                    .iter()
                    .find(|o| o.reference.id.starts_with("quinta"));
                Some(own.or(offered.first())?.reference.clone())
            });
        let mut cancel = false;
        let (yes, close) = dialog(ctx, "new-sheet", "Nova ficha", |ui| {
            ui.label(bold("Nome do personagem"));
            let first = field(
                ui,
                &mut self.name,
                "Como a ficha vai se chamar",
                MAX_SHEET_NAME,
            );
            if std::mem::take(&mut self.fresh) {
                first.request_focus();
            }
            let enter = first.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.label(bold("Modelo"));
            let name = |r: &TemplateRef| {
                let found = offered.iter().find(|o| o.reference == *r);
                found.map_or("", |o| o.name.as_str())
            };
            let mut chosen = template.clone();
            ComboBox::from_id_salt(Id::unique("new-sheet-template"))
                .truncate()
                .width(ui.available_width())
                .selected_text(template.as_ref().map_or("Nenhum modelo", name))
                .show_ui(ui, |ui| {
                    for offer in offered {
                        ui.selectable_value(
                            &mut chosen,
                            Some(offer.reference.clone()),
                            &offer.name,
                        );
                    }
                });
            self.template = chosen;
            if let Some(people) = people {
                ui.label(bold("De quem é"));
                let of = |o: Option<PlayerId>| o.map_or("Do mestre", |o| player_name(people, o));
                ComboBox::from_id_salt(Id::unique("new-sheet-owner"))
                    .truncate()
                    .width(ui.available_width())
                    .selected_text(of(self.owner))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.owner, None, of(None));
                        for person in people.iter().filter(|p| !p.removed) {
                            if let PersonId::Player(id) = person.id {
                                ui.selectable_value(&mut self.owner, Some(id), &person.name);
                            }
                        }
                    });
            }
            dialog_buttons(ui, |ui| {
                let ready = !self.name.trim().is_empty() && template.is_some();
                let yes = Btn::new(Kind::Primary, "Criar ficha").enabled(ready);
                let yes = yes.show(ui, t).clicked();
                cancel = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
                (yes || enter) && ready
            })
        });
        if yes && let Some(template) = template {
            return Some(Some(Wanted {
                name: self.name.clone(),
                template,
                owner: self.owner,
            }));
        }
        (cancel || close).then_some(None)
    }
}
