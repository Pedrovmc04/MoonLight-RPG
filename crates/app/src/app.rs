use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context as _;
use chrono::Utc;
use eframe::egui;
use moonlight_core::{
    folders::Place,
    invite::Invite,
    library::Library,
    net::{HostSession, NetMode, PlayerSession},
};
use tokio::runtime::Runtime;

use crate::{
    design, fonts,
    home::{self, Home, HomeAction},
    library_view::LibraryView,
    models::Models,
    place::Files,
    room::Room,
    settings::{JoinedRoom, Settings, load_identity},
    settings_view,
};

/// Espera antes de gravar, para não escrever no disco a cada tecla.
const SAVE_DELAY: Duration = Duration::from_millis(600);

enum Screen {
    Home,
    Settings,
    Library(Box<LibraryView>),
    Models,
    Room(Box<Room>),
}

/// De onde o programa começa.
pub struct Start {
    /// Preferências, identidade e o que não é conteúdo.
    pub config: PathBuf,
    /// Pasta Documentos da pessoa.
    pub documents: PathBuf,
    /// Pasta do programa dentro dela.
    pub name: String,
    /// Onde versões anteriores guardavam o conteúdo.
    pub old: Vec<PathBuf>,
}

pub struct MoonlightApp {
    // A ordem importa: a sala se despede da rede antes de o runtime acabar.
    screen: Screen,
    home: Home,
    library: Library,
    /// Modelos de ficha, os do programa e os da pasta.
    models: Models,
    /// Convite usado para entrar, guardado na lista quando a entrada dá certo.
    joining: Option<(Invite, String)>,
    files: Files,
    /// Preferências e identidade.
    dir: PathBuf,
    identity: [u8; 32],
    settings: Settings,
    applied: Settings,
    unsaved_since: Option<Instant>,
    last_frame: Instant,
    runtime: Runtime,
}

impl MoonlightApp {
    pub fn new(ctx: &egui::Context, start: Start, runtime: Runtime) -> anyhow::Result<Self> {
        let Start {
            config: dir,
            documents,
            name,
            old,
        } = start;
        let identity = load_identity(&dir)
            .with_context(|| format!("não foi possível usar a pasta {}", dir.display()))?;
        let settings = Settings::load(&dir);
        // A escala muda só pelas configurações, para o valor salvo ser sempre o real.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        fonts::install(ctx);
        design::apply(ctx, &settings);
        let place = Place::load(&dir, documents.join(&name));
        let files = Files::new(ctx, place, name, old);
        let folders = files.folders();
        let mut home = Home::new(folders.rooms());
        let models = Models::new(folders.clone(), dir.join("modelos"));
        home.problems.clone_from(&models.catalog.problems);
        Ok(Self {
            screen: Screen::Home,
            home,
            library: Library::load(&folders.sheets()),
            models,
            joining: None,
            files,
            dir,
            identity,
            applied: settings.clone(),
            settings,
            unsaved_since: None,
            last_frame: Instant::now(),
            runtime,
        })
    }

    fn go_home(&mut self) {
        self.close_screen();
        self.screen = Screen::Home;
        self.joining = None;
        self.home.refresh();
        self.files.remember();
        let problems = &self.models.catalog.problems;
        self.home.problems.clone_from(problems);
        if let Err(e) = self.library.flush() {
            self.home.error = Some(e.to_string());
        }
    }

    /// A pasta mudou ou recebeu arquivos.
    fn reload(&mut self) {
        let folders = self.files.folders();
        self.home.move_to(folders.rooms());
        if let Err(e) = self.library.move_to(&folders.sheets()) {
            self.home.error = Some(e.to_string());
        }
        self.models.move_to(folders);
        let problems = &self.models.catalog.problems;
        self.home.problems.clone_from(problems);
    }

