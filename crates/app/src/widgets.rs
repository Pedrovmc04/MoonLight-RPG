//! Peças reutilizadas: botões, seletores, diálogos e estados vazios.

use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, DragValue, Id, Label, Layout, Modal, Rect,
    Response, RichText, Role, Sense, Stroke, StrokeKind, TextEdit, TextStyle, Ui, WidgetInfo,
    WidgetText, pos2, vec2,
};

use crate::{
    design::{self, DIALOG, Tokens, line, on_color, radius, space},
    icons::{self, Icon},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A ação principal da tela. Só uma por vez.
    Primary,
    Secondary,
    /// Sem fundo até o ponteiro chegar.
    Ghost,
    Danger,
}

/// Botão com todos os estados: normal, sob o ponteiro, pressionado, foco,
/// selecionado e desabilitado.
pub struct Btn<'a> {
    label: &'a str,
    icon: Option<Icon>,
    icon_color: Option<Color32>,
    trailing: Option<Icon>,
    kind: Kind,
    enabled: bool,
    selected: bool,
    icon_only: bool,
}

impl<'a> Btn<'a> {
    pub fn new(kind: Kind, label: &'a str) -> Self {
        Self {
            label,
            icon: None,
            icon_color: None,
            trailing: None,
            kind,
            enabled: true,
            selected: false,
            icon_only: false,
        }
    }

    /// Só o ícone; o texto vira dica e nome para leitores de tela.
    pub fn icon_only(icon: Icon, label: &'a str) -> Self {
        Self {
            icon: Some(icon),
            icon_only: true,
            ..Self::new(Kind::Ghost, label)
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn colored_icon(mut self, icon: Icon, color: Color32) -> Self {
        self.icon = Some(icon);
        self.icon_color = Some(color);
        self
    }

    pub fn trailing(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        let height = ui.spacing().interact_size.y;
        let font = if self.kind == Kind::Primary {
            design::strong()
        } else {
            TextStyle::Button
        }
        .resolve(ui.style());
        let icon_size = (font.size * 1.2).round();
        let galley = (!self.icon_only).then(|| {
            ui.painter()
                .layout_no_wrap(self.label.to_owned(), font, Color32::PLACEHOLDER)
        });
        let size = match &galley {
            None => vec2(height, height),
            Some(g) => {
                let icon = self.icon.map_or(0.0, |_| icon_size + space::S)
                    + self.trailing.map_or(0.0, |_| icon_size + space::XS);
                vec2(
                    g.size().x + icon + 2.0 * space::M,
                    height.max(g.size().y + space::XS),
                )
            }
        };
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        response.widget_info(|| {
            WidgetInfo::selected(Role::Button, self.enabled, self.selected, self.label)
        });
        if ui.is_rect_visible(rect) {
            let (fill, ink) = self.colors(ui, t, &response);
            paint_control(ui, t, rect, fill, &response);
            if self.selected {
                ui.painter().rect_stroke(
                    rect,
                    radius::M,
                    Stroke::new(line::THIN, t.accent_text),
                    StrokeKind::Inside,
                );
            }
            let mut x = rect.left() + space::M;
            if let Some(icon) = self.icon {
                let center = if self.icon_only {
                    rect.center()
                } else {
                    pos2(x + icon_size / 2.0, rect.center().y)
                };
                let area = Rect::from_center_size(center, vec2(icon_size, icon_size));
                icons::paint(ui.painter(), area, icon, self.icon_color.unwrap_or(ink));
                x += icon_size + space::S;
            }
            if let Some(galley) = galley {
                let y = rect.center().y - galley.size().y / 2.0;
                ui.painter().galley(pos2(x, y), galley, ink);
                if let Some(icon) = self.trailing {
                    let center = pos2(rect.right() - space::M - icon_size / 2.0, rect.center().y);
                    let area = Rect::from_center_size(center, vec2(icon_size, icon_size));
                    icons::paint(ui.painter(), area, icon, t.muted);
                }
            }
        }
        if self.icon_only {
            response.on_hover_text(self.label)
        } else {
            response
        }
    }

    fn colors(&self, ui: &Ui, t: &Tokens, response: &Response) -> (Color32, Color32) {
        if !self.enabled {
            let fill = if self.kind == Kind::Ghost {
                Color32::TRANSPARENT
            } else {
                t.raised
            };
            return (fill, t.muted);
        }
        let warm = hover_amount(ui, response);
        let down = response.is_pointer_button_down_on();
        let solid = |base: Color32| {
            let ink = on_color(base);
            // Afasta-se da cor do texto, para o contraste nunca cair.
            let away = on_color(ink);
            let fill = base.lerp_to_gamma(away, 0.10 * warm + if down { 0.08 } else { 0.0 });
            (fill, ink)
        };
        let soft = |rest: Color32| {
            let fill = if down {
                t.press
            } else {
                rest.lerp_to_gamma(t.hover, warm)
            };
            (fill, t.text)
        };
        match self.kind {
            Kind::Primary => solid(t.accent),
            Kind::Danger => solid(t.error),
            _ if self.selected => (t.tint, t.text),
            Kind::Secondary => soft(t.raised),
            Kind::Ghost => soft(Color32::TRANSPARENT),
        }
    }
}

/// De 0 a 1 enquanto o ponteiro entra ou sai.
fn hover_amount(ui: &Ui, response: &Response) -> f32 {
    ui.ctx()
        .animate_bool_with_time(response.id, response.hovered(), ui.style().animation_time)
}

fn paint_control(ui: &Ui, t: &Tokens, rect: Rect, fill: Color32, response: &Response) {
    ui.painter().rect_filled(rect, radius::M, fill);
    focus_ring(ui, t, rect, response);
}

pub fn focus_ring(ui: &Ui, t: &Tokens, rect: Rect, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius::M,
            Stroke::new(line::STRONG, t.accent_text),
            StrokeKind::Outside,
        );
    }
}

