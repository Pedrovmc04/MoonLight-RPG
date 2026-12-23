//! Janelas do Windows para escolher arquivos. Rodam em outra linha de execução, para a
//! mesa continuar funcionando enquanto a pessoa escolhe.

use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, channel},
};

use eframe::egui::Context;

#[derive(Debug, Clone)]
pub enum Ask {
    Image(PathBuf),
    Import,
    ImportMany,
    /// Um ou mais arquivos.
    Many,
    /// Com o nome e a pasta sugeridos.
    Save(String, PathBuf),
}

#[cfg(any(windows, test))]
impl Ask {
    fn initial_folder(&self) -> Option<PathBuf> {
        match self {
            Self::Image(room) => moonlight_core::folders::documents::prepare(room).ok(),
            Self::Import | Self::ImportMany => directories::UserDirs::new()
                .and_then(|user| user.download_dir().map(ToOwned::to_owned)),
            Self::Many => None,
            Self::Save(_, dir) => Some(dir.clone()),
        }
    }
}

/// Uma pergunta em aberto. Guarde e consulte a cada quadro.
pub struct Picker(Receiver<Vec<PathBuf>>);

impl Picker {
    pub fn image(ctx: &Context, host: &moonlight_core::net::HostSession, portrait: bool) -> Self {
        let room = host.table(|table| table.path().to_owned());
        let (title, formats) = if portrait {
            (
                "Escolher retrato",
                "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.tif;*.tiff;*.avif",
            )
        } else {
            ("Escolher imagem", "*.png;*.jpg;*.jpeg")
        };
        Self::new(ctx, Ask::Image(room), title, "Imagens", formats)
    }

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

pub use system::open_folder;

#[cfg(test)]
#[test]
fn image_folder_follows_the_room_and_imports_follow_windows() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["Mina", "Vila (2)"] {
        let ask = Ask::Image(dir.path().join(format!("{name}.mlroom")));
        let expected = dir.path().join(name).join("Documentos");
        assert_eq!(ask.initial_folder().as_ref(), Some(&expected));
        assert!(expected.is_dir());
    }
    let downloads =
        directories::UserDirs::new().and_then(|u| u.download_dir().map(ToOwned::to_owned));
    assert_eq!(Ask::ImportMany.initial_folder(), downloads);
    assert_eq!(Ask::Import.initial_folder(), downloads);
    assert_eq!(Ask::Many.initial_folder(), None);
}

#[cfg(windows)]
mod system {
    use std::{
        ffi::OsString,
        io,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };

    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            UI::Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
                SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
        },
        core::{HSTRING, PCWSTR},
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    use super::Ask;

    pub fn pick(ask: &Ask, title: &str, kind: &str, extensions: &str) -> Vec<PathBuf> {
        let Ask::Save(name, dir) = ask else {
            return open(title, Some((ask, kind, extensions)));
        };
        let _ = std::fs::create_dir_all(dir);
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        let filter = wide(&format!("{kind} ({extensions})\0{extensions}\0"));
        let title = wide(title);
        let extension = wide(
            extensions
                .split(';')
                .next()
                .unwrap_or("")
                .trim_start_matches("*."),
        );
        let mut file = vec![0u16; 32_768];
        let place: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
        let room = file.len() - 1;
        for (slot, unit) in file.iter_mut().zip(name.encode_utf16().take(room)) {
            *slot = unit;
        }
        let mut request = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: filter.as_ptr(),
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: file.len() as u32,
            lpstrTitle: title.as_ptr(),
            lpstrInitialDir: place.as_ptr(),
            lpstrDefExt: extension.as_ptr(),
            Flags: OFN_EXPLORER
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY
                | OFN_PATHMUSTEXIST
                | OFN_OVERWRITEPROMPT,
            ..Default::default()
        };
        // SAFETY: os vetores terminados em zero vivem até o fim da chamada.
        if unsafe { GetSaveFileNameW(&mut request) } == 0 {
            return Vec::new();
        }
        let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        vec![PathBuf::from(OsString::from_wide(&file[..end]))]
    }

    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        open(title, None).pop()
    }

    fn open(title: &str, files: Option<(&Ask, &str, &str)>) -> Vec<PathBuf> {
        let choose = || -> windows::core::Result<Vec<PathBuf>> {
            // SAFETY: o COM foi iniciado nesta thread. Convertemos os nomes antes de liberá-los.
            unsafe {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
                if let Some((ask, kind, pattern)) = files {
                    if matches!(ask, Ask::Many | Ask::ImportMany) {
                        options |= FOS_ALLOWMULTISELECT;
                    }
                    let name = HSTRING::from(format!("{kind} ({pattern})"));
                    let formats = HSTRING::from(pattern);
                    dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                        pszName: PCWSTR(name.as_ptr()),
                        pszSpec: PCWSTR(formats.as_ptr()),
                    }])?;
                    // SetFolder tem precedência sobre a última pasta que o Windows lembra.
                    if let Some(path) = ask.initial_folder() {
                        let folder: windows::core::Result<IShellItem> =
                            SHCreateItemFromParsingName(&HSTRING::from(path.as_path()), None);
                        if let Ok(folder) = folder {
                            let _ = dialog.SetFolder(&folder);
                        }
                    }
                } else {
                    options |= FOS_PICKFOLDERS;
                }
                dialog.SetOptions(options)?;
                dialog.SetTitle(&HSTRING::from(title))?;
                dialog.Show(None)?;
                let items = dialog.GetResults()?;
                let mut paths = Vec::new();
                for n in 0..items.GetCount()? {
                    let name = items.GetItemAt(n)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                    paths.push(PathBuf::from(OsString::from_wide(name.as_wide())));
                    CoTaskMemFree(Some(name.0.cast()));
                }
                Ok(paths)
            }
        };
        // SAFETY: cada início bem-sucedido é encerrado na mesma thread.
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return Vec::new();
            }
            let paths = choose().unwrap_or_default();
            CoUninitialize();
            paths
        }
    }

    /// Mostra a pasta no Explorador.
    pub fn open_folder(path: &Path) -> io::Result<()> {
        if !path.is_dir() {
            return Err(io::ErrorKind::NotFound.into());
        }
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::{HSTRING, w},
        };
        // SAFETY: os textos vivem até o fim da chamada.
        let done = unsafe {
            let path = HSTRING::from(path);
            ShellExecuteW(None, w!("explore"), &path, None, None, SW_SHOWNORMAL)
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
}
