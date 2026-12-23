//! Biblioteca de tokens da sala e editor de aparência das fichas do mestre.

use eframe::egui::{
    Align, Align2, Color32, ComboBox, CornerRadius, Label, Layout, Painter, Pos2, Rect, RichText,
    Role, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2, WidgetInfo, epaint::RectShape, pos2,
    vec2,
};
use moonlight_core::{
    docs::fold,
    scene::{Life, Look, MAX_NAME, PresetId, PresetKind, Seed, Size, TokenPreset, TokenStyle},
    sheet::SheetId,
};

use crate::{
    board::{Ask, Board, Context, Dragged},
    board_ui::{look_form, numbers_form},
    design::{self, Tokens, line, radius, space},
    dock::Tab,
    icons::Icon,
    images::{Images, State},
    map::{initials, rgb},
    portrait::Studio,
    widgets::{
        Btn, Kind, bold, confirm, dialog, dialog_buttons, empty_state, field, focus_ring,
        segmented, title,
    },
};

/// O recorte quadrado já é feito ao guardar o retrato na sala.
pub fn portrait(
    painter: &Painter,
    t: &Tokens,
    images: &mut Images,
    rect: Rect,
    name: &str,
    look: Look,
) {
    if !painter.clip_rect().intersects(rect) {
        return;
    }
    let r = rect.width() * 0.5;
    let color = rgb(look.color);
    painter.circle_filled(rect.center(), r, color);
    if let Some(id) = look.image
        && let State::Ready(texture) = images.get(id)
    {
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let shape = RectShape::filled(rect, CornerRadius::same(r as u8), Color32::WHITE);
        painter.add(shape.with_texture(texture.id(), uv));
    } else {
        let text = initials((!name.is_empty()).then_some(name));
        let mut font = design::strong().resolve(&painter.ctx().global_style());
        font.size = r * if text.chars().count() > 2 { 0.63 } else { 0.94 };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            font,
            design::on_color(color),
        );
    }
    painter.circle_stroke(rect.center(), r, Stroke::new(line::THIN, t.border));
}

#[derive(Default)]
pub struct Shelf {
    search: String,
    editing: Option<Editor>,
    deleting: Option<(PresetId, String)>,
}

struct Editor {
    draft: Draft,
    studio: Studio,
}

enum Draft {
    Preset(Option<PresetId>, TokenPreset),
    Sheet(SheetId, TokenStyle),
}

impl Shelf {
    fn edit(&mut self, draft: Draft) {
        self.editing = Some(Editor {
            draft,
            studio: Studio::default(),
        });
    }

    pub fn edit_sheet(&mut self, id: SheetId, style: TokenStyle) {
        self.edit(Draft::Sheet(id, style));
    }