/// Opções lado a lado em uma mesma trilha. Se não couberem, usa os nomes curtos.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    t: &Tokens,
    value: &mut T,
    options: &[(T, &str, &str)],
) {
    let pad = space::S;
    let measure = |ui: &Ui, text: &str| {
        let font = TextStyle::Button.resolve(ui.style());
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
    };
    let full: f32 = options
        .iter()
        .map(|(_, long, _)| measure(ui, long).size().x + 2.0 * pad)
        .sum();
    let short = full > ui.available_width();
    let height = ui.spacing().interact_size.y;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let track = ui.painter().add(egui::Shape::Noop);
        let mut area = Rect::NOTHING;
        for (option, long, brief) in options {
            let galley = measure(ui, if short { brief } else { long });
            let size = vec2(galley.size().x + 2.0 * pad, height);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            area = area.union(rect);
            let chosen = value == option;
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, *long));
            let warm = hover_amount(ui, &response);
            let fill = if chosen {
                t.tint
            } else {
                Color32::TRANSPARENT.lerp_to_gamma(t.hover, warm)
            };
            ui.painter().rect_filled(rect, radius::M, fill);
            if chosen {
                ui.painter().rect_stroke(
                    rect,
                    radius::M,
                    Stroke::new(line::THIN, t.accent_text),
                    StrokeKind::Inside,
                );
            }
            focus_ring(ui, t, rect, &response);
            let origin = rect.center() - galley.size() / 2.0;
            ui.painter().galley(origin, galley, t.text);
            let response = if short {
                response.on_hover_text(*long)
            } else {
                response
            };
            if response.clicked() {
                *value = *option;
            }
        }
        ui.painter().set(
            track,
            egui::Shape::rect_filled(area, CornerRadius::same(radius::M as u8), t.raised),
        );
    });
}

pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).heading()
}

pub fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text).text_style(design::strong())
}

