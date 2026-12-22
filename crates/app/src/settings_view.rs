use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CornerRadius, CursorIcon, Label, Layout, Rect,
    RichText, Role, ScrollArea, Sense, Slider, Stroke, StrokeKind, TextStyle, Ui, WidgetInfo, pos2,
    vec2,
};

use crate::{
    brand,
    design::{COLUMN, ThemeId, Tokens, line, radius, space},
    icons::{self, Icon},
    scene,
    settings::{Appearance, FONT_SIZES, FPS_LIMITS, SCALES, Settings},
    widgets::{bold, focus_ring, segmented, title},
};

/// Quem publica escolhe o número; fora de lá, vale o do `Cargo.toml`.
const VERSION: &str = match option_env!("MOONLIGHT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

const ACCENTS: [(&str, [u8; 3]); 6] = [
    ("Azul", [0x2F, 0x7D, 0xE1]),
    ("Verde", [0x3A, 0x9D, 0x5D]),
    ("Roxo", [0x8B, 0x5C, 0xD6]),
    ("Vermelho", [0xD1, 0x43, 0x43]),
    ("Laranja", [0xDD, 0x7A, 0x1F]),
    ("Rosa", [0xD6, 0x4F, 0x8E]),
];
/// Texto exigido pela licença, sem mudar uma palavra.
const SRD_CREDIT: &str = "This work includes material from the System Reference Document 5.2.1 (“SRD 5.2.1”) by Wizards of the Coast LLC, available at https://www.dndbeyond.com/srd. The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 International License, available at https://creativecommons.org/licenses/by/4.0/legalcode.";
const THUMB: egui::Vec2 = egui::Vec2::new(152.0, 92.0);
const SWATCH: f32 = 28.0;

pub fn show(ui: &mut Ui, t: &Tokens, settings: &mut Settings) {
    show_with(ui, t, settings, |_| {});
}

/// Com um espaço antes de “Sobre” para o que só vale dentro de uma sala.
pub fn show_with(ui: &mut Ui, t: &Tokens, settings: &mut Settings, extra: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(COLUMN.min(ui.available_width()));
        ui.label(title("Configurações"));
        ui.label(RichText::new("As mudanças valem na hora e ficam salvas.").color(t.muted));

        section(ui, "Aparência");
        segmented(
            ui,
            t,
            &mut settings.appearance,
            &[
                (Appearance::System, "Seguir o Windows", "Windows"),
                (Appearance::Light, "Sempre claro", "Claro"),
                (Appearance::Dark, "Sempre escuro", "Escuro"),
            ],
        );
        for (name, ids) in [
            ("Tema claro", ThemeId::LIGHT),
            ("Tema escuro", ThemeId::DARK),
        ] {
            ui.add_space(space::S);
            ui.label(RichText::new(name).color(t.muted));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::M, space::M);
                for id in ids {
                    theme_card(ui, t, settings, id);
                }
            });
        }
        ui.add_space(space::S);
        row(ui, "Cor de destaque", |ui| accents(ui, t, settings));

        section(ui, "Texto e tamanho");
        row(ui, "Tamanho da fonte", |ui| {
            let slider = Slider::new(&mut settings.font_size, FONT_SIZES).step_by(1.0);
            ui.add(slider.custom_formatter(|n, _| format!("{n:.0}")));
        });
        let percent = |scale: f32| format!("{:.0}%", scale * 100.0);
        row(ui, "Escala da interface", |ui| {
            ComboBox::from_id_salt("scale")
                .selected_text(percent(settings.scale))
                .show_ui(ui, |ui| {
                    for scale in SCALES {
                        ui.selectable_value(&mut settings.scale, scale, percent(scale));
                    }
                });
        });
        ui.checkbox(&mut settings.compact, "Modo compacto");

        section(ui, "Movimento e desempenho");
        ui.checkbox(&mut settings.reduce_motion, "Reduzir animações");
        let limit = |fps: Option<u32>| fps.map_or("Do monitor".into(), |f| format!("{f} FPS"));
        row(ui, "Limite de FPS", |ui| {
            ComboBox::from_id_salt("fps")
                .selected_text(limit(settings.fps_limit))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut settings.fps_limit, None, limit(None));
                    for fps in FPS_LIMITS.map(Some) {
                        ui.selectable_value(&mut settings.fps_limit, fps, limit(fps));
                    }
                });
        });
        ui.label(
            RichText::new("Parado, o aplicativo não redesenha a tela, seja qual for o limite.")
                .color(t.muted),
        );

        ui.add_space(space::XL);
        extra(ui);
        ui.label(bold("Sobre"));
        ui.add_space(space::XS);
        ui.horizontal(|ui| {
            brand::symbol(ui, 64.0);
            ui.vertical(|ui| {
                ui.label(bold("MoonLight-RPG"));
                ui.label(RichText::new(format!("Versão {VERSION}")).color(t.muted));
            });
        });
        ui.add_space(space::S);
        ui.label("A ficha da quinta edição usa este material:");
        ui.add(Label::new(RichText::new(SRD_CREDIT).color(t.muted)).wrap());
        ui.add_space(space::XL);
    });
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(space::XL);
    ui.label(bold(name));
    ui.add_space(space::XS);
}

/// Nome à esquerda e controle ao lado; em janela estreita, o controle desce.
fn row(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui)) {
    let height = ui.spacing().interact_size.y;
    let label = ui.text_style_height(&TextStyle::Body) * 11.0;
    ui.horizontal_wrapped(|ui| {
        let size = vec2(label.min(ui.available_width()), height);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(size);
            ui.label(name);
        });
        control(ui);
    });
}

