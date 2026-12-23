//! Painel da esquerda: pessoas na mesa, documentos em pastas, fichas e busca.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use eframe::egui::{
    self, Align, DragAndDrop, Label, Layout, Popup, Rect, Response, RichText, Role, ScrollArea,
    Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use moonlight_core::{
    docs::{self, Doc, DocId, MAX_TITLE},
    folders::{self, documents as local},
    library::Library,
    model::{Person, PersonId, PlayerId},
    sheet::SheetId,
};

use crate::{
    board::{Board, Dragged},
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
    NewDoc,
    NewFolder,
    EditFolder(String),
    Delete(DocumentTarget),
    Share(DocumentTarget, Sharing),
    Move {
        item: std::sync::Arc<Moving>,
        to: String,
    },
    OpenLocal {
        folder: String,
        name: String,
    },
    NewSheet,
    /// Posição em “Minhas fichas”.
    Bring(usize),
}

#[derive(Clone)]
pub enum DocumentTarget {
    Text(DocId),
    Folder(String),
    Local { folder: String, name: String },
}

impl DocumentTarget {
    pub fn includes(&self, doc: &Doc) -> bool {
        match self {
            Self::Text(id) => *id == doc.id,
            Self::Folder(folder) => docs::in_folder(&doc.folder, folder),
            Self::Local { .. } => false,
        }
    }
}

pub enum Sharing {
    Everyone,
    Nobody,
    Player(PlayerId, bool),
}

/// Carga própria da lateral. Nunca pode ser recebida como ficha ou token no mapa.
pub struct Moving {
    pub from: String,
    pub name: String,
    /// Apenas os textos têm um identificador no banco da sala.
    pub text: Option<DocId>,
}

