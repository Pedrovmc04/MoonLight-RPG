//! Toca a música e os efeitos da mesa. Uma linha de execução própria decodifica, mistura
//! e manda para a saída do Windows. Os sons ficam só na memória, nunca em arquivos.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

use moonlight_core::sound::{EFFECT_WINDOW, Music, SoundId};

/// Amostras por segundo da mistura.
const RATE: u32 = 48_000;
/// Diferença do relógio da mesa que ainda não se percebe.
const DRIFT: i64 = 200;
/// Entrada e saída curtas, para nada estalar.
const SOFT: u32 = 250;
/// Efeitos guardados na memória depois de tocar, para não vir tudo de novo.
const KEPT_EFFECTS: usize = 8;

type Frame = [f32; 2];
type Bytes = Arc<[u8]>;

enum Command {
    Sound(SoundId, Option<Bytes>),
    Music(Option<Music>),
    Effect(SoundId, i64),
    /// Quanto somar ao relógio daqui para ter o do mestre.
    Clock(i64),
    Volume(Volume),
    /// O mestre ouve antes, só no computador dele.
    Preview(Option<Bytes>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub music: f32,
    pub effects: f32,
}

/// O lado da interface. A linha de execução acaba quando ele é solto.
pub struct Speaker {
    tx: Sender<Command>,
    wanted: Receiver<SoundId>,
    silent: Arc<AtomicBool>,
    volume: Option<Volume>,
    previewing: bool,
}

impl Speaker {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let (ask, wanted) = channel();
        let silent = Arc::new(AtomicBool::new(false));
        let flag = silent.clone();
        std::thread::spawn(move || {
            let ask = move |id| {
                let _ = ask.send(id);
                wake();
            };
            run(&rx, Mixer::new(Box::new(ask)), &flag);
        });
        Self {
            tx,
            wanted,
            silent,
            volume: None,
            previewing: false,
        }
    }

    fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    pub fn sound(&self, id: SoundId, bytes: Option<Bytes>) {
        self.send(Command::Sound(id, bytes));
    }

    pub fn music(&self, music: Option<Music>) {
        self.send(Command::Music(music));
    }

    pub fn effect(&self, id: SoundId, at: i64) {
        self.send(Command::Effect(id, at));
    }

    pub fn clock(&self, offset: i64) {
        self.send(Command::Clock(offset));
    }

    pub fn volume(&mut self, volume: Volume) {
        if self.volume != Some(volume) {
            self.volume = Some(volume);
            self.send(Command::Volume(volume));
        }
    }

    pub fn preview(&mut self, bytes: Option<Bytes>) {
        self.previewing = bytes.is_some();
        self.send(Command::Preview(bytes));
    }

    pub fn previewing(&self) -> bool {
        self.previewing
    }

    /// Sons que faltam para tocar o que a mesa mandou.
    pub fn take_wanted(&self) -> Vec<SoundId> {
        self.wanted.try_iter().collect()
    }

    /// Não há saída de som neste computador, ou ela não abriu.
    pub fn is_silent(&self) -> bool {
        self.silent.load(Ordering::Relaxed)
    }
}

/// Duração em milissegundos, contada decodificando tudo: garante que o arquivo toca.
pub fn measure(bytes: Bytes) -> Result<u32, String> {
    let _session = system::Session::start()?;
    let mut source = system::Decoder::open(bytes)?;
    let mut frames = 0u64;
    let mut buffer = VecDeque::new();
    while source.read(&mut buffer)? {
        frames += buffer.len() as u64;
        buffer.clear();
        if frames / u64::from(source.rate()) > 4 * 3600 {
            return Err("O som passa de 3 horas.".into());
        }
    }
    let millis = frames * 1000 / u64::from(source.rate().max(1));
    if millis == 0 {
        return Err("O arquivo não tem som.".into());
    }
    Ok(u32::try_from(millis).unwrap_or(u32::MAX))
}

/// De onde vêm as amostras de uma voz.
trait Source {
    fn rate(&self) -> u32;
    /// Soma mais um pouco ao fim da fila. `false` quando acabou.
    fn read(&mut self, out: &mut VecDeque<Frame>) -> Result<bool, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Música e a volta dela.
    Music(SoundId, i64),
    Effect,
    Preview,
}

