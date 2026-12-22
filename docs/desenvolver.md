# Desenvolver

- `crates/core`: dados, permissões, protocolo, armazenamento e rede. Não conhece a interface.
- `crates/app`: interface em egui/eframe com wgpu.
  Cores, medidas e textos ficam em `design.rs`; ícones, em `icons.rs`.
- `assets/fontes`: Grenze e Atkinson Hyperlegible, de github.com/google/fonts, com as
  licenças OFL. Para trocar, mude os arquivos e os nomes em `fonts.rs` e `build.rs`.
- `assets/modelos`: a ficha das regras de 2024, feita só com o SRD 5.2.1 (o crédito fica em
  Configurações, Sobre), o
  Lume, um sistema original e completo, e um sistema mínimo, usado nos testes.
- `assets/srd-5.2.1.json`: monstros e magias extraídos do SRD 5.2.1, sob CC-BY-4.0. O texto foi
  reorganizado em campos, sem mudar as regras. O crédito fica em Configurações, Sobre.
- `assets/marca`: `moonlight.ico` e `simbolo-app-512.png`. O `build.rs` embute os dois
  quando existem.

```powershell
cargo run -p moonlight-rpg
cargo test --workspace
cargo test -p moonlight-core --test online -- --ignored   # usa a internet
cargo build --release
```

Com `MOONLIGHT_DEMO=1` no ambiente, a compilação gera um programa de demonstração. Ele usa
`Documentos\MoonLight-RPG (demonstração)` e não abre as salas do programa normal.

O conteúdo da pessoa fica em Documentos, e `core/src/folders.rs` cuida dos nomes, das cópias e
da mudança de pasta. As preferências ficam em `%APPDATA%`. Para testar sem tocar nas pastas de
verdade, use `--data-dir <pasta>` para as preferências e `--docs-dir <pasta>` no lugar de
Documentos. As salas não usam WAL, porque a pasta pode estar no OneDrive.

O computador do mestre é a autoridade: `core/src/table.rs` valida cada ação, sorteia os
dados e decide quem recebe cada mensagem. Ao mudar as mensagens de rede, aumente
`VERSION` em `core/src/protocol.rs`.

O mesmo vale para o que se vê e se ouve: `core/src/light.rs` faz as contas de luz e visão no
computador do mestre, e só o resultado de cada jogador sai dele. O som é decodificado pelo
Windows (`app/src/audio.rs`), a partir da memória, e segue o relógio do mestre.

A conexão usa os servidores públicos do iroh (n0) para encontrar o mestre e para
repassar os dados, criptografados, quando a conexão direta não é possível.

## Versões

Cada envio para a `main` passa pelos testes no GitHub. Se tudo passar, sai uma versão nova na
página de versões, com o número do `Cargo.toml` terminado pelo número da execução. Mudanças só
em `docs` ou em arquivos `.md` não geram versão. Os outros branches só são testados.

Depois de mudar as dependências, rode `python ferramentas/licencas.py` e envie o
`LICENCAS-DE-TERCEIROS.txt` atualizado.
