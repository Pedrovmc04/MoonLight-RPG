use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
};

use chrono::{DateTime, Local, NaiveDate};
use eframe::egui::{
    self, Align, Align2, CentralPanel, Frame, Key, Label, Layout, Margin, Rect, RichText, Role,
    ScrollArea, Sense, TextEdit, TextStyle, Ui, UiBuilder, WidgetInfo, vec2,
};
use moonlight_core::{
    invite::Invite,
    model::{MAX_NAME_CHARS, MAX_ROOM_NAME_CHARS, clean_name},
    store::{Imported, RoomListing, StoreError, delete_room, import_room, list_rooms, twins},
};

use crate::{
    brand,
    design::{self, COLUMN, Tokens, radius, space},
    icons::Icon,
    native::{Ask, Picker},
    place::Files,
    scene,
    settings::Settings,
    widgets::{
        Btn, Kind, avatar, bold, confirm, dialog, dialog_buttons, empty_state, focus_ring, message,
        title,
    },
};

pub enum HomeAction {
    Models,
    Create(String),
    Open(PathBuf),
    Join {
        invite: Invite,
        text: String,
        name: String,
    },
    Settings,
    Library,
}

enum Dialog {
    Create {
        name: String,
        fresh: bool,
    },
    Join {
        invite: String,
        error: Option<String>,
        fresh: bool,
    },
    Delete {
        path: PathBuf,
        name: String,
    },
}

pub struct Home {
    rooms_dir: PathBuf,
    rooms: Result<Vec<RoomListing>, StoreError>,
    pub error: Option<String>,
    /// O erro é da pasta: a tela oferece escolher outra.
    folder_error: bool,
    /// Modelos de ficha que não puderam ser lidos.
    pub problems: Vec<String>,
    /// Boa notícia, como uma sala importada.
    done: Option<String>,
    dialog: Option<Dialog>,
    choosing: Option<Picker>,
    importing: Option<Receiver<Result<Imported, StoreError>>>,
}

/// Linha da lista: uma sala que a pessoa mestra ou em que joga.
struct Entry {
    name: String,
    last: i64,
    gm: bool,
    target: Target,
}

enum Target {
    Room(PathBuf),
    Joined(usize),
}

enum RowClick {
    Open,
    Remove,
}

impl Home {
    pub fn new(rooms_dir: PathBuf) -> Self {
        Self {
            rooms: list_rooms(&rooms_dir),
            rooms_dir,
            error: None,
            folder_error: false,
            problems: Vec::new(),
            done: None,
            dialog: None,
            choosing: None,
            importing: None,
        }
    }

    pub fn refresh(&mut self) {
        self.rooms = list_rooms(&self.rooms_dir);
    }

    /// As salas estão em outra pasta, ou chegaram outras.
    pub fn move_to(&mut self, rooms_dir: PathBuf) {
        self.rooms_dir = rooms_dir;
        self.refresh();
    }

    pub fn fail(&mut self, e: &StoreError) {
        self.folder_error = e.is_disk();
        self.error = Some(e.to_string());
    }

    pub fn rooms_dir(&self) -> &Path {
        &self.rooms_dir
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        settings: &mut Settings,
        files: &mut Files,
    ) -> Option<HomeAction> {
        let mut action = None;
        self.poll_import(ui.ctx());
        CentralPanel::no_frame()
            .frame(Frame::new().fill(t.bg))
            .show(ui, |ui| {
                let full = ui.max_rect();
                let wanted = (full.height() * 0.46).clamp(200.0, 420.0);
                let sky = Rect::from_min_size(full.min, vec2(full.width(), wanted));
                scene::paint(ui.painter(), sky, t);
                action = self.hero(ui, t, sky);
                let body = Rect::from_min_max(sky.left_bottom(), full.max);
                ui.scope_builder(UiBuilder::new().max_rect(column(body)), |ui| {
                    action = self.rooms(ui, t, settings, files).or(action.take());
                });
            });
        self.show_dialog(ui, t, settings).or(action)
    }

