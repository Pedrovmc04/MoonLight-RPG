# MoonLight-RPG

Mesa virtual de RPG para Windows, em português. O mestre abre uma sala no próprio computador e
os jogadores entram com um convite, sem conta e sem servidor para alugar.

![Mapa, combate e conversa na mesma janela](docs/tela.png)

- Mapas com grade, tokens, névoa de guerra, medidas, áreas de magia e combate por turnos.
- Luz e visão: paredes, portas, tochas e o que cada personagem enxerga.
- Músicas e efeitos em sincronia, tabelas de sorteio, macros e baralhos com mão secreta.
- Fichas que calculam e rolam sozinhas, com um editor para criar o seu sistema.
- Documentos do mestre, com a escolha de quem lê cada um.
- Conversa, sussurros, dados e rolagens secretas.
- Cada jogador recebe só o que pode ver.

## Baixar

1. Abra a [página de versões](../../releases/latest) e baixe `moonlight-rpg.exe`.
2. Abra o arquivo. Não precisa instalar.
3. O Windows pode avisar que não conhece o programa, porque ele não tem assinatura digital.
   Para abrir mesmo assim, clique em "Mais informações" e em "Executar assim mesmo".

Todos na mesa precisam da mesma versão. O número aparece em Configurações, Sobre.
As salas de uma versão anterior são convertidas ao abrir, e o programa guarda uma cópia antes.
Veja o que mudou nas [novidades](docs/novidades.md).

Para conferir se o arquivo chegou inteiro, compare o resultado deste comando com o SHA-256 da
página de versões:

```powershell
Get-FileHash .\moonlight-rpg.exe
```

Precisa de Windows 10 ou 11 de 64 bits. Veja como usar no [guia](docs/guia.md).

## Compilar

Com o [Rust](https://rustup.rs) 1.95 ou mais novo e as ferramentas de C++ do Visual Studio:

```powershell
cargo build --release --locked
```

O programa fica em `target\release\moonlight-rpg.exe`. O [guia de
desenvolvimento](docs/desenvolver.md) explica como o projeto é dividido.

## Material de terceiros

- **Regras de 2024:** This work includes material from the System Reference Document 5.2.1 (“SRD 5.2.1”) by Wizards of the Coast LLC, available at https://www.dndbeyond.com/srd. The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 International License, available at https://creativecommons.org/licenses/by/4.0/legalcode.
  Os monstros e as magias foram reorganizados em campos, e a ficha resume regras do mesmo
  documento.
- **Fontes:** Grenze e Atkinson Hyperlegible, sob a SIL Open Font License 1.1.
- **Bibliotecas:** a lista e os textos estão em
  [LICENCAS-DE-TERCEIROS.txt](LICENCAS-DE-TERCEIROS.txt).