struct Voice {
    part: Part,
    source: Box<dyn Source>,
    queue: VecDeque<Frame>,
    ended: bool,
    /// Posição entre duas amostras da origem.
    phase: f64,
    /// Amostras da origem já tocadas, contando o começo pulado.
    played: f64,
    /// De 0 a 1, e quanto muda a cada amostra.
    fade: f32,
    slope: f32,
}

impl Voice {
    fn new(part: Part, source: Box<dyn Source>, at: u32, fade: f32, millis: u32) -> Self {
        let played = f64::from(at) / 1000.0 * f64::from(source.rate());
        Self {
            part,
            source,
            queue: VecDeque::from([[0.0; 2]]),
            ended: false,
            phase: 0.0,
            played,
            fade,
            slope: slope(1.0, millis),
        }
    }

    fn leave(&mut self, millis: u32) {
        self.slope = -slope(1.0, millis);
    }

    fn leaving(&self) -> bool {
        self.slope < 0.0
    }

    fn over(&self) -> bool {
        (self.ended && self.queue.len() <= 1) || (self.leaving() && self.fade <= 0.0)
    }

    fn millis(&self) -> i64 {
        (self.played / f64::from(self.source.rate()) * 1000.0) as i64
    }

    /// Soma esta voz à mistura, com a curva de Hermite entre as amostras.
    fn mix(&mut self, out: &mut [Frame], volume: f32) {
        let step = f64::from(self.source.rate()) / f64::from(RATE);
        for frame in out {
            while !self.ended && self.queue.len() < 5 {
                self.ended = !matches!(self.source.read(&mut self.queue), Ok(true));
            }
            if self.over() {
                return;
            }
            let at = |i: usize| self.queue.get(i).copied().unwrap_or([0.0; 2]);
            let (a, b, c, d) = (at(0), at(1), at(2), at(3));
            let t = self.phase as f32;
            let loud = (self.fade * std::f32::consts::FRAC_PI_2).sin() * volume;
            for side in 0..2 {
                let (a, b, c, d) = (a[side], b[side], c[side], d[side]);
                let k1 = 0.5 * (c - a);
                let k2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
                let k3 = 0.5 * (d - a) + 1.5 * (b - c);
                frame[side] += (((k3 * t + k2) * t + k1) * t + b) * loud;
            }
            self.phase += step;
            self.played += step;
            while self.phase >= 1.0 {
                self.phase -= 1.0;
                self.queue.pop_front();
            }
            self.fade = (self.fade + self.slope).clamp(0.0, 1.0);
        }
    }
}

fn slope(whole: f32, millis: u32) -> f32 {
    whole / (millis.max(5) as f32 / 1000.0 * RATE as f32)
}

type Open = fn(Bytes, u32) -> Result<Box<dyn Source>, String>;

/// O que toca agora. Sem saber nada de Windows, para dar para testar.
struct Mixer {
    sounds: HashMap<SoundId, Bytes>,
    asked: HashSet<SoundId>,
    /// Sons que não abriram: não adianta tentar a cada volta.
    broken: HashSet<SoundId>,
    ask: Box<dyn Fn(SoundId) + Send>,
    music: Option<Music>,
    waiting: Vec<(SoundId, i64)>,
    recent: VecDeque<SoundId>,
    voices: Vec<Voice>,
    offset: i64,
    volume: Volume,
    open: Open,
}

impl Mixer {
    fn new(ask: Box<dyn Fn(SoundId) + Send>) -> Self {
        Self {
            sounds: HashMap::new(),
            asked: HashSet::new(),
            broken: HashSet::new(),
            ask,
            music: None,
            waiting: Vec::new(),
            recent: VecDeque::new(),
            voices: Vec::new(),
            offset: 0,
            volume: Volume {
                music: 1.0,
                effects: 1.0,
            },
            open: |bytes, at| {
                let mut source = system::Decoder::open(bytes)?;
                source.seek(at)?;
                Ok(Box::new(source))
            },
        }
    }

    fn want(&mut self, id: SoundId) {
        if !self.sounds.contains_key(&id) && self.asked.insert(id) {
            (self.ask)(id);
        }
    }

