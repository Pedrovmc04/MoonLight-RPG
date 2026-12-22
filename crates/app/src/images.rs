//! Imagens dos documentos, só na memória. Abrir o arquivo acontece em outra linha de
//! execução, com limites, para uma imagem ruim não travar a tela.

use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use moonlight_core::docs::{ImageId, MAX_IMAGE_SIDE};

/// Lado máximo depois de reduzir para a tela.
const SHOWN_SIDE: u32 = 2048;
/// Imagens prontas ao mesmo tempo. Passou disso, saem as vistas há mais tempo.
const MAX_READY: usize = 24;

pub enum State {
    Loading,
    Ready(TextureHandle),
    Failed,
}

struct Entry {
    state: State,
    /// Último quadro em que apareceu.
    seen: u64,
}

pub struct Images {
    all: HashMap<ImageId, Entry>,
    wanted: Vec<ImageId>,
    tx: Sender<(ImageId, Option<ColorImage>)>,
    rx: Receiver<(ImageId, Option<ColorImage>)>,
    frame: u64,
}

impl Default for Images {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            all: HashMap::new(),
            wanted: Vec::new(),
            tx,
            rx,
            frame: 0,
        }
    }
}

impl Images {
    /// O estado da imagem; na primeira vez, entra na fila de pedidos.
    pub fn get(&mut self, id: ImageId) -> &State {
        let entry = self.all.entry(id).or_insert_with(|| {
            self.wanted.push(id);
            Entry {
                state: State::Loading,
                seen: 0,
            }
        });
        entry.seen = self.frame;
        &entry.state
    }

    /// Imagens que ainda precisam ser buscadas.
    pub fn take_wanted(&mut self) -> Vec<ImageId> {
        std::mem::take(&mut self.wanted)
    }

    pub fn arrived(&mut self, ctx: &Context, id: ImageId, bytes: Option<Arc<[u8]>>) {
        // Um documento retirado no meio do caminho não volta para a memória.
        if !self.all.contains_key(&id) {
            return;
        }
        let Some(bytes) = bytes else {
            self.put(id, State::Failed);
            return;
        };
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send((id, decode(&bytes)));
            ctx.request_repaint();
        });
    }

    fn put(&mut self, id: ImageId, state: State) {
        if let Some(entry) = self.all.get_mut(&id) {
            entry.state = state;
        }
    }

    /// Uma vez por quadro: transforma o que ficou pronto em textura.
    pub fn poll(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok((id, image)) = self.rx.try_recv() {
            let state = match image {
                Some(image) => {
                    let options = TextureOptions::LINEAR
                        .with_mipmap_mode(Some(eframe::egui::TextureFilter::Linear));
                    State::Ready(ctx.load_texture("imagem", image, options))
                }
                None => State::Failed,
            };
            self.put(id, state);
        }
        while self.all.len() > MAX_READY {
            let old = self.all.iter().filter(|(_, e)| e.seen + 2 < self.frame);
            let Some(id) = old.min_by_key(|(_, e)| e.seen).map(|(id, _)| *id) else {
                break;
            };
            self.all.remove(&id);
        }
    }

    /// Solta as imagens que nenhum documento visível cita mais.
    pub fn keep(&mut self, cited: &BTreeSet<ImageId>) {
        self.all.retain(|id, _| cited.contains(id));
        self.wanted.retain(|id| cited.contains(id));
    }

    /// Depois de reconectar, tenta de novo o que não veio.
    pub fn retry(&mut self) {
        self.all.retain(|_, e| matches!(e.state, State::Ready(_)));
        self.wanted.clear();
    }
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    reader.limits(limits);
    let mut image = reader.decode().ok()?;
    if image.width().max(image.height()) > SHOWN_SIDE {
        image = image.thumbnail(SHOWN_SIDE, SHOWN_SIDE);
    }
    let pixels = image.into_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_reduced_and_bad_ones_fail() {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(3000, 10)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        assert_eq!(decode(&png).unwrap().resolution(), [2048, 7]);
        assert!(decode(&png[..png.len() / 2]).is_none());
        assert!(decode(b"nada").is_none());
    }

    #[test]
    fn revoked_images_leave_the_memory() {
        let ctx = Context::default();
        let mut images = Images::default();
        images.get(ImageId(1));
        images.get(ImageId(2));
        images.get(ImageId(2));
        assert_eq!(images.take_wanted(), [ImageId(1), ImageId(2)]);
        images.keep(&BTreeSet::from([ImageId(2)]));
        images.arrived(&ctx, ImageId(1), None);
        assert!(!images.all.contains_key(&ImageId(1)));
        images.arrived(&ctx, ImageId(2), None);
        assert!(matches!(images.get(ImageId(2)), State::Failed));
        images.retry();
        images.get(ImageId(2));
        assert_eq!(images.take_wanted(), [ImageId(2)]);
    }
}
