//! Aba de documento: ler, escrever, escolher quem vê e mostrar à mesa.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, FontSelection, Id, Label, Popup, PopupCloseBehavior, RichText, ScrollArea, Stroke,
    TextEdit, TextStyle, Ui, text::CCursor, text_edit::TextEditState, vec2,
};
use moonlight_core::{
    docs::{self, Access, Doc, DocId, ImageId, MAX_BODY, MAX_FOLDER, MAX_IMAGE_BYTES, MAX_TITLE},
    folders::documents as local,
    model::{Person, PersonId},
    net::HostSession,
    table::hidden_links,
};

use crate::{
    design::{COLUMN, Tokens, line, space},
    icons::Icon,
    images::Images,
    markdown::Page,
    native::{Ask, Picker},
    widgets::{
        Btn, Kind, bold, confirm, dialog, dialog_buttons, empty_state, field, message, segmented,
        title,
    },
};

/// Espera antes de gravar, para não escrever no disco nem enviar a cada tecla.
const SAVE_DELAY: Duration = Duration::from_millis(800);

#[derive(Default)]
struct View {
    page: Page,
    editing: bool,
    /// Texto na caixa de edição; pode estar à frente do documento.
    text: String,
    changed: Option<Instant>,
    error: Option<String>,
    fresh: bool,
}

enum Asking {
    Rename { title: String, folder: String },
    Delete,
    Show,
}

#[derive(Default)]
pub struct Documents {
    pub all: BTreeMap<DocId, Doc>,
    /// Muda a cada documento recebido, para a busca saber quando refazer.
    pub revision: u64,
    views: HashMap<DocId, View>,
    pub images: Images,
    asking: Option<(DocId, Asking)>,
    asking_error: Option<String>,
    picker: Option<(DocId, Picker)>,
    link_search: String,
}

/// O que a aba pede à mesa.
#[derive(Default)]
pub struct Outcome {
    pub open: Option<DocId>,
    pub notice: Option<String>,
    /// O documento foi mostrado a todos.
    pub shown: bool,
}

pub struct Context<'a> {
    /// Só existe no computador do mestre.
    pub host: Option<&'a HostSession>,
    pub people: &'a [Person],
}

pub fn access_name(access: &Access) -> String {
    match access {
        Access::GmOnly => "Só o mestre".into(),
        Access::Everyone => "Todos os jogadores".into(),
        Access::Players(chosen) if chosen.len() == 1 => "1 jogador".into(),
        Access::Players(chosen) => format!("{} jogadores", chosen.len()),
    }
}

pub fn access_icon(access: &Access) -> Icon {
    match access {
        Access::GmOnly => Icon::Secret,
        Access::Everyone => Icon::Eye,
        Access::Players(_) => Icon::People,
    }
}

impl Documents {
    pub fn received(&mut self, doc: Doc) {
        if let Some(view) = self.views.get_mut(&doc.id)
            && view.changed.is_none()
        {
            view.text.clone_from(&doc.body);
        }
        self.all.insert(doc.id, doc);
        self.forget_images();
    }

    pub fn gone(&mut self, id: DocId) {
        self.all.remove(&id);
        self.views.remove(&id);
        if self.asking.as_ref().is_some_and(|(asked, _)| *asked == id) {
            self.asking = None;
        }
        self.forget_images();
    }

