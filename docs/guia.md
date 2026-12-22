# Guia de uso

## Usar

- **Mestre:** crie a sala, clique em "Abrir aos jogadores" e em "Copiar convite".
- **Jogador:** clique em "Entrar com convite", escreva seu nome e cole o convite.
- **Dados:** `2d6+3`, `1d8+1d4-1`, `d%`, `1d20+5 vantagem`. No chat, `/r 2d6+3`.
  O limite é de 100 dados por rolagem e 1000 lados por dado.
- Enter envia a mensagem; Shift+Enter quebra a linha.

- **Documentos:** só o mestre cria. São escritos em Markdown, com pastas, busca, imagens e
  links como `[[A taverna]]` ou `[[A taverna|aquele lugar]]`. Cada um começa só para o mestre;
  o botão ao lado de "Editar" escolhe quem lê. "Mostrar a todos" abre uma aba nos jogadores.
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
- **Combate:** iniciativa em grupo ou manual, turnos, rodadas, dano, cura e condições com
  duração. Quem joga recebe um aviso na sua vez.
- **Monstros e magias:** 330 monstros e 339 magias do SRD 5.2.1, em inglês, como no original.
- **Minhas fichas:** a ficha do jogador também fica no computador dele. O que ele mudar fora
  da sala aparece para o mestre aceitar ou recusar. Em outra mesa, entra uma cópia.
- **Cópia da sala:** em Configurações, com a sala aberta, "Salvar cópia da sala". Na tela
  inicial, "Importar sala". Importar nunca substitui uma sala que já existe.

Todos na mesa precisam da mesma versão do programa; se não for, ele avisa.

O jogador recebe só os documentos liberados, e só na memória: nada deles vai para o disco
dele, e os outros nem têm o título enviado. Mas quem já leu pode ter copiado o texto.

O mapa segue a mesma regra: o jogador recebe só os pedaços já revelados, sem o arquivo
original nem o nome dele. Tokens ocultos, vida escondida e cenas em preparo não são enviados.

O mestre vê todos os sussurros, porque a conversa fica guardada no computador dele.
O convite dá acesso à sala e contém endereços de rede do mestre: envie só a quem vai jogar.

## Onde ficam os dados

Em `%APPDATA%\MoonLight-RPG\data`: `rooms\*.mlroom` (um arquivo SQLite por sala),
`settings.json` e `identity.key`, que identifica você como jogador. Não envie esses
arquivos a ninguém: o da sala também guarda a chave que dá endereço a ela.

- `rooms\copias`: a sala como era, antes de o programa mudar o formato do arquivo.
- `fichas`: as de "Minhas fichas", uma por arquivo.
- `modelos`: crie esta pasta e ponha nela modelos de ficha seus.

## Modelos de ficha

Um modelo é um arquivo JSON que diz quais campos existem, como se calculam e o que se rola.
Comece por uma cópia de `assets/modelos/exemplo-minimo.json`, ponha em `modelos` e reabra o
programa. A tela inicial avisa se houver erro no arquivo. Ao mudar um modelo já usado,
aumente `versao`: cada ficha guarda a versão com que foi feita.

- Tipos de campo: `texto`, `longo`, `numero`, `marca`, `escolha`, `dados`, `calculo` e `teste`.
- Fórmulas: números inteiros, `+ - * /`, comparações, `min`, `max`, `se`, `escolha`, `soma`
  e os `id` de outros campos. Só isso; um modelo não executa código.
- `painel` diz o que aparece no painel do mestre.

`moonlight-rpg.exe --data-dir <pasta>` usa outra pasta. Serve para testar com dois
jogadores no mesmo computador.
