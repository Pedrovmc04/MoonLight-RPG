//! Visualizador local do mestre. A aba guarda a posição e só a página em exibição.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
};

use crate::{
    design::{Tokens, space},
    dock::{Dock, Tab},
    icons::Icon,
    widgets::{Btn, Kind, message},
};
use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, DragValue, Rect, RichText, Sense, TextureHandle,
    TextureOptions, Ui, Vec2, pos2,
};
use moonlight_core::folders::documents as local;

#[derive(Default)]
pub struct Viewers {
    next: u32,
    views: HashMap<Tab, View>,
}

impl Viewers {
    fn find(&self, folder: &str, name: &str) -> Option<Tab> {
        self.views
            .iter()
            .find_map(|(tab, v)| (v.folder == folder && v.name == name).then_some(*tab))
    }

    pub fn active(&self, dock: &Dock, folder: &str, name: &str) -> bool {
        self.find(folder, name).is_some_and(|tab| dock.shows(tab))
    }

    pub fn close_matching(&mut self, dock: &mut Dock, matches: impl Fn(&str, &str) -> bool) {
        self.views.retain(|tab, view| {
            if matches(&view.folder, &view.name) {
                dock.close(*tab);
                false
            } else {
                true
            }
        });
    }

    pub fn open(&mut self, folder: String, name: String) -> Tab {
        if let Some(tab) = self.find(&folder, &name) {
            return tab;
        }
        self.next += 1;
        let pdf = Path::new(&name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        let tab = if pdf {
            Tab::Pdf(self.next)
        } else {
            Tab::Image(self.next)
        };
        self.views.insert(
            tab,
            View {
                folder,
                name,
                pdf,
                page: 1,
                pages: 1,
                zoom: 1.,
                offset: Vec2::ZERO,
                texture: None,
                loading: None,
                error: None,
            },
        );
        tab
    }

    pub fn title(&self, tab: Tab) -> &str {
        self.views.get(&tab).map_or("Arquivo", |v| v.name.as_str())
    }

    #[cfg(test)]
    pub fn rendered(&self, tab: Tab, page: u32) -> bool {
        let view = &self.views[&tab];
        assert!(view.error.is_none(), "{:?}", view.error);
        view.texture.is_some() && view.page == page
    }

    pub fn moved(&mut self, from: &str, name: &str, to: &str) {
        if let Some(tab) = self.find(from, name)
            && let Some(view) = self.views.get_mut(&tab)
        {
            view.folder = to.to_owned();
            view.loading = None;
            view.error = None;
        }
    }

    pub fn sync(&mut self, dock: &Dock) {
        self.views.retain(|tab, view| {
            if !dock.shows(*tab) {
                view.texture = None;
                view.loading = None;
            }
            dock.contains(*tab)
        });
    }

    pub fn show(&mut self, ui: &mut Ui, t: &Tokens, tab: Tab, root: &Path) {
        if let Some(view) = self.views.get_mut(&tab) {
            view.show(ui, t, root);
        }
    }
}

struct Page {
    image: ColorImage,
    count: u32,
}

struct View {
    folder: String,
    name: String,
    pdf: bool,
    page: u32,
    pages: u32,
    zoom: f32,
    offset: Vec2,
    texture: Option<TextureHandle>,
    loading: Option<Receiver<Result<Page, String>>>,
    error: Option<String>,
}

impl View {
    fn load(&mut self, ctx: &egui::Context, root: &Path) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok(page)) => {
                    self.pages = page.count;
                    self.texture = Some(ctx.load_texture(
                        "documento-local",
                        page.image,
                        TextureOptions::LINEAR,
                    ));
                }
                Ok(Err(error)) => self.error = Some(error),
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("A leitura foi interrompida.".into())
                }
                Err(TryRecvError::Empty) => return,
            }
            self.loading = None;
        }
        if self.texture.is_some() || self.error.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.loading = Some(rx);
        let (root, folder, name) = (root.to_owned(), self.folder.clone(), self.name.clone());
        let limit = ctx.input(|i| i.max_texture_side.min(3072) as u32);
        let (page, pdf, ctx) = (self.page, self.pdf, ctx.clone());
        std::thread::spawn(move || {
            let result = local::file(&root, &folder, &name)
                .map_err(|_| {
                    "Arquivo indisponível. Confira se ele ainda está na pasta da mesa.".to_owned()
                })
                .and_then(|path| read_page(path, pdf, page, limit));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn zoom_by(&mut self, scale: f32, anchor: Vec2) {
        let zoom = (self.zoom * scale).clamp(0.25, 8.);
        self.offset = anchor + (self.offset - anchor) * (zoom / self.zoom);
        self.zoom = zoom;
    }

    fn toolbar(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            if self.pdf {
                let old = self.page;
                let enabled = self.loading.is_none();
                if Btn::icon_only(Icon::Previous, "Página anterior")
                    .enabled(enabled && self.page > 1)
                    .show(ui, t)
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.add_enabled(
                    enabled,
                    DragValue::new(&mut self.page)
                        .range(1..=self.pages)
                        .update_while_editing(false),
                )
                .on_hover_text("Ir para a página");
                ui.add(
                    egui::Label::new(RichText::new(format!("de {}", self.pages)).color(t.muted))
                        .extend(),
                );
                if Btn::icon_only(Icon::Next, "Próxima página")
                    .enabled(enabled && self.page < self.pages)
                    .show(ui, t)
                    .clicked()
                {
                    self.page += 1;
                }
                if self.page != old {
                    self.texture = None;
                    self.error = None;
                    self.offset = Vec2::ZERO;
                }
                ui.separator();
            }
            if Btn::icon_only(Icon::Minus, "Diminuir zoom")
                .enabled(self.zoom > 0.25)
                .show(ui, t)
                .clicked()
            {
                self.zoom_by(0.8, Vec2::ZERO);
            }
            ui.add(egui::Label::new(format!("{:.0}%", self.zoom * 100.)).extend());
            let zoom_in = Btn::icon_only(Icon::Plus, "Aumentar zoom")
                .enabled(self.zoom < 8.)
                .show(ui, t);
            if zoom_in.clicked() {
                self.zoom_by(1.25, Vec2::ZERO);
            }
            if Btn::icon_only(Icon::Fit, "Ajustar à tela")
                .show(ui, t)
                .clicked()
            {
                self.zoom = 1.;
                self.offset = Vec2::ZERO;
            }
        });
    }

    fn show(&mut self, ui: &mut Ui, t: &Tokens, root: &Path) {
        self.toolbar(ui, t);
        ui.separator();
        self.load(ui.ctx(), root);
        if let Some(why) = &self.error {
            message(ui, Icon::Alert, t.error, why);
            if Btn::new(Kind::Secondary, "Tentar novamente")
                .show(ui, t)
                .clicked()
            {
                self.error = None;
                self.page = 1;
                ui.ctx().request_repaint();
            }
            return;
        }
        let Some(texture) = &self.texture else {
            ui.centered_and_justified(|ui| {
                ui.spinner();
            });
            return;
        };
        let (id, pixels) = (texture.id(), texture.resolution_vec2());
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        if !area.is_positive() {
            return;
        }
        if response.hovered() {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            let scale = ui.input(|i| i.zoom_delta());
            if let Some(pos) = response.hover_pos() {
                let scale = if scale != 1. {
                    scale
                } else {
                    (wheel * 0.0035).exp()
                };
                self.zoom_by(scale, pos - area.center());
            }
        }
        if response.dragged() {
            self.offset += response.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        let fit = (area.width() / pixels.x).min(area.height() / pixels.y);
        let size = pixels * fit * self.zoom;
        let limit = ((size - area.size()) * 0.5).max(Vec2::ZERO);
        self.offset = self.offset.clamp(-limit, limit);
        let rect = Rect::from_center_size(area.center() + self.offset, size);
        ui.painter_at(area).image(
            id,
            rect,
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            Color32::WHITE,
        );
    }
}

