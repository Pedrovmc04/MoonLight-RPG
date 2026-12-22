//! Painel da esquerda: pessoas na mesa, documentos em pastas, fichas e busca.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{
    Align, Label, Layout, Popup, Rect, RichText, Role, ScrollArea, Sense, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use moonlight_core::{
    docs::{self, Doc, DocId, MAX_TITLE},
    library::Library,
    model::{Person, PersonId},
    sheet::SheetId,
};

use crate::{
    design::{Tokens, radius, space},
    dock::{Dock, Tab},
    documents::{Documents, access_icon, access_name},
    icons::{self, Icon},
    sheets::Sheets,
    widgets::{Btn, Kind, avatar, bold, field, focus_ring},
};

pub enum Click {
    Open(Tab),
    Whisper(PersonId),
    NewDoc {
        folder: String,
    },
    NewSheet,
    /// Posição em “Minhas fichas”.
    Bring(usize),
}

#[derive(Default)]
pub struct Files {
    search: String,
    closed: BTreeSet<String>,
    /// Resultado da última busca; refeito só quando algo muda.
    found: Vec<(DocId, Option<String>)>,
    found_for: Option<(String, u64)>,
}

pub struct Context<'a> {
    pub gm: bool,
    pub you: PersonId,
    pub people: &'a [Person],
    pub docs: &'a Documents,
    pub sheets: &'a Sheets,
    pub dock: &'a Dock,
    pub library: &'a Library,
    pub connected: bool,
}