/// Miniatura do aplicativo com as cores do próprio tema.
fn theme_card(ui: &mut Ui, t: &Tokens, settings: &mut Settings, id: ThemeId) {
    let slot = if id.is_dark() {
        settings.dark
    } else {
        settings.light
    };
    let chosen = slot == id;
    let name = ui.text_style_height(&TextStyle::Body) + space::S;
    let (rect, response) = ui.allocate_exact_size(THUMB + vec2(0.0, name), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, id.name()));
    let thumb = Rect::from_min_size(rect.min, THUMB);
    miniature(ui, thumb, &id.tokens());
    let edge = if chosen {
        Stroke::new(line::STRONG, t.accent_text)
    } else if response.hovered() {
        Stroke::new(line::STRONG, t.muted)
    } else {
        Stroke::new(line::THIN, t.border)
    };
    ui.painter()
        .rect_stroke(thumb, radius::M, edge, StrokeKind::Outside);
    focus_ring(ui, t, rect, &response);
    let base = pos2(rect.left(), rect.bottom() - name / 2.0 + space::XS);
    let mut x = base.x;
    if chosen {
        let side = name - space::S;
        let mark = Rect::from_center_size(pos2(x + side / 2.0, base.y), vec2(side, side));
        icons::paint(ui.painter(), mark, Icon::Check, t.accent_text);
        x += side + space::XS;
    }
    let font = TextStyle::Body.resolve(ui.style());
    ui.painter().text(
        pos2(x, base.y),
        Align2::LEFT_CENTER,
        id.name(),
        font,
        t.text,
    );
    if response.clicked() {
        if id.is_dark() {
            settings.dark = id;
        } else {
            settings.light = id;
        }
        // Fora do modo automático, clicar em um tema já muda para ele.
        if settings.appearance != Appearance::System {
            settings.appearance = if id.is_dark() {
                Appearance::Dark
            } else {
                Appearance::Light
            };
        }
    }
}

fn miniature(ui: &Ui, rect: Rect, p: &Tokens) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, radius::M, p.bg);
    let block = |x0: f32, y0: f32, x1: f32, y1: f32, r: CornerRadius, color: Color32| {
        let area = Rect::from_min_max(rect.min + vec2(x0, y0), rect.min + vec2(x1, y1));
        painter.rect_filled(area, r, color);
    };
    scene::paint(
        &painter,
        Rect::from_min_max(rect.min + vec2(28.0, 14.0), rect.min + vec2(104.0, 60.0)),
        p,
    );
    let m = radius::M as u8;
    let corners = |nw, ne, sw, se| CornerRadius { nw, ne, sw, se };
    block(0.0, 0.0, 152.0, 14.0, corners(m, m, 0, 0), p.surface);
    block(0.0, 14.0, 28.0, 92.0, corners(0, 0, m, 0), p.surface);
    block(104.0, 14.0, 152.0, 92.0, corners(0, 0, 0, m), p.surface);
    let dot = CornerRadius::same(4);
    let bar = CornerRadius::same(2);
    block(6.0, 5.0, 40.0, 9.0, bar, p.text);
    block(126.0, 4.0, 146.0, 10.0, bar, p.accent);
    for y in [22.0, 30.0, 38.0] {
        block(6.0, y, 22.0, y + 3.0, bar, p.muted);
    }
    block(110.0, 22.0, 146.0, 42.0, bar, p.raised);
    block(114.0, 27.0, 122.0, 37.0, bar, p.text);
    block(126.0, 30.0, 142.0, 34.0, bar, p.muted);
    block(110.0, 48.0, 140.0, 51.0, bar, p.text);
    block(110.0, 55.0, 132.0, 58.0, bar, p.muted);
    for (i, color) in [p.success, p.warn, p.error].into_iter().enumerate() {
        let x = 110.0 + 12.0 * i as f32;
        block(x, 78.0, x + 8.0, 86.0, dot, color);
    }
}

fn accents(ui: &mut Ui, t: &Tokens, settings: &mut Settings) {
    if swatch(ui, t, "Cor do tema", None, settings.accent.is_none()) {
        settings.accent = None;
    }
    for (name, rgb) in ACCENTS {
        if swatch(ui, t, name, Some(rgb), settings.accent == Some(rgb)) {
            settings.accent = Some(rgb);
        }
    }
    let mut custom = [t.accent.r(), t.accent.g(), t.accent.b()];
    if ui
        .color_edit_button_srgb(&mut custom)
        .on_hover_text("Escolher outra cor")
        .changed()
    {
        settings.accent = Some(custom);
    }
}

/// Bolinha de cor. Sem cor própria, mostra a lua: vale a do tema.
fn swatch(ui: &mut Ui, t: &Tokens, name: &str, rgb: Option<[u8; 3]>, chosen: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    let fill = rgb.map_or(t.raised, |[r, g, b]| Color32::from_rgb(r, g, b));
    let ink = rgb.map_or(t.text, |_| crate::design::on_color(fill));
    ui.painter()
        .circle_filled(rect.center(), SWATCH / 2.0 - line::STRONG * 2.0, fill);
    let icon = if chosen {
        Some(Icon::Check)
    } else {
        rgb.is_none().then_some(Icon::Moon)
    };
    if let Some(icon) = icon {
        icons::paint(ui.painter(), rect.shrink(SWATCH * 0.25), icon, ink);
    }
    if chosen || response.hovered() || response.has_focus() {
        let color = if chosen { t.accent_text } else { t.muted };
        ui.painter().circle_stroke(
            rect.center(),
            SWATCH / 2.0 - line::THIN,
            Stroke::new(line::STRONG, color),
        );
    }
    response.on_hover_text(name).clicked()
}