/// Decodifica com os mesmos formatos e orientação usados na aba de imagens.
pub fn read_image(path: PathBuf) -> Result<ColorImage, String> {
    read_page(path, false, 1, 3072).map(|page| page.image)
}

#[cfg(windows)]
fn read_page(path: PathBuf, pdf: bool, number: u32, limit: u32) -> Result<Page, String> {
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Graphics::Imaging::{
            BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform,
            ColorManagementMode, ExifOrientationMode,
        },
        Storage::{FileAccessMode, StorageFile, Streams::InMemoryRandomAccessStream},
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        core::{HSTRING, Result as WinResult},
    };

    fn decode(path: &Path, pdf: bool, number: u32, limit: u32) -> WinResult<Page> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let (decoder, count) = if pdf {
            let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
            let count = document.PageCount()?;
            let page = document.GetPage(number - 1)?;
            let size = page.Size()?;
            let scale = limit.min(2400) as f32 / size.Width.max(size.Height).max(1.);
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth((size.Width * scale).round().max(1.) as u32)?;
            options.SetDestinationHeight((size.Height * scale).round().max(1.) as u32)?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?
                .join()?;
            page.Close()?;
            stream.Seek(0)?;
            (BitmapDecoder::CreateAsync(&stream)?.join()?, count)
        } else {
            let stream = file.OpenAsync(FileAccessMode::Read)?.join()?;
            (BitmapDecoder::CreateAsync(&stream)?.join()?, 1)
        };
        let (width, height) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
        let scale = (limit as f32 / width.max(height) as f32).min(1.);
        let scaled = |n: u32| (n as f32 * scale).round().max(1.) as u32;
        let transform = BitmapTransform::new()?;
        transform.SetScaledWidth(scaled(width))?;
        transform.SetScaledHeight(scaled(height))?;
        let pixels = decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Premultiplied,
                &transform,
                ExifOrientationMode::RespectExifOrientation,
                ColorManagementMode::ColorManageToSRgb,
            )?
            .join()?
            .DetachPixelData()?;
        let size = [
            scaled(decoder.OrientedPixelWidth()?) as usize,
            scaled(decoder.OrientedPixelHeight()?) as usize,
        ];
        if pixels.len() != size[0] * size[1] * 4 {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ));
        }
        Ok(Page {
            image: ColorImage::from_rgba_premultiplied(size, &pixels),
            count,
        })
    }

    // SAFETY: cada leitura roda em uma thread nova. Todos os objetos WinRT são
    // liberados por decode antes de encerrar o apartamento nesta mesma thread.
    let result = unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)
            .map_err(|_| "Não foi possível iniciar o leitor do Windows.")?;
        let page = decode(&path, pdf, number, limit);
        RoUninitialize();
        page
    };
    result.map_err(|_| {
        if pdf {
            "Não foi possível ler esta página. Confira se o PDF está íntegro e sem senha.".into()
        } else {
            "Não foi possível ler a imagem. Confira o formato e os codecs instalados no Windows."
                .into()
        }
    })
}

