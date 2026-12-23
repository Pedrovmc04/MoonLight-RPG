//! Enquadramento do retrato antes de gravar. Só o recorte final vai para a sala.
use crate::{
    board::{Ask, Context},
    design::{Tokens, radius, space},
    icons::Icon,
    map::rgb,
    native::Picker,
    widgets::{Btn, Kind, bold, dialog, dialog_buttons},
};
use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, CursorIcon, Label, Layout, Pos2, Rect,
    RichText, Sense, Slider, Stroke, TextureHandle, TextureOptions, Ui, Vec2, epaint::RectShape,
    pos2, vec2,
};
use moonlight_core::{docs::ImageId, scene::Look};
use std::{
    io::Cursor,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, channel},
    },
};

const SIDE: usize = 256;

#[derive(Clone, Copy)]
pub enum Action {
    Choose,
    Adjust,
}

#[derive(Default)]
pub struct Studio {
    picker: Option<Picker>,
    loading: Option<Receiver<Result<ColorImage, String>>>,
    editing: Option<Edit>,
    // Permite retomar um ajuste antes de fechar a ficha sem ampliar um recorte já reduzido.
    last: Option<(ImageId, Arc<ColorImage>, Framing)>,
    color: [u8; 3],
}

impl Studio {
    pub fn framing(&self) -> bool {
        self.loading.is_some() || self.editing.is_some()
    }

    pub fn busy(&self) -> bool {
        self.picker.is_some() || self.framing()
    }

