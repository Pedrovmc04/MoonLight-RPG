//! Aparência das pastas da mesa. As chaves salvas independem da ordem e dos nomes exibidos.
use std::{collections::BTreeSet, path::Path};

use eframe::egui::{
    self, Color32, Label, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, Vec2, vec2,
};
use moonlight_core::{
    docs::{self, FolderStyle, FolderStyles, MAX_FOLDER},
    folders::documents as local,
    net::HostSession,
};

use crate::{
    design::{self, Tokens, radius, space},
    icons::{self, Icon},
    settings_view::swatch,
    widgets::{Btn, Kind, bold, dialog, dialog_buttons, field, message},
};

const ICONS: &[(&str, Icon, &str)] = &[
    ("", Icon::Folder, "Pasta"),
    ("book", Icon::Book, "Livro"),
    ("map", Icon::Map, "Mapa"),
    ("castle", Icon::Castle, "Castelo"),
    ("mountains", Icon::Mountains, "Montanhas"),
    ("pin", Icon::Pin, "Local"),
    ("door", Icon::Door, "Porta"),
    ("moon", Icon::Moon, "Lua"),
    ("person", Icon::Person, "Personagem"),
    ("people", Icon::People, "Grupo"),
    ("monster", Icon::Monster, "Monstro"),
    ("skull", Icon::Skull, "Caveira"),
    ("swords", Icon::Swords, "Combate"),
    ("shield", Icon::Shield, "Escudo"),
    ("magic", Icon::Magic, "Magia"),
    ("potion", Icon::Potion, "Poção"),
    ("chest", Icon::Chest, "Tesouro"),
    ("key", Icon::Key, "Chave"),
    ("lock", Icon::Lock, "Cadeado"),
    ("eye", Icon::Eye, "Olho"),
    ("star", Icon::Star, "Estrela"),
    ("die", Icon::Die, "Dado"),
    ("image", Icon::Image, "Imagem"),
    ("music", Icon::Music, "Música"),
];

const COLORS: &[(&str, [u8; 3])] = &[
    ("Coral", [248, 114, 115]),
    ("Âmbar", [248, 184, 81]),
    ("Jade", [80, 202, 142]),
    ("Turquesa", [63, 195, 208]),
    ("Azul", [119, 164, 253]),
    ("Lilás", [182, 143, 255]),
    ("Rosa", [239, 127, 191]),
];

fn symbol(style: Option<&FolderStyle>) -> Icon {
    style
        .and_then(|s| ICONS.iter().find(|(id, _, _)| *id == s.icon))
        .map_or(Icon::Folder, |(_, icon, _)| *icon)
}

pub fn paint(ui: &Ui, t: &Tokens, rect: Rect, style: Option<&FolderStyle>) {
    let color = style
        .and_then(|s| s.color)
        .map_or(t.muted, |[r, g, b]| Color32::from_rgb(r, g, b));
    // Mantém inclusive preto no tema escuro e branco no tema claro, sem trocar o tom.
    if design::contrast(color, t.surface) < 2.5 {
        ui.painter()
            .rect_filled(rect.expand(2.), radius::M, design::on_color(color));
    }
    icons::paint(ui.painter(), rect, symbol(style), color);
}

fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

#[derive(Default)]
pub struct Editor {
    name: String,
    existing: bool,
    focused: bool,
    style: FolderStyle,
    hex: String,
    error: Option<String>,
}

pub enum Outcome {
    Cancel,
    Saved(String, FolderStyles),
}

impl Editor {
    pub fn edit(name: String, style: Option<&FolderStyle>) -> Self {
        let mut editor = Self {
            existing: true,
            name,
            style: style.cloned().unwrap_or_default(),
            ..Self::default()
        };
        editor.set_color(editor.style.color);
        editor
    }