enum Source<'a> {
    Text(&'a Doc),
    File(&'a str),
}

#[derive(Default)]
pub struct Files {
    pub root: Option<PathBuf>,
    pub styles: docs::FolderStyles,
    pub viewers: crate::viewer::Viewers,
    local: local::Listing,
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
    pub fn refresh(&mut self) -> Result<(), String> {
        if let Some(root) = &self.root {
            self.local = local::list(root).map_err(|e| folders::explain(&e))?;
        }
        Ok(())
    }

    pub fn reveal(&mut self, folder: &str) {
        self.search.clear();
        self.closed.remove(folder);
    }

    /// Nas salas antigas, a pasta só existe no campo do texto. Mantenha o
    /// destino disponível para arrastar de volta depois que sair o último.
    pub fn keep_folder(&mut self, folder: &str) -> Result<(), String> {
        if let Some(root) = &self.root
            && !folder.is_empty()
            && local::valid_folder(folder)
            && !self.local.contains_key(folder)
        {
            local::create_folder(root, folder)?;
            self.refresh()?;
        }
        Ok(())
    }

    pub fn folders<'a>(&'a self, docs: &'a Documents) -> BTreeSet<&'a str> {
        self.local
            .keys()
            .map(String::as_str)
            .chain(docs.all.values().map(|d| d.folder.as_str()))
            .filter(|f| !f.is_empty())
            .collect()
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        cx: &Context,
        board: &mut Board,
    ) -> Option<Click> {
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
                .on_hover_text("Busca nos documentos, nomes de arquivos e fichas");
            ui.add_space(space::XS);
            let searching = !self.search.trim().is_empty();
            if cx.gm || !cx.docs.all.is_empty() {
                self.documents(ui, t, cx, searching, &mut click);
                ui.add_space(space::L);
            }
            self.sheets(ui, t, cx, searching, &mut click, board);
            if cx.gm
                && let Some(item) = DragAndDrop::payload::<Moving>(ui.ctx())
            {
                drag_preview(ui, t, &item);
            }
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
        let dragging = cx.gm && DragAndDrop::has_payload_of_type::<Moving>(ui.ctx());
        let root = heading(ui, "Documentos", |ui| {
            if dragging {
                ui.label(RichText::new("Raiz").small().color(t.accent_text));
                return;
            }
            if cx.gm {
                if Btn::icon_only(Icon::Plus, "Novo documento, imagem ou PDF")
                    .show(ui, t)
                    .clicked()
                {
                    *click = Some(Click::NewDoc);
                }
                if Btn::icon_only(Icon::FolderPlus, "Nova pasta")
                    .show(ui, t)
                    .clicked()
                {
                    *click = Some(Click::NewFolder);
                }
            }
        });
        if dragging {
            drop_target(ui, t, root, "", click);
        }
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
            for (id, snippet) in &self.found {
                if let Some(doc) = cx.docs.all.get(id) {
                    doc_row(ui, t, cx, doc, 0, click);
                    if let Some(snippet) = snippet {
                        let text = RichText::new(snippet).small().color(t.muted);
                        ui.add(Label::new(text).truncate());
                    }
                }
            }
            let query = docs::fold(self.search.trim());
            let mut any = !self.found.is_empty();
            for (folder, names) in &self.local {
                for name in names {
                    if docs::fold(name).contains(&query) || docs::fold(folder).contains(&query) {
                        local_row(
                            ui,
                            t,
                            folder,
                            name,
                            0,
                            self.viewers.active(cx.dock, folder, name),
                            click,
                        );
                        any = true;
                    }
                }
            }
            if !any {
                ui.label(RichText::new("Nenhum documento encontrado.").color(t.muted));
            }
            if dragging {
                ui.separator();
                for folder in self.folders(cx.docs) {
                    let target =
                        folder_row(ui, t, cx, folder, false, self.styles.get(folder), click);
                    drop_target(ui, t, target.response.rect, folder, click);
                }
            }
            return;
        }
        if cx.docs.all.is_empty() && self.local.is_empty() {
            let text = "Use + para criar um texto ou importar imagens e PDFs.";
            ui.label(RichText::new(text).color(t.muted));
            return;
        }
        let mut folders: BTreeMap<&str, Vec<&Doc>> = BTreeMap::new();
        for folder in self.local.keys() {
            folders.entry(folder).or_default();
        }
        for doc in cx.docs.all.values() {
            folders.entry(&doc.folder).or_default().push(doc);
        }
        for (folder, mut inside) in folders {
            inside.sort_by_cached_key(|d| docs::fold(&d.title));
            let open = !self.closed.contains(folder);
            let mut target = None;
            if !folder.is_empty() {
                let row = folder_row(ui, t, cx, folder, open, self.styles.get(folder), click);
                target = Some(row.response.rect);
                if row.inner && !dragging {
                    if open {
                        self.closed.insert(folder.to_owned());
                    } else {
                        self.closed.remove(folder);
                    }
                }
            }
            if open {
                let indent = usize::from(!folder.is_empty());
                let files = self
                    .local
                    .get(folder)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if inside.is_empty() && files.is_empty() {
                    let empty = ui.horizontal(|ui| {
                        ui.add_space(space::L);
                        ui.label(RichText::new("Pasta vazia").small().color(t.muted));
                    });
                    if let Some(rect) = &mut target {
                        *rect = rect.union(empty.response.rect);
                    }
                }
                for doc in inside {
                    doc_row(ui, t, cx, doc, indent, click);
                }
                for name in files {
                    local_row(
                        ui,
                        t,
                        folder,
                        name,
                        indent,
                        self.viewers.active(cx.dock, folder, name),
                        click,
                    );
                }
            }
            if dragging && let Some(rect) = target {
                drop_target(ui, t, rect, folder, click);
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
        board: &mut Board,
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
                    source: None,
                };
                if ui
                    .push_id(id, |ui| row.show(ui, t, cx.gm.then_some((id, &mut *board))))
                    .inner
                    .clicked()
                {
                    *click = Some(Click::Open(Tab::Sheet(id)));
                }
            }
        });
    }
}

fn heading(ui: &mut Ui, name: &str, actions: impl FnOnce(&mut Ui)) -> Rect {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        actions(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(Label::new(bold(name)).truncate());
        });
    })
    .response
    .rect
}

