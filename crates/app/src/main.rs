// Sem janela de console na versão final.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod board;
mod board_ui;
mod brand;
mod chat;
mod combat;
mod design;
mod desk;
mod dice_overlay;
mod dock;
mod documents;
mod files;
mod folder_icons;
mod fonts;
mod home;
mod icons;
mod images;
mod library_view;
mod map;
mod markdown;
mod models;
mod native;
mod place;
mod portrait;
mod room;
mod scene;
mod settings;
mod settings_view;
mod sheet_view;
mod sheets;
mod sound_view;
mod tokens;
mod viewer;
mod widgets;

use std::path::PathBuf;

use anyhow::{Context, bail};
use app::Start;
use eframe::egui;
use moonlight_core::folders::adopt_settings;

const APP_NAME: &str = "MoonLight-RPG";

/// Compilar com `MOONLIGHT_DEMO=1` faz um programa de demonstração, que usa pastas só dele
/// e nunca abre as salas de verdade.
const DEMO: bool = option_env!("MOONLIGHT_DEMO").is_some();
const DEMO_NAME: &str = "MoonLight-RPG (demonstração)";

/// `--data-dir <pasta>` separa tudo em outra pasta. Serve para abrir dois jogadores
/// diferentes no mesmo computador. `--docs-dir <pasta>` faz o papel de Documentos.
fn start() -> anyhow::Result<Start> {
    let (mut data, mut documents) = (None, None);
    let mut args = std::env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let slot = match flag.to_str() {
            Some("--data-dir") => &mut data,
            Some("--docs-dir") => &mut documents,
            _ => bail!("opção desconhecida: {}", flag.display()),
        };
        let path = args.next();
        let path = path.with_context(|| format!("faltou a pasta em {}", flag.display()))?;
        *slot = Some(std::path::absolute(PathBuf::from(path))?);
    }
    let name = if DEMO { DEMO_NAME } else { APP_NAME };
    let mut old = Vec::new();
    if DEMO {
        // A demonstração guardava tudo ao lado do programa.
        old.push(std::env::current_exe()?.with_file_name("dados"));
    }
    let config = match &data {
        Some(data) => data.clone(),
        None => {
            let dirs = directories::ProjectDirs::from("", "", name);
            let dirs = dirs.context("pasta do usuário não encontrada")?;
            let config = dirs.data_dir().to_owned();
            for old in &old {
                adopt_settings(old, &config)
                    .with_context(|| format!("não foi possível ler {}", old.display()))?;
            }
            config
        }
    };
    old.push(config.clone());
    let documents = match documents.or(data) {
        Some(documents) => documents,
        None => {
            // Pergunta ao Windows: Documentos pode estar em outro disco ou no OneDrive.
            let user = directories::UserDirs::new().context("pasta do usuário não encontrada")?;
            user.document_dir().unwrap_or(user.home_dir()).to_owned()
        }
    };
    Ok(Start {
        config,
        documents,
        name: name.into(),
        old,
    })
}

fn main() -> anyhow::Result<()> {
    let start = start()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if DEMO { DEMO_NAME } else { APP_NAME })
            .with_inner_size([1280.0, 780.0])
            .with_icon(brand::window_icon())
            .with_min_inner_size([900.0, 560.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::MoonlightApp::new(
                &cc.egui_ctx,
                start,
                runtime,
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("a janela não abriu: {e}"))
}
