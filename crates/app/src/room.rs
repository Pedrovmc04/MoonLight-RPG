//! A mesa: barra em cima, ferramentas nas laterais e abas no centro.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Area, CentralPanel, ComboBox, CornerRadius, CursorIcon, Frame, Id, Label,
    Layout, Margin, Order, Panel, Popup, Rect, RichText, Role, ScrollArea, Sense, Stroke,
    StrokeKind, TextStyle, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use moonlight_core::{
    docs::{self, Access},
    folders::{Folders, documents as local, safe_name},
    library::Library,
    model::{Action, Body, Person, PersonId, PlayerId},
    net::{HostSession, NetMode, PlayerSession},
    sheet::SheetId,
    store::{Decision, EXPORT_EXTENSION},
    table::{Event, GmError, Status},
};

use crate::{
    board::{self, Ask as BoardAsk, Board},
    chat::{Chat, ChatAction, Viewer},
    combat::Extras,
    design::{COLUMN, DIALOG, Tokens, line, radius, space},
    desk::DeskView,
    dice_overlay::DiceOverlay,
    dock::{Dock, Node, Pane, Side, Tab},
    documents::{self, Created, Documents, NewDoc},
    files::{self, Click, DocumentTarget, Files, Sharing},
    folder_icons,
    icons::{self, Icon},
    models::Models,
    native::{Ask, Picker},
    place::section_in_room,
    settings::Settings,
    settings_view,
    sheets::{self, Moving, NewSheet, Request, Sheets},
    sound_view::SoundView,
    widgets::{
        Btn, Kind, avatar, bold, confirm, empty_state, focus_ring, inline_icon, message, title,
    },
};

/// Não é uma função porque só empresta alguns campos da sala, e os outros seguem livres.
macro_rules! board_context {
    ($room:expr) => {
        board::Context {
            combat_visible: $room.left_open && $room.left_tab == Tab::Combat,
            host: match &$room.session {
                Session::Host(host) => Some(host),
                Session::Player { .. } => None,
            },
            people: &$room.people,
            sheets: &$room.sheets,
            connected: $room.is_gm() || $room.status == Status::Connected,
        }
    };
}

const NOTICE_TIME: Duration = Duration::from_secs(10);
/// Abaixo desta largura, o painel esquerdo se recolhe sozinho.
const NARROW: f32 = 960.0;
const TAB_WIDTH: f32 = 200.0;
const TAB_LEAST: f32 = 96.0;
/// Menor divisão do centro que ainda dá para usar.
const PANE_LEAST: Vec2 = vec2(230.0, 170.0);
const DIVIDER: f32 = 6.0;

enum Session {
    Host(HostSession),
    Player {
        session: PlayerSession,
        /// Quem mestra esta sala, para achar as fichas dela em “Minhas fichas”.
        host: [u8; 32],
    },
}

struct Notice {
    at: Instant,
    text: String,
    /// Deu certo, em vez de precisar de atenção.
    good: bool,
    /// Aba que o aviso oferece abrir.
    open: Option<Tab>,
}

/// Onde a aba arrastada vai cair.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drop {
    Strip(u32, usize),
    Split(u32, Side),
}

pub struct Room {
    session: Session,
    events: Receiver<Event>,
    pub name: String,
    /// Nome com que as abas desta sala são guardadas.
    pub key: String,
    you: PersonId,
    status: Status,
    /// Já entrou ao menos uma vez.
    pub joined: bool,
    people: Vec<Person>,
    chat: Chat,
    dice_overlay: DiceOverlay,
    board: Board,
    playtest: Option<Box<board::Playtest>>,
    extras: Extras,
    tokens: crate::tokens::Shelf,
    desk: DeskView,
    sound: SoundView,
    docs: Documents,
    sheets: Sheets,
    files: Files,
    /// Fichas do jogador com mudanças que o mestre ainda não respondeu.
    waiting: Vec<SheetId>,
    /// Uma ficha acabou de ser pedida: a próxima que chegar abre.
    expecting: Option<Instant>,
    new_doc: Option<NewDoc>,
    deleting_document: Option<DocumentTarget>,
    folder_editor: Option<folder_icons::Editor>,
    new_sheet: Option<NewSheet>,
    notices: Vec<Notice>,
    pub dock: Dock,
    /// Abas que chegaram e ainda não foram vistas.
    unseen: HashSet<Tab>,
    dragging: Option<Tab>,
    exporting: Option<Picker>,
    saving_copy: Option<Receiver<Result<(), String>>>,
    copied: Option<Instant>,
    removing: Option<(PlayerId, String)>,
    left_open: bool,
    left_tab: Tab,
    right_open: bool,
    right_tab: Tab,
    was_narrow: bool,
    /// Chegou mensagem com a conversa recolhida.
    unread: bool,
}

impl Room {
    pub fn host(session: HostSession, events: Receiver<Event>, settings: &Settings) -> Self {
        let path = session.table(|t| t.path().to_owned());
        let key = format!(
            "mestre:{}",
            path.file_stem().unwrap_or_default().to_string_lossy()
        );
        let styles = session.table(|t| t.folder_styles());
        let session = Session::Host(session);
        let mut room = Self::new(session, events, PersonId::Gm, Status::Local, key, settings);
        room.files.root = Some(local::directory(&path));
        match styles {
            Ok(styles) => room.files.styles = styles,
            Err(error) => room.notice(format!(
                "Não foi possível ler os ícones das pastas. {error}"
            )),
        }
        room.refresh_files();
        room
    }

    fn refresh_files(&mut self) {
        if let Err(error) = self.files.refresh() {
            self.notice(format!("Não foi possível listar os documentos. {error}"));
        }
    }

    pub fn player(
        session: PlayerSession,
        events: Receiver<Event>,
        host: [u8; 32],
        settings: &Settings,
    ) -> Self {
        // O identificador certo chega com as boas-vindas do mestre.
        let you = PersonId::Player(PlayerId([0; 32]));
        let key = format!("jogador:{}", data_encoding::HEXLOWER.encode(&host));
        let session = Session::Player { session, host };
        Self::new(session, events, you, Status::Connecting, key, settings)
    }

