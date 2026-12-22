use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{design::ThemeId, dock::Dock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

/// Sala em que a pessoa entrou como jogador.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinedRoom {
    pub room: String,
    pub invite: String,
    /// Última entrada, em milissegundos desde 1970.
    #[serde(default)]
    pub last: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    pub light: ThemeId,
    pub dark: ThemeId,
    /// `None` usa a cor do tema.
    pub accent: Option<[u8; 3]>,
    pub font_size: f32,
    pub scale: f32,
    pub compact: bool,
    pub reduce_motion: bool,
    /// `None` acompanha o monitor.
    pub fps_limit: Option<u32>,
    /// Volumes de 0 a 1.
    pub music: f32,
    pub effects: f32,
    pub player_name: String,
    pub joined: Vec<JoinedRoom>,
    /// Abas de cada sala, da usada por último para a mais antiga.
    pub layouts: Vec<(String, Dock)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            light: ThemeId::Porcelain,
            dark: ThemeId::TokyoNight,
            accent: None,
            font_size: 15.0,
            scale: 1.0,
            compact: false,
            reduce_motion: false,
            fps_limit: None,
            music: 0.6,
            effects: 0.8,
            player_name: String::new(),
            joined: Vec::new(),
            layouts: Vec::new(),
        }
    }
}

pub const FONT_SIZES: std::ops::RangeInclusive<f32> = 12.0..=22.0;
pub const SCALES: [f32; 7] = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75];
pub const FPS_LIMITS: [u32; 4] = [30, 60, 120, 144];
const MAX_JOINED: usize = 12;
const MAX_LAYOUTS: usize = 30;

impl Settings {
    fn file(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    /// Um arquivo ilegível é guardado ao lado e substituído pelo padrão.
    pub fn load(dir: &Path) -> Self {
        let file = Self::file(dir);
        let Ok(text) = fs::read_to_string(&file) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(settings) => settings.sane(),
            Err(_) => {
                let _ = fs::rename(&file, file.with_extension("json.bak"));
                Self::default()
            }
        }
    }

    fn sane(mut self) -> Self {
        self.font_size = self.font_size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        self.scale = self.scale.clamp(SCALES[0], SCALES[SCALES.len() - 1]);
        self.fps_limit = self.fps_limit.map(|f| f.clamp(10, 1000));
        self.music = self.music.clamp(0.0, 1.0);
        self.effects = self.effects.clamp(0.0, 1.0);
        if self.light.is_dark() {
            self.light = Self::default().light;
        }
        if !self.dark.is_dark() {
            self.dark = Self::default().dark;
        }
        self
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let file = Self::file(dir);
        let temp = file.with_extension("json.tmp");
        fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(temp, file)
    }

    /// Coloca a sala no topo da lista. `same` diz se um convite leva à mesma sala.
    pub fn remember(&mut self, joined: JoinedRoom, same: impl Fn(&str) -> bool) {
        self.joined.retain(|j| !same(&j.invite));
        self.joined.insert(0, joined);
        self.joined.truncate(MAX_JOINED);
    }

    /// Abas da última vez nesta sala.
    pub fn layout(&self, room: &str) -> Dock {
        let saved = self.layouts.iter().find(|(r, _)| r == room);
        saved.map_or_else(Dock::default, |(_, dock)| dock.clone().sane())
    }

    pub fn save_layout(&mut self, room: &str, dock: &Dock) {
        if self
            .layouts
            .first()
            .is_some_and(|(r, d)| r == room && d == dock)
        {
            return;
        }
        self.layouts.retain(|(r, _)| r != room);
        self.layouts.insert(0, (room.to_owned(), dock.clone()));
        self.layouts.truncate(MAX_LAYOUTS);
    }
}

/// Chave que identifica este jogador nas salas. Criada uma vez e guardada à parte.
pub fn load_identity(dir: &Path) -> io::Result<[u8; 32]> {
    let file = dir.join("identity.key");
    match fs::read(&file) {
        Ok(bytes) => bytes.try_into().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "identity.key está danificado")
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(dir)?;
            let key = moonlight_core::net::new_key();
            fs::write(&file, key)?;
            Ok(key)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_recover_from_damage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let changed = Settings {
            appearance: Appearance::Dark,
            dark: ThemeId::OledBlack,
            accent: Some([1, 2, 3]),
            font_size: 18.0,
            compact: true,
            fps_limit: Some(60),
            ..Settings::default()
        };
        changed.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), changed);

        // Campos ausentes e valores absurdos não impedem o aplicativo de abrir.
        let file = Settings::file(dir.path());
        fs::write(&file, r#"{"font_size": 900.0, "light": "OledBlack"}"#).unwrap();
        let fixed = Settings::load(dir.path());
        assert_eq!((fixed.font_size, fixed.light), (22.0, ThemeId::Porcelain));

        fs::write(&file, "{quebrado").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        assert!(dir.path().join("settings.json.bak").exists());
    }

    #[test]
    fn tabs_come_back_and_old_rooms_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        let mut dock = Dock::default();
        dock.open(crate::dock::Tab::Party);
        settings.save_layout("sala", &dock);
        settings.save(dir.path()).unwrap();
        let mut back = Settings::load(dir.path());
        assert_eq!(back.layout("sala"), dock);
        assert_eq!(back.layout("outra"), Dock::default());
        for n in 0..MAX_LAYOUTS {
            back.save_layout(&n.to_string(), &dock);
        }
        assert_eq!(back.layouts.len(), MAX_LAYOUTS);
        assert_eq!(back.layout("sala"), Dock::default());
    }

    #[test]
    fn identity_is_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_identity(dir.path()).unwrap();
        assert_eq!(load_identity(dir.path()).unwrap(), first);
        fs::write(dir.path().join("identity.key"), b"curto").unwrap();
        assert!(load_identity(dir.path()).is_err());
    }
}
