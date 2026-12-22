//! Sistema visual: cores por função, medidas, textos e temas.
//! As telas só usam o que está aqui; nenhuma cor ou medida solta.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Rangef, Shadow, Stroke, TextStyle,
    Theme, ThemePreference, Visuals, style::ScrollAnimation, vec2,
};
use serde::{Deserialize, Serialize};

use crate::settings::{Appearance, Settings};

/// Escala de espaços.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
}

/// Raios de canto.
pub mod radius {
    pub const M: f32 = 8.0;
    pub const L: f32 = 12.0;
}

/// Traços.
pub mod line {
    pub const THIN: f32 = 1.0;
    pub const STRONG: f32 = 2.0;
}

/// Largura máxima de colunas de leitura e de janelas de diálogo.
pub const COLUMN: f32 = 880.0;
pub const DIALOG: f32 = 420.0;

pub const TITLE_FONT: &str = "title";
pub const BOLD_FONT: &str = "bold";

pub fn display() -> TextStyle {
    TextStyle::Name("display".into())
}

/// Total de uma rolagem.
pub fn number() -> TextStyle {
    TextStyle::Name("number".into())
}

pub fn strong() -> TextStyle {
    TextStyle::Name("strong".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeId {
    Porcelain,
    GruvboxLight,
    SolarizedLight,
    Dawn,
    OledBlack,
    Gruvbox,
    TokyoNight,
    SolarizedDark,
}

impl ThemeId {
    pub const LIGHT: [Self; 4] = [
        Self::Porcelain,
        Self::GruvboxLight,
        Self::SolarizedLight,
        Self::Dawn,
    ];
    pub const DARK: [Self; 4] = [
        Self::OledBlack,
        Self::Gruvbox,
        Self::TokyoNight,
        Self::SolarizedDark,
    ];

    pub fn is_dark(self) -> bool {
        Self::DARK.contains(&self)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Porcelain => "Porcelain",
            Self::GruvboxLight => "Gruvbox Light",
            Self::SolarizedLight => "Solarized Light",
            Self::Dawn => "Dawn",
            Self::OledBlack => "OLED Black",
            Self::Gruvbox => "Gruvbox",
            Self::TokyoNight => "Tokyo Night",
            Self::SolarizedDark => "Solarized Dark",
        }
    }

    /// Fundo, superfície, elevada, borda, texto, secundário, destaque, sucesso, aviso, erro.
    fn palette(self) -> [Color32; 10] {
        let hex: [u32; 10] = match self {
            Self::Porcelain => [
                0xFFFFFF, 0xF3F7FC, 0xE4ECF7, 0xCBD8E8, 0x1B2633, 0x56657A, 0x1F62D0, 0x1E7A46,
                0x8A5300, 0xB3261E,
            ],
            Self::GruvboxLight => [
                0xFBF1C7, 0xF2E5BC, 0xEBDBB2, 0xD5C4A1, 0x3C3836, 0x665C54, 0x076678, 0x79740E,
                0xAF3A03, 0x9D0006,
            ],
            Self::SolarizedLight => [
                0xFDF6E3, 0xEEE8D5, 0xE2DBC6, 0xCFC8B4, 0x586E75, 0x657B83, 0x268BD2, 0x859900,
                0xCB4B16, 0xDC322F,
            ],
            Self::Dawn => [
                0xFAF4ED, 0xFFFAF3, 0xF2E9E1, 0xDFDAD9, 0x575279, 0x797593, 0x286983, 0x56949F,
                0xEA9D34, 0xB4637A,
            ],
            Self::OledBlack => [
                0x000000, 0x000000, 0x16181C, 0x2C3038, 0xE6E6E6, 0x9AA0AA, 0x4C9DFF, 0x5FD38D,
                0xF5B84A, 0xFF6B6B,
            ],
            Self::Gruvbox => [
                0x282828, 0x1D2021, 0x3C3836, 0x504945, 0xEBDBB2, 0xA89984, 0x83A598, 0xB8BB26,
                0xFABD2F, 0xFB4934,
            ],
            Self::TokyoNight => [
                0x1A1B26, 0x16161E, 0x292E42, 0x3B4261, 0xC0CAF5, 0x9AA5CE, 0x7AA2F7, 0x9ECE6A,
                0xE0AF68, 0xF7768E,
            ],
            Self::SolarizedDark => [
                0x002B36, 0x073642, 0x0D4452, 0x235A68, 0x93A1A1, 0x839496, 0x268BD2, 0x859900,
                0xB58900, 0xDC322F,
            ],
        };
        hex.map(|h| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8))
    }

    pub fn tokens(self) -> Tokens {
        Tokens::build(self, None, false)
    }
}