    fn set_color(&mut self, color: Option<[u8; 3]>) {
        self.style.color = color;
        self.hex = color.map_or_else(String::new, |[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"));
    }

    fn valid(&self) -> bool {
        self.hex.is_empty() || parse_hex(&self.hex).is_some()
    }

    fn controls(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal(|ui| {
            ui.label(bold("Ícone"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if Btn::new(Kind::Ghost, "Restaurar padrão")
                    .enabled(self.style != FolderStyle::default() || !self.valid())
                    .show(ui, t)
                    .clicked()
                {
                    self.style.icon.clear();
                    self.set_color(None);
                }
            });
        });
        ui.scope(|ui| {
            let width = ui.available_width();
            let columns = if width >= 320. { 8 } else { 6 };
            let spacing = space::XS;
            let side = ((width + spacing) / columns as f32 - spacing).floor();
            ui.spacing_mut().interact_size.y = side.min(40.);
            ui.spacing_mut().item_spacing = vec2(spacing, spacing);
            for row in ICONS.chunks(columns) {
                ui.horizontal(|ui| {
                    for &(id, icon, label) in row {
                        ui.allocate_ui_with_layout(
                            vec2(side, ui.spacing().interact_size.y),
                            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                            |ui| {
                                if Btn::icon_only(icon, label)
                                    .selected(icon == symbol(Some(&self.style)))
                                    .show(ui, t)
                                    .clicked()
                                {
                                    self.style.icon = id.to_owned();
                                }
                            },
                        );
                    }
                });
            }
        });
        ui.add_space(space::XS);
        ui.label(bold("Cor do ícone"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            if swatch(ui, t, "Cor do tema", None, self.style.color.is_none()) {
                self.set_color(None);
            }
            for &(name, rgb) in COLORS {
                if swatch(ui, t, name, Some(rgb), self.style.color == Some(rgb)) {
                    self.set_color(Some(rgb));
                }
            }
            ui.add_space(space::XS);
            let mut rgb = self
                .style
                .color
                .unwrap_or([t.muted.r(), t.muted.g(), t.muted.b()]);
            if ui
                .color_edit_button_srgb(&mut rgb)
                .on_hover_text("Escolher outra cor")
                .changed()
            {
                self.set_color(Some(rgb));
            }
            if ui
                .add(
                    TextEdit::singleline(&mut self.hex)
                        .desired_width(86.)
                        .hint_text("#RRGGBB")
                        .char_limit(7),
                )
                .on_hover_text("Código hexadecimal da cor")
                .changed()
            {
                if self.hex.is_empty() {
                    self.style.color = None;
                } else if let Some(color) = parse_hex(&self.hex) {
                    self.style.color = Some(color);
                }
            }
        });
        if !self.valid() {
            ui.label(RichText::new("Use seis dígitos, como #76A5FF.").color(t.error));
        }
    }

    pub fn show(
        &mut self,
        ui: &Ui,
        t: &Tokens,
        host: &HostSession,
        root: &Path,
        folders: &BTreeSet<&str>,
    ) -> Option<Outcome> {
        let mut cancel = false;
        let heading = if self.existing {
            "Personalizar pasta"
        } else {
            "Nova pasta"
        };
        let (save, close) = dialog(ui.ctx(), "folder-style", heading, |ui| {
            let mut enter = false;
            if !self.existing {
                ui.label(bold("Nome da pasta"));
            }
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.), Sense::hover());
                ui.painter().rect_filled(rect, radius::M, t.bg);
                paint(ui, t, rect.shrink(7.), Some(&self.style));
                if self.existing {
                    ui.add(Label::new(bold(self.name.replace('/', " / "))).truncate())
                        .on_hover_text(&self.name);
                } else {
                    let first = field(ui, &mut self.name, "Lugares ou Lugares/Vila", MAX_FOLDER);
                    if !self.focused {
                        first.request_focus();
                        self.focused = true;
                    }
                    enter = first.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                }
            });
            ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 285.).max(105.))
                .show(ui, |ui| self.controls(ui, t));
            if let Some(error) = &self.error {
                message(ui, Icon::Alert, t.error, error);
            }
            dialog_buttons(ui, |ui| {
                let ready = !self.name.trim().is_empty() && self.valid();
                let label = if self.existing {
                    "Salvar"
                } else {
                    "Criar pasta"
                };
                let yes = Btn::new(Kind::Primary, label).enabled(ready).show(ui, t);
                cancel = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
                ready && (yes.clicked() || enter)
            })
        });
        if close || cancel {
            return Some(Outcome::Cancel);
        }
        if !save {
            return None;
        }
        if !self.existing {
            let name = docs::clean_folder(&self.name).unwrap_or_default();
            if folders.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
                self.error = Some("Já existe uma pasta com esse nome.".into());
                return None;
            }
            if let Err(error) = local::create_folder(root, &name) {
                self.error = Some(error);
                return None;
            }
            self.name = name;
            self.existing = true;
        }
        match host.table(|table| table.set_folder_style(&self.name, self.style.clone())) {
            Ok(styles) => Some(Outcome::Saved(self.name.clone(), styles)),
            Err(error) => {
                self.error = Some(format!(
                    "A pasta existe, mas não foi possível salvar o ícone. {error}"
                ));
                None
            }
        }
    }
}
