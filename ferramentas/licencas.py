"""Junta as licenças de tudo que vai dentro do programa.

Uso, na raiz do projeto, depois de mudar as dependências:
    python ferramentas/licencas.py
"""

import json
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"


def main():
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET]
    data = json.loads(subprocess.check_output(command, cwd=ROOT))
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    # Só o que entra no programa: nada que serve apenas para compilar ou testar.
    wanted = [i for i, p in packages.items() if p["name"] == "moonlight-rpg"]
    seen = set()
    while wanted:
        current = wanted.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                wanted.append(dep["pkg"])

    names, texts, missing = [], {}, []
    for package in sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"])):
        if package["source"] is None:
            continue
        name = f"{package['name']} {package['version']}"
        names.append(f"{name}: {package['license'] or 'ver o texto abaixo'}")
        folder = pathlib.Path(package["manifest_path"]).parent
        files = sorted(
            f for f in folder.iterdir()
            if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE"))
        )
        if not files:
            missing.append(name)
        for file in files:
            text = file.read_text(encoding="utf-8", errors="replace")
            text = "\n".join(line.rstrip() for line in text.strip().splitlines())
            texts.setdefault(text, []).append(name)

    line = "=" * 80
    out = [
        "Licenças de terceiros no MoonLight-RPG",
        "",
        "Fontes Grenze e Atkinson Hyperlegible: SIL Open Font License 1.1, textos no fim.",
        "Monstros, magias e ficha das regras de 2024: SRD 5.2.1, CC-BY-4.0. O crédito está no",
        "README e no programa, em Configurações, Sobre.",
        "",
        "Bibliotecas:",
        "",
        *names,
    ]
    if missing:
        out += ["", "Sem arquivo de licença no pacote; vale a licença indicada na lista:", *missing]
    for text, users in sorted(texts.items(), key=lambda item: item[1]):
        out += ["", line, "Vale para: " + ", ".join(users), line, "", text]
    for file in sorted((ROOT / "assets/fontes").glob("*OFL.txt")):
        out += ["", line, f"Fonte: {file.stem.removesuffix('-OFL')}", line, "", file.read_text(encoding="utf-8").strip()]
    target = ROOT / "LICENCAS-DE-TERCEIROS.txt"
    target.write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(names)} bibliotecas, {len(texts)} textos, {len(missing)} sem arquivo")


main()
