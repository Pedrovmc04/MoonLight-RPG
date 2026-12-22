//! Aba de som: volumes de cada pessoa e, para o mestre, listas, efeitos e arquivos.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::Duration,
};

use eframe::egui::{self, DragValue, Label, RichText, ScrollArea, Slider, Ui, vec2};
use moonlight_core::{
    sound::{
        MAX_FADE, MAX_NAME, MAX_SOUND_BYTES, Music, Playlist, PlaylistId, Repeat, Sound, SoundId,
        check_sound,
    },
    table::Records,
};

use crate::{
    audio::{Speaker, Volume, measure},
    board::{Ask, Context},
    design::{COLUMN, Tokens, space},
    desk::{left, row, save_or_cancel},
    icons::Icon,
    native::{self, Picker},
    settings::Settings,
    widgets::{Btn, Kind, bold, confirm, empty_state, field, message, segmented, title},
};

const RIGHTS: &str = "Use só músicas e efeitos que você pode tocar para o grupo: seus, livres ou com licença. Os jogadores ouvem durante a sessão, e o arquivo não fica no computador deles.";

/// Um arquivo lido e conferido fora da linha da interface.
type Read = Result<(Sound, Vec<u8>), String>;

#[derive(Clone)]
enum Doomed {
    Sound(SoundId, String),
    List(PlaylistId, String),
}

#[derive(Default)]
pub struct SoundView {
    records: Records,
    music: Option<Music>,
    speaker: Option<Speaker>,
    offset: i64,
    volume: Option<Volume>,
    list: Option<Playlist>,
    renaming: Option<Sound>,
    doomed: Option<Doomed>,
    picking: Option<(Picker, bool)>,
    reading: Option<(Receiver<Read>, usize)>,
    /// O som que o mestre está ouvindo antes.
    trying: Option<SoundId>,
}

