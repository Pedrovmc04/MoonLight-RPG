//! Pasta do que a pessoa cria: trazer os arquivos antigos, mostrar, abrir e mudar.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
};

use eframe::egui::{Context, Label, ProgressBar, RichText, ScrollArea, Ui};
use moonlight_core::folders::{
    Brought, Destination, Folders, Place, copy_all, destination, explain,
};

use crate::{
    design::{COLUMN, Tokens, space},
    icons::Icon,
    native::{Picker, open_folder},
    widgets::{Btn, Kind, bold, dialog, dialog_buttons, message, title},
};

enum Step {
    At(usize, usize),
    /// Lugar atualizado e o que não veio.
    Brought(Box<Place>, Result<Vec<String>, String>),
    /// Pasta que já existia no destino e ganhou outro nome.
    Copied(Folders, Result<Option<PathBuf>, String>),
}

struct Work {
    steps: Receiver<Step>,
    at: (usize, usize),
    heading: &'static str,
}

pub struct Files {
    place: Place,
    /// Nome da pasta do MoonLight dentro de outra.
    name: String,
    /// Onde a versão anterior guardava tudo.
    old: Vec<PathBuf>,
    work: Option<Work>,
    choosing: Option<Picker>,
    /// O destino já tem arquivos: a pessoa decide.
    taken: Option<(Folders, usize)>,
    /// A pasta mudou em um diálogo, e quem usa os arquivos ainda não sabe.
    settled: bool,
    /// A cópia inicial parou; a tela espera uma decisão.
    stuck: Option<String>,
    /// Arquivos que não vieram, com o motivo.
    pub problems: Vec<String>,
    good: Option<String>,
    /// A resposta acabou de chegar e pode estar fora da vista.
    reveal: bool,
    error: Option<String>,
}

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    }
}

