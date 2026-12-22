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
mod dock;
mod documents;
mod files;
mod fonts;
mod home;
mod icons;
mod images;
mod library_view;
mod map;
mod markdown;
mod models;
mod native;
mod room;
mod scene;
mod settings;
mod settings_view;
mod sheet_view;
mod sheets;
mod sound_view;
mod widgets;

use std::path::PathBuf;

use anyhow::{Context, bail};
use eframe::egui;

const APP_NAME: &str = "MoonLight-RPG";

/// Compilar com `MOONLIGHT_DEMO=1` faz um programa de demonstração, que guarda tudo na
/// pasta `dados` ao lado dele e nunca abre as salas de verdade.
const DEMO: bool = option_env!("MOONLIGHT_DEMO").is_some();

/// `--data-dir <pasta>` separa salas, identidade e configurações. Serve para abrir
/// dois jogadores diferentes no mesmo computador.
fn data_dir() -> anyhow::Result<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        None if DEMO => {
            let exe = std::env::current_exe()?;
            Ok(exe.with_file_name("dados"))
        }
        None => Ok(directories::ProjectDirs::from("", "", APP_NAME)
            .context("pasta do usuário não encontrada")?
            .data_dir()
            .to_owned()),
        Some(flag) if flag == "--data-dir" => {
            let dir = PathBuf::from(args.next().context("faltou a pasta em --data-dir")?);
            Ok(std::path::absolute(dir)?)
        }
        Some(other) => bail!("opção desconhecida: {}", other.display()),
    }
}

fn main() -> anyhow::Result<()> {
    let dir = data_dir()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if DEMO {
                "MoonLight-RPG (demonstração)"
            } else {
                APP_NAME
            })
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
                dir,
                runtime,
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("a janela não abriu: {e}"))
}
