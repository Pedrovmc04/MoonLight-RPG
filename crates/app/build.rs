//! Embute no executável o que existir em `assets`: símbolo e fontes.

use std::path::Path;

fn main() {
    // O Media Foundation falta nas edições N do Windows: só é procurado quando há som.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        for dll in ["mfplat.dll", "mfreadwrite.dll"] {
            println!("cargo::rustc-link-arg=/DELAYLOAD:{dll}");
        }
        println!("cargo::rustc-link-arg=delayimp.lib");
    }
    println!("cargo::rustc-check-cfg=cfg(has_symbol, has_fonts)");
    let assets = Path::new("../../assets");
    let all = |files: &[&str]| {
        files.iter().fold(true, |found, file| {
            let path = assets.join(file);
            println!("cargo::rerun-if-changed={}", path.display());
            found && path.is_file()
        })
    };
    if all(&["marca/simbolo-app-512.png"]) {
        println!("cargo::rustc-cfg=has_symbol");
    }
    if all(&[
        "fontes/Grenze[wght].ttf",
        "fontes/AtkinsonHyperlegible-Regular.ttf",
        "fontes/AtkinsonHyperlegible-Bold.ttf",
    ]) {
        println!("cargo::rustc-cfg=has_fonts");
    }
    if all(&["marca/moonlight.ico"]) && std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("../../assets/marca/moonlight.ico")
            .set("ProductName", "MoonLight-RPG")
            .set("FileDescription", "MoonLight-RPG")
            .compile()
            .expect("o ícone moonlight.ico precisa ser válido");
    }
}
