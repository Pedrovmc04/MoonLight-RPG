//! Músicas e efeitos. Os arquivos são do mestre; o jogador recebe só o que toca agora ou
//! toca em seguida, e nada vai para o disco dele.

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{model::clean_name, scene::ids};

pub const MAX_NAME: usize = 80;
pub const MAX_SOUND_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_SOUNDS: usize = 300;
pub const MAX_PLAYLISTS: usize = 100;
pub const MAX_TRACKS: usize = 200;
/// Milissegundos de transição entre duas músicas.
pub const MAX_FADE: u16 = 10_000;
/// Mais longo que isto não é uma música.
pub const MAX_MILLIS: u32 = 3 * 60 * 60 * 1000;
/// Um efeito que chega depois disto não toca mais.
pub const EFFECT_WINDOW: i64 = 10_000;

ids!(SoundId, PlaylistId);

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum SoundError {
    #[error("Escolha um nome de 1 a {MAX_NAME} caracteres.")]
    BadName,
    #[error("Use um arquivo MP3, M4A, WAV ou FLAC.")]
    BadFormat,
    #[error("O áudio passa de 20 MB. Use um arquivo menor ou mais comprimido, como MP3.")]
    TooBig,
    #[error("Não consegui ler a duração deste áudio.")]
    BadLength,
    #[error("Este som não existe mais.")]
    UnknownSound,
    #[error("Esta lista não existe mais.")]
    UnknownPlaylist,
    #[error("A lista está vazia.")]
    EmptyPlaylist,
    #[error("Já há sons ou listas demais nesta sala.")]
    TooMany,
}