fn clock(millis: i64) -> String {
    let seconds = millis.max(0) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn read(path: &Path, effect: bool) -> Read {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let failed = |e: String| format!("“{name}” não entrou. {e}");
    // O tamanho vem antes, para um arquivo enorme não encher a memória.
    let size = std::fs::metadata(path).map_err(|e| failed(e.to_string()))?;
    if size.len() > MAX_SOUND_BYTES as u64 {
        let e = moonlight_core::sound::SoundError::TooBig;
        return Err(failed(e.to_string()));
    }
    let bytes = std::fs::read(path).map_err(|e| failed(e.to_string()))?;
    check_sound(&bytes).map_err(|e| failed(e.to_string()))?;
    let millis = measure(bytes.as_slice().into()).map_err(failed)?;
    let sound = Sound {
        id: SoundId::random(),
        name: name.clone(),
        effect,
        millis,
    };
    Ok((sound, bytes))
}

impl SoundView {
    /// A linha de execução do som só nasce quando há o que tocar.
    fn speaker(&mut self, ctx: &egui::Context) -> &mut Speaker {
        let (offset, volume) = (self.offset, self.volume);
        self.speaker.get_or_insert_with(|| {
            let ctx = ctx.clone();
            let mut speaker = Speaker::new(move || ctx.request_repaint());
            speaker.clock(offset);
            if let Some(volume) = volume {
                speaker.volume(volume);
            }
            speaker
        })
    }

    pub fn records(&mut self, records: Records) {
        self.records = records;
    }

    pub fn music(&mut self, ctx: &egui::Context, music: Option<Music>) {
        if music.is_some() || self.speaker.is_some() {
            self.speaker(ctx).music(music.clone());
        }
        self.music = music;
    }

    pub fn effect(&mut self, ctx: &egui::Context, id: SoundId, at: i64) {
        self.speaker(ctx).effect(id, at);
    }

    pub fn arrived(&mut self, id: SoundId, bytes: Option<Arc<[u8]>>) {
        if let Some(speaker) = &self.speaker {
            speaker.sound(id, bytes);
        }
    }

    pub fn clock(&mut self, offset: i64) {
        self.offset = offset;
        if let Some(speaker) = &self.speaker {
            speaker.clock(offset);
        }
    }

    pub fn take_wanted(&self) -> Vec<SoundId> {
        self.speaker
            .as_ref()
            .map_or(Vec::new(), Speaker::take_wanted)
    }

    pub fn volume(&mut self, settings: &Settings) {
        let volume = Volume {
            music: settings.music,
            effects: settings.effects,
        };
        self.volume = Some(volume);
        if let Some(speaker) = &mut self.speaker {
            speaker.volume(volume);
        }
    }

    /// Fora da sala, silêncio, e os sons do mestre saem da memória.
    pub fn clear(&mut self) {
        *self = Self {
            offset: self.offset,
            volume: self.volume,
            ..Self::default()
        };
    }

    /// Guarda na sala o que acabou de ser lido.
    pub fn poll(&mut self, ctx: &egui::Context, cx: &Context) -> Vec<Ask> {
        let mut out = Vec::new();
        if let Some((picker, effect)) = &self.picking
            && let Some(paths) = picker.answers()
        {
            let effect = *effect;
            self.picking = None;
            self.read_files(ctx, paths, effect);
        }
        let Some((rx, left)) = &mut self.reading else {
            return out;
        };
        let mut arrived = Vec::new();
        while let Ok(read) = rx.try_recv() {
            *left = left.saturating_sub(1);
            arrived.push(read);
        }
        if *left == 0 {
            self.reading = None;
        }
        for read in arrived {
            match read {
                Ok((sound, bytes)) => {
                    cx.gm(&mut out, |t| t.add_sound(sound, &bytes));
                }
                Err(text) => out.push(Ask::Notice(text)),
            }
        }
        out
    }

    fn read_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, effect: bool) {
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        self.reading = Some((rx, paths.len()));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in paths {
                if tx.send(read(&path, effect)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
    }

    fn name(&self, id: SoundId) -> &str {
        let sound = self.records.sounds.iter().find(|s| s.id == id);
        sound.map_or("Som apagado", |s| s.name.as_str())
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        settings: &mut Settings,
        cx: &Context,
    ) -> Vec<Ask> {
        let mut out = Vec::new();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            if self.list.is_some() {
                self.list_form(ui, t, cx, &mut out);
                return;
            }
            ui.label(title("Som"));
            volumes(ui, t, settings);
            if self.speaker.as_ref().is_some_and(Speaker::is_silent) {
                let text = "Não achei uma saída de som neste computador. Tento de novo sozinho.";
                message(ui, Icon::Alert, t.warn, text);
            }
            if cx.host.is_some() {
                self.playing(ui, t, cx, &mut out);
                self.lists(ui, t, cx, &mut out);
                self.effects(ui, t, cx, &mut out);
                self.files(ui, t, cx, &mut out);
            } else {
                let text = match &self.music {
                    Some(m) if m.paused.is_none() => "O mestre está tocando uma música.",
                    Some(_) => "O mestre pausou a música.",
                    None => "Nenhuma música agora. O mestre escolhe o que toca.",
                };
                ui.add_space(space::S);
                ui.label(RichText::new(text).color(t.muted));
            }
            ui.add_space(space::XXL);
        });
        self.ask(ui, t, cx, &mut out);
        out
    }

    fn playing(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(music) = self.music.clone() else {
            return;
        };
        ui.add_space(space::M);
        t.raised_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let paused = music.paused.is_some();
            let state = if paused { "Em pausa" } else { "Tocando agora" };
            ui.label(RichText::new(state).small().color(t.muted));
            ui.add(Label::new(bold(self.name(music.track))).truncate());
            let now = chrono::Utc::now().timestamp_millis();
            let at = music.paused.map_or(now - music.started, i64::from);
            let at = at.clamp(0, i64::from(music.millis));
            let mut second = at / 1000;
            // O trilho tem a cor do cartão; aqui ele precisa aparecer.
            ui.visuals_mut().widgets.inactive.bg_fill = t.hover;
            ui.spacing_mut().slider_width = (ui.available_width() - 120.0).clamp(80.0, 420.0);
            ui.horizontal(|ui| {
                let slider = Slider::new(&mut second, 0..=i64::from(music.millis) / 1000);
                let slider = ui.add(slider.show_value(false).update_while_editing(false));
                ui.ctx().accesskit_node_builder(slider.id, |node| {
                    node.set_label("Ponto da música, em segundos");
                });
                // Arrastar mudaria a música de todo mundo a cada quadro: vale só ao soltar.
                let id = slider.id;
                if slider.dragged() {
                    ui.data_mut(|d| d.insert_temp(id, second));
                }
                let dragged = ui.data(|d| d.get_temp::<i64>(id));
                let to = if slider.drag_stopped() {
                    ui.data_mut(|d| d.remove_temp::<i64>(id));
                    dragged
                } else {
                    (slider.changed() && !slider.dragged()).then_some(second)
                };
                if let Some(to) = to {
                    let to = (to * 1000) as u32;
                    cx.gm(out, |t| {
                        t.with_player(|p, now| p.seek(to, now));
                        Ok(())
                    });
                }
                let shown = dragged.map_or(at, |s| s * 1000);
                let text = format!("{} / {}", clock(shown), clock(music.millis.into()));
                ui.label(RichText::new(text).color(t.muted));
            });
            ui.horizontal(|ui| {
                let toggle = if paused {
                    (Icon::Play, "Continuar")
                } else {
                    (Icon::Pause, "Pausar")
                };
                if Btn::icon_only(Icon::Previous, "Música anterior")
                    .show(ui, t)
                    .clicked()
                {
                    cx.gm(out, |t| {
                        t.with_player(|p, now| p.skip(false, now));
                        Ok(())
                    });
                }
                if Btn::icon_only(toggle.0, toggle.1).show(ui, t).clicked() {
                    cx.gm(out, |t| {
                        t.with_player(|p, now| if paused { p.resume(now) } else { p.pause(now) });
                        Ok(())
                    });
                }
                if Btn::icon_only(Icon::Next, "Próxima música")
                    .show(ui, t)
                    .clicked()
                {
                    cx.gm(out, |t| {
                        t.with_player(|p, now| p.skip(true, now));
                        Ok(())
                    });
                }
                if Btn::icon_only(Icon::Stop, "Parar a música")
                    .show(ui, t)
                    .clicked()
                {
                    cx.gm(out, |t| {
                        t.stop_music();
                        Ok(())
                    });
                }
            });
            if !paused {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        });
    }

    fn lists(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        heading(ui, "Listas de música");
        let songs = self.records.sounds.iter().any(|s| !s.effect);
        for list in self.records.lists.clone() {
            ui.push_id(list.id, |ui| {
                row(ui, t, |ui| {
                    if Btn::icon_only(Icon::Trash, "Apagar lista")
                        .show(ui, t)
                        .clicked()
                    {
                        self.doomed = Some(Doomed::List(list.id, list.name.clone()));
                    }
                    if Btn::icon_only(Icon::Pencil, "Editar lista")
                        .show(ui, t)
                        .clicked()
                    {
                        self.list = Some(list.clone());
                    }
                    let play = Btn::new(Kind::Secondary, "Tocar").icon(Icon::Play);
                    let on = self.records.playing == Some(list.id);
                    if play.selected(on).show(ui, t).clicked() {
                        cx.gm(out, |t| t.play(list.id, None));
                    }
                    left(ui, |ui| {
                        ui.add(Label::new(bold(&list.name)).truncate());
                        let n = list.tracks.len();
                        let text = if n == 1 {
                            "1 música".into()
                        } else {
                            format!("{n} músicas")
                        };
                        ui.add(Label::new(RichText::new(text).color(t.muted)).truncate());
                    });
                });
            });
        }
        if songs {
            let new = Btn::new(Kind::Secondary, "Nova lista").icon(Icon::Plus);
            if new.show(ui, t).clicked() {
                self.list = Some(Playlist::new());
            }
        } else {
            let text = "Adicione músicas abaixo para montar a primeira lista.";
            ui.label(RichText::new(text).color(t.muted));
        }
    }

    fn effects(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let effects: Vec<_> = self.records.sounds.iter().filter(|s| s.effect).collect();
        if effects.is_empty() {
            return;
        }
        heading(ui, "Efeitos");
        ui.label(RichText::new("Um clique toca para todos na mesa.").color(t.muted));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            for sound in effects {
                ui.push_id(sound.id, |ui| {
                    let play = Btn::new(Kind::Secondary, &sound.name).icon(Icon::Volume);
                    if play.show(ui, t).clicked() {
                        cx.gm(out, |t| t.play_effect(sound.id));
                    }
                });
            }
        });
    }

    fn files(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        heading(ui, "Arquivos da sala");
        ui.add(Label::new(RichText::new(RIGHTS).color(t.muted)).wrap());
        let busy = self.picking.is_some() || self.reading.is_some();
        ui.horizontal_wrapped(|ui| {
            for (name, effect) in [("Adicionar músicas", false), ("Adicionar efeitos", true)] {
                let add = Btn::new(Kind::Secondary, name)
                    .icon(Icon::Plus)
                    .enabled(!busy);
                if add.show(ui, t).clicked() && !busy {
                    let picker = Picker::new(
                        ui.ctx(),
                        native::Ask::Many,
                        "Escolher sons",
                        "Sons",
                        "*.mp3;*.m4a;*.wav;*.flac",
                    );
                    self.picking = Some((picker, effect));
                }
            }
            if let Some((_, left)) = &self.reading {
                let text = format!("Conferindo, faltam {left}…");
                ui.label(RichText::new(text).color(t.muted));
            }
        });
        if self.records.sounds.is_empty() {
            let text = "MP3, M4A, WAV ou FLAC, até 20 MB cada. Dá para escolher vários de uma vez.";
            empty_state(ui, t, Icon::Music, "Nenhum som na sala", text);
            return;
        }
        for sound in self.records.sounds.clone() {
            ui.push_id(("file", sound.id), |ui| self.file(ui, t, &sound, cx, out));
        }
    }

    fn file(&mut self, ui: &mut Ui, t: &Tokens, sound: &Sound, cx: &Context, out: &mut Vec<Ask>) {
        if let Some(edited) = self.renaming.as_mut().filter(|r| r.id == sound.id) {
            let mut done = None;
            t.raised_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                field(ui, &mut edited.name, "Nome do som", MAX_NAME);
                let kinds = [(false, "Música", "Música"), (true, "Efeito", "Efeito")];
                segmented(ui, t, &mut edited.effect, &kinds);
                done = save_or_cancel(ui, t);
            });
            let edited = edited.clone();
            match done {
                Some(true) => {
                    let saved = cx.gm(out, |t| {
                        t.edit_sound(edited.id, &edited.name, edited.effect)
                    });
                    if saved.is_some() {
                        self.renaming = None;
                    }
                }
                Some(false) => self.renaming = None,
                None => {}
            }
            return;
        }
        row(ui, t, |ui| {
            if Btn::icon_only(Icon::Trash, "Apagar som")
                .show(ui, t)
                .clicked()
            {
                self.doomed = Some(Doomed::Sound(sound.id, sound.name.clone()));
            }
            if Btn::icon_only(Icon::Pencil, "Editar som")
                .show(ui, t)
                .clicked()
            {
                self.renaming = Some(sound.clone());
            }
            let trying = self.trying == Some(sound.id)
                && self.speaker.as_ref().is_some_and(Speaker::previewing);
            let (icon, name) = if trying {
                (Icon::Stop, "Parar de ouvir")
            } else {
                (Icon::Play, "Ouvir só aqui")
            };
            if Btn::icon_only(icon, name).show(ui, t).clicked() {
                let bytes = if trying {
                    None
                } else {
                    let found = cx.gm(out, |t| Ok(t.sound_bytes(sound.id)?));
                    found.flatten().map(Arc::from)
                };
                self.trying = bytes.is_some().then_some(sound.id);
                self.speaker(ui.ctx()).preview(bytes);
            }
            left(ui, |ui| {
                ui.add(Label::new(bold(&sound.name)).truncate());
                let kind = if sound.effect { "efeito" } else { "música" };
                let text = format!("{kind}, {}", clock(sound.millis.into()));
                ui.add(Label::new(RichText::new(text).color(t.muted)).truncate());
            });
        });
    }

    fn list_form(&mut self, ui: &mut Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(list) = &mut self.list else { return };
        ui.label(title("Lista de música"));
        field(ui, &mut list.name, "Nome da lista", MAX_NAME);
        ui.label(bold("Quando acabar"));
        let options = [
            (Repeat::All, "Repetir a lista", "Lista"),
            (Repeat::One, "Repetir a música", "Música"),
            (Repeat::Off, "Parar", "Parar"),
        ];
        segmented(ui, t, &mut list.repeat, &options);
        ui.checkbox(&mut list.shuffled, "Ordem sorteada");
        ui.horizontal(|ui| {
            let mut seconds = f32::from(list.fade) / 1000.0;
            let most = f32::from(MAX_FADE) / 1000.0;
            ui.label("Transição entre músicas");
            let drag = DragValue::new(&mut seconds).range(0.0..=most).speed(0.1);
            if ui
                .add(
                    drag.suffix(" s")
                        .custom_formatter(|n, _| format!("{n:.1}").replace('.', ","))
                        .custom_parser(|s| s.replace(',', ".").trim().parse().ok()),
                )
                .changed()
            {
                list.fade = (seconds * 1000.0) as u16;
            }
        });
        ui.add_space(space::S);
        ui.label(bold("Músicas"));
        let songs: Vec<_> = self.records.sounds.iter().filter(|s| !s.effect).collect();
        let (mut gone, mut up) = (None, None);
        for (i, id) in list.tracks.iter().enumerate() {
            ui.push_id(i, |ui| {
                row(ui, t, |ui| {
                    if Btn::icon_only(Icon::Close, "Tirar da lista")
                        .show(ui, t)
                        .clicked()
                    {
                        gone = Some(i);
                    }
                    let raise = Btn::new(Kind::Ghost, "Subir").enabled(i > 0);
                    if raise.show(ui, t).clicked() && i > 0 {
                        up = Some(i);
                    }
                    left(ui, |ui| {
                        let name = songs.iter().find(|s| s.id == *id);
                        let name = name.map_or("Som apagado", |s| s.name.as_str());
                        ui.add(Label::new(format!("{}. {name}", i + 1)).truncate());
                    });
                });
            });
        }
        if let Some(i) = gone {
            list.tracks.remove(i);
        }
        if let Some(i) = up {
            list.tracks.swap(i, i - 1);
        }
        let left: Vec<_> = songs
            .iter()
            .filter(|s| !list.tracks.contains(&s.id))
            .collect();
        if !left.is_empty() {
            ui.label(RichText::new("Clique para pôr na lista:").color(t.muted));
            let mut add = Vec::new();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                for sound in &left {
                    let put = Btn::new(Kind::Ghost, &sound.name).icon(Icon::Plus);
                    if ui.push_id(sound.id, |ui| put.show(ui, t)).inner.clicked() {
                        add.push(sound.id);
                    }
                }
            });
            if left.len() > 1 && Btn::new(Kind::Ghost, "Pôr todas").show(ui, t).clicked() {
                add.extend(left.iter().map(|s| s.id));
            }
            list.tracks.extend(add);
        }
        ui.add_space(space::S);
        match save_or_cancel(ui, t) {
            Some(true) => {
                let list = list.clone();
                if cx.gm(out, |t| t.save_playlist(list)).is_some() {
                    self.list = None;
                }
            }
            Some(false) => self.list = None,
            None => {}
        }
    }

    fn ask(&mut self, ui: &Ui, t: &Tokens, cx: &Context, out: &mut Vec<Ask>) {
        let Some(doomed) = self.doomed.clone() else {
            return;
        };
        let (name, detail, yes) = match &doomed {
            Doomed::Sound(_, name) => (
                name,
                "O som sai da sala e das listas. O arquivo original continua no seu computador.",
                "Apagar som",
            ),
            Doomed::List(_, name) => (name, "As músicas continuam na sala.", "Apagar lista"),
        };
        let heading = format!("Apagar “{name}”?");
        let Some(answer) = confirm(ui.ctx(), t, &heading, detail, yes) else {
            return;
        };
        self.doomed = None;
        if answer {
            cx.gm(out, |t| match doomed {
                Doomed::Sound(id, _) => t.delete_sound(id),
                Doomed::List(id, _) => t.delete_playlist(id),
            });
        }
    }
}