impl Files {
    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context) -> Option<Click> {
        let mut click = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.label(bold("Na mesa"));
            let mut people: Vec<_> = cx.people.iter().filter(|p| !p.removed).collect();
            people.sort_by_key(|p| !p.online);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
                for person in people {
                    ui.push_id(person.id, |ui| {
                        if person_row(ui, t, person, person.id == cx.you) {
                            click = Some(Click::Whisper(person.id));
                        }
                    });
                }
            });
            ui.add_space(space::L);
            field(ui, &mut self.search, "Buscar", MAX_TITLE)
                .on_hover_text("Procura no título e no texto dos documentos, e nas fichas");
            ui.add_space(space::XS);
            let searching = !self.search.trim().is_empty();
            if cx.gm || !cx.docs.all.is_empty() {
                self.documents(ui, t, cx, searching, &mut click);
                ui.add_space(space::L);
            }
            self.sheets(ui, t, cx, searching, &mut click);
        });
        click
    }

    fn documents(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        cx: &Context,
        searching: bool,
        click: &mut Option<Click>,
    ) {
        heading(ui, "Documentos", |ui| {
            if cx.gm
                && Btn::icon_only(Icon::Plus, "Novo documento")
                    .show(ui, t)
                    .clicked()
            {
                *click = Some(Click::NewDoc {
                    folder: String::new(),
                });
            }
        });
        ui.spacing_mut().item_spacing.y = 2.0;
        if searching {
            let key = (self.search.clone(), cx.docs.revision);
            if self.found_for.as_ref() != Some(&key) {
                let all = cx.docs.all.values();
                self.found = all
                    .filter_map(|d| Some((d.id, docs::search(&d.title, &d.body, &self.search)?)))
                    .collect();
                self.found_for = Some(key);
            }
            if self.found.is_empty() {
                ui.label(RichText::new("Nenhum documento encontrado.").color(t.muted));
            }
            for (id, snippet) in &self.found {
                if let Some(doc) = cx.docs.all.get(id) {
                    doc_row(ui, t, cx, doc, 0, click);
                    if let Some(snippet) = snippet {
                        let text = RichText::new(snippet).small().color(t.muted);
                        ui.add(Label::new(text).truncate());
                    }
                }
            }
            return;
        }
        if cx.docs.all.is_empty() {
            let text = "Anotações, lugares, personagens: escreva aqui e mostre quando quiser.";
            ui.label(RichText::new(text).color(t.muted));
            return;
        }
        let mut folders: BTreeMap<&str, Vec<&Doc>> = BTreeMap::new();
        for doc in cx.docs.all.values() {
            folders.entry(&doc.folder).or_default().push(doc);
        }
        for (folder, mut inside) in folders {
            inside.sort_by_cached_key(|d| docs::fold(&d.title));
            let mut open = true;
            if !folder.is_empty() {
                open = !self.closed.contains(folder);
                let name = folder.replace('/', " / ");
                let row = Row {
                    icon: if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    name: &name,
                    note: "",
                    label: &format!("Pasta {name}"),
                    active: false,
                    indent: 0,
                    alert: false,
                };
                let shown = ui.push_id(("folder", folder), |ui| row.show(ui, t)).inner;
                if shown {
                    if open {
                        self.closed.insert(folder.to_owned());
                    } else {
                        self.closed.remove(folder);
                    }
                }
            }
            if open {
                for doc in inside {
                    doc_row(ui, t, cx, doc, usize::from(!folder.is_empty()), click);
                }
            }
        }
    }

    fn sheets(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        cx: &Context,
        searching: bool,
        click: &mut Option<Click>,
    ) {
        ui.scope(|ui| {
            heading(ui, "Fichas", |ui| {
                let new = Btn::icon_only(Icon::Plus, "Nova ficha").enabled(cx.connected);
                let new = new.show(ui, t);
                if cx.gm {
                    if new.clicked() {
                        *click = Some(Click::NewSheet);
                    }
                    let panel = Btn::icon_only(Icon::Shield, "Painel do mestre");
                    if panel.show(ui, t).clicked() {
                        *click = Some(Click::Open(Tab::Party));
                    }
                } else if cx.connected {
                    Popup::menu(&new).show(|ui| {
                        ui.set_min_width(220.0);
                        if Btn::new(Kind::Ghost, "Ficha em branco")
                            .show(ui, t)
                            .clicked()
                        {
                            *click = Some(Click::NewSheet);
                        }
                        if !cx.library.sheets.is_empty() {
                            ui.separator();
                            ui.label(RichText::new("Trazer uma cópia de").color(t.muted));
                        }
                        ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            for (i, local) in cx.library.sheets.iter().enumerate() {
                                // As desta sala já estão aqui.
                                if cx.sheets.all.contains_key(&local.id()) {
                                    continue;
                                }
                                let name = local.shown().name;
                                let bring = ui.push_id(i, |ui| {
                                    Btn::new(Kind::Ghost, &name).show(ui, t).clicked()
                                });
                                if bring.inner {
                                    *click = Some(Click::Bring(i));
                                }
                            }
                        });
                    });
                }
            });
            ui.spacing_mut().item_spacing.y = 2.0;
            let query = docs::fold(self.search.trim());
            let mut rows: Vec<(SheetId, &str, String)> = Vec::new();
            for room in cx.sheets.all.values() {
                let name = room.sheet.name.as_str();
                if searching && !docs::fold(name).contains(&query) {
                    continue;
                }
                let note = match room.owner {
                    _ if !cx.gm => String::new(),
                    None => "do mestre".into(),
                    Some(owner) => cx
                        .people
                        .iter()
                        .find(|p| p.id == PersonId::Player(owner))
                        .map_or(String::new(), |p| p.name.clone()),
                };
                rows.push((room.sheet.id, name, note));
            }
            rows.sort_by_cached_key(|(_, name, _)| docs::fold(name));
            if rows.is_empty() {
                let text = if searching {
                    "Nenhuma ficha encontrada."
                } else if cx.gm {
                    "As fichas dos jogadores e as suas aparecem aqui."
                } else {
                    "Crie sua ficha ou traga uma de “Minhas fichas”."
                };
                ui.label(RichText::new(text).color(t.muted));
            }
            for (id, name, note) in rows {
                let waiting = cx.sheets.has_proposal(id);
                let row = Row {
                    icon: Icon::Person,
                    name,
                    note: &note,
                    label: &format!("Abrir ficha {name}"),
                    active: cx.dock.shows(Tab::Sheet(id)),
                    indent: 0,
                    alert: waiting,
                };
                if ui.push_id(id, |ui| row.show(ui, t)).inner {
                    *click = Some(Click::Open(Tab::Sheet(id)));
                }
            }
        });
    }
}

fn heading(ui: &mut Ui, name: &str, actions: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        actions(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(Label::new(bold(name)).truncate());
        });
    });
}