/// Número com até duas casas depois da vírgula, escrito do jeito daqui.
pub fn decimal(drag: DragValue<'_>) -> DragValue<'_> {
    drag.custom_formatter(|n, _| show_decimal(n))
        .custom_parser(|text| text.replace(',', ".").trim().parse().ok())
}

fn show_decimal(n: f64) -> String {
    let text = format!("{n:.2}").replace('.', ",");
    text.trim_end_matches('0').trim_end_matches(',').to_owned()
}

/// Campo de texto de uma linha, na largura toda.
pub fn field(ui: &mut Ui, text: &mut String, hint: &str, limit: usize) -> Response {
    let response = ui.add(
        TextEdit::singleline(text)
            .hint_text(hint)
            .char_limit(limit)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(vec2(0.0, ui.spacing().interact_size.y))
            .desired_width(f32::INFINITY),
    );
    // Leitores de tela não leem a dica como nome do campo.
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(hint));
    response
}

/// Ícone alinhado a uma linha de texto.
pub fn inline_icon(ui: &mut Ui, icon: Icon, color: Color32) {
    let side = ui.text_style_height(&TextStyle::Body).round();
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
}

/// Aviso com ícone: a cor nunca é o único sinal.
pub fn message(ui: &mut Ui, icon: Icon, color: Color32, text: impl Into<WidgetText>) {
    ui.horizontal_top(|ui| {
        inline_icon(ui, icon, color);
        ui.add(Label::new(text).wrap());
    });
}

/// Círculo com a inicial da pessoa, ou a lua do mestre.
pub fn avatar(ui: &mut Ui, t: &Tokens, name: &str, gm: bool, side: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let fill = if gm { t.accent } else { t.press };
    ui.painter().circle_filled(rect.center(), side / 2.0, fill);
    if gm {
        icons::paint(
            ui.painter(),
            rect.shrink(side * 0.2),
            Icon::Moon,
            t.on_accent,
        );
    } else {
        let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
        let mut font = design::strong().resolve(ui.style());
        font.size = side * 0.5;
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            initial,
            font,
            t.text,
        );
    }
}

/// Ícone, frase e próximo passo para lugares ainda vazios.
pub fn empty_state(ui: &mut Ui, t: &Tokens, icon: Icon, title: &str, detail: &str) {
    ui.vertical_centered(|ui| {
        let side = ui.text_style_height(&TextStyle::Body) * 1.8;
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        icons::paint(ui.painter(), rect, icon, t.muted);
        ui.label(bold(title));
        ui.label(RichText::new(detail).color(t.muted));
    });
}

/// Diálogo centralizado. Devolve o conteúdo e se a pessoa quis fechar.
pub fn dialog<R>(
    ctx: &Context,
    name: &'static str,
    heading: &str,
    content: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let frame = egui::Frame::window(&ctx.style_of(ctx.theme())).inner_margin(space::XL);
    let modal = Modal::new(Id::unique(name)).frame(frame).show(ctx, |ui| {
        let room = ui.ctx().content_rect().width() - 2.0 * space::XXL - 2.0 * space::XL;
        ui.set_width(DIALOG.min(room));
        ui.label(title(heading));
        ui.add_space(space::XS);
        content(ui)
    });
    let close = modal.should_close();
    (modal.inner, close)
}

/// Linha de botões de um diálogo, à direita, com o principal na ponta.
pub fn dialog_buttons<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(space::S);
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), content)
        .inner
}

/// Pergunta antes de uma ação que não dá para desfazer.
/// `Some(true)` confirma, `Some(false)` cancela.
pub fn confirm(ctx: &Context, t: &Tokens, heading: &str, detail: &str, yes: &str) -> Option<bool> {
    let (choice, close) = dialog(ctx, "confirm", heading, |ui| {
        ui.label(detail);
        dialog_buttons(ui, |ui| {
            let yes = Btn::new(Kind::Danger, yes).show(ui, t).clicked();
            let no = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
            if yes { Some(true) } else { no.then_some(false) }
        })
    });
    choice.or(close.then_some(false))
}
