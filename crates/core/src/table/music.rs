//! Música e efeitos na mesa: o que toca, desde quando e quem pode buscar cada arquivo.

use std::collections::BTreeMap;

use super::{Event, GmError, Table};
use crate::{
    model::PlayerId,
    protocol::HostMsg,
    sound::{
        EFFECT_WINDOW, MAX_PLAYLISTS, MAX_SOUNDS, Music, Player, Playlist, PlaylistId, Sound,
        SoundError, SoundId, Turn, check_sound,
    },
    store::{Store, StoreError, now_ms},
};

const PLAYLIST: &str = "lista";

#[derive(Default)]
pub(super) struct Jukebox {
    sounds: BTreeMap<SoundId, Sound>,
    lists: BTreeMap<PlaylistId, Playlist>,
    player: Option<Player>,
    /// Efeitos tocados há pouco, com a hora.
    recent: Vec<(SoundId, i64)>,
}

/// O que o mestre vê: tudo que há na sala e o que toca.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records {
    pub sounds: Vec<Sound>,
    pub lists: Vec<Playlist>,
    pub playing: Option<PlaylistId>,
}

impl Jukebox {
    pub(super) fn load(store: &Store) -> Result<Self, StoreError> {
        let lists = store.pieces::<Playlist>(PLAYLIST)?;
        Ok(Self {
            sounds: store.sounds()?.into_iter().map(|s| (s.id, s)).collect(),
            lists: lists.into_iter().map(|l| (l.id, l)).collect(),
            ..Default::default()
        })
    }

    pub(super) fn music(&self) -> Option<Music> {
        let player = self.player.as_ref()?;
        let list = self.lists.get(&player.playlist)?;
        Some(player.music(list, |id| self.millis(id)))
    }

    fn millis(&self, id: SoundId) -> u32 {
        self.sounds.get(&id).map_or(1, |s| s.millis)
    }
}