    fn take(&mut self, command: Command) {
        match command {
            Command::Sound(id, bytes) => {
                self.asked.remove(&id);
                match bytes {
                    Some(bytes) => {
                        self.broken.remove(&id);
                        self.sounds.insert(id, bytes);
                    }
                    None => {
                        self.broken.insert(id);
                    }
                }
            }
            Command::Music(music) => {
                self.music = music;
                if let Some(Music { track, next, .. }) = &self.music {
                    let ids = [Some(*track), *next];
                    // Um pedido que falhou ganha outra chance a cada mudança.
                    for id in ids.into_iter().flatten() {
                        self.broken.remove(&id);
                        self.want(id);
                    }
                }
                self.forget();
            }
            Command::Effect(id, at) => {
                self.recent.retain(|r| *r != id);
                self.recent.push_back(id);
                if self.recent.len() > KEPT_EFFECTS {
                    self.recent.pop_front();
                }
                self.waiting.push((id, at));
                self.broken.remove(&id);
                self.want(id);
                self.forget();
            }
            Command::Clock(offset) => self.offset = offset,
            Command::Volume(volume) => self.volume = volume,
            Command::Preview(bytes) => {
                for voice in self.voices.iter_mut().filter(|v| v.part == Part::Preview) {
                    voice.leave(SOFT);
                }
                if let Some(Ok(source)) = bytes.map(|b| (self.open)(b, 0)) {
                    self.voices
                        .push(Voice::new(Part::Preview, source, 0, 1.0, SOFT));
                }
            }
        }
    }

    /// Solta da memória o que não toca nem vem em seguida.
    fn forget(&mut self) {
        let music = self.music.as_ref();
        let near = |id: &SoundId| {
            self.recent.contains(id) || music.is_some_and(|m| m.track == *id || m.next == Some(*id))
        };
        self.sounds.retain(|id, _| near(id));
        self.asked.retain(near);
    }

    /// Põe as vozes de acordo com o que a mesa mandou. `now` é o relógio daqui.
    fn arrange(&mut self, now: i64) {
        let now = now + self.offset;
        let wanted = self.music.clone().filter(|m| {
            let at = now - m.started;
            m.paused.is_none()
                && self.volume.music > 0.0
                && at < i64::from(m.millis)
                && !self.broken.contains(&m.track)
        });
        let playing = |v: &&mut Voice| matches!(v.part, Part::Music(..)) && !v.leaving();
        let key = wanted.as_ref().map(|m| Part::Music(m.track, m.started));
        let mut current = None;
        for voice in self.voices.iter_mut().filter(playing) {
            let on_time = match &wanted {
                Some(m) => (voice.millis() - (now - m.started)).abs() <= DRIFT,
                None => false,
            };
            if Some(voice.part) == key && on_time {
                current = key;
            } else {
                // Trocar de música cruza as duas; o resto é só um corte sem estalo.
                let swap = Some(voice.part) != key;
                let fade = wanted.as_ref().filter(|_| swap).map_or(0, |m| m.fade);
                voice.leave(SOFT.max(u32::from(fade)));
            }
        }
        if let (Some(m), None) = (wanted, current)
            && let Some(bytes) = self.sounds.get(&m.track).cloned()
        {
            let at = (now - m.started).max(0) as u32;
            match (self.open)(bytes, at) {
                Ok(source) => {
                    let fade = u32::from(m.fade);
                    let (from, millis) = if at < fade {
                        (at as f32 / fade as f32, fade)
                    } else {
                        (0.0, SOFT)
                    };
                    let part = Part::Music(m.track, m.started);
                    self.voices.push(Voice::new(part, source, at, from, millis));
                }
                Err(_) => {
                    self.broken.insert(m.track);
                }
            }
        }
        for (id, at) in std::mem::take(&mut self.waiting) {
            if now - at > EFFECT_WINDOW || self.broken.contains(&id) || self.volume.effects <= 0.0 {
                continue;
            }
            let Some(bytes) = self.sounds.get(&id).cloned() else {
                self.waiting.push((id, at));
                continue;
            };
            match (self.open)(bytes, 0) {
                Ok(source) => {
                    let voice = Voice::new(Part::Effect, source, 0, 1.0, SOFT);
                    self.voices.push(voice);
                }
                Err(_) => {
                    self.broken.insert(id);
                }
            }
        }
        self.voices.retain(|v| !v.over());
    }

