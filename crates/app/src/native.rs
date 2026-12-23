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
    /// Com o nome e a pasta sugeridos.
    Save(String, PathBuf),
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

    /// Escolher uma pasta.
    pub fn folder(ctx: &Context, title: &'static str) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(system::pick_folder(title).into_iter().collect());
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

pub use system::{open_document, open_folder};

#[cfg(windows)]
mod system {
    use std::{
        ffi::OsString,
        io,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };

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
        let mut place = Vec::new();
        if let Ask::Save(name, dir) = ask {
            // Sem a pasta, o Windows sugere outra.
            let _ = std::fs::create_dir_all(dir);
            place = dir.as_os_str().encode_wide().chain([0]).collect();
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
            lpstrInitialDir: if place.is_empty() {
                std::ptr::null()
            } else {
                place.as_ptr()
            },
            lpstrDefExt: extension.as_ptr(),
            Flags: match ask {
                Ask::Open => common | OFN_FILEMUSTEXIST,
                Ask::Many => common | OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT,
                Ask::Save(..) => common | OFN_OVERWRITEPROMPT,
            },
            ..Default::default()
        };
        // SAFETY: todos os ponteiros apontam para vetores terminados em zero que vivem até
        // o fim da função, e `nMaxFile` é o tamanho real de `file`.
        let chosen = unsafe {
            match ask {
                Ask::Open | Ask::Many => GetOpenFileNameW(&mut request),
                Ask::Save(..) => GetSaveFileNameW(&mut request),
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

    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        use windows::{
            Win32::{
                System::Com::{
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoTaskMemFree, CoUninitialize,
                },
                UI::Shell::{
                    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog,
                    IFileOpenDialog, SIGDN_FILESYSPATH,
                },
            },
            core::HSTRING,
        };
        let ask = || -> windows::core::Result<PathBuf> {
            // SAFETY: esta linha de execução é só desta janela e já iniciou o COM; o texto
            // devolvido é copiado antes de ser solto.
            unsafe {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let options = dialog.GetOptions()?;
                dialog.SetOptions(
                    options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR,
                )?;
                dialog.SetTitle(&HSTRING::from(title))?;
                dialog.Show(None)?;
                let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.0.cast()));
                Ok(path)
            }
        };
        // SAFETY: cada início que deu certo tem o seu fim, na mesma linha de execução.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
            let path = ask().ok();
            CoUninitialize();
            path
        }
    }

    /// Mostra a pasta no Explorador.
    pub fn open_folder(path: &Path) -> io::Result<()> {
        if !path.is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        launch(path, true)
    }

    pub fn open_document(path: &Path) -> io::Result<()> {
        if !moonlight_core::folders::documents::supported(path) || !path.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        launch(path, false)
    }

    fn launch(path: &Path, folder: bool) -> io::Result<()> {
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::{HSTRING, w},
        };
        let verb = if folder { w!("explore") } else { w!("open") };
        // SAFETY: os textos vivem até o fim da chamada.
        let done = unsafe {
            let path = HSTRING::from(path);
            ShellExecuteW(None, verb, &path, None, None, SW_SHOWNORMAL)
        };
        // O Windows responde com um número maior que 32 quando dá certo.
        if done.0 as usize > 32 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(windows))]
mod system {
    pub fn pick(_: &super::Ask, _: &str, _: &str, _: &str) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    pub fn pick_folder(_: &str) -> Option<std::path::PathBuf> {
        None
    }

    pub fn open_folder(_: &std::path::Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub fn open_document(_: &std::path::Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}