fn summary(b: &Brought) -> String {
    let parts = [
        count(b.rooms, "sala", "salas"),
        count(b.sheets, "ficha", "fichas"),
        count(b.templates, "modelo", "modelos"),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl Files {
    pub fn new(ctx: &Context, mut place: Place, name: String, old: Vec<PathBuf>) -> Self {
        let error = place
            .remember()
            .err()
            .map(|e| format!("A pasta em uso não foi anotada. {}", explain(&e)));
        let mut files = Self {
            place,
            name,
            old,
            work: None,
            choosing: None,
            taken: None,
            settled: false,
            stuck: None,
            problems: Vec::new(),
            good: None,
            reveal: false,
            error,
        };
        if files.place.forgot {
            files.problems.push(
                "A lista de pastas estava ilegível e recomeçou. Se você usava outra pasta, escolha de novo em Configurações, Arquivos.".into(),
            );
        }
        if files.place.has_pending(&files.old) {
            files.bring(ctx);
        }
        files
    }

    pub fn folders(&self) -> Folders {
        self.place.folders()
    }

    /// Copiando, ou à espera de uma decisão: o resto do aplicativo aguarda.
    pub fn busy(&self) -> bool {
        self.work.is_some() || self.stuck.is_some()
    }

    fn start(
        &mut self,
        ctx: &Context,
        heading: &'static str,
        run: impl FnOnce(&dyn Fn(Step)) + Send + 'static,
    ) {
        let (tx, steps) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            run(&|step| {
                let _ = tx.send(step);
                ctx.request_repaint();
            });
        });
        self.work = Some(Work {
            steps,
            at: (0, 0),
            heading,
        });
    }

    fn bring(&mut self, ctx: &Context) {
        self.stuck = None;
        let (mut place, old) = (self.place.clone(), self.old.clone());
        self.start(ctx, "Trazendo seus arquivos", move |send| {
            let done = place.bring(&old, |at, of| send(Step::At(at, of)));
            send(Step::Brought(
                Box::new(place),
                done.map_err(|e| explain(&e)),
            ));
        });
    }

    fn change(&mut self, ctx: &Context, to: Folders) {
        let from = self.folders();
        self.start(ctx, "Copiando para a pasta nova", move |send| {
            let done = copy_all(&from, &to, |at, of| send(Step::At(at, of)));
            send(Step::Copied(to, done));
        });
    }

    /// Passa a usar a pasta, que já está pronta.
    fn adopt(&mut self, to: Folders, good: String) -> bool {
        match self.place.choose(to.root) {
            Ok(()) => {
                self.good = Some(good);
                true
            }
            Err(e) => {
                self.error = Some(format!("A pasta não mudou. {}", explain(&e)));
                false
            }
        }
    }

    /// Anota a pasta depois da primeira gravação.
    pub fn remember(&mut self) {
        if let Err(e) = self.place.remember() {
            self.error = Some(format!("A pasta em uso não foi anotada. {}", explain(&e)));
        }
    }

    /// Devolve `true` quando a pasta mudou ou recebeu arquivos: tudo precisa ser relido.
    pub fn poll(&mut self, ctx: &Context) -> bool {
        let mut changed = std::mem::take(&mut self.settled);
        while let Some(step) = self.work.as_ref().and_then(|w| w.steps.try_recv().ok()) {
            match step {
                Step::At(at, of) => {
                    if let Some(work) = &mut self.work {
                        work.at = (at, of);
                    }
                }
                Step::Brought(place, done) => {
                    self.work = None;
                    self.place = *place;
                    changed = true;
                    match done {
                        Ok(problems) => self.problems = problems,
                        Err(why) => self.stuck = Some(why),
                    }
                }
                Step::Copied(to, done) => {
                    self.work = None;
                    self.reveal = true;
                    let before = self.folders().root;
                    match done {
                        Ok(aside) => {
                            let mut good = format!(
                                "Tudo foi copiado e conferido. A pasta de antes continua em {}, e o programa não mexe mais nela.",
                                before.display()
                            );
                            if let Some(aside) = aside {
                                good += &format!(
                                    " O que já estava no destino foi para {}.",
                                    aside.display()
                                );
                            }
                            changed |= self.adopt(to, good);
                        }
                        Err(why) => {
                            self.error = Some(format!("A pasta não mudou. {why}"));
                        }
                    }
                }
            }
        }
        if let Some(answer) = self.choosing.as_ref().and_then(Picker::answer) {
            self.choosing = None;
            if let Some(picked) = answer {
                changed |= self.picked(ctx, &picked);
            }
        }
        changed
    }

    fn picked(&mut self, ctx: &Context, picked: &Path) -> bool {
        (self.good, self.error) = (None, None);
        let from = self.folders();
        match destination(&from, picked, &self.name) {
            Err(why) => self.refuse(why),
            Ok((to, Destination::Taken(rooms))) => self.taken = Some((to, rooms)),
            Ok((to, Destination::Free)) => {
                if let Err(e) = to.check() {
                    self.refuse(explain(&e));
                } else if from.root.exists() {
                    self.stuck = None;
                    self.change(ctx, to);
                } else {
                    return self.settle(ctx, to);
                }
            }
        }
        false
    }

    fn refuse(&mut self, why: String) {
        if self.stuck.is_some() {
            self.stuck = Some(why);
        } else {
            self.error = Some(why);
        }
    }

    /// Muda sem copiar nada: ou não há o que levar, ou a pessoa quer o que já está lá.
    fn settle(&mut self, ctx: &Context, to: Folders) -> bool {
        let good = format!("A pasta agora é {}.", to.root.display());
        let changed = self.adopt(to, good);
        if changed {
            self.stuck = None;
            if self.place.has_pending(&self.old) {
                self.bring(ctx);
            }
        }
        changed
    }

    fn choose(&mut self, ctx: &Context) {
        if self.choosing.is_none() {
            self.choosing = Some(Picker::folder(
                ctx,
                "Pasta para os arquivos do MoonLight-RPG",
            ));
        }
    }

    fn open(&mut self, path: &Path) {
        // Antes da primeira gravação ela ainda não existe.
        let done = std::fs::create_dir_all(path).and_then(|()| open_folder(path));
        if let Err(e) = done {
            self.error = Some(explain(&e));
        }
    }

    /// Tela inteira enquanto a cópia anda ou espera uma decisão.
    pub fn wait(&mut self, ui: &mut Ui, t: &Tokens) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(COLUMN.min(ui.available_width()));
            ui.add_space(space::XL);
            if let Some(work) = &self.work {
                ui.label(title(work.heading));
                let text = "Cada arquivo é copiado e conferido. Os originais ficam onde estão. Se o programa fechar no meio, ele continua na próxima vez.";
                ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
                ui.add_space(space::M);
                let (at, of) = work.at;
                let part = at.saturating_sub(1) as f32 / of.max(1) as f32;
                let mut bar = ProgressBar::new(part);
                if of > 0 {
                    bar = bar.text(format!("{at} de {of}"));
                }
                ui.add(bar);
                return;
            }
            let Some(why) = self.stuck.clone() else {
                return;
            };
            ui.label(title("Seus arquivos ainda não vieram"));
            message(ui, Icon::Alert, t.error, why);
            ui.add_space(space::S);
            let root = self.folders().root;
            let text = format!(
                "Nada foi perdido: o que você já tinha continua onde estava. A pasta nova seria {}.",
                root.display()
            );
            ui.add(Label::new(text).wrap());
            ui.add_space(space::M);
            ui.horizontal_wrapped(|ui| {
                if Btn::new(Kind::Primary, "Tentar de novo").show(ui, t).clicked() {
                    self.bring(ui.ctx());
                }
                let choose = Btn::new(Kind::Secondary, "Escolher outra pasta");
                if choose.show(ui, t).clicked() {
                    self.choose(ui.ctx());
                }
                if Btn::new(Kind::Ghost, "Agora não").show(ui, t).clicked() {
                    self.stuck = None;
                    self.problems = vec![
                        "Seus arquivos de antes ainda não vieram. O programa tenta de novo na próxima abertura.".into(),
                    ];
                }
            });
        });
        self.ask(ui.ctx(), t);
    }

    /// Avisos para a tela inicial.
    pub fn home(&mut self, ui: &mut Ui, t: &Tokens) {
        let root = self.folders().root;
        if self.place.missing() {
            let text = format!(
                "A pasta {} não foi encontrada, então suas salas não aparecem. Se ela está em outro disco ou no OneDrive, ligue-o e abra o programa de novo.",
                root.display()
            );
            message(ui, Icon::Alert, t.error, text);
            if Btn::new(Kind::Secondary, "Escolher outra pasta")
                .show(ui, t)
                .clicked()
            {
                self.choose(ui.ctx());
            }
            ui.add_space(space::S);
        }
        if let Some(notice) = self.place.notice().filter(|n| n.any()).cloned() {
            let (mut open, mut close) = (false, false);
            t.raised_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(bold("Seus arquivos têm uma pasta nova"));
                let from: Vec<_> = notice.from.iter().map(|p| p.display().to_string()).collect();
                let text = format!(
                    "Copiados e conferidos: {}.\nAgora ficam em {}\nOs originais continuam em {}\nO programa não mexe mais neles.",
                    summary(&notice),
                    root.display(),
                    from.join(" e ")
                );
                ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
                ui.horizontal_wrapped(|ui| {
                    open = Btn::new(Kind::Secondary, "Abrir pasta").show(ui, t).clicked();
                    close = Btn::new(Kind::Ghost, "Entendi").show(ui, t).clicked();
                });
            });
            ui.add_space(space::S);
            if open {
                self.open(&root);
            }
            if close && let Err(e) = self.place.dismiss() {
                self.error = Some(explain(&e));
            }
        }
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        }
        if let Some(good) = &self.good {
            message(ui, Icon::Check, t.success, good);
        }
        self.ask(ui.ctx(), t);
    }

    /// Seção das configurações.
    pub fn section(&mut self, ui: &mut Ui, t: &Tokens) {
        let root = self.folders().root;
        describe(ui, t, &root);
        ui.horizontal_wrapped(|ui| {
            if Btn::new(Kind::Secondary, "Abrir pasta")
                .show(ui, t)
                .clicked()
            {
                self.open(&root);
            }
            let change = Btn::new(Kind::Secondary, "Mudar pasta").enabled(self.choosing.is_none());
            if change.show(ui, t).clicked() {
                self.choose(ui.ctx());
            }
        });
        if let Some(error) = &self.error {
            message(ui, Icon::Alert, t.error, error);
        }
        if let Some(good) = &self.good {
            message(ui, Icon::Check, t.success, good);
        }
        if std::mem::take(&mut self.reveal) {
            ui.scroll_to_cursor(None);
        }
        ui.add_space(space::XL);
        self.ask(ui.ctx(), t);
    }

    fn ask(&mut self, ctx: &Context, t: &Tokens) {
        let Some((to, rooms)) = &self.taken else {
            return;
        };
        let to = to.clone();
        let there = count(*rooms, "sala", "salas").unwrap_or("nenhuma sala".into());
        let (choice, close) = dialog(ctx, "pasta-ocupada", "Já há arquivos nesta pasta", |ui| {
            let text = format!(
                "{} já existe, com {there}. Você pode passar a usar o que está lá, ou levar os seus arquivos de agora: nesse caso, a pasta que está lá muda de nome e nada é apagado.",
                to.root.display()
            );
            ui.add(Label::new(text).wrap());
            dialog_buttons(ui, |ui| {
                let bring = Btn::new(Kind::Primary, "Levar os meus")
                    .show(ui, t)
                    .clicked();
                let theirs = Btn::new(Kind::Secondary, "Usar os de lá")
                    .show(ui, t)
                    .clicked();
                let no = Btn::new(Kind::Ghost, "Cancelar").show(ui, t).clicked();
                (bring, theirs, no)
            })
        });
        let (bring, theirs, no) = choice;
        if bring || theirs || no || close {
            self.taken = None;
        }
        if bring {
            self.stuck = None;
            self.change(ctx, to);
        } else if theirs {
            self.settled = self.settle(ctx, to);
        }
    }
}