    pub fn start(&mut self, action: Action, look: Look, ui: &Ui, cx: &Context, out: &mut Vec<Ask>) {
        let Some(host) = cx.host else { return };
        self.color = look.color;
        match action {
            Action::Choose => self.picker = Some(Picker::image(ui.ctx(), host, true)),
            Action::Adjust => {
                let Some(id) = look.image else { return };
                if let Some((_, source, framing)) =
                    self.last.as_ref().filter(|(old, _, _)| *old == id)
                {
                    self.editing = Some(Edit::new(source.clone(), *framing));
                    return;
                }
                // Um token antigo só tem o retrato quadrado já gravado.
                let image = host
                    .table(|table| table.image(id))
                    .ok()
                    .flatten()
                    .and_then(|bytes| image::load_from_memory(&bytes).ok());
                if let Some(image) = image {
                    let rgba = image.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let source = ColorImage::from_rgba_unmultiplied(size, &rgba);
                    self.editing = Some(Edit::new(Arc::new(source), Framing::default()));
                } else {
                    out.push(Ask::Notice(
                        "Não foi possível recuperar o retrato. Escolha a imagem novamente.".into(),
                    ));
                }
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &Ui,
        t: &Tokens,
        cx: &Context,
        out: &mut Vec<Ask>,
    ) -> Option<ImageId> {
        if let Some(answer) = self.picker.as_ref().and_then(Picker::answer) {
            self.picker = None;
            let path = answer?;
            let (tx, rx) = channel();
            let ctx = ui.ctx().clone();
            self.loading = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::viewer::read_image(path));
                ctx.request_repaint();
            });
        }
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok(image)) => {
                    self.editing = Some(Edit::new(Arc::new(image), Framing::default()))
                }
                Ok(Err(err)) => out.push(Ask::Notice(err)),
                Err(TryRecvError::Disconnected) => {
                    out.push(Ask::Notice("A leitura da imagem foi interrompida.".into()))
                }
                Err(TryRecvError::Empty) => {
                    let (cancel, close) =
                        dialog(ui.ctx(), "portrait-wait", "Preparando retrato", |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Abrindo imagem…");
                            });
                            dialog_buttons(ui, |ui| {
                                Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked()
                            })
                        });
                    if close || cancel {
                        self.loading = None;
                    }
                    return None;
                }
            }
            self.loading = None;
        }
        let edit = self.editing.as_mut()?;
        let mut cancel = false;
        let (apply, close) = dialog(ui.ctx(), "portrait-frame", "Enquadrar retrato", |ui| {
            edit.form(ui, t, rgb(self.color));
            dialog_buttons(ui, |ui| {
                let yes = Btn::new(Kind::Primary, "Aplicar")
                    .icon(Icon::Check)
                    .show(ui, t)
                    .clicked();
                cancel = Btn::new(Kind::Secondary, "Cancelar").show(ui, t).clicked();
                yes
            })
        });
        if cancel || close {
            self.editing = None;
        } else if apply {
            let bytes = edit
                .framing
                .png(&edit.source)
                .map_err(|_| {
                    out.push(Ask::Notice("Não foi possível preparar o retrato.".into()));
                })
                .ok()?;
            let id = cx.gm(out, |table| table.add_portrait(&bytes))?;
            self.last = Some((id, edit.source.clone(), edit.framing));
            self.editing = None;
            return Some(id);
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Framing {
    /// Ponto da imagem original sob o centro do token, em coordenadas normalizadas.
    center: Vec2,
    zoom: f32,
    angle: f32,
}

impl Default for Framing {
    fn default() -> Self {
        Self {
            center: Vec2::splat(0.5),
            zoom: 100.,
            angle: 0.,
        }
    }
}

impl Framing {
    /// Base inversa: a mesma transformação rege o arraste, a prévia e a arte salva.
    fn axes(self, size: Vec2) -> (Vec2, Vec2) {
        let span = size.min_elem() * 100. / self.zoom;
        let (sin, cos) = self.angle.to_radians().sin_cos();
        (vec2(cos, -sin) * span, vec2(sin, cos) * span)
    }

    fn pan(&mut self, delta: Vec2, size: Vec2) {
        let (x, y) = self.axes(size);
        self.center =
            (self.center - (x * delta.x + y * delta.y) / size).clamp(Vec2::ZERO, Vec2::splat(1.));
    }

    fn render(self, source: &ColorImage) -> ColorImage {
        let [w, h] = source.resolution();
        let size = vec2(w as f32, h as f32);
        let (dx, dy) = self.axes(size);
        let center = self.center * size;
        let mut out = ColorImage::filled([SIDE, SIDE], Color32::TRANSPARENT);
        for (i, pixel) in out.pixels_mut().iter_mut().enumerate() {
            let x = ((i % SIDE) as f32 + 0.5) / SIDE as f32 - 0.5;
            let y = ((i / SIDE) as f32 + 0.5) / SIDE as f32 - 0.5;
            let p = center + dx * x + dy * y;
            if p.x < 0. || p.y < 0. || p.x >= size.x || p.y >= size.y {
                continue;
            }
            let p = (p - Vec2::splat(0.5)).max(Vec2::ZERO);
            let (left, top) = (p.x as usize, p.y as usize);
            let right = (left + 1).min(w - 1);
            let bottom = (top + 1).min(h - 1);
            let row = |y| source[(left, y)].lerp_to_gamma(source[(right, y)], p.x.fract());
            *pixel = row(top).lerp_to_gamma(row(bottom), p.y.fract());
        }
        out
    }

    fn png(self, source: &ColorImage) -> image::ImageResult<Vec<u8>> {
        let image = self.render(source);
        let rgba = image::RgbaImage::from_fn(SIDE as u32, SIDE as u32, |x, y| {
            image::Rgba(image[(x as usize, y as usize)].to_srgba_unmultiplied())
        });
        let mut bytes = Cursor::new(Vec::new());
        rgba.write_to(&mut bytes, image::ImageFormat::Png)?;
        Ok(bytes.into_inner())
    }
}

struct Edit {
    source: Arc<ColorImage>,
    framing: Framing,
    preview: Option<(Framing, TextureHandle)>,
}
impl Edit {
    fn new(source: Arc<ColorImage>, framing: Framing) -> Self {
        Self {
            source,
            framing,
            preview: None,
        }
    }

    fn form(&mut self, ui: &mut Ui, t: &Tokens, color: Color32) {
        let side = (ui.ctx().content_rect().height() - 380.)
            .clamp(112., 236.)
            .min((ui.available_width() - 100.).max(80.));
        let [w, h] = self.source.resolution();
        let size = vec2(w as f32, h as f32);
        let (area, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), side + space::L * 2.),
            Sense::hover(),
        );
        let center = area.center();
        let pic = Rect::from_center_size(center, Vec2::splat(side));
        let handle = ui.interact(pic, ui.scope_id().with("portrait-pan"), Sense::drag());
        if handle.dragged() {
            self.framing.pan(handle.drag_delta() / side, size);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if handle.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let factor = ui.input(|i| i.zoom_delta()) * (scroll * 0.0035).exp();
            let old = self.framing.zoom;
            self.framing.zoom = (old * factor).clamp(5., 600.);
            if let Some(mouse) = handle.hover_pos() {
                self.framing.pan(
                    (mouse - center) / side * (1. - self.framing.zoom / old),
                    size,
                );
            }
        }
        ui.painter().rect_filled(area, radius::L, t.bg);
        for (dir, icon, label) in [
            (-1., Icon::Undo, "Girar 90° à esquerda"),
            (1., Icon::Redo, "Girar 90° à direita"),
        ] {
            let at = center + vec2(dir * (area.width() + side) / 4., 0.);
            let rect = Rect::from_center_size(at, Vec2::splat(ui.spacing().interact_size.y));
            let layout = Layout::left_to_right(Align::Center);
            let mut button = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(label)
                    .max_rect(rect)
                    .layout(layout),
            );
            if Btn::icon_only(icon, label)
                .kind(Kind::Secondary)
                .show(&mut button, t)
                .clicked()
            {
                self.framing.angle =
                    (self.framing.angle + dir * 90. + 180.).rem_euclid(360.) - 180.;
            }
        }
        ui.add(
            Label::new(
                RichText::new("Arraste para posicionar. Use a roda ou digite o zoom e a rotação.")
                    .small()
                    .color(t.muted),
            )
            .wrap(),
        );
        let slider = |ui: &mut Ui, label: &str, slider: Slider<'_>| {
            ui.horizontal(|ui| {
                ui.add_sized([75., ui.spacing().interact_size.y], Label::new(bold(label)));
                ui.spacing_mut().slider_width = (ui.available_width() - 87.).max(48.);
                ui.add(slider)
                    .on_hover_text("Clique no valor para digitar um número.");
            });
        };
        slider(
            ui,
            "Zoom",
            Slider::new(&mut self.framing.zoom, 5.0..=600.0)
                .step_by(1.)
                .suffix("%")
                .fixed_decimals(0),
        );
        slider(
            ui,
            "Rotação",
            Slider::new(&mut self.framing.angle, -180.0..=180.0)
                .step_by(1.)
                .suffix("°")
                .fixed_decimals(0),
        );
        ui.horizontal_wrapped(|ui| {
            if Btn::new(Kind::Ghost, "Centralizar").show(ui, t).clicked() {
                self.framing.center = Vec2::splat(0.5);
            }
            if Btn::new(Kind::Ghost, "Imagem inteira")
                .show(ui, t)
                .clicked()
            {
                self.framing.center = Vec2::splat(0.5);
                self.framing.zoom = (size.min_elem() * 100. / size.length()).max(5.);
            }
            if Btn::new(Kind::Ghost, "Redefinir").show(ui, t).clicked() {
                self.framing = Framing::default();
            }
        });
        if self
            .preview
            .as_ref()
            .is_none_or(|(old, _)| *old != self.framing)
        {
            let pixels = self.framing.render(&self.source);
            if let Some((old, texture)) = &mut self.preview {
                texture.set(pixels, TextureOptions::LINEAR);
                *old = self.framing;
            } else {
                self.preview = Some((
                    self.framing,
                    ui.ctx()
                        .load_texture("retrato", pixels, TextureOptions::LINEAR),
                ));
            }
        }
        if let Some((_, texture)) = &self.preview {
            let painter = ui.painter();
            painter.circle_filled(center, side / 2., color);
            let shape = RectShape::filled(
                pic,
                CornerRadius::same((side / 2.).ceil() as u8),
                Color32::WHITE,
            );
            painter.add(
                shape.with_texture(texture.id(), Rect::from_min_max(Pos2::ZERO, pos2(1., 1.))),
            );
            painter.circle_stroke(center, side / 2. + 2., Stroke::new(2., t.accent_text));
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes() -> ColorImage {
        let mut image = ColorImage::filled([400, 200], Color32::GREEN);
        for y in 0..200 {
            for x in 0..400 {
                if x < 100 {
                    image[(x, y)] = Color32::RED;
                }
                if x >= 200 {
                    image[(x, y)] = Color32::BLUE;
                }
            }
        }
        image
    }

    #[test]
    fn portrait_rotation_zoom_and_drag_match_the_saved_png() {
        let src = stripes();
        let mut framing = Framing::default();
        let first = framing.render(&src);
        assert_eq!(first[(40, 128)], Color32::GREEN);
        assert_eq!(first[(210, 128)], Color32::BLUE);
        framing.angle = 90.;
        let rotated = framing.render(&src);
        assert_eq!(rotated[(128, 40)], Color32::GREEN);
        assert_eq!(rotated[(128, 210)], Color32::BLUE);
        framing.zoom = 150.;
        framing.pan(vec2(0., 0.5), vec2(400., 200.));
        let result = framing.render(&src);
        assert_eq!(result[(128, 40)], Color32::RED);
        assert_eq!(result[(128, 210)], Color32::GREEN);
        let bytes = framing.png(&src).unwrap();
        let saved = moonlight_core::scene::portrait(&bytes).unwrap();
        let rgba = image::load_from_memory(&saved).unwrap().to_rgba8();
        for (x, y, p) in rgba.enumerate_pixels() {
            assert_eq!(
                p.0,
                result[(x as usize, y as usize)].to_srgba_unmultiplied()
            );
        }
        assert_eq!(src[(205, 125)], Color32::BLUE);
    }

    #[test]
    fn zooming_out_and_turning_keeps_empty_edges_transparent() {
        let frame = Framing {
            zoom: 35.,
            angle: -33.,
            ..Framing::default()
        };
        let result = frame.render(&stripes());
        assert_eq!(result[(0, 128)], Color32::TRANSPARENT);
        assert_eq!(result[(128, 0)], Color32::TRANSPARENT);
        assert_eq!(result[(128, 128)].a(), 255);
    }
}