    fn poll_import(&mut self, ctx: &egui::Context) {
        if let Some(answer) = self.choosing.as_ref().and_then(Picker::answer) {
            self.choosing = None;
            if let Some(file) = answer {
                let (tx, rx) = channel();
                let (dir, ctx) = (self.rooms_dir.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(import_room(&dir, &file));
                    ctx.request_repaint();
                });
                self.importing = Some(rx);
            }
        }
        let Some(Ok(result)) = self.importing.as_ref().map(Receiver::try_recv) else {
            return;
        };
        self.importing = None;
        self.refresh();
        match result {
            Err(e) => self.fail(&e),
            Ok(room) if room.renewed => {
                self.done = Some(format!(
                    "Você já tinha esta sala, e ela não foi mexida. A do arquivo entrou como “{}”, com outro convite.",
                    room.name
                ));
            }
            Ok(room) => self.done = Some(format!("A sala “{}” foi importada.", room.name)),
        }
    }

    /// Título e as duas portas de entrada, sobre a noite.
    fn hero(&mut self, ui: &mut Ui, t: &Tokens, sky: Rect) -> Option<HomeAction> {
        let mut action = None;
        ui.scope_builder(UiBuilder::new().max_rect(column(sky)), |ui| {
            ui.add_space(space::L);
            ui.horizontal(|ui| {
                brand::symbol(ui, (sky.height() * 0.42).min(160.0));
                ui.vertical(|ui| self.hero_text(ui, t, sky.height()));
            });
        });
        let corner = sky.shrink(space::L);
        let layout = Layout::right_to_left(Align::Min);
        ui.scope_builder(UiBuilder::new().max_rect(corner).layout(layout), |ui| {
            let open = Btn::icon_only(Icon::Sliders, "Configurações").kind(Kind::Secondary);
            if open.show(ui, t).clicked() {
                action = Some(HomeAction::Settings);
            }
            let sheets = Btn::new(Kind::Secondary, "Minhas fichas").icon(Icon::Person);
            if sheets.show(ui, t).clicked() {
                action = Some(HomeAction::Library);
            }
            let models = Btn::icon_only(Icon::Table, "Modelos de ficha").kind(Kind::Secondary);
            if models.show(ui, t).clicked() {
                action = Some(HomeAction::Models);
            }
        });
        action
    }

    fn hero_text(&mut self, ui: &mut Ui, t: &Tokens, height: f32) {
        let ink = scene::title_ink(t);
        ui.add_space((height * 0.08).min(space::XXL));
        let name = RichText::new("MoonLight").text_style(design::display());
        ui.add(Label::new(name.color(ink)).truncate());
        ui.label(RichText::new("Sua mesa de RPG, onde cada um estiver.").color(ink));
        ui.add_space(space::S);
        ui.horizontal_wrapped(|ui| {
            let create = Btn::new(Kind::Primary, "Criar sala").icon(Icon::Plus);
            if create.show(ui, t).clicked() {
                self.dialog = Some(Dialog::Create {
                    name: String::new(),
                    fresh: true,
                });
            }
            let join = Btn::new(Kind::Secondary, "Entrar com convite").icon(Icon::Enter);
            if join.show(ui, t).clicked() {
                self.ask_join(String::new());
            }
        });
    }

    fn ask_join(&mut self, invite: String) {
        self.dialog = Some(Dialog::Join {
            invite,
            error: None,
            fresh: true,
        });
    }

    fn rooms(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        settings: &mut Settings,
        files: &mut Files,
    ) -> Option<HomeAction> {
        let mut action = None;
        if let Some(error) = &self.error {
            let close = t
                .raised_frame()
                .show(ui, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        let close = Btn::icon_only(Icon::Close, "Fechar aviso").show(ui, t);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            message(ui, Icon::Alert, t.error, error);
                            let other = Btn::new(Kind::Secondary, "Escolher outra pasta");
                            if self.folder_error && other.show(ui, t).clicked() {
                                action = Some(HomeAction::Settings);
                            }
                        });
                        close.clicked()
                    })
                    .inner
                })
                .inner;
            if close {
                self.error = None;
            }
        }
        files.home(ui, t);
        if let Some(done) = &self.done {
            message(ui, Icon::Check, t.success, done);
        }
        let mut entries: Vec<Entry> = Vec::new();
        let mut broken = self.problems.clone();
        broken.extend(files.problems.iter().cloned());
        match &self.rooms {
            Err(e) => broken.push(e.to_string()),
            Ok(rooms) => {
                for same in twins(rooms) {
                    let names: Vec<_> = same
                        .iter()
                        .map(|p| {
                            format!("“{}”", p.file_name().unwrap_or_default().to_string_lossy())
                        })
                        .collect();
                    broken.push(format!(
                        "Estes arquivos são cópias da mesma sala: {}. O OneDrive faz isso quando dois computadores mudam a sala ao mesmo tempo. Abra cada um, veja qual está completo e guarde o outro fora da pasta Mesas.",
                        names.join(", ")
                    ));
                }
                for room in rooms {
                    match &room.info {
                        Ok(info) => entries.push(Entry {
                            name: info.name.clone(),
                            last: info.last_opened,
                            gm: true,
                            target: Target::Room(room.path.clone()),
                        }),
                        Err(e) => {
                            let file = room.path.file_name().unwrap_or_default();
                            broken.push(format!("{}: {e}", file.to_string_lossy()));
                        }
                    }
                }
            }
        }
        entries.extend(settings.joined.iter().enumerate().map(|(i, j)| Entry {
            name: j.room.clone(),
            last: j.last,
            gm: false,
            target: Target::Joined(i),
        }));
        entries.sort_by_key(|e| std::cmp::Reverse(e.last));

        if entries.is_empty() && broken.is_empty() {
            ui.add_space(space::XL);
            empty_state(
                ui,
                t,
                Icon::Map,
                "Nenhuma sala ainda",
                "Crie uma para mestrar ou entre com o convite que o mestre enviou.",
            );
            ui.vertical_centered(|ui| self.import_button(ui, t));
            return None;
        }
        ui.horizontal(|ui| {
            ui.label(title("Suas salas"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.import_button(ui, t);
            });
        });
        let mut forget = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            for (i, entry) in entries.iter().enumerate() {
                match ui.push_id(i, |ui| room_row(ui, t, entry)).inner {
                    Some(RowClick::Open) => match &entry.target {
                        Target::Room(path) => action = Some(HomeAction::Open(path.clone())),
                        Target::Joined(i) => {
                            let text = settings.joined[*i].invite.clone();
                            match join_action(&text, &settings.player_name) {
                                Ok(join) => action = Some(join),
                                Err(_) => self.ask_join(text),
                            }
                        }
                    },
                    Some(RowClick::Remove) => match &entry.target {
                        Target::Room(path) => {
                            self.dialog = Some(Dialog::Delete {
                                path: path.clone(),
                                name: entry.name.clone(),
                            });
                        }
                        Target::Joined(i) => forget = Some(*i),
                    },
                    None => {}
                }
            }
            for text in broken {
                message(ui, Icon::Alert, t.warn, RichText::new(text).color(t.muted));
            }
            ui.add_space(space::L);
        });
        if let Some(i) = forget {
            settings.joined.remove(i);
        }
        action
    }

    fn import_button(&mut self, ui: &mut Ui, t: &Tokens) {
        let busy = self.choosing.is_some() || self.importing.is_some();
        let label = if self.importing.is_some() {
            "Importando…"
        } else {
            "Importar sala"
        };
        let import = Btn::new(Kind::Ghost, label).enabled(!busy).show(ui, t);
        if import.clicked() && !busy {
            self.done = None;
            self.choosing = Some(Picker::new(
                ui.ctx(),
                Ask::Import,
                "Importar sala",
                "Sala do MoonLight-RPG",
                "*.moonlight",
            ));
        }
    }

    fn show_dialog(&mut self, ui: &Ui, t: &Tokens, settings: &mut Settings) -> Option<HomeAction> {
        let mut action = None;
        let mut done = false;
        match self.dialog.as_mut()? {
            Dialog::Create { name, fresh } => {
                let (submit, close) = dialog(ui.ctx(), "create", "Nova sala", |ui| {
                    ui.label(
                        RichText::new(
                            "Ela fica salva neste computador, com a conversa e as rolagens.",
                        )
                        .color(t.muted),
                    );
                    let field = ui.add(
                        TextEdit::singleline(name)
                            .hint_text("Nome da sala")
                            .char_limit(MAX_ROOM_NAME_CHARS)
                            .align(Align2::LEFT_CENTER)
                            .min_size(vec2(0.0, ui.spacing().interact_size.y))
                            .desired_width(f32::INFINITY),
                    );
                    if std::mem::take(fresh) {
                        field.request_focus();
                    }
                    let ready = clean_name(name, MAX_ROOM_NAME_CHARS).is_some();
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let (yes, no) = pair(ui, t, ready, "Criar e abrir");
                    done = no;
                    (yes || enter) && ready
                });
                if submit {
                    action = Some(HomeAction::Create(name.clone()));
                }
                done |= close || submit;
            }
            Dialog::Join {
                invite,
                error,
                fresh,
            } => {
                let (submit, close) = dialog(ui.ctx(), "join", "Entrar em uma sala", |ui| {
                    let name = ui.label(bold("Seu nome na mesa"));
                    let first = ui
                        .add(
                            TextEdit::singleline(&mut settings.player_name)
                                .hint_text("Como os outros vão ver você")
                                .char_limit(MAX_NAME_CHARS)
                                .align(Align2::LEFT_CENTER)
                                .min_size(vec2(0.0, ui.spacing().interact_size.y))
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(name.id);
                    if std::mem::take(fresh) {
                        first.request_focus();
                    }
                    ui.add_space(space::S);
                    let label = ui.label(bold("Convite"));
                    ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                        let field = TextEdit::multiline(invite)
                            .hint_text("Cole aqui o texto que o mestre enviou")
                            .desired_rows(3)
                            .desired_width(f32::INFINITY);
                        if ui.add(field).labelled_by(label.id).changed() {
                            *error = None;
                        }
                    });
                    if let Some(error) = error {
                        message(ui, Icon::Alert, t.error, error.as_str());
                    }
                    let ready = clean_name(&settings.player_name, MAX_NAME_CHARS).is_some()
                        && !invite.trim().is_empty();
                    let (yes, no) = pair(ui, t, ready, "Entrar");
                    done = no;
                    yes
                });
                if submit {
                    match join_action(invite, &settings.player_name) {
                        Ok(join) => {
                            action = Some(join);
                            done = true;
                        }
                        Err(e) => *error = Some(e),
                    }
                }
                done |= close;
            }
            Dialog::Delete { path, name } => {
                let heading = format!("Apagar “{name}”?");
                let detail = "A conversa, os textos, as fichas e a lista de jogadores somem para sempre. O convite deixa de funcionar. As imagens e os PDFs da pasta Documentos ficam no computador.";
                if let Some(yes) = confirm(ui.ctx(), t, &heading, detail, "Apagar sala") {
                    if yes {
                        if let Err(e) = delete_room(path) {
                            self.folder_error = false;
                            self.error = Some(e.to_string());
                        }
                        self.rooms = list_rooms(&self.rooms_dir);
                    }
                    done = true;
                }
            }
        }
        if done {
            self.dialog = None;
        }
        action
    }
}