/// Cores por função e densidade, já com a cor de destaque escolhida.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub raised: Color32,
    /// Superfície elevada sob o ponteiro e pressionada.
    pub hover: Color32,
    pub press: Color32,
    /// Item selecionado.
    pub tint: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Destaque como preenchimento; para texto e ícones, use `accent_text`.
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub warn: Color32,
    pub error: Color32,
    pub pad: f32,
    pub gap: f32,
}

fn luminance(c: Color32) -> f32 {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Contraste da WCAG, de 1 a 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Preto ou branco, o que ler melhor sobre `fill`.
pub fn on_color(fill: Color32) -> Color32 {
    if contrast(fill, Color32::WHITE) >= contrast(fill, Color32::BLACK) {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

const MIN_CONTRAST: f32 = 4.5;

/// Ajusta `color` só o necessário para ser lida sobre todos os `backs`.
pub fn readable(color: Color32, backs: &[Color32]) -> Color32 {
    let toward = on_color(backs[0]);
    (0..=20)
        .map(|step| color.lerp_to_gamma(toward, step as f32 / 20.0))
        .find(|c| backs.iter().all(|b| contrast(*c, *b) >= MIN_CONTRAST))
        .unwrap_or(toward)
}

impl Tokens {
    fn build(id: ThemeId, accent: Option<[u8; 3]>, compact: bool) -> Self {
        let [
            bg,
            surface,
            raised,
            border,
            text,
            muted,
            own,
            success,
            warn,
            error,
        ] = id.palette();
        let accent = accent.map_or(own, |[r, g, b]| Color32::from_rgb(r, g, b));
        let hover = raised.lerp_to_gamma(text, 0.08);
        let press = raised.lerp_to_gamma(text, 0.14);
        let tint = raised.lerp_to_gamma(accent, 0.18);
        let rest = [bg, surface, raised];
        Self {
            dark: id.is_dark(),
            bg,
            surface,
            raised,
            hover,
            press,
            tint,
            border,
            text: readable(text, &[bg, surface, raised, hover, press, tint]),
            muted: readable(muted, &rest),
            accent,
            on_accent: on_color(accent),
            accent_text: readable(accent, &rest),
            success: readable(success, &rest),
            warn: readable(warn, &rest),
            error: readable(error, &rest),
            pad: if compact { space::S } else { space::L },
            gap: if compact { space::XS } else { space::S },
        }
    }

    /// Tokens em uso agora.
    pub fn current(ctx: &egui::Context, settings: &Settings) -> Self {
        let id = match ctx.theme() {
            Theme::Light => settings.light,
            Theme::Dark => settings.dark,
        };
        Self::build(id, settings.accent, settings.compact)
    }

    /// Cartão ou grupo elevado, sem borda: o tom já separa.
    pub fn raised_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.raised)
            .corner_radius(radius::M)
            .inner_margin(Margin::symmetric(space::M as i8, self.gap as i8))
    }

    fn visuals(&self) -> Visuals {
        let mut v = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.panel_fill = self.surface;
        v.window_fill = self.surface;
        v.extreme_bg_color = self.bg;
        v.text_edit_bg_color = Some(self.bg);
        v.faint_bg_color = self.raised;
        v.code.bg_color = self.raised;
        v.window_stroke = Stroke::new(line::THIN, self.border);
        v.window_corner_radius = CornerRadius::same(radius::L as u8);
        v.menu_corner_radius = CornerRadius::same(radius::M as u8);
        let shadow = |blur, alpha| Shadow {
            offset: [0, 4],
            blur,
            spread: 0,
            color: Color32::from_black_alpha(alpha),
        };
        v.window_shadow = shadow(32, if self.dark { 140 } else { 50 });
        v.popup_shadow = shadow(16, if self.dark { 110 } else { 35 });
        v.weak_text_color = Some(self.muted);
        v.hyperlink_color = self.accent_text;
        v.error_fg_color = self.error;
        v.warn_fg_color = self.warn;
        v.selection.bg_fill = self.tint;
        v.selection.stroke = Stroke::new(line::STRONG, self.accent_text);
        v.slider_trailing_fill = true;
        v.text_cursor.stroke.color = self.accent_text;
        for (w, fill, edge) in [
            (&mut v.widgets.noninteractive, self.surface, self.border),
            (&mut v.widgets.inactive, self.raised, self.border),
            (&mut v.widgets.hovered, self.hover, self.muted),
            (&mut v.widgets.active, self.press, self.accent_text),
            (&mut v.widgets.open, self.hover, self.muted),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(line::THIN, edge);
            w.fg_stroke = Stroke::new(line::THIN, self.text);
            w.corner_radius = CornerRadius::same(radius::M as u8);
            w.expansion = 0.0;
        }
        v
    }
}

/// Aplica as configurações visuais. Chamada ao abrir e a cada mudança.
pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let tokens = |id| Tokens::build(id, settings.accent, settings.compact);
    ctx.set_visuals_of(Theme::Light, tokens(settings.light).visuals());
    ctx.set_visuals_of(Theme::Dark, tokens(settings.dark).visuals());
    ctx.set_theme(match settings.appearance {
        Appearance::System => ThemePreference::System,
        Appearance::Light => ThemePreference::Light,
        Appearance::Dark => ThemePreference::Dark,
    });
    ctx.set_zoom_factor(settings.scale);
    let size = settings.font_size;
    let compact = settings.compact;
    let title = || FontFamily::Name(TITLE_FONT.into());
    let bold = || FontFamily::Name(BOLD_FONT.into());
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, 0.86, FontFamily::Proportional),
            (TextStyle::Body, 1.0, FontFamily::Proportional),
            (TextStyle::Button, 1.0, FontFamily::Proportional),
            (TextStyle::Monospace, 0.95, FontFamily::Monospace),
            (strong(), 1.0, bold()),
            (TextStyle::Heading, 1.6, title()),
            (number(), 2.1, title()),
            (display(), 3.2, title()),
        ]
        .into_iter()
        .map(|(style, scale, family)| (style, FontId::new((size * scale).round(), family)))
        .collect();
        let s = &mut style.spacing;
        s.item_spacing = if compact {
            vec2(space::S, space::XS)
        } else {
            vec2(space::S, space::S)
        };
        s.button_padding = if compact {
            vec2(space::S, 2.0)
        } else {
            vec2(space::M, space::XS)
        };
        s.interact_size.y = (size * if compact { 1.7 } else { 2.2 }).round();
        s.window_margin = Margin::same(space::XL as i8);
        s.menu_margin = Margin::same(space::S as i8);
        s.combo_width = 0.0;
        s.icon_width = size * 1.2;
        s.slider_width = 160.0;
        let calm = settings.reduce_motion;
        style.animation_time = if calm { 0.0 } else { 0.12 };
        style.visuals.text_cursor.blink = !calm;
        style.scroll_animation = if calm {
            ScrollAnimation {
                points_per_second: f32::INFINITY,
                duration: Rangef::new(0.0, 0.0),
            }
        } else {
            ScrollAnimation::default()
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_readable_even_with_odd_accents() {
        let accents = [
            None,
            Some([255, 255, 0]),
            Some([0; 3]),
            Some([255; 3]),
            Some([128; 3]),
        ];
        for id in ThemeId::LIGHT.into_iter().chain(ThemeId::DARK) {
            for accent in accents {
                let t = Tokens::build(id, accent, false);
                let rest = [t.bg, t.surface, t.raised];
                let mut pairs = vec![(t.on_accent, t.accent), (on_color(t.error), t.error)];
                for ink in [t.text, t.muted, t.accent_text, t.success, t.warn, t.error] {
                    pairs.extend(rest.map(|back| (ink, back)));
                }
                pairs.extend([t.hover, t.press, t.tint].map(|back| (t.text, back)));
                for (ink, back) in pairs {
                    let ratio = contrast(ink, back);
                    assert!(
                        ratio >= MIN_CONTRAST,
                        "{}: {ink:?} em {back:?} = {ratio}",
                        id.name()
                    );
                }
            }
        }
        assert_eq!(ThemeId::OledBlack.tokens().bg, Color32::BLACK);
        assert_eq!(ThemeId::OledBlack.tokens().surface, Color32::BLACK);
    }
}
