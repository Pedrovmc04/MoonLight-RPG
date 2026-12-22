//! O símbolo do aplicativo, quando os arquivos estão em `assets/marca`.

use eframe::egui::{
    ColorImage, Context, IconData, Id, TextureHandle, TextureOptions, Ui, Vec2, load::SizedTexture,
};

#[cfg(has_symbol)]
const SYMBOL: Option<&[u8]> = Some(include_bytes!("../../../assets/marca/simbolo-app-512.png"));
#[cfg(not(has_symbol))]
const SYMBOL: Option<&[u8]> = None;

/// Ícone da janela. Sem o símbolo, fica o ícone padrão do Windows.
pub fn window_icon() -> IconData {
    SYMBOL
        .and_then(|png| eframe::icon_data::from_png_bytes(png).ok())
        .unwrap_or_default()
}

fn texture(ctx: &Context) -> Option<TextureHandle> {
    let id = Id::unique("symbol");
    if let Some(ready) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(ready);
    }
    let icon = eframe::icon_data::from_png_bytes(SYMBOL?).ok()?;
    let size = [icon.width as usize, icon.height as usize];
    let image = ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let options =
        TextureOptions::LINEAR.with_mipmap_mode(Some(eframe::egui::TextureFilter::Linear));
    let handle = ctx.load_texture("symbol", image, options);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// Mostra o símbolo com `side` pontos de lado. Sem o arquivo, não ocupa espaço.
pub fn symbol(ui: &mut Ui, side: f32) {
    if let Some(texture) = texture(ui.ctx()) {
        ui.image(SizedTexture::new(texture.id(), Vec2::splat(side)));
    }
}