fn pair(ui: &mut Ui, t: &Tokens, ready: bool, yes: &str) -> (bool, bool) {
    dialog_buttons(ui, |ui| {
        let yes = Btn::new(Kind::Primary, yes).enabled(ready).show(ui, t);
        let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t);
        (yes.clicked(), no.clicked())
    })
}

fn join_action(text: &str, name: &str) -> Result<HomeAction, String> {
    let name = clean_name(name, MAX_NAME_CHARS).ok_or("Escreva seu nome na mesa.")?;
    let invite = Invite::decode(text).map_err(|e| e.to_string())?;
    Ok(HomeAction::Join {
        invite,
        text: text.trim().to_owned(),
        name,
    })
}

/// Coluna central, com margens laterais.
fn column(area: Rect) -> Rect {
    let width = (area.width() - 2.0 * space::XL).min(COLUMN);
    Rect::from_center_size(area.center(), vec2(width, area.height()))
}

/// Linha inteira clicável; o botão de remover fica à direita.
fn room_row(ui: &mut Ui, t: &Tokens, entry: &Entry) -> Option<RowClick> {
    let line = ui.text_style_height(&TextStyle::Body);
    let height = 2.0 * line + 2.0 * t.gap + space::S;
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let label = format!("Abrir {}", entry.name);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let warm =
        ui.ctx()
            .animate_bool_with_time(response.id, response.hovered(), ui.style().animation_time);
    let fill = if response.is_pointer_button_down_on() {
        t.press
    } else {
        t.raised.lerp_to_gamma(t.hover, warm)
    };
    ui.painter().rect_filled(rect, radius::M, fill);
    focus_ring(ui, t, rect, &response);
    let mut removed = false;
    let inner = rect.shrink2(vec2(space::M, 0.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (icon, tip) = if entry.gm {
                (Icon::Trash, format!("Apagar {}", entry.name))
            } else {
                (Icon::Close, format!("Esquecer {}", entry.name))
            };
            removed = Btn::icon_only(icon, &tip).show(ui, t).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                avatar(ui, t, &entry.name, entry.gm, line * 1.9);
                ui.add_space(space::XS);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space((height - 2.0 * line) / 2.0);
                    ui.add(Label::new(bold(&entry.name)).truncate().selectable(false));
                    let role = if entry.gm {
                        "Você mestra"
                    } else {
                        "Você joga"
                    };
                    let detail = match when(entry.last) {
                        Some(when) => format!("{role}, {when}"),
                        None => role.to_owned(),
                    };
                    let detail = RichText::new(detail).color(t.muted);
                    ui.add(Label::new(detail).truncate().selectable(false));
                });
            });
        });
    });
    if removed {
        Some(RowClick::Remove)
    } else {
        response.clicked().then_some(RowClick::Open)
    }
}