    fn new(
        session: Session,
        events: Receiver<Event>,
        you: PersonId,
        status: Status,
        key: String,
        settings: &Settings,
    ) -> Self {
        Self {
            session,
            events,
            name: String::new(),
            dock: settings.layout(&key),
            key,
            you,
            status,
            joined: false,
            people: Vec::new(),
            chat: Chat::default(),
            dice_overlay: DiceOverlay::default(),
            board: Board::default(),
            playtest: None,
            extras: Extras::default(),
            tokens: crate::tokens::Shelf::default(),
            desk: DeskView::default(),
            sound: SoundView::default(),
            docs: Documents::default(),
            sheets: Sheets::default(),
            files: Files::default(),
            waiting: Vec::new(),
            expecting: None,
            new_doc: None,
            deleting_document: None,
            folder_editor: None,
            new_sheet: None,
            notices: Vec::new(),
            unseen: HashSet::new(),
            dragging: None,
            exporting: None,
            saving_copy: None,
            copied: None,
            removing: None,
            left_open: true,
            left_tab: Tab::Files,
            right_open: true,
            right_tab: Tab::Chat,
            was_narrow: false,
            unread: false,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, library: &mut Library) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(ctx, event, library);
        }
        let host = match &self.session {
            Session::Host(host) => Some(host),
            Session::Player { .. } => None,
        };
        self.board.poll(ctx, host);
        for id in self.board.images.take_wanted() {
            match &self.session {
                Session::Host(host) => {
                    let bytes = host.table(|t| t.image(id)).ok().flatten();
                    self.board.images.arrived(ctx, id, bytes.map(Into::into));
                }
                Session::Player { session, .. } => session.want_image(id),
            }
        }
        for id in self.sound.take_wanted() {
            match &self.session {
                Session::Host(host) => {
                    let bytes = host.table(|t| t.sound_bytes(id)).ok().flatten();
                    self.sound.arrived(id, bytes.map(Into::into));
                }
                Session::Player { session, .. } => session.want_sound(id),
            }
        }
        if self.is_gm() {
            let cx = board_context!(self);
            let asks = self.sound.poll(ctx, &cx);
            self.board_asks(asks);
        }
        self.docs.images.poll(ctx);
        for id in self.docs.images.take_wanted() {
            match &self.session {
                Session::Host(host) => {
                    let bytes = host.table(|t| t.image(id)).ok().flatten();
                    self.docs.images.arrived(ctx, id, bytes.map(Into::into));
                }
                Session::Player { session, .. } => session.want_image(id),
            }
        }
        if let Session::Host(host) = &self.session
            && let Some(left) = self.docs.flush(host, false)
        {
            ctx.request_repaint_after(left);
        }
        let dock = &self.dock;
        let actions = self
            .sheets
            .flush(|id| dock.shows(Tab::Sheet(id)), dock.shows(Tab::Party));
        for action in actions {
            self.act(action);
        }
        self.poll_export(ctx);
    }

    /// Envia tudo que foi escrito e ainda não saiu, antes de fechar a sala.
    pub fn finish(&mut self) {
        if let Session::Host(host) = &self.session {
            self.docs.flush(host, true);
        }
        for action in self.sheets.flush(|_| false, false) {
            self.act(action);
        }
    }

    fn handle(&mut self, ctx: &egui::Context, event: Event, library: &mut Library) {
        match event {
            Event::Room { name, you } => {
                self.name = name;
                self.you = you;
            }
            Event::History {
                reset,
                start,
                entries,
            } => self.chat.history(reset, start, entries),
            Event::Entry(entry) => {
                if entry.visible_to(self.you)
                    && let Body::Roll(roll) = &entry.body
                {
                    self.dice_overlay
                        .start(ctx, roll, &entry.from_name, &entry.audience);
                }
                self.unread |= !self.right_open || self.right_tab != Tab::Chat;
                self.chat.push(entry);
            }
            Event::People(people) => self.people = people,
            Event::Status(status) => {
                self.joined |= status == Status::Connected;
                if matches!(status, Status::Ended(_)) {
                    // Fora da sala, o que era do mestre sai da memória.
                    self.docs.clear();
                    self.board.clear();
                    self.desk.clear();
                    self.sound.clear();
                }
                self.status = status;
            }
            Event::Notice(text) => {
                self.board.rejected();
                self.notice(text);
            }
            Event::Shelf(shelf) => {
                self.docs.keep_only(&shelf.docs);
                self.sheets.keep_only(&shelf.sheets);
                self.dock.keep(|tab| match tab {
                    Tab::Doc(id) => shelf.docs.contains(&id),
                    Tab::Sheet(id) => shelf.sheets.contains(&id),
                    _ => true,
                });
                if let Session::Player { host, .. } = &self.session {
                    let host = *host;
                    for decision in &shelf.decided {
                        self.decided(library, *decision);
                    }
                    if let Err(e) = library.keep_only(&host, &shelf.sheets) {
                        self.notice(e.to_string());
                    }
                    self.waiting.clear();
                    for (sheet, draft) in library.drafts(&host) {
                        self.waiting.push(sheet);
                        self.act(Action::Propose {
                            sheet,
                            draft: draft.id,
                            changes: draft.changes,
                        });
                    }
                }
            }
            Event::Templates(offered) => self.sheets.offered = offered,
            Event::Template(template) => {
                let reference = template.reference();
                self.sheets.templates.insert(reference, template);
            }
            Event::Sheet(mut room) => {
                let id = room.sheet.id;
                let template = self.sheets.templates.get(&room.sheet.template).cloned();
                if let (Session::Player { host, .. }, Some(template)) = (&self.session, &template) {
                    // O que vem da rede passa pelo modelo antes de ir para o disco.
                    let synced = room
                        .sheet
                        .clone()
                        .sanitized(template)
                        .map_err(Into::into)
                        .and_then(|clean| {
                            room.sheet = clean;
                            library.sync(*host, &self.name, &room.sheet, template)
                        });
                    if let Err(e) = synced {
                        self.notice(format!("A cópia desta ficha não foi salva aqui. {e}"));
                    }
                }
                let new = self.sheets.name(id).is_none();
                self.sheets.received(room);
                if new
                    && self
                        .expecting
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
                {
                    self.expecting = None;
                    self.dock.open(Tab::Sheet(id));
                }
            }
            Event::SheetGone(id) => {
                if let Session::Player { host, .. } = &self.session {
                    let done = library.unlink(host, id);
                    let name = self.sheets.name(id).unwrap_or("Uma ficha").to_owned();
                    self.waiting.retain(|w| *w != id);
                    self.notice(match done {
                        Ok(()) => format!(
                            "“{name}” não é mais sua nesta sala. Sua cópia continua em Minhas fichas."
                        ),
                        Err(e) => e.to_string(),
                    });
                }
                self.sheets.gone(id);
                self.dock.close(Tab::Sheet(id));
            }
            Event::Proposals(proposals) => self.sheets.proposals(proposals),
            Event::Decided(decision) => self.decided(library, decision),
            Event::Doc(doc) => self.docs.received(doc),
            Event::DocGone(id) => {
                self.docs.gone(id);
                self.unseen.remove(&Tab::Doc(id));
                self.dock.close(Tab::Doc(id));
            }
            Event::ShowDoc(id) => {
                let tab = Tab::Doc(id);
                if let Some(title) = self.docs.title(id)
                    && !self.dock.shows(tab)
                {
                    self.notices.push(Notice {
                        at: Instant::now(),
                        text: format!("O mestre mostrou “{title}”."),
                        good: true,
                        open: Some(tab),
                    });
                    self.dock.open_behind(tab);
                    self.unseen.insert(tab);
                }
            }
            Event::Image { id, bytes } => {
                self.board.images.arrived(ctx, id, bytes.clone());
                self.docs.images.arrived(ctx, id, bytes);
            }
            Event::Scenes(list) => self.board.list = list,
            Event::Board(update) => {
                if let Some(id) = self.board.received(update)
                    && !self.is_gm()
                {
                    let name = self.board.token_name(id).to_owned();
                    self.good_notice(format!("É a sua vez, {name}."));
                    let ask = egui::UserAttentionType::Informational;
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(ask));
                }
            }
            Event::Tile { map, index, bytes } => self.board.tile(ctx, map, index, bytes),
            Event::Ping { at, name } => self.board.pinged(at, name),
            Event::Desk(desk) => self.desk.received(desk),
            Event::Deck(deck) => self.desk.deck(deck),
            Event::Records(records) => self.sound.records(records),
            Event::Music(music) => self.sound.music(ctx, music),
            Event::Effect { id, at } => self.sound.effect(ctx, id, at),
            Event::Sound { id, bytes } => self.sound.arrived(id, bytes),
            Event::Clock(offset) => self.sound.clock(offset),
        }
    }

    /// O mestre respondeu às mudanças feitas fora da sala.
    fn decided(&mut self, library: &mut Library, decision: Decision) {
        let Session::Player { host, .. } = &self.session else {
            return;
        };
        let Decision {
            sheet,
            draft,
            accepted,
            refused,
        } = decision;
        let waiting = library
            .find(host, sheet)
            .is_some_and(|l| l.draft.as_ref().is_some_and(|d| d.id == draft));
        let copy = library.decided(host, sheet, draft, refused);
        self.waiting.retain(|w| *w != sheet);
        if !waiting {
            return;
        }
        self.notice(match copy {
            Err(e) => e.to_string(),
            Ok(None) => {
                self.good_notice("O mestre aceitou o que você mudou na ficha fora da sala.".into());
                return;
            }
            Ok(Some(copy)) => format!(
                "O mestre aceitou {accepted} e recusou {refused} das suas mudanças. Sua versão ficou em Minhas fichas como “{copy}”."
            ),
        });
    }

    /// Motivo do fim, quando o jogador nem chegou a entrar.
    pub fn failed_to_join(&self) -> Option<&str> {
        match &self.status {
            Status::Ended(why) if !self.joined => Some(why),
            _ => None,
        }
    }

    fn is_gm(&self) -> bool {
        self.you == PersonId::Gm
    }

    fn notice(&mut self, text: String) {
        // Repetido só renova o que já está na tela.
        self.notices.retain(|n| n.text != text);
        self.notices.push(Notice {
            at: Instant::now(),
            text,
            good: false,
            open: None,
        });
    }

    fn good_notice(&mut self, text: String) {
        self.notice(text);
        self.notices.last_mut().expect("acabou de entrar").good = true;
    }

    fn act(&mut self, action: Action) {
        match &self.session {
            Session::Host(host) => {
                if let Err(e) = host.act(action) {
                    self.notice(e.to_string());
                }
            }
            Session::Player { session, .. } => session.act(action),
        }
    }

    fn gm_act(&mut self, work: impl FnOnce(&HostSession) -> Result<(), GmError>) {
        if let Session::Host(host) = &self.session
            && let Err(e) = work(host)
        {
            self.notice(e.to_string());
        }
    }

    fn connected(&self) -> bool {
        self.is_gm() || self.status == Status::Connected
    }

    /// Devolve `true` quando a pessoa quer sair da sala.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        settings: &mut Settings,
        library: &Library,
        models: &mut Models,
    ) -> bool {
        self.sound.volume(settings);
        if let (Some(test), Session::Host(host)) = (&mut self.playtest, &self.session) {
            if test.show(ui, t, host, &self.sheets, &mut self.board) {
                self.playtest = None;
                ui.ctx().request_repaint();
            }
            return false;
        }
        if ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        }) {
            self.refresh_files();
        }
        let width = ui.available_width();
        let narrow = width < NARROW;
        if narrow != self.was_narrow {
            self.was_narrow = narrow;
            self.left_open = !narrow;
        }
        let side = Frame::new()
            .fill(t.surface)
            .inner_margin(vec2(space::S, t.pad));
        let bar = Margin::symmetric(t.pad as i8, t.gap as i8);
        let leave = Panel::top("room-bar")
            .show_separator_line(false)
            .frame(Frame::new().fill(t.surface).inner_margin(bar))
            .show(ui, |ui| self.top_bar(ui, t, narrow))
            .inner;
        let was_left_open = self.left_open;
        let mut left = was_left_open;
        Panel::left("files")
            .frame(side)
            .default_size(220.0)
            .size_range(170.0..=340.0)
            .show_collapsible(ui, &mut left, |ui| {
                self.sidebar(ui, t, library, Side::Left);
            });
        // Um sussurro pode ter trocado a barra aberta durante o desenho.
        if left != was_left_open {
            self.left_open = left;
            if narrow && left {
                self.right_open = false;
            }
        }
        let mut right = self.right_open;
        let widest = (ui.available_width() - 200.0).clamp(280.0, 560.0);
        Panel::right("chat")
            .frame(side)
            .default_size(if narrow { 300.0 } else { 360.0 })
            .size_range(280.0..=widest)
            .show_collapsible(ui, &mut right, |ui| {
                self.sidebar(ui, t, library, Side::Right);
            });
        if narrow && right && !self.right_open {
            self.left_open = false;
        }
        self.right_open = right;
        self.unread &= !right || self.right_tab != Tab::Chat;
        // A ficha pode estar aberta no centro quando o mestre arrasta o nome dela.
        if self.board.scene.is_some()
            && egui::DragAndDrop::has_payload_of_type::<board::Dragged>(ui.ctx())
            && !self.dock.shows(Tab::Scene)
        {
            self.dock.open(Tab::Scene);
        }
        CentralPanel::no_frame()
            .frame(Frame::new().fill(t.bg))
            .show(ui, |ui| {
                self.show_notices(ui, t);
                self.browser(ui, t, settings, models);
            });
        self.ask_remove(ui, t);
        self.confirm_document_deletion(ui, t);
        self.ask_new(ui, t);
        if self.is_gm() {
            let cx = board_context!(self);
            let asks = self.tokens.dialogs(ui, t, &mut self.board, &cx);
            self.board_asks(asks);
        }
        self.dice_overlay.show(ui.ctx(), t);
        leave
    }

    fn top_bar(&mut self, ui: &mut Ui, t: &Tokens, narrow: bool) -> bool {
        let mut leave = false;
        let line = ui.text_style_height(&TextStyle::Body) + ui.text_style_height(&TextStyle::Small);
        let size = vec2(ui.available_width(), line.max(ui.spacing().interact_size.y));
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            let right = Btn::icon_only(Icon::PanelRight, "Barra lateral direita")
                .selected(self.right_open)
                .show(ui, t);
            if self.unread && !self.right_open {
                let dot = right.rect.right_top() + vec2(-space::XS, space::XS);
                ui.painter().circle_filled(dot, space::XS, t.error);
            }
            if right.clicked() {
                if self.right_open {
                    self.right_open = false;
                } else {
                    self.open(self.right_tab);
                }
            }
            if Btn::icon_only(Icon::Sliders, "Configurações")
                .show(ui, t)
                .clicked()
            {
                self.dock.open(Tab::Settings);
            }
            if self.is_gm()
                && Btn::icon_only(Icon::People, "Jogadores")
                    .show(ui, t)
                    .clicked()
            {
                self.dock.open(Tab::Players);
            }
            if self.is_gm()
                && Btn::icon_only(Icon::Shield, "Painel do mestre")
                    .show(ui, t)
                    .clicked()
            {
                self.dock.open(Tab::Party);
            }
            self.hosting_controls(ui, t, narrow);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                leave = Btn::icon_only(Icon::Back, "Sair da sala")
                    .show(ui, t)
                    .clicked();
                let files = Btn::icon_only(Icon::PanelLeft, "Barra lateral esquerda");
                if files.selected(self.left_open).show(ui, t).clicked() {
                    if self.left_open {
                        self.left_open = false;
                    } else {
                        self.open(self.left_tab);
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().interact_size.y = 0.0;
                    let name = if self.name.is_empty() {
                        "Sala"
                    } else {
                        &self.name
                    };
                    ui.add(Label::new(bold(name)).truncate());
                    self.status_label(ui, t);
                });
            });
        });
        leave
    }

    fn hosting_controls(&mut self, ui: &mut Ui, t: &Tokens, narrow: bool) {
        let Session::Host(host) = &mut self.session else {
            return;
        };
        match &self.status {
            Status::Hosting { invite, .. } => {
                let fresh = self
                    .copied
                    .and_then(|t| Duration::from_secs(2).checked_sub(t.elapsed()));
                if let Some(left) = fresh {
                    ui.ctx().request_repaint_after(left);
                }
                let (icon, label) = if fresh.is_some() {
                    (Icon::Check, "Convite copiado")
                } else {
                    (Icon::Copy, "Copiar convite")
                };
                if Btn::new(Kind::Primary, label)
                    .icon(icon)
                    .show(ui, t)
                    .clicked()
                {
                    ui.ctx().copy_text(invite.clone());
                    self.copied = Some(Instant::now());
                }
                let label = "Fechar aos jogadores";
                let close = if narrow {
                    Btn::icon_only(Icon::Close, label)
                } else {
                    Btn::new(Kind::Ghost, label)
                };
                if close.show(ui, t).clicked() {
                    host.go_offline();
                }
            }
            Status::Local => {
                if Btn::new(Kind::Primary, "Abrir aos jogadores")
                    .show(ui, t)
                    .clicked()
                    && let Err(e) = host.go_online(NetMode::Internet)
                {
                    self.notice(e.to_string());
                }
            }
            _ => {
                if Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked() {
                    host.go_offline();
                }
            }
        }
    }

    fn status_label(&self, ui: &mut Ui, t: &Tokens) {
        let (text, color, on) = match &self.status {
            Status::Local => ("Só neste computador".into(), t.muted, false),
            Status::Starting => ("Abrindo a sala…".into(), t.warn, false),
            Status::Hosting { relay: true, .. } => ("Aberta aos jogadores".into(), t.success, true),
            Status::Hosting { relay: false, .. } => {
                ("Aberta só na rede local".into(), t.warn, true)
            }
            Status::Connecting => ("Conectando…".into(), t.warn, false),
            Status::Connected => ("Conectado".into(), t.success, true),
            Status::Reconnecting { attempt } => {
                (format!("Reconectando, tentativa {attempt}"), t.warn, false)
            }
            Status::Ended(_) => ("Desconectado".into(), t.error, false),
        };
        ui.horizontal(|ui| {
            let side = ui.text_style_height(&TextStyle::Small);
            let (rect, _) = ui.allocate_exact_size(vec2(space::S, side), Sense::hover());
            // Cheio quando há ligação, só o contorno quando não há.
            if on {
                ui.painter().circle_filled(rect.center(), space::XS, color);
            } else {
                let ring = egui::Stroke::new(1.5, color);
                ui.painter()
                    .circle_stroke(rect.center(), space::XS - 1.0, ring);
            }
            ui.add(Label::new(RichText::new(text).small().color(t.muted)).truncate());
        });
    }

    fn open(&mut self, tab: Tab) {
        match tab.sidebar() {
            Some(Side::Left) => {
                self.left_tab = tab;
                self.left_open = true;
                if self.was_narrow {
                    self.right_open = false;
                }
            }
            Some(Side::Right) => {
                self.right_tab = tab;
                self.right_open = true;
                if self.was_narrow {
                    self.left_open = false;
                }
            }
            _ => self.dock.open(tab),
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, t: &Tokens, library: &Library, side: Side) {
        let (current, tabs): (_, &[Tab]) = if side == Side::Left {
            (self.left_tab, &[Tab::Files, Tab::Combat])
        } else if self.is_gm() {
            (
                self.right_tab,
                &[
                    Tab::Chat,
                    Tab::Encounters,
                    Tab::Library,
                    Tab::Tokens,
                    Tab::Spells,
                ],
            )
        } else {
            (self.right_tab, &[Tab::Chat, Tab::Spells])
        };
        let selected = match current {
            Tab::Monster(_) => Tab::Library,
            Tab::Spell(_) => Tab::Spells,
            _ => current,
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let height = ui.spacing().interact_size.y.max(space::XXL);
            let back = if current == selected {
                0.0
            } else {
                ui.spacing().interact_size.y
            };
            let width = (ui.available_width() - back) / tabs.len() as f32;
            for &tab in tabs {
                let active = tab == selected;
                let (rect, button) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                let name = self.tab_title(tab);
                button.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, active, &name));
                let warm = ui.ctx().animate_bool_with_time(
                    button.id,
                    button.hovered(),
                    ui.style().animation_time,
                );
                let base = if active { t.tint } else { t.surface };
                let fill = base.lerp_to_gamma(t.hover, warm);
                let area = rect.shrink2(vec2(line::STRONG, 0.0));
                ui.painter().rect_filled(area, radius::M, fill);
                if active {
                    let mark = Rect::from_center_size(
                        area.center_bottom() - vec2(0.0, line::THIN),
                        vec2(area.width() * 0.5, line::STRONG),
                    );
                    ui.painter().rect_filled(mark, line::THIN, t.accent_text);
                }
                let size = (height * 0.64).round();
                let icon = Rect::from_center_size(rect.center(), Vec2::splat(size));
                let ink = if active {
                    t.accent_text
                } else {
                    t.muted.lerp_to_gamma(t.text, warm)
                };
                icons::paint(ui.painter(), icon, tab_icon(tab), ink);
                focus_ring(ui, t, area, &button);
                if tab == Tab::Chat && self.unread {
                    ui.painter()
                        .circle_filled(icon.right_top(), space::XS, t.error);
                }
                if button.on_hover_text(name).clicked() {
                    self.open(tab);
                }
            }
            if selected != current
                && Btn::icon_only(Icon::Back, "Voltar à lista")
                    .show(ui, t)
                    .clicked()
            {
                self.open(selected);
            }
        });
        ui.separator();
        let tab = if side == Side::Left {
            self.left_tab
        } else {
            self.right_tab
        };
        ui.push_id(tab, |ui| match tab {
            Tab::Files => self.files_panel(ui, t, library),
            Tab::Chat => self.chat_panel(ui, t),
            _ => {
                let cx = board_context!(self);
                let (extras, board) = (&mut self.extras, &mut self.board);
                let asks = match tab {
                    Tab::Combat => extras.combat(ui, t, board, &cx),
                    Tab::Encounters if cx.host.is_some() => extras.encounters(ui, t, board, &cx),
                    Tab::Tokens if cx.host.is_some() => self.tokens.show(ui, t, board),
                    Tab::Library | Tab::Spells => extras.library(ui, t, &cx, tab == Tab::Spells),
                    _ => extras.entry(ui, t, tab, &cx),
                };
                self.board_asks(asks);
            }
        });
    }

    fn files_panel(&mut self, ui: &mut Ui, t: &Tokens, library: &Library) {
        let cx = files::Context {
            gm: self.is_gm(),
            you: self.you,
            people: &self.people,
            docs: &self.docs,
            sheets: &self.sheets,
            dock: &self.dock,
            library,
            connected: self.connected(),
        };
        match self.files.show(ui, t, &cx, &mut self.board) {
            Some(Click::Open(tab)) => self.dock.open(tab),
            Some(Click::Whisper(who)) => {
                self.open(Tab::Chat);
                self.chat.whisper_to(who);
            }
            Some(Click::NewDoc) => self.new_doc = Some(NewDoc::default()),
            Some(Click::Delete(target)) => self.deleting_document = Some(target),
            Some(Click::Share(target, change)) => self.share_documents(&target, change),
            Some(Click::NewFolder) => self.folder_editor = Some(folder_icons::Editor::default()),
            Some(Click::EditFolder(path)) => {
                let style = self.files.styles.get(&path);
                self.folder_editor = Some(folder_icons::Editor::edit(path, style));
            }
            Some(Click::Move { item, to }) => self.move_document(&item, &to),
            Some(Click::OpenLocal { folder, name }) => {
                if self.is_gm() {
                    let tab = self.files.viewers.open(folder, name);
                    self.dock.open(tab);
                }
            }
            Some(Click::NewSheet) => self.new_sheet = Some(NewSheet::new()),
            Some(Click::Bring(at)) => {
                if let Some(local) = library.sheets.get(at) {
                    self.expecting = Some(Instant::now());
                    self.act(Action::BringSheet {
                        sheet: local.shown(),
                        template: local.template.source.clone(),
                    });
                }
            }
            None => {}
        }
    }

    fn share_documents(&mut self, target: &DocumentTarget, change: Sharing) {
        let Session::Host(host) = &self.session else {
            return;
        };
        let ids: Vec<_> = self
            .docs
            .all
            .values()
            .filter(|doc| target.includes(doc))
            .map(|doc| doc.id)
            .collect();
        let people = self
            .people
            .iter()
            .filter(|p| !p.removed)
            .filter_map(|p| match p.id {
                PersonId::Player(id) => Some(id),
                PersonId::Gm => None,
            });
        self.docs.flush(host, true);
        let result = host.table(|table| {
            table.change_doc_access(&ids, |access| {
                let (id, grant) = match change {
                    Sharing::Everyone => return Access::Everyone,
                    Sharing::Nobody => return Access::GmOnly,
                    Sharing::Player(id, grant) => (id, grant),
                };
                if access.allows(id) == grant {
                    return access.clone();
                }
                let mut players = match access {
                    Access::GmOnly => Default::default(),
                    Access::Players(players) => players.clone(),
                    Access::Everyone => people.clone().collect(),
                };
                if grant {
                    players.insert(id);
                } else {
                    players.remove(&id);
                }
                if players.is_empty() {
                    Access::GmOnly
                } else {
                    Access::Players(players)
                }
            })
        });
        if let Err(error) = result {
            self.notice(error.to_string());
        }
    }

    fn confirm_document_deletion(&mut self, ui: &Ui, t: &Tokens) {
        let Some(target) = &self.deleting_document else {
            return;
        };
        let Session::Host(host) = &self.session else {
            self.deleting_document = None;
            return;
        };
        let (name, detail, action) = match target {
            DocumentTarget::Text(id) => {
                let Some(name) = self.docs.title(*id) else {
                    self.deleting_document = None;
                    return;
                };
                (
                    name,
                    "O texto será excluído também para os jogadores que podiam ler.",
                    "Excluir documento",
                )
            }
            DocumentTarget::Folder(path) => (
                path.as_str(),
                "Serão excluídos todos os textos, arquivos e subpastas desta pasta, inclusive arquivos que não aparecem na lista.",
                "Excluir pasta",
            ),
            DocumentTarget::Local { name, .. } => (
                name.as_str(),
                "A cópia nos documentos desta mesa será apagada do disco.",
                "Excluir arquivo",
            ),
        };
        let heading = format!("Excluir “{name}”?");
        let Some(confirmed) = confirm(ui.ctx(), t, &heading, detail, action) else {
            return;
        };
        let target = self.deleting_document.take().unwrap();
        if !confirmed {
            return;
        }
        let result = match target {
            DocumentTarget::Text(id) => host
                .table(|table| table.delete_doc(id))
                .map_err(|e| e.to_string()),
            DocumentTarget::Folder(path) => host
                .table(|table| table.delete_document_folder(&path))
                .map(|(styles, warning)| {
                    self.files.styles = styles;
                    self.files
                        .viewers
                        .close_matching(&mut self.dock, |folder, _| docs::in_folder(folder, &path));
                    if let Some(warning) = warning {
                        self.notice(warning);
                    }
                }),
            DocumentTarget::Local { folder, name } => {
                let Some(root) = &self.files.root else { return };
                local::delete_file(root, &folder, &name).map(|()| {
                    self.files
                        .viewers
                        .close_matching(&mut self.dock, |f, n| f == folder && n == name);
                })
            }
        };
        self.refresh_files();
        if let Err(error) = result {
            self.notice(error);
        }
    }

    fn move_document(&mut self, item: &files::Moving, to: &str) {
        let (Session::Host(host), Some(root)) = (&self.session, &self.files.root) else {
            return;
        };
        if item.from == to {
            return;
        }
        let result = if let Some(id) = item.text {
            let Some(doc) = self.docs.all.get(&id) else {
                return;
            };
            host.table(|table| table.rename_doc(id, &doc.title, to))
                .map_err(|e| e.to_string())
        } else {
            local::move_file(root, &item.from, &item.name, to)
        };
        if item.text.is_none() {
            self.refresh_files();
        }
        match result {
            Ok(()) => {
                self.files.reveal(to);
                if item.text.is_none() {
                    self.files.viewers.moved(&item.from, &item.name, to);
                }
                if item.text.is_some()
                    && let Err(error) = self.files.keep_folder(&item.from)
                {
                    self.notice(format!(
                        "O texto foi movido, mas a pasta de origem não pôde ser mantida. {error}"
                    ));
                }
            }
            Err(error) => self.notice(error),
        }
    }

    fn ask_new(&mut self, ui: &Ui, t: &Tokens) {
        if let (Some(editor), Session::Host(host), Some(root)) =
            (&mut self.folder_editor, &self.session, &self.files.root)
            && let Some(outcome) = editor.show(ui, t, host, root, &self.files.folders(&self.docs))
        {
            if let folder_icons::Outcome::Saved(path, styles) = outcome {
                self.files.styles = styles;
                if !self.files.folders(&self.docs).contains(path.as_str()) {
                    self.files.reveal(&path);
                }
            }
            self.folder_editor = None;
            self.refresh_files();
        }
        if let (Some(new), Session::Host(host), Some(root)) =
            (&mut self.new_doc, &self.session, &self.files.root)
            && let Some(answer) = new.show(
                ui,
                t,
                host,
                root,
                &self.files.folders(&self.docs),
                &self.files.styles,
            )
        {
            if !matches!(answer, Created::Cancel) {
                self.files.reveal(new.destination());
            }
            self.new_doc = None;
            match answer {
                Created::Cancel => (),
                Created::Text(id) => {
                    self.docs.edit(id);
                    self.dock.open(Tab::Doc(id));
                }
                Created::Imported(count, error) => {
                    self.refresh_files();
                    if let Some(error) = error {
                        self.notice(error);
                    } else if count == 1 {
                        self.good_notice("Arquivo copiado para os documentos da mesa.".into());
                    } else {
                        self.good_notice(format!(
                            "{count} arquivos copiados para os documentos da mesa."
                        ));
                    }
                }
            }
        }
        let people = self.is_gm().then_some(self.people.as_slice());
        if let Some(new) = &mut self.new_sheet
            && let Some(answer) = new.show(ui.ctx(), t, &self.sheets.offered, people)
        {
            self.new_sheet = None;
            if let Some(wanted) = answer {
                self.expecting = Some(Instant::now());
                self.act(Action::NewSheet {
                    template: wanted.template,
                    name: wanted.name,
                    owner: wanted.owner,
                });
            }
        }
    }

    fn requests(&mut self, requests: Vec<Request>) {
        for request in requests {
            match request {
                Request::Act(action) => {
                    let rolled = matches!(action, Action::RollSheet { .. });
                    self.act(action);
                    // O resultado sai na conversa.
                    if rolled {
                        self.open(Tab::Chat);
                    }
                }
                Request::Token(id) => {
                    if let Session::Host(host) = &self.session
                        && let Some(style) = host.table(|table| table.sheet_token_style(id))
                    {
                        self.tokens.edit_sheet(id, style);
                    }
                }
                Request::Assign(id, owner) => {
                    self.gm_act(|h| h.table(|t| t.assign_sheet(id, owner)))
                }
                Request::Delete(id) => self.gm_act(|h| h.table(|t| t.delete_sheet(id))),
                Request::Decide(id, draft, accept) => {
                    self.gm_act(|h| h.table(|t| t.decide(id, draft, &accept).map(|_| ())));
                }
                Request::Open(id) => self.dock.open(Tab::Sheet(id)),
                Request::Compare(sheet, to) => {
                    // O que ainda está no campo entra na conta.
                    for action in self.sheets.flush(|_| false, false) {
                        self.act(action);
                    }
                    if let Session::Host(host) = &self.session {
                        let lost = host.table(|t| t.lost_in_template(sheet, &to.reference.id));
                        self.sheets.moving = lost.map(|lost| Moving { sheet, to, lost });
                    }
                }
                Request::Move(id, to) => self.gm_act(|h| h.table(|t| t.move_sheet(id, &to))),
            }
        }
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        if let Some(answer) = self.exporting.as_ref().and_then(Picker::answer) {
            self.exporting = None;
            if let (Some(path), Session::Host(host)) = (answer, &self.session) {
                self.docs.flush(host, true);
                self.export(ctx, path);
            }
        }
        if let Some(done) = &self.saving_copy
            && let Ok(result) = done.try_recv()
        {
            self.saving_copy = None;
            match result {
                Ok(()) => self.good_notice("A cópia da sala foi salva e conferida.".into()),
                Err(e) => self.notice(format!("A cópia da sala não foi salva. {e}")),
            }
        }
    }

    fn export(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Session::Host(host) = &self.session else {
            return;
        };
        let (tx, rx) = channel();
        let save = host.exporter();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(save(&path).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.saving_copy = Some(rx);
    }

    /// Parte das configurações que só existe com uma sala aberta pelo mestre.
    fn room_copy(&mut self, ui: &mut Ui, t: &Tokens, exports: &Folders) {
        ui.label(bold("Cópia da sala"));
        let text = "A cópia inclui a conversa, os textos, as cenas, os mapas, as imagens incorporadas, as fichas e a chave do convite. Copie a pasta Documentos separadamente para levar os PDFs e as imagens locais. Em outro computador, escolha “Importar sala” na tela inicial.";
        ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
        let busy = self.exporting.is_some() || self.saving_copy.is_some();
        let label = if self.saving_copy.is_some() {
            "Salvando…"
        } else {
            "Salvar cópia da sala"
        };
        let save = Btn::new(Kind::Secondary, label).enabled(!busy);
        if save.show(ui, t).clicked() && !busy {
            let today = chrono::Local::now().format("%Y-%m-%d");
            let name = format!("{} {today}.{EXPORT_EXTENSION}", safe_name(&self.name));
            self.exporting = Some(Picker::new(
                ui.ctx(),
                Ask::Save(name, exports.exports()),
                "Salvar cópia da sala",
                "Sala do MoonLight-RPG",
                "*.moonlight",
            ));
        }
        ui.add_space(space::L);
    }

    fn chat_panel(&mut self, ui: &mut Ui, t: &Tokens) {
        if let Some(action) = self.desk.bar(ui, t, self.connected()) {
            self.act(action);
        }
        let viewer = Viewer {
            you: self.you,
            people: &self.people,
            connected: self.connected(),
        };
        match self.chat.show(ui, t, &viewer) {
            Some(ChatAction::Send(action)) => self.act(action),
            Some(ChatAction::LoadOlder(before)) => {
                if let Session::Host(host) = &self.session {
                    match host.older(before) {
                        Ok((start, entries)) => self.chat.prepend(start, entries),
                        Err(e) => self.notice(e.to_string()),
                    }
                }
            }
            None => {}
        }
    }

    /// Avisos flutuam embaixo do centro, visíveis com qualquer painel recolhido.
    fn show_notices(&mut self, ui: &Ui, t: &Tokens) {
        let now = Instant::now();
        self.notices.retain(|n| now - n.at < NOTICE_TIME);
        let Some(first) = self.notices.first().map(|n| n.at) else {
            return;
        };
        ui.ctx()
            .request_repaint_after(NOTICE_TIME.saturating_sub(now - first));
        let area = ui.max_rect();
        // Com o mapa à vista, os avisos ficam acima da barra de cenas.
        let map = self
            .dock
            .panes()
            .iter()
            .any(|p| p.shown() == Some(Tab::Scene));
        let lift = if map { 100.0 } else { space::L };
        let mut closed = None;
        let mut open = None;
        Area::new(Id::unique("notices"))
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(area.center_bottom() - vec2(0.0, lift))
            .show(ui.ctx(), |ui| {
                ui.set_width(DIALOG.min(area.width() - space::XL));
                for (i, notice) in self.notices.iter().enumerate() {
                    let frame = t.raised_frame().shadow(ui.visuals().popup_shadow);
                    frame.show(ui, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            if Btn::icon_only(Icon::Close, "Fechar aviso")
                                .show(ui, t)
                                .clicked()
                            {
                                closed = Some(i);
                            }
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.add_space(space::XS);
                                match notice.open {
                                    None if notice.good => {
                                        message(ui, Icon::Check, t.success, &notice.text);
                                    }
                                    None => message(ui, Icon::Alert, t.warn, &notice.text),
                                    Some(tab) => {
                                        message(ui, Icon::Document, t.accent_text, &notice.text);
                                        let label = "Abrir agora";
                                        let go = Btn::new(Kind::Secondary, label).show(ui, t);
                                        if go.clicked() {
                                            open = Some(tab);
                                            closed = Some(i);
                                        }
                                    }
                                }
                            });
                        });
                    });
                }
            });
        if let Some(tab) = open {
            self.dock.open(tab);
        }
        if let Some(i) = closed {
            self.notices.remove(i);
        }
    }

    fn browser(&mut self, ui: &mut Ui, t: &Tokens, settings: &mut Settings, models: &mut Models) {
        let area = ui.max_rect();
        let mut places = Vec::new();
        let mut root = std::mem::replace(&mut self.dock.root, Dock::default().root);
        arrange(ui, t, &mut root, area, Id::unique("dock"), &mut places);
        self.dock.root = root;
        // Clicar em qualquer ponto de uma divisão a torna a atual.
        let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if let Some(at) = pressed.flatten()
            && ui.ctx().layer_id_at(at) == Some(ui.layer_id())
            && let Some((pane, _)) = places.iter().find(|(_, r)| r.contains(at))
        {
            self.dock.focused = *pane;
        }
        let mut drop = None;
        for (id, rect) in &places {
            let Some(pane) = self.dock.panes().into_iter().find(|p| p.id == *id).cloned() else {
                continue;
            };
            let builder = UiBuilder::new().max_rect(*rect).id_salt(("pane", id));
            ui.scope_builder(builder, |ui| {
                ui.shrink_clip_rect(*rect);
                let strip = Panel::top("tabs")
                    .show_separator_line(false)
                    .frame(Frame::new().fill(t.raised).inner_margin(Margin {
                        left: space::S as i8,
                        right: space::S as i8,
                        top: space::XS as i8,
                        bottom: 0,
                    }))
                    .show(ui, |ui| self.tab_strip(ui, t, &pane));
                drop = drop.or(strip.inner);
                let body = ui.available_rect_before_wrap();
                // O mapa vai de borda a borda.
                let margin = match pane.shown() {
                    Some(Tab::Scene) => 0.0,
                    _ => t.pad + space::XS,
                };
                CentralPanel::no_frame()
                    .frame(Frame::new().inner_margin(margin))
                    .show(ui, |ui| {
                        if let Status::Ended(why) = &self.status {
                            message(ui, Icon::Alert, t.error, bold(why).color(t.error));
                        }
                        if let Some(tab) = pane.shown() {
                            ui.push_id(tab, |ui| self.content(ui, t, tab, settings, models));
                        }
                    });
                drop = drop.or_else(|| self.drop_on_body(ui, t, &pane, body));
            });
        }
        self.finish_drag(ui, t, drop);
        self.files.viewers.sync(&self.dock);
    }

    fn content(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        tab: Tab,
        settings: &mut Settings,
        models: &mut Models,
    ) {
        self.unseen.remove(&tab);
        match tab {
            Tab::Scene => self.scene_tab(ui, t),
            Tab::Files
            | Tab::Chat
            | Tab::Combat
            | Tab::Encounters
            | Tab::Library
            | Tab::Tokens
            | Tab::Spells
            | Tab::Monster(_)
            | Tab::Spell(_) => self.open(tab),
            Tab::Desk => {
                let cx = board_context!(self);
                let asks = self.desk.show(ui, t, &cx);
                // O resultado sai na conversa.
                if asks.iter().any(|a| {
                    matches!(
                        a,
                        BoardAsk::Act(Action::RollTable { .. } | Action::RunMacro(_))
                    )
                }) {
                    self.open(Tab::Chat);
                }
                self.board_asks(asks);
            }
            Tab::Sound => {
                let cx = board_context!(self);
                let asks = self.sound.show(ui, t, settings, &cx);
                self.board_asks(asks);
            }
            Tab::Players if self.is_gm() => self.players_tab(ui, t),
            Tab::Settings => {
                let gm = self.is_gm();
                settings_view::show(ui, t, settings, |ui| {
                    if gm {
                        self.room_copy(ui, t, &models.folders);
                    }
                    if let Some(why) = section_in_room(ui, t, &models.folders.root) {
                        self.notice(why);
                    }
                });
            }
            Tab::Image(_) | Tab::Pdf(_) => {
                if let Some(root) = &self.files.root {
                    self.files.viewers.show(ui, t, tab, root);
                }
            }
            Tab::Doc(id) => {
                let cx = documents::Context {
                    host: match &self.session {
                        Session::Host(host) => Some(host),
                        Session::Player { .. } => None,
                    },
                    people: &self.people,
                };
                let out = self.docs.show(ui, t, id, &cx);
                if let Some(id) = out.open {
                    self.dock.open(Tab::Doc(id));
                }
                if let Some(text) = out.notice {
                    self.notice(text);
                }
                if out.shown {
                    let text = "O documento abriu em uma aba nova para os jogadores.";
                    self.good_notice(text.into());
                }
            }
            Tab::Models if self.is_gm() => self.models_tab(ui, t, models),
            Tab::Sheet(_) | Tab::Party | Tab::Players | Tab::Models => {
                let gm = self.is_gm();
                let mut mode = self.chat.mode;
                let mut cx = sheets::Context {
                    gm,
                    connected: self.connected(),
                    people: &self.people,
                    mode: &mut mode,
                    secret: gm && self.chat.secret,
                    waiting: &self.waiting,
                };
                let requests = match tab {
                    Tab::Sheet(id) => self.sheets.show(ui, t, id, &mut cx),
                    Tab::Party if gm => self.sheets.party(ui, t, &mut cx),
                    _ => Vec::new(),
                };
                self.chat.mode = mode;
                self.requests(requests);
            }
        }
    }

    /// O sistema da mesa e o editor de modelos.
    fn models_tab(&mut self, ui: &mut Ui, t: &Tokens, models: &mut Models) {
        if !models.editing() {
            let now = self.board.list.system.clone();
            let mut system = now.clone();
            let name = |id: &str| {
                let found = self.sheets.offered.iter().find(|o| o.reference.id == id);
                found.map_or("Outro sistema", |o| o.name.as_str())
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(bold("Sistema desta mesa"));
                ComboBox::from_id_salt("system")
                    .selected_text(name(&system))
                    .width(260.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for offer in &self.sheets.offered {
                            let id = offer.reference.id.clone();
                            ui.selectable_value(&mut system, id, &offer.name);
                        }
                    });
            });
            let text = "Decide a iniciativa, as condições e o modelo que já vem escolhido em fichas novas. Um combate em andamento continua como começou.";
            ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
            ui.add_space(space::M);
            if system != now {
                self.gm_act(|h| h.table(|t| t.set_system(&system)));
            }
        }
        if models.show(ui, t).changed {
            self.gm_act(|h| {
                h.table(|t| t.set_catalog(models.catalog.clone()));
                Ok(())
            });
        }
    }

    fn board_asks(&mut self, asks: Vec<BoardAsk>) {
        for ask in asks {
            match ask {
                BoardAsk::Act(action) => self.act(action),
                BoardAsk::Simulate(id) => {
                    if let Session::Host(host) = &self.session {
                        match board::Playtest::new(host, id) {
                            Ok(test) => self.playtest = Some(Box::new(test)),
                            Err(error) => self.notice(error.to_string()),
                        }
                    }
                }
                BoardAsk::Customize(seed) => self.tokens.customize(seed),
                BoardAsk::Open(tab) => self.open(tab),
                BoardAsk::Notice(text) => self.notice(text),
                BoardAsk::Good(text) => self.good_notice(text),
            }
        }
    }

    fn tab_title(&self, tab: Tab) -> String {
        match tab {
            Tab::Scene => "Cena principal".into(),
            Tab::Party => "Painel do mestre".into(),
            Tab::Files => "Pessoas, documentos e fichas".into(),
            Tab::Chat => "Conversa e dados".into(),
            Tab::Combat => "Combate".into(),
            Tab::Encounters => "Encontros".into(),
            Tab::Library | Tab::Monster(_) => "Monstros".into(),
            Tab::Tokens => "Tokens personalizados".into(),
            Tab::Spells | Tab::Spell(_) => "Magias".into(),
            Tab::Desk => "Sorteios".into(),
            Tab::Sound => "Som".into(),
            Tab::Models => "Modelos de ficha".into(),
            Tab::Players => "Jogadores".into(),
            Tab::Settings => "Configurações".into(),
            Tab::Doc(id) => self.docs.title(id).unwrap_or("Documento").into(),
            Tab::Image(_) | Tab::Pdf(_) => self.files.viewers.title(tab).into(),
            Tab::Sheet(id) => self.sheets.name(id).unwrap_or("Ficha").into(),
        }
    }

    fn tab_strip(&mut self, ui: &mut Ui, t: &Tokens, pane: &Pane) -> Option<Drop> {
        let height = ui.spacing().interact_size.y + space::XS;
        let mut rects = Vec::new();
        let mut strip = Rect::NOTHING;
        let mut command = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let room = ui.available_width() - height - space::S;
            let count = pane.tabs.len() as f32;
            let width = (room / count - 2.0).clamp(TAB_LEAST, TAB_WIDTH);
            let tabs = ScrollArea::horizontal()
                .max_width(room)
                .auto_shrink([true, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            let shown = tabs.show(ui, |ui| {
                for (i, tab) in pane.tabs.iter().copied().enumerate() {
                    let look = TabLook {
                        name: self.tab_title(tab),
                        icon: tab_icon(tab),
                        active: pane.active == i,
                        focused: self.dock.focused == pane.id,
                        unseen: self.unseen.contains(&tab),
                        closable: tab != Tab::Scene,
                    };
                    let shown = ui.push_id(tab, |ui| {
                        let (response, click) = browser_tab(ui, t, &look, vec2(width, height));
                        if click.is_some() {
                            command = click.map(|c| (tab, c));
                        }
                        if response.drag_started() && look.closable {
                            self.dragging = Some(tab);
                        }
                        if look.closable {
                            response.context_menu(|ui| {
                                if let Some(c) = self.tab_menu(ui, t, tab, pane.id) {
                                    command = Some((tab, c));
                                    ui.close();
                                }
                            });
                        }
                        response.rect
                    });
                    rects.push(shown.inner);
                }
                // A aba que acabou de abrir pode estar fora da faixa visível.
                let id = Id::unique(("shown-tab", pane.id));
                let now = pane.shown();
                if ui.data(|d| d.get_temp::<Option<Tab>>(id)) != Some(now) {
                    ui.data_mut(|d| d.insert_temp(id, now));
                    if let Some(rect) = rects.get(pane.active) {
                        ui.scroll_to_rect(*rect, None);
                    }
                }
            });
            strip = shown.inner_rect;
            let new = Btn::icon_only(Icon::Plus, "Abrir aba").show(ui, t);
            Popup::menu(&new).show(|ui| {
                if let Some(id) = self.new_menu(ui, t) {
                    self.dock.focused = pane.id;
                    self.dock.open(id);
                }
            });
            strip.max.x = ui.max_rect().right();
        });
        match command {
            Some((tab, TabClick::Select)) => {
                let at = pane.tabs.iter().position(|t| *t == tab).unwrap_or(0);
                self.dock.select(pane.id, at);
            }
            Some((tab, TabClick::Close)) => self.dock.close(tab),
            Some((tab, TabClick::Split(side))) => self.dock.split(tab, pane.id, side),
            None => {}
        }
        self.dragging?;
        let at = ui
            .ctx()
            .pointer_interact_pos()
            .filter(|p| strip.contains(*p))?;
        let index = rects.iter().filter(|r| r.center().x < at.x).count().max(
            // Nada passa na frente da Cena principal.
            usize::from(pane.tabs.first() == Some(&Tab::Scene)),
        );
        let x = rects.get(index).map_or_else(
            || rects.last().map_or(strip.left(), |r| r.right()),
            |r| r.left(),
        );
        ui.painter().vline(
            x,
            strip.y_range(),
            Stroke::new(line::STRONG + 1.0, t.accent_text),
        );
        Some(Drop::Strip(pane.id, index))
    }

    /// Mesmo que arrastar, para quem usa teclado ou prefere o menu.
    fn tab_menu(&self, ui: &mut Ui, t: &Tokens, tab: Tab, pane: u32) -> Option<TabClick> {
        let can = self.dock.can_split(tab, pane);
        for (label, click) in [
            ("Dividir à direita", TabClick::Split(Side::Right)),
            ("Dividir abaixo", TabClick::Split(Side::Bottom)),
            ("Fechar aba", TabClick::Close),
        ] {
            let enabled = can || click == TabClick::Close;
            let item = Btn::new(Kind::Ghost, label).enabled(enabled);
            if item.show(ui, t).clicked() && enabled {
                return Some(click);
            }
        }
        None
    }

    fn new_menu(&mut self, ui: &mut Ui, t: &Tokens) -> Option<Tab> {
        let mut open = None;
        let item = |ui: &mut Ui, icon, label: &str| {
            Btn::new(Kind::Ghost, label)
                .icon(icon)
                .show(ui, t)
                .clicked()
        };
        if self.is_gm() && item(ui, Icon::Document, "Novo documento") {
            self.new_doc = Some(NewDoc::default());
            ui.close();
        }
        if self.connected() && item(ui, Icon::Person, "Nova ficha") {
            self.new_sheet = Some(NewSheet::new());
            ui.close();
        }
        for tab in [
            Tab::Desk,
            Tab::Sound,
            Tab::Party,
            Tab::Models,
            Tab::Players,
            Tab::Settings,
        ] {
            let open_to_all = matches!(tab, Tab::Settings | Tab::Desk | Tab::Sound);
            if !open_to_all && !self.is_gm() {
                continue;
            }
            let title = self.tab_title(tab);
            if item(ui, tab_icon(tab), &title) {
                open = Some(tab);
                ui.close();
            }
        }
        open
    }

    fn drop_on_body(&self, ui: &Ui, t: &Tokens, pane: &Pane, body: Rect) -> Option<Drop> {
        let tab = self.dragging?;
        let at = ui
            .ctx()
            .pointer_interact_pos()
            .filter(|p| body.contains(*p))?;
        let rel = (at - body.min) / body.size();
        let sides = [
            (rel.x, Side::Left),
            (1.0 - rel.x, Side::Right),
            (rel.y, Side::Top),
            (1.0 - rel.y, Side::Bottom),
        ];
        let (near, side) = sides
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("há quatro lados");
        let beside = matches!(side, Side::Left | Side::Right);
        let fits = if beside {
            body.width() >= 2.0 * PANE_LEAST.x
        } else {
            body.height() >= 2.0 * PANE_LEAST.y
        };
        let split = near < 0.28 && fits && self.dock.can_split(tab, pane.id);
        let mut area = body;
        if split {
            match side {
                Side::Left => area.max.x = body.center().x,
                Side::Right => area.min.x = body.center().x,
                Side::Top => area.max.y = body.center().y,
                Side::Bottom => area.min.y = body.center().y,
            }
        }
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            Order::Foreground,
            Id::unique("drop-area"),
        ));
        let area = area.shrink(space::XS);
        painter.rect_filled(area, radius::M, t.accent_text.gamma_multiply(0.18));
        let edge = Stroke::new(line::STRONG, t.accent_text);
        painter.rect_stroke(area, radius::M, edge, StrokeKind::Inside);
        Some(if split {
            Drop::Split(pane.id, side)
        } else {
            Drop::Strip(pane.id, pane.tabs.len())
        })
    }

    fn finish_drag(&mut self, ui: &Ui, t: &Tokens, drop: Option<Drop>) {
        let Some(tab) = self.dragging else { return };
        let ctx = ui.ctx();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dragging = None;
            return;
        }
        if ctx.input(|i| i.pointer.any_down()) {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            if let Some(at) = ctx.pointer_interact_pos() {
                Area::new(Id::unique("dragged-tab"))
                    .order(Order::Tooltip)
                    .interactable(false)
                    .fixed_pos(at + vec2(space::M, space::M))
                    .show(ctx, |ui| {
                        let frame = t.raised_frame().shadow(ui.visuals().popup_shadow);
                        frame.show(ui, |ui| ui.label(self.tab_title(tab)));
                    });
            }
            return;
        }
        self.dragging = None;
        match drop {
            Some(Drop::Strip(pane, at)) => self.dock.move_to(tab, pane, at),
            Some(Drop::Split(pane, side)) => self.dock.split(tab, pane, side),
            None => {}
        }
    }

    fn scene_tab(&mut self, ui: &mut Ui, t: &Tokens) {
        if self.is_gm() || self.board.scene.is_some() {
            let cx = board_context!(self);
            let asks = self.board.show(ui, t, &cx);
            self.board_asks(asks);
        }
        if self.board.scene.is_none() {
            let margin = Frame::new().inner_margin(t.pad + space::XS);
            margin.show(ui, |ui| self.before_the_scene(ui, t));
        }
    }

    /// Enquanto não há mapa, o centro mostra o que falta para começar a jogar.
    fn before_the_scene(&mut self, ui: &mut Ui, t: &Tokens) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space((ui.available_height() * 0.14).min(160.0));
            if !self.is_gm() {
                empty_state(
                    ui,
                    t,
                    Icon::Moon,
                    "O mestre ainda não abriu uma cena",
                    "Enquanto isso, converse e role os dados ao lado.",
                );
                return;
            }
            let hosting = matches!(self.status, Status::Hosting { .. });
            let players = self.people.iter().filter(|p| p.id != PersonId::Gm);
            let online = players.clone().filter(|p| p.online).count();
            let steps = [
                (
                    hosting,
                    "Abra a sala",
                    "Use “Abrir aos jogadores”, no alto da janela.",
                ),
                (
                    players.count() > 0,
                    "Envie o convite",
                    "Copie o convite e mande para cada jogador.",
                ),
                (
                    online > 0,
                    "Espere a mesa encher",
                    "Quem entrar aparece em “Na mesa”.",
                ),
            ];
            let width = DIALOG.min(ui.available_width());
            let left = (ui.available_width() - width) / 2.0;
            ui.horizontal_top(|ui| {
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(width - space::S);
                    let ready = steps.iter().all(|(done, ..)| *done);
                    let heading = if ready {
                        "Tudo pronto para jogar"
                    } else {
                        "Prepare a mesa"
                    };
                    ui.label(title(heading));
                    ui.add_space(space::S);
                    for (done, name, detail) in steps {
                        ui.horizontal_top(|ui| {
                            if done {
                                inline_icon(ui, Icon::Check, t.success);
                            } else {
                                let side = ui.text_style_height(&TextStyle::Body).round();
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(side, side), Sense::hover());
                                let ring = egui::Stroke::new(1.5, t.muted);
                                ui.painter().circle_stroke(rect.center(), side * 0.3, ring);
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.label(bold(name));
                                ui.add(Label::new(RichText::new(detail).color(t.muted)).wrap());
                            });
                        });
                        ui.add_space(space::XS);
                    }
                    ui.add_space(space::S);
                    self.board.new_scene_button(ui, t);
                });
            });
        });
    }

    fn players_tab(&mut self, ui: &mut Ui, t: &Tokens) {
        let players: Vec<_> = self
            .people
            .iter()
            .filter_map(|p| match p.id {
                PersonId::Player(id) => Some((id, p.clone())),
                PersonId::Gm => None,
            })
            .collect();
        let mut action = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            ui.label(title("Jogadores"));
            if players.is_empty() {
                let text =
                    "Ninguém entrou nesta sala ainda. Copie o convite e envie aos jogadores.";
                ui.label(RichText::new(text).color(t.muted));
            }
            for (id, person) in &players {
                ui.push_id(id, |ui| {
                    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
                    let row = Layout::right_to_left(Align::Center);
                    ui.allocate_ui_with_layout(size, row, |ui| {
                        if person.removed {
                            let again = Btn::new(Kind::Secondary, "Permitir de novo");
                            if again.show(ui, t).clicked() {
                                action = Some(Action::Readmit(*id));
                            }
                        } else if Btn::new(Kind::Ghost, "Remover").show(ui, t).clicked() {
                            self.removing = Some((*id, person.name.clone()));
                        }
                        let (text, color) = match (person.removed, person.online) {
                            (true, _) => ("Removido", t.error),
                            (_, true) => ("Conectado", t.success),
                            _ => ("Ausente", t.muted),
                        };
                        ui.label(RichText::new(text).color(color));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let side = ui.spacing().interact_size.y;
                            avatar(ui, t, &person.name, false, side);
                            ui.add(Label::new(&person.name).truncate());
                        });
                    });
                });
            }
            ui.add_space(space::XL);
            ui.label(bold("Convite"));
            let text =
                "Se o convite vazou, troque por um novo. Quem já entrou continua podendo entrar.";
            ui.label(RichText::new(text).color(t.muted));
            if Btn::new(Kind::Secondary, "Trocar convite")
                .show(ui, t)
                .clicked()
            {
                action = Some(Action::RenewInvite);
                self.good_notice("O convite antigo não vale mais para novos jogadores.".into());
            }
        });
        if let Some(action) = action {
            self.act(action);
        }
    }

    fn ask_remove(&mut self, ui: &Ui, t: &Tokens) {
        let Some((id, name)) = self.removing.clone() else {
            return;
        };
        let title = format!("Remover {name}?");
        let detail = "A pessoa sai da sala e não consegue voltar até você permitir de novo.";
        match confirm(ui.ctx(), t, &title, detail, "Remover") {
            Some(true) => {
                self.act(Action::Remove(id));
                self.removing = None;
            }
            Some(false) => self.removing = None,
            None => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TabClick {
    Select,
    Close,
    Split(Side),
}

fn tab_icon(tab: Tab) -> Icon {
    match tab {
        Tab::Scene => Icon::Map,
        Tab::Party => Icon::Shield,
        Tab::Files => Icon::Book,
        Tab::Chat => Icon::Whisper,
        Tab::Combat => Icon::Swords,
        Tab::Encounters => Icon::Group,
        Tab::Library | Tab::Monster(_) => Icon::Monster,
        Tab::Tokens => Icon::Pawn,
        Tab::Spells | Tab::Spell(_) => Icon::Magic,
        Tab::Desk => Icon::Cards,
        Tab::Sound => Icon::Music,
        Tab::Models => Icon::Table,
        Tab::Players => Icon::People,
        Tab::Settings => Icon::Sliders,
        Tab::Doc(_) => Icon::Document,
        Tab::Image(_) => Icon::Image,
        Tab::Pdf(_) => Icon::Pdf,
        Tab::Sheet(_) => Icon::Person,
    }
}

/// Divide a área entre as divisões e desenha as alças entre elas.
fn arrange(ui: &Ui, t: &Tokens, node: &mut Node, area: Rect, id: Id, out: &mut Vec<(u32, Rect)>) {
    let (beside, ratio, first, second) = match node {
        Node::Pane(pane) => {
            out.push((pane.id, area));
            return;
        }
        Node::Split {
            beside,
            ratio,
            first,
            second,
        } => (*beside, ratio, first, second),
    };
    let (length, least) = if beside {
        (area.width(), PANE_LEAST.x)
    } else {
        (area.height(), PANE_LEAST.y)
    };
    // Sem espaço para as duas, cada uma fica com metade.
    let edge = (least / length.max(1.0)).min(0.5);
    let at = length * ratio.clamp(edge, 1.0 - edge);
    let (mut one, mut two, mut handle) = (area, area, area);
    if beside {
        let x = area.left() + at;
        (one.max.x, two.min.x) = (x - DIVIDER / 2.0, x + DIVIDER / 2.0);
        (handle.min.x, handle.max.x) = (one.max.x, two.min.x);
    } else {
        let y = area.top() + at;
        (one.max.y, two.min.y) = (y - DIVIDER / 2.0, y + DIVIDER / 2.0);
        (handle.min.y, handle.max.y) = (one.max.y, two.min.y);
    }
    let cursor = if beside {
        CursorIcon::ResizeHorizontal
    } else {
        CursorIcon::ResizeVertical
    };
    let response = ui
        .interact(handle, id, Sense::drag())
        .on_hover_cursor(cursor);
    let hot = response.hovered() || response.dragged();
    ui.painter()
        .rect_filled(handle, 0.0, if hot { t.accent_text } else { t.raised });
    if let Some(pointer) = response
        .interact_pointer_pos()
        .filter(|_| response.dragged())
    {
        let moved = if beside {
            pointer.x - area.left()
        } else {
            pointer.y - area.top()
        };
        *ratio = (moved / length.max(1.0)).clamp(edge, 1.0 - edge);
    }
    arrange(ui, t, first, one, id.with(1), out);
    arrange(ui, t, second, two, id.with(2), out);
}

struct TabLook {
    name: String,
    icon: Icon,
    active: bool,
    focused: bool,
    unseen: bool,
    closable: bool,
}

/// Aba com cantos arredondados em cima; a ativa se funde com a página.
fn browser_tab(
    ui: &mut Ui,
    t: &Tokens,
    look: &TabLook,
    size: Vec2,
) -> (egui::Response, Option<TabClick>) {
    let sense = if look.closable {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let TabLook {
        name,
        active,
        closable,
        ..
    } = look;
    let (active, closable) = (*active, *closable);
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, name));
    let warm =
        ui.ctx()
            .animate_bool_with_time(response.id, response.hovered(), ui.style().animation_time);
    let fill = if active {
        t.bg
    } else {
        t.raised.lerp_to_gamma(t.hover, warm)
    };
    let corner = radius::M as u8;
    let corners = CornerRadius {
        nw: corner,
        ne: corner,
        sw: 0,
        se: 0,
    };
    ui.painter().rect_filled(rect, corners, fill);
    focus_ring(ui, t, rect.shrink(2.0), &response);

    let side = rect.height() - space::S;
    let icon = ui.text_style_height(&TextStyle::Body).round();
    let mark = Rect::from_center_size(
        pos2(rect.left() + space::S + icon / 2.0, rect.center().y),
        vec2(icon, icon),
    );
    let ink = if active && look.focused {
        t.accent_text
    } else {
        t.muted
    };
    icons::paint(ui.painter(), mark, look.icon, ink);
    if look.unseen {
        ui.painter()
            .circle_filled(mark.right_top(), space::XS, t.error);
    }
    let end = rect.right() - if closable { side } else { space::S };
    let text = Rect::from_min_max(
        pos2(mark.right() + space::S, rect.top()),
        pos2(end.max(mark.right() + space::S), rect.bottom()),
    );
    if text.width() > space::XL {
        let label = if active {
            bold(name).color(t.text)
        } else {
            RichText::new(name).color(t.muted)
        };
        let layout = Layout::left_to_right(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(text).layout(layout), |ui| {
            ui.add(Label::new(label).truncate().selectable(false));
        });
    }
    let mut close = response.middle_clicked() && closable;
    if closable {
        let area = Rect::from_min_max(pos2(end, rect.top()), rect.max);
        let layout = Layout::centered_and_justified(egui::Direction::LeftToRight);
        ui.scope_builder(UiBuilder::new().max_rect(area).layout(layout), |ui| {
            ui.spacing_mut().interact_size.y = side - space::S;
            let label = format!("Fechar {name}");
            close |= Btn::icon_only(Icon::Close, &label).show(ui, t).clicked();
        });
    }
    let click = if close {
        Some(TabClick::Close)
    } else {
        response.clicked().then_some(TabClick::Select)
    };
    (response.on_hover_text(name), click)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::{Event as Input, Modifiers, PointerButton, Pos2, RawInput};
    use moonlight_core::{
        scene::{AreaKind, Pt},
        sheet::catalog::Catalog,
        srd::srd,
        table::{GmError, Table},
    };

    use crate::board::{Brush, Tool};

    use super::*;

    struct Screen {
        labels: Vec<(String, Pos2)>,
        pictures: Vec<Rect>,
        size: Vec2,
        room: Room,
        ctx: egui::Context,
        settings: Settings,
        library: Library,
        models: Models,
        at: Pos2,
    }

    impl Room {
        fn gm<T>(&mut self, work: impl FnOnce(&mut Table) -> Result<T, GmError>) -> T {
            match &self.session {
                Session::Host(host) => host.table(work).unwrap(),
                Session::Player { .. } => panic!("não é a sala do mestre"),
            }
        }
    }

    impl Screen {
        /// Desenha um quadro da sala com estes eventos.
        fn frame(&mut self, events: Vec<Input>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            self.room.poll(&ctx, &mut self.library);
            let t = Tokens::current(&ctx, &self.settings);
            let mut out = ctx.run_ui(input, |ui| {
                let (settings, library) = (&mut self.settings, &self.library);
                self.room.show(ui, &t, settings, library, &mut self.models);
            });
            out.textures_delta.clear();
            self.pictures = out
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
                    _ => None,
                })
                .collect();
            self.labels = out
                .shapes
                .iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = &shape.shape else {
                        return None;
                    };
                    Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() * 0.5,
                    ))
                })
                .collect();
        }

        fn label(&self, name: &str) -> Pos2 {
            self.labels
                .iter()
                .find(|(s, _)| s == name)
                .unwrap_or_else(|| panic!("Faltou {name}: {:?}", self.labels))
                .1
        }

        fn go(&mut self, to: Pos2) {
            self.at = to;
            self.frame(vec![Input::PointerMoved(to)]);
        }

        fn button(&mut self, pressed: bool) {
            self.frame(vec![Input::PointerButton {
                pos: self.at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }

        fn click(&mut self, at: Pos2) {
            self.go(at);
            self.button(true);
            self.button(false);
            self.frame(Vec::new());
        }

        fn right_click(&mut self, at: Pos2) {
            self.go(at);
            for pressed in [true, false] {
                self.frame(vec![Input::PointerButton {
                    pos: at,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.frame(vec![]);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.go(from);
            self.button(true);
            for step in 1..=5 {
                self.go(from.lerp(to, step as f32 / 5.0));
            }
            self.button(false);
            self.frame(Vec::new());
        }

        fn key(&mut self, key: egui::Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![
                    Input::ModifiersChanged(modifiers),
                    Input::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    },
                ]);
            }
            self.frame(vec![Input::ModifiersChanged(Modifiers::NONE)]);
        }

        fn panes(&self) -> Vec<Vec<Tab>> {
            let panes = self.room.dock.panes();
            panes.into_iter().map(|p| p.tabs.clone()).collect()
        }
    }

    #[test]
    fn folder_icons_survive_changes_and_cancel_without_moving_files() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.frame(vec![]);
        screen.frame(vec![]);
        let y = screen.label("Documentos").y;
        screen.click(pos2(154., y));
        screen.frame(vec![Input::Text("Vila/Relíquias".into())]);
        screen.frame(vec![]);
        let colors = screen.label("Cor do ícone");
        // Baú na última linha, âmbar na paleta.
        screen.click(pos2(454., colors.y - 41.));
        screen.click(pos2(508., colors.y + 34.));
        screen.label("#F8B851");
        screen.click(screen.label("Criar pasta"));
        screen.frame(vec![]);
        let path = "Vila/Relíquias";
        let styles = &screen.room.files.styles;
        assert_eq!(styles[path].icon, "chest");
        assert_eq!(styles[path].color, Some([248, 184, 81]));
        assert!(!styles.contains_key("Vila"));
        let file = dir.path().join("Mina/Documentos/Vila/Relíquias");
        assert!(file.is_dir());
        let y = screen.label("Vila / Relíquias").y;
        screen.click(pos2(48., y));
        screen.frame(vec![]);
        screen.label("Personalizar pasta");
        screen.click(screen.label("#F8B851"));
        screen.key(egui::Key::A, Modifiers::COMMAND);
        screen.frame(vec![Input::Text("#123AbC".into())]);
        screen.click(screen.label("Salvar"));
        screen.frame(vec![]);
        let read = |room: &mut Room| room.gm(|t| t.folder_styles());
        let saved = read(&mut screen.room);
        assert_eq!(saved[path].color, Some([0x12, 0x3a, 0xbc]));
        assert_eq!(saved[path].icon, "chest");
        assert_eq!(screen.room.files.styles, saved);
        screen.right_click(screen.label("Vila / Relíquias"));
        screen.click(screen.label("Personalizar pasta"));
        screen.click(screen.label("Restaurar padrão"));
        screen.click(screen.label("Cancelar"));
        assert_eq!(read(&mut screen.room), saved);
        screen.click(pos2(48., y));
        screen.frame(vec![]);
        screen.click(screen.label("Restaurar padrão"));
        screen.click(screen.label("Salvar"));
        assert!(read(&mut screen.room).is_empty());
        assert!(file.is_dir());
        assert_eq!(std::fs::read_dir(file).unwrap().count(), 0);
    }

    #[test]
    fn document_context_menus_change_access_and_confirm_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let ana = PlayerId([1; 32]);
        let bia = PlayerId([2; 32]);
        let (doc, nested, ana_updates, bia_updates) = screen.room.gm(|table| {
            let invite = table.token();
            let ana_updates = table.admit(ana, invite, "Ana", 0).unwrap();
            let bia_updates = table.admit(bia, invite, "Bia", 0).unwrap();
            let doc = table.new_doc("Pista", "Vila")?;
            let nested = table.new_doc("Mapa secreto", "Vila/Norte")?;
            table.set_access(doc, Access::Everyone)?;
            Ok((doc, nested, ana_updates, bia_updates))
        });
        let mut ana_rx = ana_updates.outbox;
        let mut bia_rx = bia_updates.outbox;
        while ana_rx.try_recv().is_ok() {}
        while bia_rx.try_recv().is_ok() {}
        let root = screen.room.files.root.clone().unwrap();
        local::create_folder(&root, "Vila/Norte").unwrap();
        let file = root.join("Vila/Norte/Mapa.pdf");
        std::fs::write(&file, b"PDF de teste").unwrap();
        let loose = root.join("Avulso.pdf");
        std::fs::write(&loose, b"PDF avulso").unwrap();
        screen.room.refresh_files();
        screen.frame(vec![]);
        screen.frame(vec![]);

        screen.right_click(screen.label("Pista"));
        screen.click(screen.label("Retirar acesso de"));
        let ana_menu = screen
            .labels
            .iter()
            .rev()
            .find(|(name, _)| name == "Ana")
            .unwrap()
            .1;
        screen.click(ana_menu);
        assert_eq!(
            screen.room.docs.all[&doc].access,
            Access::Players([bia].into())
        );
        assert_eq!(
            ana_rx.try_recv().unwrap(),
            moonlight_core::protocol::HostMsg::DocGone(doc)
        );
        assert!(bia_rx.try_recv().is_err());
        assert_eq!(screen.room.docs.all[&nested].access, Access::GmOnly);

        screen.right_click(screen.label("Vila"));
        screen.click(screen.label("Compartilhar com"));
        let everyone = screen.label("Todos os jogadores");
        screen.click(everyone);
        assert_eq!(screen.room.docs.all[&doc].access, Access::Everyone);
        assert_eq!(screen.room.docs.all[&nested].access, Access::Everyone);

        screen.right_click(screen.label("Pista"));
        screen.click(screen.label("Excluir documento…"));
        assert!(screen.room.docs.all.contains_key(&doc));
        screen.click(screen.label("Cancelar"));
        assert!(screen.room.docs.all.contains_key(&doc));

        screen.right_click(screen.label("Vila"));
        screen.click(screen.label("Excluir pasta…"));
        assert!(file.exists());
        screen.label("Excluir “Vila”?");
        screen.click(screen.label("Excluir pasta"));
        assert!(!file.exists());
        assert!(screen.room.docs.all.is_empty());
        assert!(loose.exists());

        screen.right_click(screen.label("Avulso.pdf"));
        screen.click(screen.label("Excluir arquivo…"));
        assert!(loose.exists());
        screen.click(screen.label("Excluir arquivo"));
        assert!(!loose.exists());
    }

    fn screen(dir: &std::path::Path, rt: &tokio::runtime::Runtime) -> Screen {
        let (session, events) = HostSession::create(
            dir,
            "Mina",
            Arc::new(Catalog::built_in()),
            rt.handle().clone(),
            Arc::new(|| {}),
        )
        .unwrap();
        let settings = Settings::default();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::design::apply(&ctx, &settings);
        Screen {
            labels: vec![],
            pictures: vec![],
            size: vec2(1280.0, 780.0),
            room: Room::host(session, events, &settings),
            ctx,
            settings,
            library: Library::load(&dir.join("fichas")),
            models: Models::new(Folders { root: dir.into() }, dir.join("modelos")),
            at: Pos2::ZERO,
        }
    }

    #[test]
    fn preview_is_a_central_tab_and_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let root = dir.path().join("Mina/Documentos");
        local::create_folder(&root, "Pistas").unwrap();
        image::RgbImage::new(48, 32)
            .save(root.join("Mapa.png"))
            .unwrap();
        #[cfg(windows)]
        std::fs::write(root.join("Carta.pdf"), crate::viewer::sample_pdf()).unwrap();
        screen.room.refresh_files();
        let id = screen.room.gm(|t| t.new_doc("Enigma", ""));
        screen.frame(vec![]);
        screen.frame(vec![]);
        screen.click(screen.label("Enigma"));
        screen.click(screen.label("Mapa.png"));
        let image = Tab::Image(1);
        assert_eq!(screen.panes(), vec![vec![Tab::Scene, Tab::Doc(id), image]]);
        assert!(screen.room.dock.shows(image));
        let wait = |screen: &mut Screen, tab, page| {
            for _ in 0..500 {
                screen.frame(vec![]);
                if screen.room.files.viewers.rendered(tab, page) {
                    screen.frame(vec![]);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("O visualizador não terminou de abrir");
        };
        wait(&mut screen, image, 1);
        let zoom = screen.label("100%");
        screen.click(zoom + vec2(38., 0.));
        screen.label("125%");
        screen.drag(screen.label("Mapa.png"), screen.label("Pistas"));
        assert!(root.join("Pistas/Mapa.png").is_file());
        screen.click(screen.label("Mapa.png"));
        assert_eq!(screen.panes()[0].len(), 3);
        screen.label("125%");
        #[cfg(windows)]
        {
            screen.click(screen.label("Carta.pdf"));
            let pdf = Tab::Pdf(2);
            wait(&mut screen, pdf, 1);
            assert!(screen.room.dock.shows(pdf));
            let next = screen.label("de 2") + vec2(32., 0.);
            screen.click(next);
            wait(&mut screen, pdf, 2);
            assert_eq!(screen.panes()[0].len(), 4);
            screen.click(screen.label("Mapa.png"));
            wait(&mut screen, image, 1);
            screen.label("125%");
        }
        let restored = screen.room.dock.clone().sane();
        assert!(!restored.contains(image));
        assert!(restored.contains(Tab::Doc(id)));
    }

    #[test]
    fn dragging_documents_moves_only_the_requested_item() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let root = dir.path().join("Mina/Documentos");
        local::create_folder(&root, "Pistas/Norte").unwrap();
        std::fs::write(root.join("Mapa.png"), b"imagem").unwrap();
        std::fs::write(root.join("Carta.pdf"), b"carta").unwrap();
        screen.room.refresh_files();
        let id = screen.room.gm(|t| t.new_doc("Enigma", ""));
        screen.room.gm(|t| t.save_body(id, "Resposta"));
        let old = screen.room.gm(|t| t.new_doc("Rascunho", "Antiga"));
        screen.frame(vec![]);
        screen.frame(vec![]);
        let initial = screen.panes();
        screen.drag(screen.label("Enigma"), screen.label("Pistas"));
        assert_eq!(screen.room.docs.all[&id].folder, "Pistas");
        assert_eq!(screen.room.docs.all[&id].body, "Resposta");
        screen.drag(screen.label("Mapa.png"), screen.label("Pasta vazia"));
        assert!(root.join("Pistas/Norte/Mapa.png").is_file());
        screen.click(screen.label("Pistas"));
        screen.drag(screen.label("Carta.pdf"), screen.label("Pistas"));
        screen.label("Enigma");
        assert!(root.join("Pistas/Carta.pdf").is_file());
        screen.drag(screen.label("Enigma"), screen.label("Documentos"));
        assert!(screen.room.docs.all[&id].folder.is_empty());
        screen.drag(screen.label("Carta.pdf"), screen.label("Documentos"));
        assert!(root.join("Carta.pdf").is_file());
        screen.drag(screen.label("Carta.pdf"), pos2(550., 400.));
        assert!(root.join("Carta.pdf").is_file());
        assert_eq!(screen.panes(), initial);
        screen.drag(screen.label("Rascunho"), screen.label("Pistas"));
        assert!(root.join("Antiga").is_dir());
        assert_eq!(screen.room.docs.all[&old].folder, "Pistas");
        let start = screen.label("Rascunho");
        screen.go(start);
        screen.button(true);
        screen.go(screen.label("Documentos"));
        screen.key(egui::Key::Escape, Modifiers::NONE);
        screen.button(false);
        screen.frame(vec![]);
        assert_eq!(screen.room.docs.all[&old].folder, "Pistas");
        screen.click(screen.label("Buscar"));
        screen.frame(vec![Input::Text("Mapa".into())]);
        screen.frame(vec![]);
        let start = screen.label("Mapa.png");
        screen.go(start);
        screen.button(true);
        screen.go(start + vec2(16., 0.));
        screen.frame(vec![]);
        screen.go(screen.label("Pistas"));
        screen.button(false);
        screen.frame(vec![]);
        assert!(root.join("Pistas/Mapa.png").is_file());
        assert!(!root.join("Pistas/Norte/Mapa.png").exists());
        screen.label("Carta.pdf");
        screen.click(screen.label("Enigma"));
        assert!(screen.room.dock.shows(Tab::Doc(id)));
        screen.room.finish();
        drop(screen.room);
        let (session, events) = HostSession::open(
            &dir.path().join("Mina.mlroom"),
            Arc::new(Catalog::built_in()),
            rt.handle().clone(),
            Arc::new(|| {}),
        )
        .unwrap();
        screen.room = Room::host(session, events, &screen.settings);
        screen.frame(vec![]);
        screen.frame(vec![]);
        assert_eq!(screen.room.docs.all[&old].folder, "Pistas");
        screen.label("Antiga");
        screen.label("Mapa.png");
    }

    #[test]
    fn local_documents_in_sidebar() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.frame(vec![]);
        screen.frame(vec![]);
        let y = screen.label("Documentos").y;
        screen.click(pos2(154., y));
        screen.label("Nova pasta");
        screen.frame(vec![Input::Text("Pistas".into())]);
        screen.click(screen.label("Criar pasta"));
        screen.frame(vec![]);
        screen.label("Pistas");
        screen.label("Pasta vazia");
        let folder = dir.path().join("Mina/Documentos/Pistas");
        assert!(folder.is_dir());
        let map = dir.path().join("Mapa.png");
        let pdf = dir.path().join("Carta.pdf");
        std::fs::write(&pdf, b"%PDF-1.7").unwrap();
        image::RgbImage::new(4, 4).save(&map).unwrap();
        screen.click(pos2(190., y));
        screen.click(screen.label("Imagem ou PDF"));
        screen.label("Escolher arquivos");
        screen
            .room
            .new_doc
            .as_mut()
            .unwrap()
            .choose_for_test(vec![map, pdf]);
        screen.frame(vec![]);
        screen.frame(vec![]);
        let at = screen.label("Pasta");
        screen.click(pos2(825., at.y + 33.));
        let option = screen
            .labels
            .iter()
            .find(|(name, at)| name == "Pistas" && at.x > 250.)
            .unwrap_or_else(|| panic!("{:?}", screen.labels))
            .1;
        screen.click(option);
        screen.click(screen.label("Importar"));
        for _ in 0..100 {
            screen.frame(vec![]);
            if screen.room.new_doc.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        screen.frame(vec![]);
        assert!(folder.join("Mapa.png").exists());
        assert!(folder.join("Carta.pdf").exists());
        assert!(screen.room.docs.all.is_empty());
        screen.label("Mapa.png");
        screen.label("Carta.pdf");
        screen.click(screen.label("Pistas"));
        screen.frame(vec![]);
        assert!(!screen.labels.iter().any(|(label, _)| label == "Carta.pdf"));
        screen.click(pos2(190., y));
        screen.frame(vec![Input::Text("Enigma".into())]);
        screen.click(screen.label("Criar"));
        screen.frame(vec![]);
        screen.label("Enigma");
        screen.room.finish();
        drop(screen.room);
        let (session, events) = HostSession::open(
            &dir.path().join("Mina.mlroom"),
            Arc::new(Catalog::built_in()),
            rt.handle().clone(),
            Arc::new(|| {}),
        )
        .unwrap();
        screen.room = Room::host(session, events, &screen.settings);
        screen.frame(vec![]);
        screen.frame(vec![]);
        screen.label("Mapa.png");
        screen.label("Carta.pdf");
        screen.label("Enigma");
        screen.click(screen.label("Buscar"));
        screen.frame(vec![Input::Text("carta".into())]);
        screen.frame(vec![]);
        screen.label("Carta.pdf");
        assert!(!screen.labels.iter().any(|(label, _)| label == "Mapa.png"));
    }

    #[test]
    fn playtest_moves_only_the_chosen_token_and_returns_to_the_gm() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let scene = screen.room.gm(|t| t.new_scene("Vila"));
        let seed = srd()
            .monsters
            .iter()
            .find(|m| m.name == "Goblin Warrior")
            .unwrap()
            .seed(1);
        let at = Pt::new(1435, 1085);
        let actor = screen
            .room
            .gm(|t| t.add_tokens(scene, std::slice::from_ref(&seed), at, true))[0];
        let other = screen
            .room
            .gm(|t| t.add_tokens(scene, &[seed], Pt::new(1785, 1085), false))[0];
        for _ in 0..4 {
            screen.frame(vec![]);
        }
        let start = screen.room.board.tokens[&actor].at;
        let old_pos = screen.room.board.on_screen(start).unwrap();
        screen.click(old_pos);
        screen.frame(vec![]);
        screen.click(screen.label("Simular"));
        screen.frame(vec![]);
        screen.label("Simulação");
        screen.label("Voltar ao mestre");
        screen.label("Visão dinâmica desligada");
        assert!(!screen.labels.iter().any(|(label, _)| label == "Documentos"));
        let trial = |s: &Screen| s.room.playtest.as_ref().unwrap().board.tokens[&actor].at;
        let spot = |s: &Screen, p: Pt| {
            s.room
                .playtest
                .as_ref()
                .unwrap()
                .board
                .on_screen(p)
                .unwrap()
        };
        assert!(screen.room.playtest.as_ref().unwrap().board.tokens[&actor].mine);
        assert!(!screen.room.playtest.as_ref().unwrap().board.tokens[&other].mine);
        let side = screen.room.board.scene.as_ref().unwrap().grid.side() as i32;
        let end = Pt::new(start.x + 2 * side, start.y);
        screen.drag(spot(&screen, start), spot(&screen, end));
        assert_eq!(trial(&screen), end);
        assert_eq!(screen.room.board.tokens[&actor].at, start);
        screen.key(egui::Key::ArrowDown, Modifiers::NONE);
        assert_eq!(trial(&screen), Pt::new(end.x, end.y + side));
        screen.click(screen.label("Reiniciar"));
        assert_eq!(trial(&screen), start);
        screen.key(egui::Key::ArrowRight, Modifiers::NONE);
        assert_eq!(trial(&screen), Pt::new(start.x + side, start.y));
        screen.key(egui::Key::Escape, Modifiers::NONE);
        assert!(screen.room.playtest.is_none());
        screen.label("Documentos");
        assert_eq!(screen.room.board.on_screen(start), Some(old_pos));
        assert!(screen.room.board.tokens[&actor].hidden);
        assert_eq!(
            screen.room.gm(|t| Ok(t.find_token(actor).unwrap().at)),
            start
        );
        screen.click(screen.label("Simular"));
        screen.frame(vec![]);
        screen.click(screen.label("Voltar ao mestre"));
        assert!(screen.room.playtest.is_none());
    }

    #[test]
    fn drawing_over_a_wall_replaces_only_the_selected_section() {
        use moonlight_core::light::WallKind::{Door, Wall, Window};
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let scene = screen.room.gm(|t| t.new_scene("Ponte"));
        let a = Pt::new(980, 770);
        let b = Pt::new(1820, 1610);
        screen.room.gm(|t| t.add_walls(scene, &[a, b], Wall, false));
        for _ in 0..4 {
            screen.frame(vec![]);
        }
        let spot = |screen: &Screen, p| screen.room.board.on_screen(p).unwrap();
        let left = Pt::new(1190, 980);
        let right = Pt::new(1610, 1400);
        let from = spot(&screen, left);
        let to = spot(&screen, right);
        screen.room.board.turn_to(Tool::Wall(Some(Door)));
        screen.frame(vec![]);
        screen.click(from);
        screen.click(to);
        let sections = |screen: &Screen| {
            let mut walls: Vec<_> = screen
                .room
                .board
                .walls
                .values()
                .map(|w| (w.a, w.b, w.kind))
                .collect();
            walls.sort_by_key(|(a, b, _)| a.x.min(b.x));
            walls
        };
        assert_eq!(
            sections(&screen),
            [(a, left, Wall), (left, right, Door), (right, b, Wall)]
        );
        screen.room.board.turn_to(Tool::Wall(Some(Window)));
        screen.drag(to, from);
        assert_eq!(
            sections(&screen),
            [(a, left, Wall), (right, left, Window), (right, b, Wall)]
        );
        screen.room.board.turn_to(Tool::Wall(Some(Wall)));
        screen.drag(from, to);
        assert_eq!(
            sections(&screen),
            [(a, left, Wall), (left, right, Wall), (right, b, Wall)]
        );
        screen.key(egui::Key::Z, Modifiers::COMMAND);
        assert_eq!(sections(&screen)[1], (right, left, Window));
    }

    #[test]
    fn using_the_map_with_the_mouse() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let scene = screen.room.gm(|t| t.new_scene("Ponte"));
        let goblin = srd().monsters.iter().find(|m| m.name == "Goblin Warrior");
        let seed = goblin.unwrap().seed(1);
        let at = Pt::new(1435, 1085);
        let ids = screen.room.gm(|t| t.add_tokens(scene, &[seed], at, false));
        for _ in 0..4 {
            screen.frame(Vec::new());
        }
        let place = |screen: &Screen| screen.room.board.tokens[&ids[0]].at;
        let start = place(&screen);
        let spot = |screen: &Screen, p: Pt| screen.room.board.on_screen(p).unwrap();

        // Arrasta o token três casas para o lado.
        let side = screen.room.board.scene.as_ref().unwrap().grid.side() as i32;
        let end = Pt::new(start.x + 3 * side, start.y);
        screen.drag(spot(&screen, start), spot(&screen, end));
        screen.frame(Vec::new());
        assert_eq!(place(&screen), end);
        assert!(screen.room.board.selected.contains(&ids[0]));

        // A seta anda uma casa, e o desfazer volta.
        screen.key(egui::Key::ArrowDown, Modifiers::NONE);
        assert_eq!(place(&screen), Pt::new(end.x, end.y + side));
        screen.key(egui::Key::Z, Modifiers::COMMAND);
        assert_eq!(place(&screen), end);

        // Arrastar o fundo anda com o mapa sem mexer no token.
        let empty = spot(&screen, Pt::new(end.x - 4 * side, end.y + 2 * side));
        let before = spot(&screen, end);
        screen.drag(empty, empty + vec2(60.0, 0.0));
        assert!(spot(&screen, end).x > before.x + 40.0);
        assert_eq!(place(&screen), end);

        // A roda aproxima sem tirar do lugar o que está sob o ponteiro.
        let under = spot(&screen, end);
        screen.go(under);
        let far = spot(&screen, start).distance(under);
        for _ in 0..12 {
            screen.frame(vec![Input::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 30.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert!(spot(&screen, start).distance(spot(&screen, end)) > far * 1.3);
        assert!(spot(&screen, end).distance(under) < 1.0);

        // Uma área cobre o token; a névoa revela onde o pincel passa.
        screen.room.board.fit();
        screen.frame(Vec::new());
        screen.room.board.turn_to(Tool::Area(AreaKind::Circle));
        let edge = Pt::new(end.x + 2 * side, end.y);
        screen.drag(spot(&screen, end), spot(&screen, edge));
        screen.frame(Vec::new());
        let mark = screen.room.board.marks.values().next().unwrap().clone();
        assert_eq!(screen.room.board.inside(&mark.shape), ids);

        screen.room.gm_act(|h| {
            h.table(|t| {
                let mut foggy = t.scene_list().scenes[0].clone();
                foggy.fogged = true;
                t.edit_scene(foggy)
            })
        });
        screen.frame(Vec::new());
        screen.room.board.turn_to(Tool::Fog(Brush::Round));
        screen.drag(spot(&screen, start), spot(&screen, end));
        screen.frame(Vec::new());
        assert!(screen.room.board.revealed(end));
        assert!(!screen.room.board.revealed(Pt::new(30, 30)));

        // O botão direito abre o menu do token.
        screen.room.board.turn_to(Tool::Select);
        screen.go(spot(&screen, end));
        for pressed in [true, false] {
            screen.frame(vec![Input::PointerButton {
                pos: screen.at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        screen.frame(Vec::new());
        assert!(egui::Popup::is_any_open(&screen.ctx));
        assert_eq!(screen.room.board.spot.token, Some(ids[0]));
        screen.key(egui::Key::Escape, Modifiers::NONE);

        // As ferramentas deixam o mapa no mesmo lugar.
        let before = spot(&screen, end);
        for tab in [
            Tab::Combat,
            Tab::Encounters,
            Tab::Library,
            Tab::Monster(3),
            Tab::Spells,
            Tab::Spell(3),
            Tab::Chat,
            Tab::Files,
        ] {
            screen.room.board_asks(vec![BoardAsk::Open(tab)]);
            screen.frame(Vec::new());
            screen.frame(Vec::new());
            assert_eq!(screen.panes(), [vec![Tab::Scene]]);
            assert_eq!(spot(&screen, end), before, "{tab:?}");
        }
    }

    #[test]
    fn combat_and_chat_share_the_screen_without_splitting_the_scene() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let scene = screen.room.gm(|t| t.new_scene("Ponte"));
        let seed = srd()
            .monsters
            .iter()
            .find(|m| m.name == "Goblin Warrior")
            .unwrap()
            .seed(7);
        let at = Pt::new(1435, 1085);
        let ids = screen.room.gm(|t| t.add_tokens(scene, &[seed], at, false));
        screen.room.gm(|t| t.join_combat(scene, &ids));
        screen.room.gm(|t| t.roll_initiative(true, true));
        for _ in 0..4 {
            screen.frame(Vec::new());
        }
        let before = screen.room.board.on_screen(at);
        screen.click(pos2(157.0, 80.0));
        assert_eq!(screen.room.left_tab, Tab::Combat);
        assert_eq!(screen.room.right_tab, Tab::Chat);
        assert_eq!(screen.room.board.on_screen(at), before);
        screen.click(pos2(70.0, 163.0));
        assert_eq!(screen.room.board.combat.as_ref().unwrap().round, 1);
        let first = screen.room.board.combat.as_ref().unwrap().turn;
        screen.click(pos2(70.0, 210.0));
        assert_ne!(screen.room.board.combat.as_ref().unwrap().turn, first);
        screen.click(pos2(32.0, 210.0));
        assert_eq!(screen.room.board.combat.as_ref().unwrap().turn, first);
        screen.click(pos2(1100.0, 80.0));
        assert_eq!(screen.room.right_tab, Tab::Library);
        screen.room.act(Action::Say {
            text: "Cheguei".into(),
            to: None,
        });
        screen.frame(Vec::new());
        assert!(screen.room.unread);
        screen.click(pos2(950.0, 80.0));
        assert_eq!(screen.room.right_tab, Tab::Chat);
        assert!(!screen.room.unread);
        screen.click(pos2(32.0, 80.0));
        assert_eq!(screen.room.left_tab, Tab::Files);
        assert_eq!(screen.panes(), [vec![Tab::Scene]]);
        assert_eq!(screen.room.board.on_screen(at), before);
    }

    #[test]
    fn narrow_window_switches_sides_and_keeps_the_map() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.size = vec2(840.0, 680.0);
        screen.settings.reduce_motion = true;
        crate::design::apply(&screen.ctx, &screen.settings);
        screen.room.gm(|t| t.new_scene("Ponte"));
        screen.frame(Vec::new());
        assert!(!screen.room.left_open && screen.room.right_open);
        for tab in [Tab::Combat, Tab::Encounters, Tab::Combat, Tab::Chat] {
            screen.room.board_asks(vec![BoardAsk::Open(tab)]);
            screen.frame(Vec::new());
            assert_eq!(screen.room.left_open, tab == Tab::Combat);
            assert_eq!(screen.room.right_open, tab != Tab::Combat);
            assert_eq!(screen.panes(), [vec![Tab::Scene]]);
        }
    }

    #[test]
    fn framing_a_portrait_can_be_cancelled_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let mut seed = srd()
            .monsters
            .iter()
            .find(|m| m.name == "Goblin Warrior")
            .unwrap()
            .seed(1);
        seed.name = "Guardião".into();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(256, 256, |x, y| image::Rgb([x as u8, y as u8, 90]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let original = screen.room.gm(|t| t.add_portrait(png.get_ref()));
        seed.look.image = Some(original);
        screen.room.tokens.customize(seed);
        for _ in 0..4 {
            screen.frame(vec![]);
        }
        screen.click(screen.label("Enquadrar"));
        screen.frame(vec![]);
        screen.label("Enquadrar retrato");
        screen.click(screen.label("Imagem inteira"));
        screen.click(screen.label("Cancelar"));
        screen.frame(vec![]);
        screen.label("Novo token");
        screen.click(screen.label("Enquadrar"));
        screen.frame(vec![]);
        screen.label("100");
        let center = screen
            .pictures
            .iter()
            .find(|r| r.width() > 200. && r.width() < 260.)
            .unwrap()
            .center();
        screen.click(center + vec2(164., 0.));
        screen.label("90");
        screen.drag(center, center + vec2(28., 0.));
        screen.click(screen.label("Aplicar"));
        screen.frame(vec![]);
        screen.click(screen.label("Salvar"));
        screen.frame(vec![]);
        let saved = screen
            .room
            .board
            .list
            .library
            .presets
            .values()
            .next()
            .unwrap()
            .seed
            .look
            .image
            .unwrap();
        assert_ne!(saved, original);
        let bytes = screen.room.gm(|t| Ok(t.image(saved).unwrap().unwrap()));
        let pic = image::load_from_memory(&bytes).unwrap().to_rgb8();
        let center = pic.get_pixel(128, 128).0;
        assert!(
            (125..=130).contains(&center[0]) && center[1] > 146,
            "{center:?}"
        );
        let old = screen.room.gm(|t| Ok(t.image(original).unwrap().unwrap()));
        assert_eq!(
            image::load_from_memory(&old)
                .unwrap()
                .to_rgb8()
                .get_pixel(128, 128)
                .0,
            [128, 128, 90]
        );
    }

    #[test]
    fn dragging_sheet_and_custom_tokens_keeps_links_and_portraits() {
        use moonlight_core::scene::{PresetKind, TokenPreset, TokenStyle};
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.room.gm(|t| t.new_scene("Estrada"));
        let template = Catalog::built_in()
            .latest(moonlight_core::sheet::catalog::FIRST_SYSTEM)
            .unwrap()
            .reference();
        screen.room.act(Action::NewSheet {
            template,
            name: "Lia".into(),
            owner: None,
        });
        screen.frame(vec![]);
        let sheet = *screen.room.sheets.all.keys().next().unwrap();
        let mut seed = srd()
            .monsters
            .iter()
            .find(|m| m.name == "Goblin Warrior")
            .unwrap()
            .seed(1);
        seed.name = "Vigia".into();
        seed.monster = None;
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(32, 32, image::Rgb([42, 80, 116]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let image = screen.room.gm(|t| t.add_portrait(png.get_ref()));
        seed.look.image = Some(image);
        let style = TokenStyle {
            look: seed.look,
            size: seed.size,
        };
        screen.room.gm(|t| t.set_sheet_token(sheet, style));
        screen.room.gm(|t| {
            t.save_preset(
                None,
                TokenPreset {
                    kind: PresetKind::Npc,
                    seed,
                },
            )
        });
        for _ in 0..4 {
            screen.frame(vec![]);
        }
        screen.click(pos2(1168.0, 80.0));
        assert_eq!(screen.room.right_tab, Tab::Tokens);
        let deadline = Instant::now() + Duration::from_secs(3);
        while screen.pictures.len() < 2 && Instant::now() < deadline {
            std::thread::yield_now();
            screen.frame(vec![]);
        }
        assert!(
            screen.pictures.iter().any(|r| r.center().x < 220.0),
            "retrato da ficha"
        );
        assert!(
            screen.pictures.iter().any(|r| r.center().x > 920.0),
            "miniatura do NPC"
        );
        screen.click(screen.label("Vigia"));
        screen.frame(vec![]);
        screen.click(screen.label("Salvar"));
        let at = Pt::new(840, 1085);
        let to = screen.room.board.on_screen(at).unwrap();
        screen.drag(screen.label("Lia"), to);
        assert_eq!(screen.room.board.tokens.len(), 1);
        let hero = screen.room.board.tokens.values().next().unwrap();
        assert_eq!(hero.sheet, Some(sheet));
        assert_eq!(hero.look.image, Some(image));
        assert!(hero.at.distance(at) < 100.0);
        assert!(!hero.hidden);
        screen.drag(screen.label("Lia"), to);
        assert_eq!(screen.room.board.tokens.len(), 1);
        let at = Pt::new(1900, 1085);
        let to = screen.room.board.on_screen(at).unwrap();
        screen.drag(screen.label("Vigia"), to);
        let npc = screen
            .room
            .board
            .tokens
            .values()
            .find(|t| t.sheet.is_none())
            .unwrap();
        assert!(npc.hidden);
        assert_eq!(npc.look.image, Some(image));
        assert!(npc.at.distance(at) < 100.0);
        screen.drag(screen.label("Vigia"), to);
        assert_eq!(screen.room.board.tokens.len(), 3);
        assert_eq!(screen.panes(), [vec![Tab::Scene]]);
        screen.click(screen.label("Lia"));
        assert!(screen.room.dock.shows(Tab::Sheet(sheet)));
        screen.room.requests(vec![Request::Token(sheet)]);
        for _ in 0..3 {
            screen.frame(vec![]);
        }
        screen.click(screen.label("Tirar"));
        screen.click(screen.label("Salvar"));
        let hero = screen
            .room
            .board
            .tokens
            .values()
            .find(|t| t.sheet == Some(sheet))
            .unwrap();
        assert_eq!(hero.look.image, None);
        assert!(
            screen
                .room
                .board
                .tokens
                .values()
                .filter(|t| t.sheet.is_none())
                .all(|t| t.look.image == Some(image))
        );
        screen.drag(screen.label("Vigia"), to);
        assert!(screen.room.dock.shows(Tab::Scene));
        assert_eq!(screen.room.board.tokens.len(), 4);
    }

    #[test]
    fn customizing_a_monster_saves_a_separate_draggable_copy() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.room.gm(|t| t.new_scene("Costa"));
        screen.room.open(Tab::Library);
        for _ in 0..4 {
            screen.frame(Vec::new());
        }
        let name = srd().monsters.first().unwrap().name.as_str();
        let row = screen.label(name);
        screen.click(pos2(1254.0, row.y));
        screen.frame(vec![]);
        screen.click(screen.label("Salvar"));
        screen.frame(vec![]);
        assert_eq!(screen.room.right_tab, Tab::Tokens);
        let saved = screen
            .room
            .board
            .list
            .library
            .presets
            .values()
            .next()
            .unwrap();
        assert_eq!(saved.kind, moonlight_core::scene::PresetKind::Monster);
        assert_eq!(saved.seed.name, name);
        assert!(screen.room.board.tokens.is_empty());
        screen.drag(screen.label(name), pos2(540.0, 400.0));
        assert_eq!(screen.room.board.tokens.len(), 1);
    }

    #[test]
    fn dropping_a_monster_from_the_library_on_the_scene() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        screen.room.gm(|t| t.new_scene("Ponte"));
        screen.room.open(Tab::Combat);
        screen.room.open(Tab::Library);
        for _ in 0..4 {
            screen.frame(Vec::new());
        }
        assert_eq!(screen.panes(), [vec![Tab::Scene]]);
        let middle = screen.room.board.middle();
        let to = screen.room.board.on_screen(middle).unwrap();
        screen.drag(pos2(1010.0, 400.0), to);
        screen.frame(Vec::new());
        let token = screen.room.board.tokens.values().next().unwrap();
        assert!(token.hidden, "monstro novo entra oculto");
        assert!(token.at.distance(middle) < 100.0);
    }

    #[test]
    fn dragging_a_tab_splits_the_center_and_dragging_back_joins_it() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut screen = screen(dir.path(), &rt);
        let doc = screen.room.gm(|t| t.new_doc("Taverna", ""));
        let taverna = Tab::Doc(doc);
        screen.frame(Vec::new());
        screen.room.dock.open(taverna);
        for _ in 0..3 {
            screen.frame(Vec::new());
        }
        assert_eq!(screen.panes(), [vec![Tab::Scene, taverna]]);

        // Da faixa de abas até a borda direita do centro.
        screen.drag(pos2(500.0, 73.0), pos2(890.0, 400.0));
        assert_eq!(screen.panes(), [vec![Tab::Scene], vec![taverna]]);
        // De volta para a faixa da esquerda: a divisão vazia some.
        screen.drag(pos2(650.0, 73.0), pos2(480.0, 73.0));
        assert_eq!(screen.panes(), [vec![Tab::Scene, taverna]]);
        // A Cena principal não sai do lugar.
        screen.drag(pos2(300.0, 73.0), pos2(890.0, 400.0));
        assert_eq!(screen.panes(), [vec![Tab::Scene, taverna]]);
        // Clicar de novo no arquivo não abre uma segunda aba.
        screen.room.dock.open(taverna);
        assert_eq!(screen.panes(), [vec![Tab::Scene, taverna]]);
    }
}