    /// Grava o que a tela atual ainda tem por salvar.
    fn close_screen(&mut self) {
        match &mut self.screen {
            Screen::Room(room) => {
                room.finish();
                self.settings.save_layout(&room.key, &room.dock);
            }
            Screen::Library(view) => view.save(&mut self.library),
            Screen::Home | Screen::Settings | Screen::Models => {}
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: HomeAction) {
        let repaint = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || repaint.request_repaint());
        let rt = self.runtime.handle().clone();
        let catalog = self.models.catalog.clone();
        self.home.error = None;
        let opened = match action {
            HomeAction::Settings => {
                self.screen = Screen::Settings;
                return;
            }
            HomeAction::Library => {
                self.screen = Screen::Library(Box::default());
                return;
            }
            HomeAction::Models => {
                self.screen = Screen::Models;
                return;
            }
            HomeAction::Join { invite, text, name } => {
                let host = *invite.host.id.as_bytes();
                let (session, events) = PlayerSession::join(
                    invite.clone(),
                    name,
                    self.identity,
                    NetMode::Internet,
                    rt,
                    wake,
                );
                self.joining = Some((invite, text));
                self.screen = Screen::Room(Box::new(Room::player(
                    session,
                    events,
                    host,
                    &self.settings,
                )));
                return;
            }
            HomeAction::Create(name) => {
                HostSession::create(self.home.rooms_dir(), &name, catalog, rt, wake)
            }
            HomeAction::Open(path) => HostSession::open(&path, catalog, rt, wake),
        };
        match opened {
            Ok((session, events)) => {
                self.screen = Screen::Room(Box::new(Room::host(session, events, &self.settings)));
            }
            Err(e) => self.home.fail(&e),
        }
    }

    fn poll_room(&mut self, ctx: &egui::Context) {
        let Screen::Room(room) = &mut self.screen else {
            return;
        };
        room.poll(ctx, &mut self.library);
        // Só números; vai para o disco junto com as configurações.
        self.settings.save_layout(&room.key, &room.dock);
        if let Some(why) = room.failed_to_join() {
            let why = why.to_owned();
            self.go_home();
            self.home.error = Some(why);
        } else if room.joined
            && let Some((invite, text)) = self.joining.take()
        {
            let joined = JoinedRoom {
                room: room.name.clone(),
                invite: text,
                last: Utc::now().timestamp_millis(),
            };
            self.settings.remember(joined, |other| {
                Invite::decode(other).is_ok_and(|i| i.host.id == invite.host.id)
            });
        }
    }

    fn sync_settings(&mut self, ctx: &egui::Context) {
        if self.settings != self.applied {
            // Mexer nas abas não muda o visual.
            let mut before = self.applied.clone();
            before.layouts.clone_from(&self.settings.layouts);
            if self.settings != before {
                design::apply(ctx, &self.settings);
            }
            self.applied = self.settings.clone();
            self.unsaved_since = Some(Instant::now());
        }
        if let Some(since) = self.unsaved_since {
            match SAVE_DELAY.checked_sub(since.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.save_settings(),
            }
        }
    }

    fn save_settings(&mut self) {
        if self.unsaved_since.take().is_some()
            && let Err(e) = self.settings.save(&self.dir)
        {
            self.home.error = Some(format!("As configurações não foram salvas: {e}"));
        }
    }

    /// Segura o quadro até completar o intervalo do limite escolhido.
    fn limit_fps(&mut self) {
        if let Some(fps) = self.settings.fps_limit {
            let interval = Duration::from_secs(1) / fps.max(1);
            if let Some(left) = interval.checked_sub(self.last_frame.elapsed()) {
                std::thread::sleep(left);
            }
        }
        self.last_frame = Instant::now();
    }
}

impl eframe::App for MoonlightApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.limit_fps();
        self.poll_room(ctx);
        if self.files.poll(ctx) {
            self.reload();
        }
        self.sync_settings(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let t = design::Tokens::current(&ctx, &self.settings);
        let mut action = None;
        let mut back = false;
        match &mut self.screen {
            _ if self.files.busy() => {
                home::blank(ui, &t, |ui| self.files.wait(ui, &t));
            }
            Screen::Home => {
                action = self.home.show(ui, &t, &mut self.settings, &mut self.files);
            }
            Screen::Settings => {
                back = home::page(ui, &t, |ui| {
                    settings_view::show(ui, &t, &mut self.settings, |ui| {
                        self.files.section(ui, &t);
                    });
                });
            }
            Screen::Library(view) => {
                back = view.show(ui, &t, &mut self.library, &self.models.catalog);
            }
            Screen::Models => {
                back = home::wide_page(ui, &t, |ui| {
                    self.models.show(ui, &t);
                });
            }
            Screen::Room(room) => {
                let (settings, library) = (&mut self.settings, &self.library);
                back = room.show(ui, &t, settings, library, &mut self.models);
            }
        }
        if back {
            self.go_home();
        }
        if let Some(action) = action {
            self.run(&ctx, action);
        }
        // Aplica já no próximo quadro o que mudou neste.
        if self.settings != self.applied {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self) {
        self.close_screen();
        self.models.keep_draft();
        if self.library.flush().is_err() {
            // Volta para a pasta certa na próxima abertura.
            let _ = self.library.rescue(&self.dir.join("fichas"));
        }
        if self.settings != self.applied {
            self.unsaved_since = Some(Instant::now());
        }
        self.save_settings();
    }
}