fn folder_row(
    ui: &mut Ui,
    t: &Tokens,
    cx: &Context,
    folder: &str,
    open: bool,
    style: Option<&docs::FolderStyle>,
    click: &mut Option<Click>,
) -> egui::InnerResponse<bool> {
    let name = folder.replace('/', " / ");
    ui.push_id(("folder", folder), |ui| {
        let height = ui.spacing().interact_size.y - space::XS;
        let (rect, row) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        row.widget_info(|| WidgetInfo::selected(Role::Button, true, open, format!("Pasta {name}")));
        let side = height * 0.62;
        let arrow = Rect::from_center_size(
            pos2(rect.left() + height * 0.5, rect.center().y),
            vec2(side, side),
        );
        let icon = Rect::from_center_size(
            arrow.center() + vec2(height * 0.85, 0.),
            vec2(height, height),
        );
        let edit = cx.gm.then(|| {
            let response = ui
                .interact(icon, row.id.with("icon"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Personalizar pasta {name}"))
            });
            response
        });
        let edit_hovered = edit.as_ref().is_some_and(Response::hovered);
        if row.hovered() || edit_hovered {
            ui.painter().rect_filled(rect, radius::M, t.hover);
        }
        if edit_hovered {
            ui.painter().rect_filled(icon, radius::M, t.tint);
        }
        focus_ring(ui, t, rect, &row);
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        icons::paint(ui.painter(), arrow, chevron, t.muted);
        crate::folder_icons::paint(
            ui,
            t,
            Rect::from_center_size(icon.center(), vec2(side, side)),
            style,
        );
        let text = Rect::from_min_max(
            pos2(icon.right() + space::XS, rect.top()),
            rect.right_bottom(),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(text)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.add(
                    Label::new(RichText::new(&name).color(t.text))
                        .truncate()
                        .selectable(false),
                );
            },
        );
        if let Some(edit) = edit {
            focus_ring(ui, t, icon, &edit);
            if edit.clicked() {
                *click = Some(Click::EditFolder(folder.to_owned()));
            }
            for response in [&row, &edit] {
                response.context_menu(|ui| {
                    if menu_item(ui, "Personalizar pasta") {
                        *click = Some(Click::EditFolder(folder.to_owned()));
                    }
                    let target = DocumentTarget::Folder(folder.to_owned());
                    sharing_menu(ui, cx, &target, click);
                    if menu_item(ui, "Excluir pasta…") {
                        *click = Some(Click::Delete(target));
                    }
                });
            }
            edit.on_hover_text("Personalizar ícone e cor");
        }
        row.on_hover_text(name).clicked()
    })
}

fn drop_target(ui: &Ui, t: &Tokens, rect: Rect, folder: &str, click: &mut Option<Click>) {
    if !ui.rect_contains_pointer(rect) {
        return;
    }
    let Some(item) = DragAndDrop::payload::<Moving>(ui.ctx()) else {
        return;
    };
    if item.from == folder {
        return;
    }
    ui.painter()
        .rect_filled(rect, radius::M, t.accent_text.gamma_multiply(0.12));
    ui.painter().rect_stroke(
        rect,
        radius::M,
        (1.5, t.accent_text),
        egui::StrokeKind::Inside,
    );
    if ui.input(|i| i.pointer.primary_released()) {
        DragAndDrop::clear_payload(ui.ctx());
        *click = Some(Click::Move {
            item,
            to: folder.into(),
        });
    }
}

fn drag_preview(ui: &Ui, t: &Tokens, item: &Moving) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    // Mantém os destinos distantes alcançáveis sem soltar o mouse.
    let clip = ui.clip_rect();
    if clip.contains(pos) {
        let edge = ui.spacing().interact_size.y;
        let speed =
            ((clip.top() + edge - pos.y).max(0.0) - (pos.y - clip.bottom() + edge).max(0.0)) * 12.;
        if speed != 0. {
            ui.scroll_with_delta(vec2(0., speed * ui.input(|i| i.stable_dt.min(0.05))));
            ui.ctx().request_repaint();
        }
    }
    let bounds = ui.ctx().content_rect();
    let at = pos + vec2(16., 14.);
    egui::Area::new(egui::Id::unique("moving-document"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(at)
        .constrain_to(bounds)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .fill(t.raised)
                .show(ui, |ui| {
                    ui.set_max_width(220.);
                    ui.add(Label::new(RichText::new(&item.name).color(t.text)).truncate());
                });
        });
}

