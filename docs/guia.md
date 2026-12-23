# Guia de uso

## Usar

- **Mestre:** crie a sala, clique em "Abrir aos jogadores" e em "Copiar convite".
- **Jogador:** clique em "Entrar com convite", escreva seu nome e cole o convite.
- **Dados:** `2d6+3`, `1d8+1d4-1`, `d%`, `1d20+5 vantagem`. No chat, `/r 2d6+3`.
  O limite é de 100 dados por rolagem e 1000 lados por dado.
- Enter envia a mensagem; Shift+Enter quebra a linha.

- **Documentos** — O mestre usa a pasta com + para criar uma pasta, mesmo vazia.
  Para criar subpastas, escreva `Lugares/Vila`. O botão + à direita abre "Novo documento".
  Use a seta ao lado de "Pasta" para escolher o destino.
- **Organizar documentos** — Arraste o nome de um texto, imagem ou PDF até a pasta
  destacada e solte. A pasta pode estar fechada. Para tirar o arquivo de uma pasta,
  solte sobre o título "Documentos". Esc cancela o arraste. Durante uma busca, os
  destinos aparecem abaixo dos resultados assim que você começa a arrastar.
- **Documento de texto** — Escreva em Markdown, com imagens e links como `[[A taverna]]`
  ou `[[A taverna|aquele lugar]]`. Cada texto começa privado. O botão ao lado de "Editar"
  escolhe quem lê. "Mostrar a todos" abre uma aba para os jogadores.
- **Imagem ou PDF** — Clique em "Escolher arquivos", selecione um ou mais e clique em
  "Importar". O MoonLight copia os arquivos, preserva os originais e numera nomes repetidos.
  Busque pelo nome e clique para abrir uma aba no centro da mesa. A roda do mouse muda
  o zoom e o arraste move a visualização. Use as setas ou o número para mudar de página
  no PDF. Só o mestre vê esses arquivos. As abas locais fecham ao sair da sala.
- **Abas:** clique em um arquivo aberto e a aba dele volta. Arraste uma aba até a borda do
  centro para dividir, ou use o botão direito. A arrumação volta na próxima sessão.
- **Fichas:** clique em uma perícia, resistência ou ataque para rolar no chat. Em campos de
  número, `+5` soma e `-5` tira. O escudo no alto abre o painel do mestre.
- **Cenas:** a aba "Cena principal" mostra o mapa. O mestre cria quantas quiser na barra de
  baixo, prepara sem ninguém ver e clica em "Mostrar aos jogadores". A roda do mouse aproxima
  e arrastar o fundo move o mapa.
- **Tokens:** arraste para mover. Cada jogador só move os seus. O mestre põe tokens pelas
  fichas, pela biblioteca ou por encontros prontos, e decide se a vida aparece em número,
  em barra ou não aparece.
- **Ferramentas:** régua por trechos, áreas de magia, desenho, texto e sinal. Ctrl+Z e Ctrl+Y
  desfazem e refazem o que o mestre fez.
- **Névoa:** o mestre cobre e revela com pincel, retângulo, círculo ou polígono.
- **Luz e visão:** em "Configurar cena", ligue a visão e escolha a luz do ambiente. Com
  "Paredes e portas", clique nos cantos para fazer paredes, janelas e portas, inclusive
  secretas. "Luzes" põe tochas e lampiões. Em "Editar" no token, diga até onde ele enxerga no
  escuro e se leva uma luz. "Ver como ele" mostra ao mestre o que aquele token alcança. O que
  já foi visto fica na memória, mais apagado, sem mostrar quem está lá agora.
- **Combate:** iniciativa em grupo ou manual, turnos, rodadas, dano, cura e condições com
  duração. Quem joga recebe um aviso na sua vez.
- **Som:** na aba "Som", o mestre adiciona arquivos do computador (MP3, M4A, WAV ou FLAC)
  e monta listas com repetição e transição. Todos ouvem o mesmo ponto da música, e cada um
  escolhe o próprio volume. Use só o que você pode tocar para o grupo.
- **Sorteios:** tabelas com pesos e subtabelas, macros que viram botões embaixo da conversa e
  baralhos. Em um resultado de tabela, `{2d6}` vira uma rolagem. As cartas da mão só
  aparecem para o dono; para o mestre, só a quantidade.
- **Sistema da mesa:** na aba "Modelos de ficha", o mestre escolhe o sistema. Ele decide a
  iniciativa, as condições e o modelo das fichas novas. O programa traz a quinta edição de
  2024 e o Lume, um sistema original e curto.