    /// Só fica o que ainda existe para esta pessoa.
    pub fn keep_only(&mut self, present: &[DocId]) {
        self.all.retain(|id, _| present.contains(id));
        self.views.retain(|id, _| present.contains(id));
        self.images.retry();
        self.forget_images();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn forget_images(&mut self) {
        self.revision += 1;
        let mut cited: BTreeSet<ImageId> = BTreeSet::new();
        for doc in self.all.values() {
            cited.extend(docs::images(&doc.body));
        }
        for view in self.views.values() {
            cited.extend(docs::images(&view.text));
        }
        self.images.keep(&cited);
    }

    pub fn title(&self, id: DocId) -> Option<&str> {
        self.all.get(&id).map(|d| d.title.as_str())
    }

    pub fn edit(&mut self, id: DocId) {
        let body = self.all.get(&id).map(|d| d.body.clone());
        let view = self.views.entry(id).or_default();
        if view.changed.is_none() {
            view.text = body.unwrap_or_default();
        }
        view.editing = true;
        view.fresh = true;
    }

    /// Grava o que está esperando. Sem `all`, só o que já passou da hora.
    pub fn flush(&mut self, host: &HostSession, all: bool) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        for (id, view) in &mut self.views {
            let Some(at) = view.changed else { continue };
            let left = SAVE_DELAY.saturating_sub(at.elapsed());
            if !all && !left.is_zero() {
                next = Some(next.map_or(left, |n| n.min(left)));
                continue;
            }
            match host.table(|t| t.save_body(*id, &view.text)) {
                Ok(()) => {
                    view.changed = None;
                    view.error = None;
                }
                Err(e) => {
                    // Continua na caixa e tenta de novo daqui a pouco.
                    view.changed = Some(Instant::now());
                    next = Some(next.map_or(SAVE_DELAY, |n| n.min(SAVE_DELAY)));
                    view.error = Some(format!("O texto ainda não foi salvo. {e}"));
                }
            }
        }
        next
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, id: DocId, cx: &Context) -> Outcome {
        let mut out = Outcome::default();
        let Some(doc) = self.all.get(&id).cloned() else {
            ui.add_space(space::XXL);
            empty_state(
                ui,
                t,
                Icon::Document,
                "Abrindo o documento",
                "Ele aparece quando a sala responder.",
            );
            return out;
        };
        self.answer_picker(ui, id, cx, &mut out);
        let width = COLUMN.min(ui.available_width());
        let side = ((ui.available_width() - width) / 2.0).max(0.0);
        let editing = cx.host.is_some() && self.views.entry(id).or_default().editing;
        if editing {
            self.header(ui, t, &doc, cx, &mut out);
            self.editor(ui, t, &doc, cx);
        } else {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = space::S;
                        ui.set_max_width(width);
                        self.header(ui, t, &doc, cx, &mut out);
                        self.reader(ui, t, &doc, cx, &mut out);
                        ui.add_space(space::XXL);
                    });
                });
            });
        }
        if let Some(host) = cx.host {
            self.ask(ui, t, &doc, host, &mut out);
        }
        out
    }

    fn header(&mut self, ui: &mut Ui, t: &Tokens, doc: &Doc, cx: &Context, out: &mut Outcome) {
        if !doc.folder.is_empty() {
            let folder = doc.folder.replace('/', " / ");
            ui.label(RichText::new(folder).small().color(t.muted));
        }
        ui.add(Label::new(title(&doc.title)).wrap());
        let Some(host) = cx.host else {
            ui.add_space(space::S);
            return;
        };
        ui.horizontal_wrapped(|ui| {
            let view = self.views.entry(doc.id).or_default();
            let mut editing = view.editing;
            let options = [(false, "Ler", "Ler"), (true, "Editar", "Editar")];
            segmented(ui, t, &mut editing, &options);
            if editing != view.editing {
                if editing {
                    self.edit(doc.id);
                } else {
                    view.editing = false;
                    self.flush(host, true);
                }
            }
            self.access_menu(ui, t, doc, host, cx.people, out);
            let show = Btn::new(Kind::Secondary, "Mostrar a todos").icon(Icon::Send);
            if show.show(ui, t).clicked() {
                if doc.access == Access::Everyone {
                    self.show_everyone(host, doc.id, out);
                } else {
                    self.asking = Some((doc.id, Asking::Show));
                }
            }
            let rename = Btn::icon_only(Icon::Pencil, "Título e pasta");
            if rename.show(ui, t).clicked() {
                self.asking_error = None;
                self.asking = Some((
                    doc.id,
                    Asking::Rename {
                        title: doc.title.clone(),
                        folder: doc.folder.clone(),
                    },
                ));
            }
            let delete = Btn::icon_only(Icon::Trash, "Apagar documento");
            if delete.show(ui, t).clicked() {
                self.asking = Some((doc.id, Asking::Delete));
            }
        });
        let hidden = hidden_links(&self.all, doc.id, &doc.access);
        if !hidden.is_empty() {
            let text = format!(
                "Quem lê aqui não pode abrir: {}. O título fica escondido no texto dos jogadores.",
                hidden.join(", ")
            );
            message(ui, Icon::Alert, t.warn, RichText::new(text).color(t.muted));
        }
        ui.add_space(space::S);
    }

    fn show_everyone(&mut self, host: &HostSession, id: DocId, out: &mut Outcome) {
        self.flush(host, true);
        match host.table(|t| t.show_doc(id)) {
            Ok(()) => out.shown = true,
            Err(e) => out.notice = Some(e.to_string()),
        }
    }

    fn access_menu(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        doc: &Doc,
        host: &HostSession,
        people: &[Person],
        out: &mut Outcome,
    ) {
        let name = access_name(&doc.access);
        let button = Btn::new(Kind::Secondary, &name)
            .icon(access_icon(&doc.access))
            .show(ui, t)
            .on_hover_text("Quem pode ler");
        let mut chosen = None;
        Popup::menu(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(240.0);
                // Menus tiram o contorno; sem ele, as opções vazias quase somem.
                let idle = &mut ui.visuals_mut().widgets.inactive;
                idle.bg_stroke = Stroke::new(line::THIN, t.muted);
                ui.label(bold("Quem pode ler"));
                let picked = match &doc.access {
                    Access::Players(p) => p.clone(),
                    _ => BTreeSet::new(),
                };
                if ui
                    .radio(doc.access == Access::GmOnly, "Só o mestre")
                    .clicked()
                {
                    chosen = Some(Access::GmOnly);
                }
                if ui
                    .radio(doc.access == Access::Everyone, "Todos os jogadores")
                    .clicked()
                {
                    chosen = Some(Access::Everyone);
                }
                ui.separator();
                let players: Vec<_> = people
                    .iter()
                    .filter(|p| !p.removed)
                    .filter_map(|p| match p.id {
                        PersonId::Player(id) => Some((id, &p.name)),
                        PersonId::Gm => None,
                    })
                    .collect();
                let text = if players.is_empty() {
                    "Quem entrar na sala aparece aqui, para você escolher."
                } else {
                    "Ou só para:"
                };
                ui.label(RichText::new(text).color(t.muted));
                for (id, name) in players {
                    let mut on = picked.contains(&id);
                    if ui.checkbox(&mut on, name).changed() {
                        let mut next = picked.clone();
                        if on {
                            next.insert(id);
                        } else {
                            next.remove(&id);
                        }
                        chosen = Some(if next.is_empty() {
                            Access::GmOnly
                        } else {
                            Access::Players(next)
                        });
                    }
                }
            });
        if let Some(access) = chosen.filter(|a| *a != doc.access) {
            self.flush(host, true);
            if let Err(e) = host.table(|t| t.set_access(doc.id, access)) {
                out.notice = Some(e.to_string());
            }
        }
    }

    fn reader(&mut self, ui: &mut Ui, t: &Tokens, doc: &Doc, cx: &Context, out: &mut Outcome) {
        if doc.body.trim().is_empty() {
            let text = if cx.host.is_some() {
                "Este documento está vazio. Clique em Editar para escrever."
            } else {
                "O mestre ainda não escreveu nada aqui."
            };
            ui.label(RichText::new(text).color(t.muted));
            return;
        }
        let all = &self.all;
        let find = |title: &str| all.values().find(|d| docs::same_title(&d.title, title));
        let known = |title: &str| find(title).is_some();
        let view = self.views.entry(doc.id).or_default();
        let gm = cx.host.is_some();
        let clicked = view
            .page
            .show(ui, t, &doc.body, &mut self.images, &known, gm);
        let Some(title) = clicked else { return };
        if let Some(target) = find(&title) {
            out.open = Some(target.id);
        } else if let Some(host) = cx.host {
            match host.table(|t| t.new_doc(&title, &doc.folder)) {
                Ok(id) => {
                    self.edit(id);
                    out.open = Some(id);
                }
                Err(e) => out.notice = Some(e.to_string()),
            }
        }
    }

    fn editor(&mut self, ui: &mut Ui, t: &Tokens, doc: &Doc, cx: &Context) {
        let id = Id::unique(("doc-text", doc.id));
        ui.horizontal_wrapped(|ui| {
            self.toolbar(ui, t, doc.id, id);
            let view = &self.views[&doc.id];
            let (text, color) = match (&view.error, view.changed) {
                (Some(_), _) => return,
                (None, Some(_)) => ("Salvando…", t.muted),
                (None, None) if doc.access != Access::GmOnly => {
                    ("Salvo. Os jogadores veem o que você escreve.", t.warn)
                }
                _ => ("Salvo", t.muted),
            };
            ui.label(RichText::new(text).small().color(color));
        });
        // Arrastar um arquivo de imagem para a janela também insere.
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let (Some(path), Some(host)) = (dropped, cx.host)
            && ui.rect_contains_pointer(ui.max_rect())
        {
            self.insert_image(ui, doc.id, host, &path);
        }
        let view = self.views.entry(doc.id).or_default();
        if let Some(error) = &view.error {
            message(ui, Icon::Alert, t.error, error);
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let height = ui.available_height();
            let edit = TextEdit::multiline(&mut view.text)
                .id(id)
                .font(FontSelection::Style(TextStyle::Body))
                .hint_text("Escreva aqui. Use # para títulos, **negrito** e [[Título]] para ligar documentos.")
                .char_limit(MAX_BODY)
                .lock_focus(true)
                .desired_width(f32::INFINITY)
                .min_size(vec2(0.0, height));
            let shown = ui.add(edit);
            if std::mem::take(&mut view.fresh) {
                shown.request_focus();
            }
            if shown.changed() {
                view.changed = Some(Instant::now());
                view.error = None;
            }
        });
    }

    fn toolbar(&mut self, ui: &mut Ui, t: &Tokens, id: DocId, edit: Id) {
        let ctx = ui.ctx().clone();
        for (name, tip, mark) in [
            ("N", "Negrito", ("**", "**")),
            ("I", "Itálico", ("*", "*")),
            ("T", "Título", ("\n## ", "\n")),
            ("•", "Lista", ("\n- ", "")),
        ] {
            let button = Btn::new(Kind::Ghost, name).show(ui, t).on_hover_text(tip);
            if button.clicked() {
                self.insert(&ctx, id, edit, mark.0, mark.1);
            }
        }
        let link = Btn::icon_only(Icon::Link, "Ligar a outro documento").show(ui, t);
        let mut chosen = None;
        Popup::menu(&link)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(260.0);
                field(ui, &mut self.link_search, "Buscar documento", MAX_TITLE);
                ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    let query = docs::fold(&self.link_search);
                    for doc in self.all.values().filter(|d| d.id != id) {
                        if docs::fold(&doc.title).contains(query.trim())
                            && Btn::new(Kind::Ghost, &doc.title).show(ui, t).clicked()
                        {
                            chosen = Some(doc.title.clone());
                            ui.close();
                        }
                    }
                });
            });
        if let Some(title) = chosen {
            self.link_search.clear();
            self.insert(&ctx, id, edit, &format!("[[{title}]]"), "");
        }
        let image = Btn::icon_only(Icon::Image, "Inserir imagem PNG ou JPEG")
            .enabled(self.picker.is_none());
        if image.show(ui, t).clicked() && self.picker.is_none() {
            let picker = Picker::new(
                &ctx,
                Ask::Open,
                "Escolher imagem",
                "Imagens",
                "*.png;*.jpg;*.jpeg",
            );
            self.picker = Some((id, picker));
        }
    }

    /// Envolve a seleção, ou insere no cursor.
    fn insert(&mut self, ctx: &egui::Context, id: DocId, edit: Id, before: &str, after: &str) {
        let view = self.views.entry(id).or_default();
        let total = view.text.chars().count();
        let mut state = TextEditState::load(ctx, edit).unwrap_or_default();
        let (start, end) = state.cursor.char_range().map_or((total, total), |r| {
            let r = r.as_sorted_char_range();
            (r.start.0.min(total), r.end.0.min(total))
        });
        let byte = |at: usize| {
            let mut all = view.text.char_indices();
            all.nth(at).map_or(view.text.len(), |(b, _)| b)
        };
        let (from, to) = (byte(start), byte(end));
        // No começo de uma linha não precisa quebrar de novo.
        let line_start = from == 0 || view.text[..from].ends_with('\n');
        let before = if line_start {
            before.strip_prefix('\n').unwrap_or(before)
        } else {
            before
        };
        let middle = view.text[from..to].to_owned();
        view.text
            .replace_range(from..to, &format!("{before}{middle}{after}"));
        let at = start + before.chars().count() + middle.chars().count();
        let cursor = egui::text::CCursorRange::one(CCursor::new(at));
        state.cursor.set_char_range(Some(cursor));
        state.store(ctx, edit);
        ctx.memory_mut(|m| m.request_focus(edit));
        view.changed = Some(Instant::now());
        view.error = None;
    }

    fn answer_picker(&mut self, ui: &Ui, id: DocId, cx: &Context, out: &mut Outcome) {
        let Some((_, picker)) = self.picker.as_ref().filter(|(d, _)| *d == id) else {
            return;
        };
        let Some(answer) = picker.answer() else {
            return;
        };
        self.picker = None;
        if let (Some(path), Some(host)) = (answer, cx.host) {
            if self.views.get(&id).is_some_and(|v| v.editing) {
                self.insert_image(ui, id, host, &path);
            } else {
                out.notice = Some("Clique em Editar antes de inserir a imagem.".into());
            }
        }
    }

    fn insert_image(&mut self, ui: &Ui, id: DocId, host: &HostSession, path: &Path) {
        let read = || -> Result<ImageId, String> {
            let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
            if size > MAX_IMAGE_BYTES as u64 {
                return Err(docs::DocError::ImageTooBig.to_string());
            }
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            host.table(|t| t.add_image(&bytes))
                .map_err(|e| e.to_string())
        };
        match read() {
            Ok(image) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                let name: String = name.chars().filter(|c| !"[]()\n".contains(*c)).collect();
                let edit = Id::unique(("doc-text", id));
                // Em parágrafo próprio, para não entrar na lista ou citação de cima.
                let text = format!("\n\n![{name}]({})\n", image.address());
                self.insert(ui.ctx(), id, edit, &text, "");
            }
            Err(e) => {
                self.views.entry(id).or_default().error =
                    Some(format!("A imagem não entrou no documento. {e}"));
            }
        }
    }

    fn ask(&mut self, ui: &Ui, t: &Tokens, doc: &Doc, host: &HostSession, out: &mut Outcome) {
        let Some((_, asking)) = self.asking.as_mut().filter(|(id, _)| *id == doc.id) else {
            return;
        };
        let ctx = ui.ctx();
        let mut done = false;
        match asking {
            Asking::Show => {
                let heading = format!("Mostrar “{}” a todos?", doc.title);
                let detail = "O documento passa a ser de todos os jogadores, os de agora e os que entrarem depois. Você pode mudar isso quando quiser.";
                let (yes, close) = dialog(ctx, "show-doc", &heading, |ui| {
                    ui.label(detail);
                    dialog_buttons(ui, |ui| {
                        let yes = Btn::new(Kind::Primary, "Mostrar a todos").show(ui, t);
                        let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t);
                        done = no.clicked();
                        yes.clicked()
                    })
                });
                done |= yes || close;
                if yes {
                    self.show_everyone(host, doc.id, out);
                }
            }
            Asking::Delete => {
                let heading = format!("Apagar “{}”?", doc.title);
                let detail = "O texto some para sempre, também para os jogadores que podiam ler.";
                if let Some(yes) = confirm(ctx, t, &heading, detail, "Apagar documento") {
                    done = true;
                    if yes && let Err(e) = host.table(|t| t.delete_doc(doc.id)) {
                        out.notice = Some(e.to_string());
                    }
                }
            }
            Asking::Rename { title, folder } => {
                let mut wanted = None;
                let error = &self.asking_error;
                let (yes, close) = dialog(ctx, "rename-doc", "Título e pasta", |ui| {
                    ui.label(bold("Título"));
                    field(ui, title, "Título do documento", MAX_TITLE);
                    ui.label(bold("Pasta"));
                    field(ui, folder, "Vazio, ou como Vilões/Norte", MAX_FOLDER);
                    let detail = "Os links para este documento acompanham o título novo.";
                    ui.label(RichText::new(detail).color(t.muted));
                    if let Some(error) = error {
                        message(ui, Icon::Alert, t.error, error);
                    }
                    dialog_buttons(ui, |ui| {
                        let ready = docs::clean_title(title).is_some();
                        let yes = Btn::new(Kind::Primary, "Salvar").enabled(ready).show(ui, t);
                        let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t);
                        done = no.clicked();
                        yes.clicked() && ready
                    })
                });
                if yes {
                    wanted = Some((title.clone(), folder.clone()));
                }
                done |= close;
                if let Some((title, folder)) = wanted {
                    self.flush(host, true);
                    match host.table(|t| t.rename_doc(doc.id, &title, &folder)) {
                        Ok(()) => done = true,
                        Err(e) => self.asking_error = Some(e.to_string()),
                    }
                }
            }
        }
        if done {
            self.asking = None;
        }
    }
}