fn when(at: i64) -> Option<String> {
    let at = DateTime::from_timestamp_millis(at)
        .filter(|_| at > 0)?
        .with_timezone(&Local);
    Some(day_name(at.date_naive(), Local::now().date_naive()))
}

/// “hoje”, “ontem” ou a data.
pub fn day_name(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "hoje".into(),
        1 => "ontem".into(),
        _ => day.format("%d/%m/%Y").to_string(),
    }
}

/// Página simples com botão de voltar, usada pelas configurações fora da mesa.
pub fn page(ui: &mut Ui, t: &Tokens, content: impl FnOnce(&mut Ui)) -> bool {
    page_in(ui, t, column, content)
}

/// Sem saída: algo precisa terminar antes.
pub fn blank(ui: &mut Ui, t: &Tokens, content: impl FnOnce(&mut Ui)) {
    let frame = Frame::new()
        .fill(t.bg)
        .inner_margin(Margin::symmetric(0, space::L as i8));
    CentralPanel::no_frame().frame(frame).show(ui, |ui| {
        let area = column(ui.max_rect());
        ui.scope_builder(UiBuilder::new().max_rect(area), content);
    });
}

/// Para telas com duas colunas.
pub fn wide_page(ui: &mut Ui, t: &Tokens, content: impl FnOnce(&mut Ui)) -> bool {
    page_in(ui, t, |area| area.shrink2(vec2(space::XL, 0.0)), content)
}

fn page_in(
    ui: &mut Ui,
    t: &Tokens,
    column: impl Fn(Rect) -> Rect,
    content: impl FnOnce(&mut Ui),
) -> bool {
    CentralPanel::no_frame()
        .frame(
            Frame::new()
                .fill(t.bg)
                .inner_margin(Margin::symmetric(0, space::L as i8)),
        )
        .show(ui, |ui| {
            let area = column(ui.max_rect());
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                let back = Btn::new(Kind::Ghost, "Voltar").icon(Icon::Back).show(ui, t);
                ui.add_space(space::S);
                content(ui);
                back.clicked()
            })
            .inner
        })
        .inner
}