fn doc_row(
    ui: &mut Ui,
    t: &Tokens,
    cx: &Context,
    doc: &Doc,
    indent: usize,
    click: &mut Option<Click>,
) {
    let label = if cx.gm {
        format!("Abrir {}. Quem lê: {}", doc.title, access_name(&doc.access))
    } else {
        format!("Abrir {}", doc.title)
    };
    let row = Row {
        icon: if cx.gm {
            access_icon(&doc.access)
        } else {
            Icon::Document
        },
        name: &doc.title,
        note: "",
        label: &label,
        active: cx.dock.shows(Tab::Doc(doc.id)),
        indent,
        alert: false,
    };
    if ui.push_id(doc.id, |ui| row.show(ui, t)).inner {
        *click = Some(Click::Open(Tab::Doc(doc.id)));
    }
}

struct Row<'a> {
    icon: Icon,
    name: &'a str,
    note: &'a str,
    label: &'a str,
    active: bool,
    indent: usize,
    alert: bool,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, t: &Tokens) -> bool {
        let height = ui.spacing().interact_size.y - space::XS;
        let size = vec2(ui.available_width(), height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.active, self.label));
        if !ui.is_rect_visible(rect) {
            return false;
        }
        if self.active || response.hovered() {
            let fill = if self.active { t.tint } else { t.hover };
            ui.painter().rect_filled(rect, radius::M, fill);
        }
        focus_ring(ui, t, rect, &response);
        let side = (height * 0.56).round();
        let left = rect.left() + space::S + self.indent as f32 * space::L;
        let center = pos2(left + side / 2.0, rect.center().y);
        let mark = Rect::from_center_size(center, vec2(side, side));
        let ink = if self.active { t.accent_text } else { t.muted };
        icons::paint(ui.painter(), mark, self.icon, ink);
        let mut right = rect.right() - space::S;
        if self.alert {
            let center = pos2(right - side / 2.0, rect.center().y);
            let area = Rect::from_center_size(center, vec2(side, side));
            icons::paint(ui.painter(), area, Icon::Alert, t.warn);
            right = area.left() - space::XS;
        }
        let text = Rect::from_min_max(
            pos2(mark.right() + space::S, rect.top()),
            pos2(right, rect.bottom()),
        );
        let layout = Layout::left_to_right(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(text).layout(layout), |ui| {
            ui.add(
                Label::new(RichText::new(self.name).color(t.text))
                    .truncate()
                    .selectable(false),
            );
            if !self.note.is_empty() {
                let note = RichText::new(self.note).small().color(t.muted);
                ui.add(Label::new(note).truncate().selectable(false));
            }
        });
        let label = if self.alert {
            format!("{}. Há mudanças para você aceitar ou recusar.", self.label)
        } else {
            self.label.to_owned()
        };
        response.on_hover_text(label).clicked()
    }
}

/// Devolve `true` ao clicar em alguém para sussurrar.
fn person_row(ui: &mut Ui, t: &Tokens, person: &Person, you: bool) -> bool {
    let height = ui.spacing().interact_size.y;
    let can = person.online && !you;
    let sense = if can { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let label = if can {
        format!("Sussurrar para {}", person.name)
    } else {
        person.name.clone()
    };
    response.widget_info(|| {
        let role = if can { Role::Button } else { Role::Label };
        WidgetInfo::labeled(role, true, &label)
    });
    if can && response.hovered() {
        ui.painter().rect_filled(rect, radius::M, t.hover);
    }
    focus_ring(ui, t, rect, &response);
    let layout = Layout::left_to_right(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), |ui| {
        let gm = person.id == PersonId::Gm;
        avatar(ui, t, &person.name, gm, height - space::S);
        let (suffix, color) = match (you, person.online) {
            (true, _) => (" (você)", t.text),
            (_, true) => ("", t.text),
            _ => (" (ausente)", t.muted),
        };
        let name = RichText::new(format!("{}{suffix}", person.name)).color(color);
        ui.add(Label::new(name).truncate().selectable(false));
    });
    if can {
        response.on_hover_text(label).clicked()
    } else {
        false
    }
}