/// O que há na pasta e onde ela está.
fn describe(ui: &mut Ui, t: &Tokens, root: &Path) {
    ui.label(bold("Arquivos"));
    ui.add_space(space::XS);
    let text = "O que você cria fica nesta pasta: salas em Mesas, suas fichas em Fichas e seus modelos em Modelos.";
    ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
    ui.add(
        Label::new(root.display().to_string())
            .wrap()
            .selectable(true),
    );
    if root.to_string_lossy().contains("OneDrive") {
        let text = "Esta pasta está no OneDrive. Saia da sala e espere o OneDrive terminar antes de abri-la em outro computador.";
        ui.add(Label::new(RichText::new(text).color(t.muted)).wrap());
    }
}

/// A mesma seção dentro de uma sala, onde a pasta não pode mudar.
pub fn section_in_room(ui: &mut Ui, t: &Tokens, root: &Path) -> Option<String> {
    describe(ui, t, root);
    let open = Btn::new(Kind::Secondary, "Abrir pasta").show(ui, t);
    let text = "Para mudar a pasta, saia da sala.";
    ui.label(RichText::new(text).color(t.muted));
    ui.add_space(space::XL);
    open.clicked()
        .then(|| open_folder(root).err().map(|e| explain(&e)))
        .flatten()
}
