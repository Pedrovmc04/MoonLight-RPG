//! Fontes do aplicativo: Grenze nos títulos e Atkinson Hyperlegible no texto.
//! Para trocar, substitua os arquivos em `assets/fontes` e os nomes aqui e no `build.rs`.

use std::sync::Arc;

use eframe::egui::{Context, FontDefinitions, FontFamily};

use crate::design::{BOLD_FONT, TITLE_FONT};

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let base = fonts.families[&FontFamily::Proportional].clone();
    for name in [TITLE_FONT, BOLD_FONT] {
        fonts
            .families
            .insert(FontFamily::Name(Arc::from(name)), base.clone());
    }
    #[cfg(has_fonts)]
    embed(&mut fonts);
    ctx.set_fonts(fonts);
}

/// As fontes padrão continuam atrás, para os caracteres que faltarem.
#[cfg(has_fonts)]
fn embed(fonts: &mut FontDefinitions) {
    use eframe::egui::{FontData, FontTweak, epaint::text::VariationCoords};
    let title = FontData::from_static(include_bytes!("../../../assets/fontes/Grenze[wght].ttf"))
        .tweak(FontTweak {
            coords: VariationCoords::new([(b"wght", 600.0)]),
            ..Default::default()
        });
    let regular = include_bytes!("../../../assets/fontes/AtkinsonHyperlegible-Regular.ttf");
    let bold = include_bytes!("../../../assets/fontes/AtkinsonHyperlegible-Bold.ttf");
    for (name, data, family) in [
        ("grenze", title, FontFamily::Name(TITLE_FONT.into())),
        (
            "atkinson",
            FontData::from_static(regular),
            FontFamily::Proportional,
        ),
        (
            "atkinson-bold",
            FontData::from_static(bold),
            FontFamily::Name(BOLD_FONT.into()),
        ),
    ] {
        fonts.font_data.insert(name.into(), Arc::new(data));
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
}