fn local_row(
    ui: &mut Ui,
    t: &Tokens,
    folder: &str,
    name: &str,
    indent: usize,
    active: bool,
    click: &mut Option<Click>,
) {
    let pdf = Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let path = if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    };
    let row = Row {
        icon: if pdf { Icon::Pdf } else { Icon::Image },
        name,
        note: "",
        label: &format!("Abrir {path} em uma aba · Só no seu computador"),
        source: Some(Source::File(folder)),
        active,
        indent,
        alert: false,
    };
    let response = ui
        .push_id(("local", &path), |ui| row.show(ui, t, None))
        .inner;
    if response.clicked() {
        *click = Some(Click::OpenLocal {
            folder: folder.into(),
            name: name.into(),
        });
    }
    response.context_menu(|ui| {
        if menu_item(ui, "Excluir arquivo…") {
            *click = Some(Click::Delete(DocumentTarget::Local {
                folder: folder.into(),
                name: name.into(),
            }));
        }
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
        source: cx.gm.then_some(Source::Text(doc)),
        indent,
        alert: false,
    };
    let response = ui.push_id(doc.id, |ui| row.show(ui, t, None)).inner;
    if response.clicked() {
        *click = Some(Click::Open(Tab::Doc(doc.id)));
    }
    if cx.gm {
        response.context_menu(|ui| {
            let target = DocumentTarget::Text(doc.id);
            sharing_menu(ui, cx, &target, click);
            if menu_item(ui, "Excluir documento…") {
                *click = Some(Click::Delete(target));
            }
        });
    }
}

fn menu_item(ui: &mut Ui, label: &str) -> bool {
    let clicked = ui.button(label).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

fn sharing_menu(ui: &mut Ui, cx: &Context, target: &DocumentTarget, click: &mut Option<Click>) {
    let docs: Vec<_> = cx
        .docs
        .all
        .values()
        .filter(|doc| target.includes(doc))
        .collect();
    if docs.is_empty() {
        return;
    }
    for (grant, label, all) in [
        (true, "Compartilhar com", Sharing::Everyone),
        (false, "Retirar acesso de", Sharing::Nobody),
    ] {
        ui.menu_button(label, |ui| {
            if menu_item(ui, "Todos os jogadores") {
                *click = Some(Click::Share(target.clone(), all));
            }
            for person in cx.people.iter().filter(|p| !p.removed) {
                let PersonId::Player(id) = person.id else {
                    continue;
                };
                if docs.iter().any(|doc| doc.access.allows(id) != grant)
                    && menu_item(ui, &person.name)
                {
                    *click = Some(Click::Share(target.clone(), Sharing::Player(id, grant)));
                }
            }
        });
    }
    ui.separator();
}

struct Row<'a> {
    source: Option<Source<'a>>,
    icon: Icon,
    name: &'a str,
    note: &'a str,
    label: &'a str,
    active: bool,
    indent: usize,
    alert: bool,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, t: &Tokens, sheet: Option<(SheetId, &mut Board)>) -> Response {
        let height = ui.spacing().interact_size.y - space::XS;
        let size = vec2(ui.available_width(), height);
        let sense = if sheet.is_some() || self.source.is_some() {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        if let Some(source) = &self.source {
            if response.drag_started() {
                let (from, text) = match source {
                    Source::Text(doc) => (doc.folder.as_str(), Some(doc.id)),
                    Source::File(folder) => (*folder, None),
                };
                response.dnd_set_drag_payload(Moving {
                    from: from.into(),
                    name: self.name.into(),
                    text,
                });
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        if let Some((id, _)) = &sheet {
            Dragged::source(&response, || Dragged::Sheet(*id));
        }
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.active, self.label));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        if self.active || response.hovered() {
            let fill = if self.active { t.tint } else { t.hover };
            ui.painter().rect_filled(rect, radius::M, fill);
        }
        focus_ring(ui, t, rect, &response);
        let draggable = sheet.is_some();
        let side = (height * if draggable { 0.84 } else { 0.56 }).round();
        let left = rect.left() + space::S + self.indent as f32 * height;
        let center = pos2(left + side / 2.0, rect.center().y);
        let mark = Rect::from_center_size(center, vec2(side, side));
        let ink = match self.icon {
            Icon::Pdf => t.warn,
            Icon::Image => t.accent_text,
            _ if self.active => t.accent_text,
            _ => t.muted,
        };
        if let Some((id, board)) = sheet
            && let Some(style) = board.list.library.sheets.get(&id)
        {
            crate::tokens::portrait(
                ui.painter(),
                t,
                &mut board.images,
                mark,
                self.name,
                style.look,
            );
        } else {
            icons::paint(ui.painter(), mark, self.icon, ink);
        }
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
        let label = if self.source.is_some() {
            format!(
                "{}\nArraste para uma pasta ou para o título Documentos.",
                self.label
            )
        } else if self.alert {
            format!("{}. Há mudanças para você aceitar ou recusar.", self.label)
        } else {
            self.label.to_owned()
        };
        let label = if draggable {
            format!("{label}. Arraste para o mapa.")
        } else {
            label
        };
        response.on_hover_text(label)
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