- **Monstros e magias:** 330 monstros e 339 magias do SRD 5.2.1, em inglês, como no original.
- **Minhas fichas:** a ficha do jogador também fica no computador dele. O que ele mudar fora
  da sala aparece para o mestre aceitar ou recusar. Em outra mesa, entra uma cópia.
- **Cópia da sala:** em Configurações, com a sala aberta, "Salvar cópia da sala". Na tela
  inicial, "Importar sala". Importar nunca substitui uma sala que já existe.

Todos na mesa precisam da mesma versão do programa; se não for, ele avisa.

O jogador recebe só os documentos liberados, e só na memória: nada deles vai para o disco
dele, e os outros nem têm o título enviado. Mas quem já leu pode ter copiado o texto.

O mapa segue a mesma regra: o jogador recebe só os pedaços já revelados, sem o arquivo
original nem o nome dele. Com a visão ligada, vale o mesmo para o que os tokens dele não
alcançam, para paredes e portas secretas, e para quem está fora de vista. Tokens ocultos, vida escondida e cenas em preparo não são enviados.

O mestre vê todos os sussurros, porque a conversa fica guardada no computador dele.
O convite dá acesso à sala e contém endereços de rede do mestre: envie só a quem vai jogar.

## Onde ficam os seus arquivos

O que você cria fica em `Documentos\MoonLight-RPG`, com o nome que você deu:

- `Mesas` guarda uma sala por arquivo `.mlroom`, com os textos e as imagens incorporadas.
- `Mesas\<nome do arquivo da sala>\Documentos` guarda as pastas, imagens e PDFs locais.
  Por exemplo, os de `Mina.mlroom` ficam em `Mesas\Mina\Documentos`. Esses arquivos
  permanecem no computador ao apagar a sala. Para fazer backup, copie essa pasta também.
  A exportação `.moonlight` não inclui os arquivos locais.
- `Mesas\Cópias de segurança`: a sala como era, antes de o programa mudar o formato dela.
- `Fichas`: as de "Minhas fichas", uma por arquivo. O arquivo muda de nome junto com a ficha.
- `Modelos`: os modelos de ficha que você criou ou importou.
- `Exportações`: a pasta sugerida para salvar cópias.

Em Configurações, Arquivos, você vê a pasta, abre ou muda de lugar. Ao mudar, o programa copia
tudo, confere e só então passa a usar a pasta nova. A antiga fica onde estava.

Na primeira vez, o programa copia para lá o que a versão anterior guardava em
`%APPDATA%\MoonLight-RPG\data`. Os originais não são apagados. A versão anterior continua
usando a pasta antiga: o que você mudar nela depois não passa para a nova.

Se Documentos estiver no OneDrive, saia da sala e espere o OneDrive terminar antes de abri-la
em outro computador. Se dois computadores mudarem a mesma sala, o OneDrive guarda duas cópias,
e a tela inicial avisa.

As preferências e o `identity.key`, que identifica você como jogador, continuam em
`%APPDATA%\MoonLight-RPG\data`. Não envie esse arquivo nem o de uma sala a ninguém: o da sala
também guarda a chave que dá endereço a ela. Para passar uma sala adiante, use "Salvar cópia da
sala" e entregue só a quem vai mestrar.

## Modelos de ficha

Na tela inicial, o botão "Modelos de ficha" abre o editor. Comece um modelo novo ou faça uma
cópia de um pronto. O editor confere tudo enquanto você escreve e mostra uma prévia que rola
de verdade. Salvar uma mudança cria uma versão nova: as fichas prontas ficam como estão até
você clicar em "Atualizar ficha", e o programa diz antes o que se perderia. Você também pode
exportar um modelo e importar o de outra pessoa.

O modelo é um arquivo JSON e não executa código. Para quem quiser editar à mão:

- Tipos de campo: `texto`, `longo`, `numero`, `marca`, `escolha`, `dados`, `calculo` e `teste`.
- Fórmulas: números inteiros, `+ - * /`, comparações, `min`, `max`, `se`, `escolha`, `soma`
  e os `id` de outros campos. Só isso; um modelo não executa código.
- `painel` diz o que aparece no painel do mestre.

`moonlight-rpg.exe --data-dir <pasta>` usa outra pasta para tudo. Serve para testar com dois
jogadores no mesmo computador.