    pub fn customize(&mut self, mut seed: Seed) {
        let kind = PresetKind::resolve(seed.kind.take(), seed.monster.as_deref());
        seed.count = 1;
        self.edit(Draft::Preset(None, TokenPreset { kind, seed }));
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, board: &mut Board) -> Vec<Ask> {
        ui.horizontal(|ui| {
            ui.label(title("Meus tokens"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Btn::icon_only(Icon::Plus, "Novo token personalizado")
                    .kind(Kind::Primary)
                    .show(ui, t)
                    .clicked()
                {
                    self.customize(Seed {
                        name: String::new(),
                        count: 1,
                        size: Size::Medium,
                        look: Look::default(),
                        life: Some(Life::full(10)),
                        armor: None,
                        initiative: 0,
                        monster: None,
                        kind: None,
                    });
                }
            });
        });
        let presets = &board.list.library.presets;
        if presets.is_empty() {
            ui.add_space(space::XL);
            empty_state(
                ui,
                t,
                Icon::Pawn,
                "NPCs e monstros",
                "Use + para criar um token ou o peão na lista de monstros para personalizar uma criatura.",
            );
            return vec![];
        }
        field(ui, &mut self.search, "Buscar NPC ou monstro", MAX_NAME);
        let query = fold(self.search.trim());
        let mut rows: Vec<_> = presets
            .iter()
            .filter(|(_, p)| query.is_empty() || fold(&p.seed.name).contains(&query))
            .collect();
        rows.sort_by_cached_key(|(_, p)| fold(&p.seed.name));
        if rows.is_empty() {
            ui.label("Nenhum token encontrado.");
        } else {
            ui.add(
                Label::new(
                    RichText::new("Arraste para o mapa. O token começa oculto.")
                        .small()
                        .color(t.muted),
                )
                .wrap(),
            );
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (kind, label) in [(PresetKind::Npc, "NPCs"), (PresetKind::Monster, "Monstros")] {
                let group = rows.iter().filter(|(_, p)| p.kind == kind);
                let count = group.clone().count();
                if count == 0 {
                    continue;
                }
                ui.add_space(space::XS);
                ui.horizontal(|ui| {
                    ui.label(bold(label));
                    ui.label(RichText::new(count.to_string()).small().color(t.muted));
                });
                for &(id, preset) in group {
                    ui.push_id(id, |ui| self.row(ui, t, &mut board.images, *id, preset));
                }
            }
        });
        vec![]
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        images: &mut Images,
        id: PresetId,
        preset: &TokenPreset,
    ) {
        let seed = &preset.seed;
        let side = ui.spacing().interact_size.y.max(space::XXL) + space::S;
        let size = vec2(ui.available_width(), side + space::S);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if Btn::icon_only(Icon::Trash, "Excluir modelo")
                .show(ui, t)
                .clicked()
            {
                self.deleting = Some((id, seed.name.clone()));
            }
            let edit = Btn::icon_only(Icon::Pencil, "Editar token").show(ui, t);
            let (rect, row) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
            row.widget_info(|| WidgetInfo::labeled(Role::Button, true, &seed.name));
            Dragged::source(&row, || {
                Dragged::Creature(Seed {
                    kind: Some(preset.kind),
                    ..seed.clone()
                })
            });
            if row.hovered() || row.dragged() {
                ui.painter().rect_filled(rect, radius::M, t.hover);
            }
            focus_ring(ui, t, rect, &row);
            let pic = Rect::from_center_size(
                pos2(rect.left() + space::XS + side / 2.0, rect.center().y),
                Vec2::splat(side),
            );
            portrait(ui.painter(), t, images, pic, &seed.name, seed.look);
            let text = Rect::from_min_max(pos2(pic.right() + space::S, rect.top()), rect.max);
            let layout = Layout::left_to_right(Align::Center);
            ui.scope_builder(UiBuilder::new().max_rect(text).layout(layout), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.add(Label::new(bold(&seed.name)).truncate().selectable(false));
                    let mut detail = seed.size.name().to_owned();
                    if let Some(life) = seed.life {
                        detail.push_str(&format!("  ·  {} PV", life.now));
                    }
                    if let Some(armor) = seed.armor {
                        detail.push_str(&format!("  ·  Defesa {armor}"));
                    }
                    ui.add(
                        Label::new(RichText::new(detail).small().color(t.muted))
                            .truncate()
                            .selectable(false),
                    );
                });
            });
            if row
                .on_hover_text(format!(
                    "{} — clique para editar ou arraste para o mapa.",
                    seed.name
                ))
                .clicked()
                || edit.clicked()
            {
                self.edit(Draft::Preset(Some(id), preset.clone()));
            }
        });
    }

    pub fn dialogs(&mut self, ui: &Ui, t: &Tokens, board: &mut Board, cx: &Context) -> Vec<Ask> {
        let mut out = vec![];
        if let Some((id, name)) = &self.deleting {
            let detail =
                format!("Excluir “{name}” da biblioteca? Os tokens nas cenas serão mantidos.");
            if let Some(yes) = confirm(ui.ctx(), t, "Excluir modelo", &detail, "Excluir") {
                if yes {
                    cx.gm(&mut out, |table| table.delete_preset(*id));
                }
                self.deleting = None;
            }
        }
        let Some(editor) = &mut self.editing else {
            return out;
        };
        if editor.studio.busy() {
            let was_framing = editor.studio.framing();
            if let Some(id) = editor.studio.show(ui, t, cx, &mut out) {
                match &mut editor.draft {
                    Draft::Sheet(_, style) => style.look.image = Some(id),
                    Draft::Preset(_, p) => p.seed.look.image = Some(id),
                }
            }
            if was_framing || editor.studio.framing() {
                if !editor.studio.framing() {
                    ui.ctx().request_repaint();
                }
                return out;
            }
        }
        let heading = match editor.draft {
            Draft::Sheet(..) => "Token da ficha",
            Draft::Preset(None, _) => "Novo token",
            Draft::Preset(Some(_), _) => "Editar token",
        };
        let mut cancel = false;
        let (save, close) = dialog(ui.ctx(), "token-editor", heading, |ui| {
            let height = (ui.ctx().content_rect().height() - 200.0).max(120.0);
            ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| editor.form(ui, t, board, cx, &mut out));
            let valid = match &editor.draft {
                Draft::Sheet(id, _) => cx.sheets.all.contains_key(id),
                Draft::Preset(_, p) => !p.seed.name.trim().is_empty(),
            };
            dialog_buttons(ui, |ui| {
                let save = Btn::new(Kind::Primary, "Salvar")
                    .enabled(valid && !editor.studio.busy())
                    .show(ui, t)
                    .clicked();
                cancel = Btn::new(Kind::Ghost, "Cancelar").show(ui, t).clicked();
                save
            })
        });
        if save {
            let done = match &mut editor.draft {
                Draft::Preset(id, p) => {
                    p.seed.name = p.seed.name.trim().to_owned();
                    let saved = cx
                        .gm(&mut out, |table| table.save_preset(*id, p.clone()))
                        .is_some();
                    if saved {
                        self.search.clear();
                        out.push(Ask::Open(Tab::Tokens));
                    }
                    saved
                }
                Draft::Sheet(id, style) => cx
                    .gm(&mut out, |table| table.set_sheet_token(*id, *style))
                    .is_some(),
            };
            if done {
                self.editing = None;
            }
        } else if close || cancel {
            self.editing = None;
        }
        out
    }
}

