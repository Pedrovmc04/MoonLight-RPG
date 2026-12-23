//! Modo local do mestre. A cena real continua recebendo as ações dos jogadores.
//! Nenhuma ação deste mapa é encaminhada à sessão da mesa.
use super::*;
use crate::widgets::{Btn, Kind, bold, inline_icon};
use eframe::egui::{CentralPanel, Frame, Label, Panel, RichText};
use moonlight_core::table::Simulation;

pub struct Playtest {
    trial: Simulation,
    pub(crate) board: Board,
    actor: TokenId,
    error: Option<String>,
}

impl Playtest {
    pub fn new(host: &HostSession, actor: TokenId) -> Result<Self, GmError> {
        let trial = host.table(|table| table.simulate(actor))?;
        let mut test = Self {
            trial,
            board: Board::default(),
            actor,
            error: None,
        };
        test.refresh();
        test.center();
        Ok(test)
    }

    fn refresh(&mut self) {
        for update in self.trial.updates() {
            self.board.received(update);
        }
    }

    fn center(&mut self) {
        self.board.turn_to(Tool::Select);
        self.board.selected = [self.actor].into();
        self.board.focus_map = true;
        if let Some(token) = self.board.tokens.get(&self.actor) {
            let side = self
                .board
                .scene
                .as_ref()
                .map_or(70., |s| s.grid.side() as f32);
            self.board.camera = Some(Camera {
                center: point(token.at),
                zoom: self
                    .board
                    .camera
                    .map_or((52. / side).clamp(0.2, 2.), |c| c.zoom),
            });
        }
    }

    fn apply(&mut self, ask: Ask) {
        let result = match ask {
            Ask::Act(Action::MoveToken { token, to }) if token == self.actor => {
                self.trial.move_to(to)
            }
            Ask::Act(Action::UseDoor(door)) => self.trial.use_door(door),
            Ask::Act(Action::Ping(at)) => {
                self.board
                    .pinged(at, self.board.token_name(self.actor).to_owned());
                return;
            }
            _ => return,
        };
        self.board.rejected();
        self.error = result.err().map(|e| e.to_string());
        if self.error.is_none() {
            self.refresh();
        }
    }

    /// Retorna verdadeiro para voltar à mesa real, sem confirmar ou gravar o teste.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        host: &HostSession,
        sheets: &Sheets,
        live: &mut Board,
    ) -> bool {
        if live.scene.as_ref().map(|s| (s.id, s.map))
            != self.board.scene.as_ref().map(|s| (s.id, s.map))
        {
            return true;
        }
        let compact = ui.available_width() < 680.;
        let mut leave = !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let frame = Frame::new()
            .fill(t.surface)
            .inner_margin(vec2(space::M, space::S));
        Panel::top("trial-header").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if compact {
                        "Voltar"
                    } else {
                        "Voltar ao mestre"
                    };
                    leave |= Btn::new(Kind::Primary, label)
                        .icon(Icon::Back)
                        .show(ui, t)
                        .on_hover_text("Encerrar a simulação (Esc)")
                        .clicked();
                    let reset = if compact {
                        Btn::icon_only(Icon::Undo, "Reiniciar")
                    } else {
                        Btn::new(Kind::Secondary, "Reiniciar").icon(Icon::Undo)
                    };
                    if reset
                        .show(ui, t)
                        .on_hover_text("Recomeçar da posição atual na mesa real")
                        .clicked()
                    {
                        match Self::new(host, self.actor) {
                            Ok(fresh) => *self = fresh,
                            Err(e) => self.error = Some(e.to_string()),
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        inline_icon(ui, Icon::Play, t.accent_text);
                        ui.label(bold("Simulação").color(t.accent_text));
                        ui.separator();
                        ui.add(Label::new(bold(self.board.token_name(self.actor))).truncate());
                    });
                });
            });
        });
        Panel::bottom("trial-tools")
            .frame(frame)
            .show(ui, |ui| self.tools(ui, t, compact));
        if leave {
            return true;
        }
        let player = Context {
            host: None,
            connected: false,
            combat_visible: false,
            sheets,
            people: &[],
        };
        let mut actions = Vec::new();
        CentralPanel::no_frame().show(ui, |ui| {
            // As texturas já carregadas são as mesmas. A máscara opaca, os controles,
            // a câmera e a lista de entidades pertencem ao tabuleiro de jogador.
            std::mem::swap(&mut live.tiles, &mut self.board.tiles);
            std::mem::swap(&mut live.images, &mut self.board.images);
            self.board.show_map(ui, t, &player, &mut actions);
            std::mem::swap(&mut live.images, &mut self.board.images);
            std::mem::swap(&mut live.tiles, &mut self.board.tiles);
        });
        for ask in actions {
            self.apply(ask);
            ui.ctx().request_repaint();
        }
        false
    }

    fn tools(&mut self, ui: &mut Ui, t: &Tokens, compact: bool) {
        let walls = "Em Configurar cena, ligue a visão para testar as paredes.";
        let help = "Arraste ou use as setas. As mudanças ficam só aqui.";
        ui.horizontal(|ui| {
            for (tool, icon, hint) in [
                (Tool::Select, Icon::Pointer, "Mover personagem"),
                (Tool::Ruler, Icon::Ruler, "Medir distância"),
            ] {
                if Btn::icon_only(icon, hint)
                    .selected(self.board.tool == tool)
                    .show(ui, t)
                    .clicked()
                {
                    self.board.turn_to(tool);
                    self.board.focus_map = true;
                }
            }
            if Btn::icon_only(Icon::Pin, "Centralizar no personagem")
                .show(ui, t)
                .clicked()
            {
                self.center();
            }
            if Btn::icon_only(Icon::Fit, "Ver o mapa inteiro")
                .show(ui, t)
                .clicked()
            {
                self.board.fit();
            }
            ui.separator();
            let vision = self.board.scene.as_ref().is_some_and(|s| s.light.is_some());
            let label = if vision {
                "Visão dinâmica"
            } else {
                "Visão dinâmica desligada"
            };
            let color = if vision { t.success } else { t.warn };
            inline_icon(ui, Icon::Eye, color);
            ui.add(Label::new(RichText::new(label).color(color)).truncate())
                .on_hover_text(walls);
            if !compact {
                ui.separator();
                ui.add(Label::new(RichText::new(help).color(t.muted)).truncate());
            }
        });
        if let Some(error) = &self.error {
            ui.horizontal_wrapped(|ui| {
                inline_icon(ui, Icon::Alert, t.warn);
                ui.label(RichText::new(error).color(t.warn));
            });
        }
    }
}