/// Janela de criação. Arquivos avulsos nunca se tornam documentos compartilháveis.
#[derive(Default)]
pub struct NewDoc {
    title: String,
    folder: String,
    error: Option<String>,
    focused: bool,
    folder_only: bool,
    upload: bool,
    picker: Option<Picker>,
    selected: Vec<PathBuf>,
    copying: Option<Receiver<(usize, Option<String>)>>,
}

pub enum Created {
    Cancel,
    Text(DocId),
    Folder,
    Imported(usize, Option<String>),
}

impl NewDoc {
    #[cfg(test)]
    pub fn choose_for_test(&mut self, paths: Vec<PathBuf>) {
        self.selected = paths;
    }

    pub fn folder() -> Self {
        Self {
            folder_only: true,
            ..Self::default()
        }
    }

    pub fn destination(&self) -> &str {
        &self.folder
    }

    pub fn show(
        &mut self,
        ui: &Ui,
        t: &Tokens,
        host: &HostSession,
        root: &Path,
        folders: &BTreeSet<&str>,
    ) -> Option<Created> {
        if let Some(rx) = &self.copying {
            match rx.try_recv() {
                Ok((count, error)) => return Some(Created::Imported(count, error)),
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("A cópia foi interrompida.".into())
                }
                Err(TryRecvError::Empty) => {
                    dialog(ui.ctx(), "new-doc", "Importando arquivos", |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Copiando e conferindo os arquivos da mesa…");
                        });
                    });
                    return None;
                }
            }
            self.copying = None;
        }
        if let Some(paths) = self.picker.as_ref().and_then(Picker::answers) {
            self.picker = None;
            if !paths.is_empty() {
                self.selected = paths;
                self.error = None;
            }
        }
        let mut cancel = false;
        let heading = if self.folder_only {
            "Nova pasta"
        } else {
            "Novo documento"
        };
        let (yes, close) = dialog(ui.ctx(), "new-doc", heading, |ui| {
            if !self.folder_only {
                let old = self.upload;
                segmented(
                    ui,
                    t,
                    &mut self.upload,
                    &[
                        (false, "Documento de texto", "Texto"),
                        (true, "Imagem ou PDF", "Imagem ou PDF"),
                    ],
                );
                if self.upload != old {
                    self.error = None;
                    self.focused = false;
                }
            }
            let mut enter = false;
            if self.upload {
                ui.label(RichText::new("Os arquivos ficam na pasta desta mesa. Os originais são preservados e os jogadores não recebem cópias.").color(t.muted));
                let label = if self.selected.is_empty() {
                    "Escolher arquivos"
                } else {
                    "Trocar arquivos"
                };
                if Btn::new(Kind::Secondary, label)
                    .icon(Icon::Image)
                    .enabled(self.picker.is_none())
                    .show(ui, t)
                    .clicked()
                {
                    self.picker = Some(Picker::new(
                        ui.ctx(),
                        Ask::Many,
                        "Escolher imagens e PDFs",
                        "Imagens e PDFs",
                        "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.tif;*.tiff;*.avif;*.pdf",
                    ));
                }
                if !self.selected.is_empty() {
                    ScrollArea::vertical().max_height(78.).show(ui, |ui| {
                        for path in &self.selected {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            ui.add(Label::new(name.as_ref()).truncate())
                                .on_hover_text(path.display().to_string());
                        }
                    });
                }
            } else {
                let (label, hint, limit) = if self.folder_only {
                    ("Nome da pasta", "Lugares ou Lugares/Vila", MAX_FOLDER)
                } else {
                    ui.label(
                        RichText::new("Só você vê o texto até compartilhá-lo.").color(t.muted),
                    );
                    ("Título", "A taverna, Zé Bigode…", MAX_TITLE)
                };
                ui.label(bold(label));
                let first = field(ui, &mut self.title, hint, limit);
                if !self.focused {
                    first.request_focus();
                    self.focused = true;
                }
                enter = first.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            if !self.folder_only {
                ui.label(bold("Pasta"));
                folder_field(ui, t, &mut self.folder, folders, self.upload);
            }
            if let Some(error) = &self.error {
                message(ui, Icon::Alert, t.error, error);
            }
            dialog_buttons(ui, |ui| {
                let (label, ready) = if self.upload {
                    (
                        "Importar",
                        !self.selected.is_empty() && self.picker.is_none(),
                    )
                } else if self.folder_only {
                    ("Criar pasta", !self.title.trim().is_empty())
                } else {
                    ("Criar", docs::clean_title(&self.title).is_some())
                };
                let yes = Btn::new(Kind::Primary, label).enabled(ready).show(ui, t);
                cancel = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
                (yes.clicked() || enter) && ready
            })
        });
        if cancel || close {
            return Some(Created::Cancel);
        }
        if !yes {
            return None;
        }
        if self.folder_only {
            let folder = docs::clean_folder(&self.title).unwrap_or_default();
            if folders
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&folder))
            {
                self.error = Some("Já existe uma pasta com esse nome.".into());
            } else {
                match local::create_folder(root, &folder) {
                    Ok(()) => {
                        self.folder = folder;
                        return Some(Created::Folder);
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        } else if self.upload {
            let Ok(folder) = docs::clean_folder(&self.folder) else {
                self.error = Some("O nome da pasta é longo demais.".into());
                return None;
            };
            if !local::valid_folder(&folder) {
                self.error = Some("Use um nome válido de pasta do Windows.".into());
                return None;
            }
            self.folder = folder;
            let paths = std::mem::take(&mut self.selected);
            let (folder, root, ctx) = (self.folder.clone(), root.to_owned(), ui.ctx().clone());
            let (tx, rx) = channel();
            self.copying = Some(rx);
            std::thread::spawn(move || {
                let mut count = 0;
                let mut failed = Vec::new();
                for path in paths {
                    match local::import(&root, &folder, &path) {
                        Ok(_) => count += 1,
                        Err(e) => failed.push((path, e)),
                    }
                }
                let error = failed.first().map(|(path, error)| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    format!(
                        "Arquivos importados: {count}. Falhas: {}. {name} — {error}",
                        failed.len()
                    )
                });
                let _ = tx.send((count, error));
                ctx.request_repaint();
            });
        } else {
            match host.table(|t| t.new_doc(&self.title, &self.folder)) {
                Ok(id) => return Some(Created::Text(id)),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        None
    }
}

fn folder_field(
    ui: &mut Ui,
    t: &Tokens,
    folder: &mut String,
    folders: &BTreeSet<&str>,
    local_only: bool,
) {
    ui.horizontal(|ui| {
        let side = ui.spacing().interact_size.y;
        let width = ui.available_width() - side - ui.spacing().item_spacing.x;
        ui.allocate_ui(vec2(width, side), |ui| {
            field(ui, folder, "Documentos", MAX_FOLDER);
        });
        let choose = Btn::icon_only(Icon::ChevronDown, "Escolher pasta").show(ui, t);
        Popup::menu(&choose)
            .align(egui::RectAlign::BOTTOM_END)
            .show(|ui| {
                ui.set_width(width);
                ScrollArea::vertical().max_height(200.).show(ui, |ui| {
                    for path in std::iter::once("").chain(folders.iter().copied()) {
                        if local_only && !local::valid_folder(path) {
                            continue;
                        }
                        let label = if path.is_empty() {
                            "Documentos".into()
                        } else {
                            path.replace('/', " / ")
                        };
                        if ui.selectable_label(folder == path, label).clicked() {
                            *folder = path.to_owned();
                            ui.close();
                        }
                    }
                });
            });
    });
}