impl Editor {
    fn form(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        board: &mut Board,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) {
        let (name, look, size) = match &mut self.draft {
            Draft::Preset(_, p) => {
                segmented(
                    ui,
                    t,
                    &mut p.kind,
                    &[
                        (PresetKind::Npc, "NPC", "NPC"),
                        (PresetKind::Monster, "Monstro", "Monstro"),
                    ],
                );
                field(ui, &mut p.seed.name, "Nome do token", MAX_NAME - 4);
                (&*p.seed.name, &mut p.seed.look, &mut p.seed.size)
            }
            Draft::Sheet(id, style) => {
                let name = cx.sheets.name(*id).unwrap_or("Ficha removida");
                ui.label(bold(name));
                let presets = &board.list.library.presets;
                if !presets.is_empty() {
                    ComboBox::from_id_salt("copy-token")
                        .selected_text("Usar aparência de um token")
                        .show_ui(ui, |ui| {
                            for (id, p) in presets {
                                let seed = &p.seed;
                                ui.push_id(id, |ui| {
                                    if ui.selectable_label(false, &seed.name).clicked() {
                                        style.look = seed.look;
                                        style.size = seed.size;
                                    }
                                });
                            }
                        });
                }
                (name, &mut style.look, &mut style.size)
            }
        };
        ui.horizontal(|ui| {
            let (pic, _) = ui.allocate_exact_size(Vec2::splat(space::XL * 3.0), Sense::hover());
            portrait(ui.painter(), t, &mut board.images, pic, name, *look);
            ui.vertical(|ui| {
                if let Some(action) = look_form(ui, t, look, !self.studio.busy()) {
                    self.studio.start(action, *look, ui, cx, out);
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("Tamanho");
            ComboBox::from_id_salt("token-size")
                .selected_text(size.name())
                .show_ui(ui, |ui| {
                    for value in Size::ALL {
                        ui.selectable_value(size, value, value.name());
                    }
                });
        });
        if let Draft::Preset(_, p) = &mut self.draft {
            ui.separator();
            numbers_form(
                ui,
                &mut p.seed.life,
                &mut p.seed.armor,
                &mut p.seed.initiative,
            );
        } else {
            ui.add(Label::new(RichText::new("O retrato e o tamanho serão aplicados a todas as cenas. A vida e a iniciativa vêm da ficha.").color(t.muted)).wrap());
        }
    }
}