#[cfg(not(windows))]
fn read_page(path: PathBuf, pdf: bool, _: u32, limit: u32) -> Result<Page, String> {
    if pdf {
        return Err("O leitor de PDF requer o Windows.".into());
    }
    let image = image::open(path)
        .map_err(|e| e.to_string())?
        .thumbnail(limit, limit)
        .to_rgba8();
    Ok(Page {
        image: ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            &image,
        ),
        count: 1,
    })
}

/// PDF mínimo de duas páginas para testar o leitor real com cores distintas.
#[cfg(all(test, windows))]
pub fn sample_pdf() -> String {
    use std::fmt::Write;
    let mut pdf = String::from("%PDF-1.4\n");
    let mut index = String::from("xref\n0 7\n0000000000 65535 f \n");
    let mut object = |n: usize, body: &str| {
        writeln!(index, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{n} 0 obj\n{body}\nendobj").unwrap();
    };
    object(1, "<< /Type /Catalog /Pages 2 0 R >>");
    object(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>");
    for i in 3..=4 {
        object(
            i,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources << >> /Contents {} 0 R >>",
                i + 2
            ),
        );
    }
    for (n, color) in [(5, "1 0 0"), (6, "0 0 1")] {
        let content = format!("{color} rg 0 0 200 300 re f\n");
        object(
            n,
            &format!(
                "<< /Length {} >>\nstream\n{content}endstream",
                content.len()
            ),
        );
    }
    let start = pdf.len();
    write!(
        pdf,
        "{index}trailer\n<< /Root 1 0 R /Size 7 >>\nstartxref\n{start}\n%%EOF\n"
    )
    .unwrap();
    pdf
}

#[cfg(all(test, windows))]
#[test]
fn render_pdf_pages_with_native_reader() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("Códice.pdf");
    std::fs::write(&pdf, sample_pdf()).unwrap();
    for (page, color) in [(1, Color32::RED), (2, Color32::BLUE)] {
        let view = read_page(pdf.clone(), true, page, 300).unwrap();
        assert_eq!(view.count, 2);
        assert_eq!(view.image.resolution(), [200, 300]);
        assert_eq!(view.image[(100, 150)], color);
    }
    std::fs::write(&pdf, b"arquivo incompleto").unwrap();
    assert!(read_page(pdf, true, 1, 300).is_err());
}