    fn mix(&mut self, out: &mut [Frame]) {
        out.fill([0.0; 2]);
        // O ouvido percebe volume em curva; ao quadrado o controle fica natural.
        let Volume { music, effects } = self.volume;
        for voice in &mut self.voices {
            let volume = match voice.part {
                Part::Music(..) => music,
                Part::Effect => effects,
                Part::Preview => 0.8,
            };
            voice.mix(out, volume * volume);
        }
        for side in out.iter_mut().flatten() {
            *side = side.clamp(-1.0, 1.0);
        }
        self.voices.retain(|v| !v.over());
    }

    /// Nada soa e nada vai soar sem uma ordem nova. Parado, o som não gasta nada.
    fn idle(&self) -> bool {
        self.voices.is_empty() && self.waiting.is_empty()
    }
}

fn local_now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn run(rx: &Receiver<Command>, mut mixer: Mixer, silent: &AtomicBool) {
    let session = system::Session::start();
    let mut output: Option<system::Output> = None;
    let mut retry = Instant::now();
    let mut buffer: Vec<Frame> = Vec::new();
    loop {
        let command = if mixer.idle() {
            output = None;
            match rx.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(15)) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        for command in command.into_iter().chain(rx.try_iter()) {
            mixer.take(command);
        }
        if session.is_err() {
            silent.store(true, Ordering::Relaxed);
            mixer.waiting.clear();
            mixer.voices.clear();
            continue;
        }
        mixer.arrange(local_now());
        if mixer.idle() {
            continue;
        }
        if output.is_none() && retry <= Instant::now() {
            output = system::Output::open().ok();
            silent.store(output.is_none(), Ordering::Relaxed);
            // Fone tirado no meio: tenta a saída nova de vez em quando.
            retry = Instant::now() + Duration::from_secs(2);
        }
        let Some(out) = &output else {
            // Sem saída, as vozes não andam; na volta, a música entra no ponto certo.
            mixer.voices.clear();
            mixer.waiting.clear();
            std::thread::sleep(Duration::from_millis(100));
            if mixer.music.is_some() {
                std::thread::sleep(Duration::from_millis(900));
            }
            continue;
        };
        let done = out.room().and_then(|frames| {
            buffer.resize(frames, [0.0; 2]);
            mixer.mix(&mut buffer);
            out.play(&buffer)
        });
        if done.is_err() {
            output = None;
            retry = Instant::now();
        }
    }
}

#[cfg(windows)]
mod system {
    use std::collections::VecDeque;

    use windows::{
        Win32::{
            Media::{
                Audio::{
                    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient,
                    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
                },
                MediaFoundation::{
                    IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
                    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
                    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
                    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION,
                    MFAudioFormat_Float, MFAudioFormat_PCM, MFCreateMFByteStreamOnStream,
                    MFCreateMediaType, MFCreateSourceReaderFromByteStream, MFMediaType_Audio,
                    MFSTARTUP_LITE, MFShutdown, MFStartup,
                },
                Multimedia::WAVE_FORMAT_IEEE_FLOAT,
            },
            System::{
                Com::{
                    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                    CoUninitialize, StructuredStorage::PROPVARIANT,
                },
                LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            },
            UI::Shell::SHCreateMemStream,
        },
        core::{GUID, w},
    };

    use super::{Bytes, Frame, RATE, Source};

    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    /// Atraso entre misturar e ouvir, em amostras.
    const BUFFER: u32 = RATE / 10;

    fn told(e: windows::core::Error) -> String {
        format!("O Windows não abriu este som. {}", e.message())
    }

    /// COM e Media Foundation ligados nesta linha de execução.
    pub struct Session;