/// Confere e copia os sons de uma sala importada.
pub(crate) fn copy_sounds(from: &Store, to: &Store) -> Result<bool, StoreError> {
    let sounds = from.sounds()?;
    let lists = from.pieces::<Playlist>(PLAYLIST)?;
    if sounds.len() > MAX_SOUNDS || lists.len() > MAX_PLAYLISTS {
        return Ok(false);
    }
    for sound in sounds {
        let bytes = from.sound_bytes(sound.id)?.unwrap_or_default();
        match (sound.cleaned(), check_sound(&bytes)) {
            (Ok(sound), Ok(())) => to.put_sound(&sound, &bytes)?,
            _ => return Ok(false),
        }
    }
    for list in lists {
        match list.cleaned() {
            Ok(list) => to.put_piece(PLAYLIST, list.id.0, &list)?,
            Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

impl Table {
    pub(super) fn announce_records(&self) {
        let j = &self.jukebox;
        let mut sounds: Vec<_> = j.sounds.values().cloned().collect();
        sounds.sort_by_key(|s| s.name.to_lowercase());
        let mut lists: Vec<_> = j.lists.values().cloned().collect();
        lists.sort_by_key(|l| l.name.to_lowercase());
        self.events.send(Event::Records(Records {
            sounds,
            lists,
            playing: j.player.as_ref().map(|p| p.playlist),
        }));
    }

    fn sync_music(&mut self) {
        self.announce_records();
        let music = self.jukebox.music();
        self.events.send(Event::Music(music.clone()));
        let seats = self.seats.keys();
        let seats = seats.map(|p| (*p, HostMsg::Music(music.clone())));
        let seats = seats.collect();
        self.deliver(seats);
    }

    pub fn add_sound(&mut self, sound: Sound, bytes: &[u8]) -> Result<(), GmError> {
        check_sound(bytes)?;
        let sound = sound.cleaned()?;
        if self.jukebox.sounds.len() >= MAX_SOUNDS {
            return Err(SoundError::TooMany.into());
        }
        self.store.put_sound(&sound, bytes)?;
        self.jukebox.sounds.insert(sound.id, sound);
        self.announce_records();
        Ok(())
    }

    /// Nome e tipo. A duração é a do arquivo e não muda.
    pub fn edit_sound(&mut self, id: SoundId, name: &str, effect: bool) -> Result<(), GmError> {
        let old = self.jukebox.sounds.get(&id);
        let old = old.ok_or(SoundError::UnknownSound)?.clone();
        let sound = Sound {
            name: name.into(),
            effect,
            ..old
        };
        let sound = sound.cleaned()?;
        self.store.edit_sound(&sound)?;
        self.jukebox.sounds.insert(id, sound);
        self.announce_records();
        Ok(())
    }

    /// Sai também das listas. A que estiver tocando para, se era ele.
    pub fn delete_sound(&mut self, id: SoundId) -> Result<(), GmError> {
        let lists = self.jukebox.lists.values();
        let lists: Vec<_> = lists.filter(|l| l.tracks.contains(&id)).cloned().collect();
        self.store.drop_sound(id)?;
        self.jukebox.sounds.remove(&id);
        self.jukebox.recent.retain(|(s, _)| *s != id);
        for mut list in lists {
            list.tracks.retain(|t| *t != id);
            self.put_playlist(list)?;
        }
        self.sync_music();
        Ok(())
    }

    pub fn save_playlist(&mut self, list: Playlist) -> Result<(), GmError> {
        let list = list.cleaned()?;
        let j = &self.jukebox;
        if j.lists.len() >= MAX_PLAYLISTS && !j.lists.contains_key(&list.id) {
            return Err(SoundError::TooMany.into());
        }
        self.put_playlist(list)?;
        self.sync_music();
        Ok(())
    }

    fn put_playlist(&mut self, mut list: Playlist) -> Result<(), StoreError> {
        let j = &mut self.jukebox;
        list.tracks.retain(|t| j.sounds.contains_key(t));
        self.store.put_piece(PLAYLIST, list.id.0, &list)?;
        let old = j.lists.insert(list.id, list.clone());
        let same = old.is_some_and(|o| o.tracks == list.tracks && o.shuffled == list.shuffled);
        // Outra ordem ou outras músicas: segue da que toca, se ela continua na lista.
        if let Some(player) = j.player.as_mut().filter(|p| p.playlist == list.id && !same) {
            let kept = list.tracks.contains(&player.track());
            j.player = kept.then(|| player.relist(&list));
        }
        Ok(())
    }

    pub fn delete_playlist(&mut self, id: PlaylistId) -> Result<(), GmError> {
        self.store.drop_piece(PLAYLIST, id.0)?;
        self.jukebox.lists.remove(&id);
        self.jukebox.player.take_if(|p| p.playlist == id);
        self.sync_music();
        Ok(())
    }

    pub fn play(&mut self, id: PlaylistId, from: Option<SoundId>) -> Result<(), GmError> {
        let list = self.jukebox.lists.get(&id);
        let list = list.ok_or(SoundError::UnknownPlaylist)?;
        self.jukebox.player = Some(Player::start(list, from, now_ms())?);
        self.sync_music();
        Ok(())
    }

    pub fn stop_music(&mut self) {
        if self.jukebox.player.take().is_some() {
            self.sync_music();
        }
    }

    /// Pausa, volta, pula: mexe no tocador, se há um.
    pub fn with_player(&mut self, work: impl FnOnce(&mut Player, i64)) {
        if let Some(player) = &mut self.jukebox.player {
            work(player, now_ms());
            self.sync_music();
        }
    }

    /// Passa para a próxima música na hora certa. Chamado algumas vezes por segundo.
    pub fn tick(&mut self, now: i64) {
        let Jukebox {
            sounds,
            lists,
            player,
            ..
        } = &mut self.jukebox;
        let Some(playing) = player else { return };
        let millis = |id: SoundId| sounds.get(&id).map_or(1, |s| s.millis);
        let turned = match lists.get(&playing.playlist) {
            Some(list) => playing.tick(list, now, millis),
            None => Turn::Over,
        };
        match turned {
            Turn::Same => return,
            Turn::Next => {}
            Turn::Over => *player = None,
        }
        self.sync_music();
    }

    pub fn play_effect(&mut self, id: SoundId) -> Result<(), GmError> {
        let j = &mut self.jukebox;
        if !j.sounds.get(&id).is_some_and(|s| s.effect) {
            return Err(SoundError::UnknownSound.into());
        }
        let now = now_ms();
        j.recent.retain(|(_, at)| now - at < 3 * EFFECT_WINDOW);
        j.recent.push((id, now));
        self.events.send(Event::Effect { id, at: now });
        let seats = self
            .seats
            .keys()
            .map(|p| (*p, HostMsg::Effect { id, at: now }));
        let seats = seats.collect();
        self.deliver(seats);
        Ok(())
    }

    /// Só o que toca agora, o que vem em seguida e os efeitos de há pouco.
    pub fn may_hear(&self, player: PlayerId, conn: u64, id: SoundId) -> bool {
        let music = self.jukebox.music();
        let now = now_ms();
        let recent = &self.jukebox.recent;
        self.is_seated(player, conn)
            && (music.is_some_and(|m| m.track == id || m.next == Some(id))
                || recent
                    .iter()
                    .any(|(s, at)| *s == id && now - at < 3 * EFFECT_WINDOW))
    }

    pub fn sound_bytes(&self, id: SoundId) -> Result<Option<Vec<u8>>, StoreError> {
        self.store.sound_bytes(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{ANA, drain, join, table},
        *,
    };
    use crate::table::Admission;

    fn sound(name: &str, effect: bool) -> Sound {
        Sound {
            id: SoundId::random(),
            name: name.into(),
            effect,
            millis: 60_000,
        }
    }

    fn heard(a: &mut Admission) -> Option<Option<Music>> {
        drain(a).into_iter().rev().find_map(|m| match m {
            HostMsg::Music(m) => Some(m),
            _ => None,
        })
    }

    #[test]
    fn players_only_reach_what_plays() {
        let (mut t, _rx, _dir) = table();
        let mut ana = join(&mut t, ANA, "Ana");
        let all = ["Tema do traidor", "Dois", "Três"].map(|n| sound(n, false));
        let bell = sound("Sino", true);
        for s in all.iter().chain([&bell]) {
            t.add_sound(s.clone(), b"ID3 falso").unwrap();
        }
        assert!(t.add_sound(sound("Vírus", false), b"MZ").is_err());
        let [a, b, c] = all.clone().map(|s| s.id);
        let mut list = Playlist {
            name: "Clima".into(),
            tracks: vec![a, b, c, SoundId(9)],
            ..Playlist::new()
        };
        t.save_playlist(list.clone()).unwrap();
        let hears = |t: &Table, conn| [a, b, c, bell.id].map(|s| t.may_hear(ANA, conn, s));
        assert_eq!(hears(&t, ana.conn), [false; 4]);
        t.play(list.id, None).unwrap();
        assert_eq!(hears(&t, ana.conn), [true, true, false, false]);
        assert_eq!(hears(&t, ana.conn + 1), [false; 4]);
        let seen = format!("{:?}", drain(&mut ana));
        assert!(seen.contains("Music") && !seen.contains("traidor"));

        t.tick(now_ms() + 57_500);
        let music = heard(&mut ana).unwrap().unwrap();
        assert_eq!((music.track, music.next), (b, Some(c)));
        assert_eq!(hears(&t, ana.conn), [false, true, true, false]);
        // Quem volta entra no mesmo ponto.
        let again = join(&mut t, ANA, "Ana");
        assert!(again.shelf.contains(&HostMsg::Music(Some(music))));

        t.play_effect(bell.id).unwrap();
        assert!(t.play_effect(a).is_err());
        assert!(t.may_hear(ANA, again.conn, bell.id));
        // Tirar uma música da lista não interrompe a que toca.
        list.tracks = vec![b, a];
        t.save_playlist(list.clone()).unwrap();
        assert_eq!(t.jukebox.music().unwrap().track, b);
        t.delete_sound(b).unwrap();
        assert!(t.jukebox.music().is_none());
        assert_eq!(t.jukebox.lists[&list.id].tracks, [a]);
        let saved = Jukebox::load(&t.store).unwrap();
        assert_eq!((saved.sounds.len(), &saved.lists), (3, &t.jukebox.lists));
    }
}