fn heading(ui: &mut Ui, name: &str) {
    ui.add_space(space::L);
    ui.label(bold(name));
}

/// Cada pessoa escolhe o seu, e vale para todas as salas.
pub fn volumes(ui: &mut Ui, t: &Tokens, settings: &mut Settings) {
    ui.label(RichText::new("O volume é só seu; ninguém mais percebe.").color(t.muted));
    let width = ui.text_style_height(&egui::TextStyle::Body) * 5.0;
    let height = ui.spacing().interact_size.y;
    for (name, value) in [
        ("Música", &mut settings.music),
        ("Efeitos", &mut settings.effects),
    ] {
        ui.horizontal(|ui| {
            let size = vec2(width, height);
            let middle = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, middle, |ui| {
                ui.set_min_size(size);
                ui.label(name);
            });
            let slider = Slider::new(value, 0.0..=1.0).step_by(0.05);
            let slider = slider
                .custom_formatter(|n, _| format!("{:.0}%", n * 100.0))
                .custom_parser(|s| {
                    s.trim_end_matches('%')
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .map(|n| n / 100.0)
                });
            let slider = ui.add(slider);
            ui.ctx().accesskit_node_builder(slider.id, |node| {
                node.set_label(format!("Volume: {name}"));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_shown_in_minutes() {
        assert_eq!(clock(-5), "0:00");
        assert_eq!(clock(65_900), "1:05");
        assert_eq!(clock(3_600_000), "60:00");
    }

    #[test]
    fn bad_files_are_refused_with_their_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Trovão.mp3");
        std::fs::write(&file, b"MZ nada disso").unwrap();
        let error = read(&file, true).unwrap_err();
        assert!(error.contains("Trovão") && error.contains("MP3"), "{error}");
        assert!(read(&dir.path().join("sumiu.wav"), true).is_err());
    }
}