    impl Session {
        pub fn start() -> Result<Self, String> {
            // As edições N do Windows vêm sem o Media Foundation. O programa abre mesmo
            // assim, porque estas bibliotecas só são procuradas na primeira chamada.
            // SAFETY: são nomes fixos, procurados só na pasta do sistema.
            let found = unsafe {
                [w!("mfplat.dll"), w!("mfreadwrite.dll")]
                    .into_iter()
                    .all(|name| LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).is_ok())
            };
            if !found {
                return Err("Este Windows veio sem os recursos de mídia. Instale o “Media Feature Pack” nas configurações do Windows.".into());
            }
            // SAFETY: cada início tem o seu fim em `drop`, na mesma linha de execução.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED)
                    .ok()
                    .map_err(told)?;
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                    CoUninitialize();
                    return Err(told(e));
                }
            }
            Ok(Self)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: `start` só devolve uma sessão depois de os dois inícios darem certo.
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
    }

    pub struct Decoder {
        reader: IMFSourceReader,
        rate: u32,
        channels: usize,
        float: bool,
        /// Depois de pular, descarta o que vier antes deste instante, em décimos de µs.
        skip: i64,
    }

    impl Decoder {
        pub fn open(bytes: Bytes) -> Result<Self, String> {
            // SAFETY: chamadas COM com ponteiros válidos; `SHCreateMemStream` copia os dados.
            unsafe {
                let stream = SHCreateMemStream(Some(&bytes)).ok_or("Faltou memória para o som.")?;
                let stream = MFCreateMFByteStreamOnStream(&stream).map_err(told)?;
                let reader = MFCreateSourceReaderFromByteStream(&stream, None).map_err(told)?;
                let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
                reader.SetStreamSelection(all, false).map_err(told)?;
                reader.SetStreamSelection(AUDIO, true).map_err(told)?;
                let ask = |format: &GUID, bits: Option<u32>| {
                    let wanted = MFCreateMediaType()?;
                    wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    wanted.SetGUID(&MF_MT_SUBTYPE, format)?;
                    if let Some(bits) = bits {
                        wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)?;
                    }
                    reader.SetCurrentMediaType(AUDIO, None, &wanted)
                };
                let float = ask(&MFAudioFormat_Float, None).is_ok();
                if !float {
                    ask(&MFAudioFormat_PCM, Some(16)).map_err(told)?;
                }
                let got = reader.GetCurrentMediaType(AUDIO).map_err(told)?;
                let number = |key| got.GetUINT32(key).map_err(told);
                let rate = number(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
                let channels = number(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
                let bits = number(&MF_MT_AUDIO_BITS_PER_SAMPLE)?;
                if !(8_000..=384_000).contains(&rate)
                    || !(1..=8).contains(&channels)
                    || bits != if float { 32 } else { 16 }
                {
                    return Err("Este som usa um formato que não sei tocar.".into());
                }
                Ok(Self {
                    reader,
                    rate,
                    channels,
                    float,
                    skip: 0,
                })
            }
        }

        pub fn seek(&mut self, millis: u32) -> Result<(), String> {
            if millis == 0 {
                return Ok(());
            }
            self.skip = i64::from(millis) * 10_000;
            let to = PROPVARIANT::from(self.skip);
            // SAFETY: `to` vive até o fim da chamada. A unidade vazia é a de 100 ns.
            unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &to) }.map_err(told)
        }

        fn frame(&self, sample: &[u8]) -> Frame {
            let side = |channel: usize| {
                if self.float {
                    let at = channel * 4;
                    f32::from_le_bytes(sample[at..at + 4].try_into().expect("são 4 bytes"))
                } else {
                    let at = channel * 2;
                    let raw = i16::from_le_bytes(sample[at..at + 2].try_into().expect("são 2"));
                    f32::from(raw) / 32768.0
                }
            };
            match self.channels {
                1 => [side(0); 2],
                2 => [side(0), side(1)],
                // Som envolvente: o canal do meio leva as vozes e vai para os dois lados.
                _ => [0, 1].map(|s| (side(s) + side(2) * 0.7) * 0.6),
            }
        }
    }

    impl Source for Decoder {
        fn rate(&self) -> u32 {
            self.rate
        }

        fn read(&mut self, out: &mut VecDeque<Frame>) -> Result<bool, String> {
            let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
            // SAFETY: os três ponteiros são de variáveis locais que vivem até o fim.
            unsafe {
                self.reader
                    .ReadSample(
                        AUDIO,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut time),
                        Some(&mut sample),
                    )
                    .map_err(told)?;
            }
            let ended = MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0;
            let Some(sample) = sample else {
                return Ok(flags & ended as u32 == 0);
            };
            let size = self.channels * if self.float { 4 } else { 2 };
            let early = (self.skip - time).max(0) as u64 * u64::from(self.rate) / 10_000_000;
            // SAFETY: entre `Lock` e `Unlock` o ponteiro vale por `length` bytes, e nada
            // guarda a fatia depois disso.
            unsafe {
                let buffer = sample.ConvertToContiguousBuffer().map_err(told)?;
                let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
                buffer
                    .Lock(&mut data, None, Some(&mut length))
                    .map_err(told)?;
                if !data.is_null() {
                    let bytes = std::slice::from_raw_parts(data, length as usize);
                    let frames = bytes.chunks_exact(size).skip(early as usize);
                    out.extend(frames.map(|f| self.frame(f)));
                }
                buffer.Unlock().map_err(told)?;
            }
            Ok(flags & ended as u32 == 0)
        }
    }

    /// A saída padrão do Windows, em modo compartilhado.
    pub struct Output {
        client: IAudioClient,
        render: IAudioRenderClient,
        size: u32,
    }

    impl Output {
        pub fn open() -> Result<Self, String> {
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // SAFETY: chamadas COM; `format` vive até o fim de `Initialize`.
            let opened = || unsafe {
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                let flags =
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                let length = i64::from(BUFFER) * 10_000_000 / i64::from(RATE);
                let mode = AUDCLNT_SHAREMODE_SHARED;
                client.Initialize(mode, flags, length, 0, &format, None)?;
                let size = client.GetBufferSize()?;
                let render = client.GetService()?;
                client.Start()?;
                Ok(Self {
                    client,
                    render,
                    size,
                })
            };
            opened().map_err(told)
        }

        /// Quantas amostras cabem agora.
        pub fn room(&self) -> Result<usize, String> {
            // SAFETY: só lê um número do cliente aberto.
            let full = unsafe { self.client.GetCurrentPadding() }.map_err(told)?;
            Ok(self.size.min(BUFFER).saturating_sub(full) as usize)
        }

        pub fn play(&self, frames: &[Frame]) -> Result<(), String> {
            if frames.is_empty() {
                return Ok(());
            }
            let count = frames.len() as u32;
            // SAFETY: `GetBuffer` devolve espaço para `count` amostras de 8 bytes, do mesmo
            // formato pedido em `open`, até `ReleaseBuffer`.
            unsafe {
                let data = self.render.GetBuffer(count).map_err(told)?;
                std::ptr::copy_nonoverlapping(frames.as_ptr(), data.cast::<Frame>(), frames.len());
                self.render.ReleaseBuffer(count, 0).map_err(told)
            }
        }
    }

    impl Drop for Output {
        fn drop(&mut self) {
            // SAFETY: parar um cliente aberto, uma vez só.
            unsafe {
                let _ = self.client.Stop();
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::collections::VecDeque;

    use super::{Bytes, Frame, Source};

    const WHY: &str = "O som ainda só funciona no Windows.";

    pub struct Session;
    pub struct Decoder;
    pub struct Output;

    impl Session {
        pub fn start() -> Result<Self, String> {
            Err(WHY.into())
        }
    }

    impl Decoder {
        pub fn open(_: Bytes) -> Result<Self, String> {
            Err(WHY.into())
        }

        pub fn seek(&mut self, _: u32) -> Result<(), String> {
            Err(WHY.into())
        }
    }

    impl Source for Decoder {
        fn rate(&self) -> u32 {
            1
        }

        fn read(&mut self, _: &mut VecDeque<Frame>) -> Result<bool, String> {
            Err(WHY.into())
        }
    }

    impl Output {
        pub fn open() -> Result<Self, String> {
            Err(WHY.into())
        }

        pub fn room(&self) -> Result<usize, String> {
            Err(WHY.into())
        }

        pub fn play(&self, _: &[Frame]) -> Result<(), String> {
            Err(WHY.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Um tom em WAV, com volume que diz em que segundo está.
    fn wav(rate: u32, channels: u16, seconds: f32, hertz: f32) -> Bytes {
        let frames = (seconds * rate as f32) as u32;
        let align = channels * 2;
        let size = frames * u32::from(align);
        let mut out = Vec::from(*b"RIFF");
        out.extend((36 + size).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * u32::from(align)).to_le_bytes());
        out.extend(align.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(size.to_le_bytes());
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            let v = (t * hertz * std::f32::consts::TAU).sin() * 0.5;
            for _ in 0..channels {
                out.extend(((v * 32767.0) as i16).to_le_bytes());
            }
        }
        out.into()
    }

    /// Valor sempre igual, para medir volume.
    struct Flat(u32);

    impl Source for Flat {
        fn rate(&self) -> u32 {
            RATE
        }

        fn read(&mut self, out: &mut VecDeque<Frame>) -> Result<bool, String> {
            out.extend(std::iter::repeat_n([0.5; 2], 480));
            self.0 = self.0.saturating_sub(480);
            Ok(self.0 > 0)
        }
    }

    fn mixer() -> (Mixer, Receiver<SoundId>) {
        let (tx, rx) = channel();
        let ask = move |id| {
            let _ = tx.send(id);
        };
        let mut mixer = Mixer::new(Box::new(ask));
        mixer.open = |_, at| Ok(Box::new(Flat((10_000u32.saturating_sub(at)) * 48)));
        (mixer, rx)
    }

    fn music(track: u64, started: i64, next: Option<u64>) -> Music {
        Music {
            track: SoundId(track),
            started,
            millis: 10_000,
            paused: None,
            fade: 1000,
            next: next.map(SoundId),
        }
    }

    fn loud(m: &mut Mixer, millis: usize) -> f32 {
        let mut out = vec![[0.0; 2]; millis * 48];
        m.mix(&mut out);
        out.last().unwrap()[0]
    }

    #[test]
    fn music_crosses_over_and_pauses_without_clicks() {
        let (mut m, asked) = mixer();
        m.take(Command::Music(Some(music(1, 0, Some(2)))));
        assert_eq!(
            asked.try_iter().collect::<Vec<_>>(),
            [SoundId(1), SoundId(2)]
        );
        m.arrange(0);
        assert!(m.idle(), "sem o arquivo não há voz");
        for id in [1, 2] {
            m.take(Command::Sound(SoundId(id), Some(Arc::new([0]))));
        }
        // Quem entra no meio pega a música no ponto dela.
        m.arrange(5000);
        assert!((m.voices[0].millis() - 5000).abs() < 5);
        assert!((loud(&mut m, 300) - 0.5).abs() < 0.01);
        m.arrange(5300);
        assert_eq!(m.voices.len(), 1);

        m.take(Command::Music(Some(music(2, 5300, None))));
        m.arrange(5300);
        assert_eq!(m.voices.len(), 2);
        let half = loud(&mut m, 500);
        assert!((half - 0.707).abs() < 0.03, "a soma no meio foi {half}");
        assert!((loud(&mut m, 600) - 0.5).abs() < 0.01);
        assert_eq!(m.voices.len(), 1);
        assert!(!m.sounds.contains_key(&SoundId(1)));

        // Relógio que pulou: recomeça no lugar certo.
        m.arrange(8000);
        assert_eq!(m.voices.len(), 2);
        loud(&mut m, 300);
        assert_eq!(m.voices.len(), 1);

        let paused = Music {
            paused: Some(3000),
            ..music(2, 5300, None)
        };
        m.take(Command::Music(Some(paused)));
        m.arrange(8300);
        loud(&mut m, 300);
        assert!(m.idle());
    }

    #[test]
    fn late_effects_and_muted_sounds_do_not_play() {
        let (mut m, _asked) = mixer();
        m.take(Command::Clock(1_000_000));
        m.take(Command::Effect(SoundId(7), 1_000_000));
        m.arrange(200);
        assert!(!m.idle() && m.voices.is_empty());
        m.take(Command::Sound(SoundId(7), Some(Arc::new([0]))));
        m.arrange(400);
        assert_eq!(m.voices.len(), 1);
        m.take(Command::Effect(SoundId(7), 1_000_000));
        m.arrange(EFFECT_WINDOW + 1);
        assert_eq!(m.voices.len(), 1);
        m.take(Command::Volume(Volume {
            music: 0.0,
            effects: 0.0,
        }));
        m.take(Command::Music(Some(music(7, 1_000_000, None))));
        m.arrange(500);
        assert_eq!(m.voices.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_decodes_and_seeks() {
        for (rate, channels) in [(44_100, 2), (22_050, 1), (48_000, 2)] {
            let millis = measure(wav(rate, channels, 2.0, 440.0)).unwrap();
            assert!((1990..=2010).contains(&millis), "{rate}: {millis}");
        }
        let _session = system::Session::start().unwrap();
        let mut source = system::Decoder::open(wav(44_100, 2, 3.0, 440.0)).unwrap();
        source.seek(2000).unwrap();
        let mut left = VecDeque::new();
        while source.read(&mut left).unwrap() {}
        let seconds = left.len() as f32 / 44_100.0;
        assert!((seconds - 1.0).abs() < 0.02, "sobraram {seconds} s");
        assert!(left.iter().any(|f| f[0] > 0.45));
        assert!(measure(Arc::new(*b"ID3 isto nao e musica")).is_err());
    }
}
