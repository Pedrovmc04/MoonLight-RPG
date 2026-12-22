//! Janelas do Windows para escolher arquivos. Rodam em outra linha de execução, para a
//! mesa continuar funcionando enquanto a pessoa escolhe.

use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, channel},
};

use eframe::egui::Context;

#[derive(Debug, Clone)]
pub enum Ask {
    Open,
    /// Um ou mais arquivos.
    Many,
    /// Com o nome sugerido.
    Save(String),
}

/// Uma pergunta em aberto. Guarde e consulte a cada quadro.
pub struct Picker(Receiver<Vec<PathBuf>>);

impl Picker {
    /// `extensions` separadas por ponto e vírgula, como `*.png;*.jpg`.
    pub fn new(
        ctx: &Context,
        ask: Ask,
        title: &'static str,
        kind: &'static str,
        extensions: &'static str,
    ) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(system::pick(&ask, title, kind, extensions));
            ctx.request_repaint();
        });
        Self(rx)
    }

    /// `None` enquanto a janela está aberta; `Some(None)` se a pessoa desistiu.
    pub fn answer(&self) -> Option<Option<PathBuf>> {
        Some(self.answers()?.into_iter().next())
    }

    /// Todos os escolhidos; vazio se a pessoa desistiu.
    pub fn answers(&self) -> Option<Vec<PathBuf>> {
        match self.0.try_recv() {
            Ok(paths) => Some(paths),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Vec::new()),
        }
    }
}

/// Nome aceito pelo Windows, tirado do nome da sala.
pub fn file_name(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) { '-' } else { c })
        .collect();
    let plain = plain.trim_matches(['.', ' ']);
    if plain.is_empty() {
        "sala".into()
    } else {
        plain.into()
    }
}

#[cfg(windows)]
mod system {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
        OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    use super::Ask;

    /// Cabe uma escolha de centenas de arquivos.
    const PATH_MAX: usize = 32_768;

    pub fn pick(ask: &Ask, title: &str, kind: &str, extensions: &str) -> Vec<PathBuf> {
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        // Pares de nome e padrão, com um zero a mais no fim.
        let filter = wide(&format!("{kind} ({extensions})\0{extensions}\0"));
        let title = wide(title);
        let extension = extensions.split(';').next().unwrap_or("");
        let extension = wide(extension.trim_start_matches("*."));
        let mut file = vec![0u16; PATH_MAX];
        if let Ask::Save(name) = ask {
            let room = PATH_MAX - 1;
            for (slot, unit) in file.iter_mut().zip(name.encode_utf16().take(room)) {
                *slot = unit;
            }
        }
        let common = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST;
        let mut request = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: filter.as_ptr(),
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: PATH_MAX as u32,
            lpstrTitle: title.as_ptr(),
            lpstrDefExt: extension.as_ptr(),
            Flags: match ask {
                Ask::Open => common | OFN_FILEMUSTEXIST,
                Ask::Many => common | OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT,
                Ask::Save(_) => common | OFN_OVERWRITEPROMPT,
            },
            ..Default::default()
        };
        // SAFETY: todos os ponteiros apontam para vetores terminados em zero que vivem até
        // o fim da função, e `nMaxFile` é o tamanho real de `file`.
        let chosen = unsafe {
            match ask {
                Ask::Open | Ask::Many => GetOpenFileNameW(&mut request),
                Ask::Save(_) => GetSaveFileNameW(&mut request),
            }
        };
        if chosen == 0 {
            return Vec::new();
        }
        let parts = file.split(|u| *u == 0).take_while(|p| !p.is_empty());
        let mut parts = parts.map(|p| PathBuf::from(OsString::from_wide(p)));
        let Some(first) = parts.next() else {
            return Vec::new();
        };
        // Com vários, o primeiro é a pasta e os outros são os nomes. Nos outros casos, o
        // que vem depois do zero é sobra do nome sugerido.
        let names: Vec<_> = match ask {
            Ask::Many => parts.map(|name| first.join(name)).collect(),
            _ => Vec::new(),
        };
        if names.is_empty() { vec![first] } else { names }
    }
}

#[cfg(not(windows))]
mod system {
    pub fn pick(_: &super::Ask, _: &str, _: &str, _: &str) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_names_become_file_names() {
        assert_eq!(file_name("A Mina: parte 1/2"), "A Mina- parte 1-2");
        assert_eq!(file_name(" ..."), "sala");
    }
}