/// Confere tamanho e tipo pelos primeiros bytes. O nome do arquivo não vale nada.
pub fn check_sound(bytes: &[u8]) -> Result<(), SoundError> {
    if bytes.len() > MAX_SOUND_BYTES {
        return Err(SoundError::TooBig);
    }
    let is = |at: usize, text: &[u8]| bytes.get(at..).is_some_and(|b| b.starts_with(text));
    let wav = is(0, b"RIFF") && is(8, b"WAVE");
    // Sem etiqueta, um MP3 começa pela marca do quadro: 11 bits ligados e camada 3.
    let frame = matches!(bytes, [0xFF, b, ..] if b & 0xE0 == 0xE0 && b & 0x06 == 0x02);
    if wav || is(0, b"fLaC") || is(0, b"ID3") || is(4, b"ftyp") || frame {
        Ok(())
    } else {
        Err(SoundError::BadFormat)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sound {
    pub id: SoundId,
    pub name: String,
    /// Toca por cima da música, uma vez só.
    pub effect: bool,
    pub millis: u32,
}

impl Sound {
    pub fn cleaned(mut self) -> Result<Self, SoundError> {
        self.name = clean_name(&self.name, MAX_NAME).ok_or(SoundError::BadName)?;
        if !(1..=MAX_MILLIS).contains(&self.millis) {
            return Err(SoundError::BadLength);
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Repeat {
    Off,
    #[default]
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    pub tracks: Vec<SoundId>,
    pub repeat: Repeat,
    pub shuffled: bool,
    /// Transição, em milissegundos.
    pub fade: u16,
}

impl Playlist {
    pub fn new() -> Self {
        Self {
            id: PlaylistId::random(),
            name: String::new(),
            tracks: Vec::new(),
            repeat: Repeat::All,
            shuffled: false,
            fade: 3000,
        }
    }

    pub fn cleaned(mut self) -> Result<Self, SoundError> {
        self.name = clean_name(&self.name, MAX_NAME).ok_or(SoundError::BadName)?;
        self.fade = self.fade.min(MAX_FADE);
        self.tracks.truncate(MAX_TRACKS);
        Ok(self)
    }
}

impl Default for Playlist {
    fn default() -> Self {
        Self::new()
    }
}

/// O que toca agora, no relógio do mestre. Não diz o nome: ele poderia estragar a surpresa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Music {
    pub track: SoundId,
    /// Quando a música começou, em milissegundos desde 1970. Diferencia duas voltas dela.
    pub started: i64,
    pub millis: u32,
    /// Parada neste ponto, em milissegundos.
    pub paused: Option<u32>,
    pub fade: u16,
    /// Para trazer antes da hora.
    pub next: Option<SoundId>,
}

/// O que a passagem do tempo fez com a música.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Same,
    Next,
    Over,
}

/// O tocador do mestre: a lista, onde ela está e quando a música começou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub playlist: PlaylistId,
    order: Vec<SoundId>,
    at: usize,
    started: i64,
    paused: Option<u32>,
}

impl Player {
    pub fn start(list: &Playlist, from: Option<SoundId>, now: i64) -> Result<Self, SoundError> {
        let mut order = list.tracks.clone();
        if list.shuffled {
            order.shuffle(&mut rand::rng());
        }
        let at = from.and_then(|id| order.iter().position(|t| *t == id));
        if let Some(at) = at.filter(|_| list.shuffled) {
            order.swap(0, at);
        }
        let at = at.filter(|_| !list.shuffled).unwrap_or(0);
        if order.is_empty() {
            return Err(SoundError::EmptyPlaylist);
        }
        Ok(Self {
            playlist: list.id,
            order,
            at,
            started: now,
            paused: None,
        })
    }

    /// A lista mudou enquanto tocava: segue da mesma música, que precisa continuar nela.
    pub fn relist(&self, list: &Playlist) -> Self {
        let next = Self::start(list, Some(self.track()), self.started);
        Self {
            paused: self.paused,
            ..next.unwrap_or_else(|_| self.clone())
        }
    }

    pub fn track(&self) -> SoundId {
        self.order[self.at]
    }

    fn next(&self, repeat: Repeat) -> Option<usize> {
        match repeat {
            Repeat::One => Some(self.at),
            Repeat::All => Some((self.at + 1) % self.order.len()),
            Repeat::Off => Some(self.at + 1).filter(|n| *n < self.order.len()),
        }
    }

    pub fn music(&self, list: &Playlist, millis: impl Fn(SoundId) -> u32) -> Music {
        let track = self.track();
        let millis = millis(track);
        Music {
            track,
            started: self.started,
            millis,
            paused: self.paused,
            // Uma música curta não passa metade do tempo sumindo.
            fade: list.fade.min((millis / 3).min(u32::from(MAX_FADE)) as u16),
            next: self.next(list.repeat).map(|n| self.order[n]),
        }
    }

    pub fn pause(&mut self, now: i64) {
        if self.paused.is_none() {
            self.paused = Some((now - self.started).clamp(0, i64::from(MAX_MILLIS)) as u32);
        }
    }

    pub fn resume(&mut self, now: i64) {
        if let Some(at) = self.paused.take() {
            self.started = now - i64::from(at);
        }
    }

    /// Vai para outra parte da mesma música.
    pub fn seek(&mut self, to: u32, now: i64) {
        self.started = now - i64::from(to);
        if self.paused.is_some() {
            self.paused = Some(to);
        }
    }

    /// Pula para a próxima ou para a anterior, dando a volta na lista.
    pub fn skip(&mut self, forward: bool, now: i64) {
        let n = self.order.len();
        self.at = (self.at + if forward { 1 } else { n - 1 }) % n;
        self.started = now;
        self.paused = self.paused.map(|_| 0);
    }

    /// Passa para a próxima quando chega a hora da transição.
    pub fn tick(&mut self, list: &Playlist, now: i64, millis: impl Fn(SoundId) -> u32) -> Turn {
        if self.paused.is_some() {
            return Turn::Same;
        }
        let mut changed = false;
        loop {
            let music = self.music(list, &millis);
            let last = music.next.is_none();
            let length = i64::from(music.millis) - if last { 0 } else { i64::from(music.fade) };
            let end = self.started + length.max(1);
            if now < end {
                return if changed { Turn::Next } else { Turn::Same };
            }
            let Some(next) = self.next(list.repeat) else {
                return Turn::Over;
            };
            self.at = next;
            // Depois de o computador dormir, recomeça daqui em vez de correr atrás.
            self.started = if now - end > 5000 { now } else { end };
            changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(repeat: Repeat) -> Playlist {
        Playlist {
            name: "Viagem".into(),
            tracks: vec![SoundId(1), SoundId(2)],
            repeat,
            fade: 1000,
            ..Playlist::new()
        }
    }

    #[test]
    fn the_queue_follows_the_clock() {
        let millis = |_| 10_000;
        let l = list(Repeat::Off);
        let mut p = Player::start(&l, None, 0).unwrap();
        assert_eq!(p.tick(&l, 8999, millis), Turn::Same);
        assert_eq!(p.tick(&l, 9100, millis), Turn::Next);
        let music = p.music(&l, millis);
        assert_eq!(
            (music.track, music.started, music.next),
            (SoundId(2), 9000, None)
        );
        p.pause(12_000);
        assert_eq!(p.tick(&l, 99_000, millis), Turn::Same);
        p.resume(20_000);
        assert_eq!(p.music(&l, millis).started, 17_000);
        assert_eq!(p.tick(&l, 26_999, millis), Turn::Same);
        assert_eq!(p.tick(&l, 27_000, millis), Turn::Over, "acabou");

        let l = list(Repeat::One);
        let mut p = Player::start(&l, Some(SoundId(2)), 0).unwrap();
        assert_eq!(p.tick(&l, 9000, millis), Turn::Next);
        assert_eq!(p.track(), SoundId(2));
        let l = list(Repeat::All);
        assert_eq!(p.tick(&l, 18_000, millis), Turn::Next);
        assert_eq!(p.track(), SoundId(1));
        // O computador dormiu: recomeça agora.
        assert_eq!(p.tick(&l, 900_000, millis), Turn::Next);
        assert_eq!(p.music(&l, millis).started, 900_000);
        p.skip(false, 900_001);
        assert_eq!(p.track(), SoundId(1));
    }

    #[test]
    fn only_real_audio_enters() {
        for good in [
            &b"RIFF\0\0\0\0WAVEfmt "[..],
            b"ID3\x04",
            b"fLaC\0",
            b"\0\0\0\x20ftypM4A ",
            b"\xFF\xFB\x90\x00",
        ] {
            assert_eq!(check_sound(good), Ok(()));
        }
        for bad in [
            &b""[..],
            b"MZ\x90",
            b"\x89PNG",
            b"RIFF\0\0\0\0AVI ",
            b"\xFF\xD8\xFF",
        ] {
            assert_eq!(check_sound(bad), Err(SoundError::BadFormat));
        }
        assert_eq!(
            check_sound(&vec![0; MAX_SOUND_BYTES + 1]),
            Err(SoundError::TooBig)
        );
    }
}
