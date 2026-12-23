//! Um mestre e dois jogadores conversando por conexões de verdade neste computador.

use std::{
    net::UdpSocket,
    path::Path,
    sync::{Arc, Mutex, mpsc::Receiver},
    time::{Duration, Instant},
};

use iroh::{Endpoint, SecretKey, endpoint::presets};
use moonlight_core::{
    docs::Access,
    invite::Invite,
    library::Library,
    light::WallKind,
    model::{Action, Audience, Body, ChatEntry, PersonId, PlayerId},
    net::{HostSession, NetMode, PlayerSession},
    pieces::Card,
    protocol::{
        ALPN, HostMsg, MAX_FROM_HOST, MAX_FROM_PLAYER, PlayerMsg, VERSION, read_msg,
        write_greeting, write_msg,
    },
    scene::{BoardUpdate, FogShape, LifeRule, Pt, SceneId, Seed, Size, TokenId},
    sheet::{Change, Value, catalog::Catalog},
    sound::{Playlist, Sound, SoundId},
    table::{Event, Status},
};
use tempfile::TempDir;
use tokio::runtime::Runtime;

const LOCAL: NetMode = NetMode::Loopback { port: 0 };

/// Guarda tudo que uma pessoa recebeu, do jeito que a tela receberia.
struct Seen {
    rx: Receiver<Event>,
    all: Vec<Event>,
    chat: Vec<ChatEntry>,
}

impl Seen {
    fn new(rx: Receiver<Event>) -> Self {
        Self {
            rx,
            all: Vec::new(),
            chat: Vec::new(),
        }
    }

    fn take(&mut self, event: Event) {
        match &event {
            Event::Entry(e) => self.chat.push(e.clone()),
            Event::History { reset, entries, .. } => {
                if *reset {
                    self.chat.clear();
                }
                self.chat.extend(entries.iter().cloned());
            }
            _ => {}
        }
        self.all.push(event);
    }

    #[track_caller]
    fn until<T>(&mut self, limit: Duration, mut want: impl FnMut(&Event) -> Option<T>) -> T {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = self.rx.recv_timeout(left) else {
                panic!("não aconteceu a tempo; recebido: {:#?}", self.all);
            };
            let found = want(&event);
            self.take(event);
            if let Some(found) = found {
                return found;
            }
        }
    }

    #[track_caller]
    fn status(&mut self, want: Status) {
        self.until(Duration::from_secs(40), |e| {
            (*e == Event::Status(want.clone())).then_some(())
        });
    }

    #[track_caller]
    fn text(&mut self, text: &str) {
        self.until(Duration::from_secs(20), |e| match e {
            Event::Entry(e) => (e.body == Body::Text(text.into())).then_some(()),
            _ => None,
        });
    }

    #[track_caller]
    fn invite(&mut self) -> Invite {
        self.until(Duration::from_secs(20), |e| match e {
            Event::Status(Status::Hosting { invite, .. }) => Some(Invite::decode(invite).unwrap()),
            _ => None,
        })
    }

    #[track_caller]
    fn ended(&mut self) -> String {
        self.until(Duration::from_secs(20), |e| match e {
            Event::Status(Status::Ended(why)) => Some(why.clone()),
            _ => None,
        })
    }

    fn texts(&self) -> Vec<&str> {
        self.chat
            .iter()
            .filter_map(|e| match &e.body {
                Body::Text(t) => Some(t.as_str()),
                Body::Roll(_) | Body::Drawn { .. } => None,
            })
            .collect()
    }
}

/// Porta que o mestre solta e pega de novo. Fica fora da faixa que o sistema sorteia, senão
/// outro teste ao mesmo tempo pode ficar com ela no meio da queda.
fn free_port() -> u16 {
    loop {
        let port = 20_000 + rand::random_range(0..20_000);
        if UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

struct Room {
    rt: Runtime,
    dir: TempDir,
}

fn room() -> Room {
    Room {
        rt: Runtime::new().unwrap(),
        dir: tempfile::tempdir().unwrap(),
    }
}

impl Room {
    fn host(&self, mode: NetMode) -> (HostSession, Seen) {
        let (mut host, rx) = HostSession::create(
            self.dir.path(),
            "Mina",
            catalog(),
            self.rt.handle().clone(),
            Arc::new(|| {}),
        )
        .unwrap();
        host.go_online(mode).unwrap();
        (host, Seen::new(rx))
    }

    fn join(&self, invite: &Invite, name: &str, key: u8, mode: NetMode) -> (PlayerSession, Seen) {
        let (s, rx) = PlayerSession::join(
            invite.clone(),
            name.into(),
            [key; 32],
            mode,
            self.rt.handle().clone(),
            Arc::new(|| {}),
        );
        (s, Seen::new(rx))
    }
}

fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::built_in())
}

fn player(key: u8) -> PersonId {
    PersonId::Player(player_id(key))
}

fn player_id(key: u8) -> PlayerId {
    PlayerId(*SecretKey::from_bytes(&[key; 32]).public().as_bytes())
}

fn say(text: &str) -> Action {
    Action::Say {
        text: text.into(),
        to: None,
    }
}

fn whisper(text: &str, to: PersonId) -> Action {
    Action::Say {
        text: text.into(),
        to: Some(to),
    }
}

fn roll(secret: bool) -> Action {
    Action::Roll {
        expr: "2d6+3".into(),
        secret,
    }
}

#[test]
fn secrets_stay_secret_for_two_players() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    host.act(whisper("x", player(9))).unwrap_err();
    host.act(roll(true)).unwrap();

    let (ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    ana_sees.status(Status::Connected);
    let (bia, mut bia_sees) = room.join(&invite, "Bia", 2, LOCAL);
    bia_sees.status(Status::Connected);

    ana.act(whisper("só para Bia", player(2)));
    bia_sees.text("só para Bia");
    bia.act(whisper("só para o mestre", PersonId::Gm));
    gm.text("só para o mestre");
    host.act(whisper("só para Ana", player(1))).unwrap();
    host.act(roll(true)).unwrap();
    host.act(roll(false)).unwrap();
    // Um jogador não consegue pedir rolagem secreta nem remover alguém.
    ana.act(roll(true));
    ana.act(Action::Remove(player_id(2)));
    ana.act(say("fim"));
    ana_sees.text("fim");
    bia_sees.text("fim");
    gm.text("fim");

    assert_eq!(ana_sees.texts(), ["só para Bia", "só para Ana", "fim"]);
    assert_eq!(bia_sees.texts(), ["só para Bia", "só para o mestre", "fim"]);
    assert_eq!(
        gm.texts(),
        ["só para Bia", "só para o mestre", "só para Ana", "fim"]
    );
    let secret = |s: &Seen| {
        s.chat
            .iter()
            .filter(|e| e.audience == Audience::GmOnly)
            .count()
    };
    assert_eq!(
        (secret(&gm), secret(&ana_sees), secret(&bia_sees)),
        (2, 0, 0)
    );

    // Quem entra depois recebe o histórico já filtrado.
    let (_caio, mut caio_sees) = room.join(&invite, "Caio", 3, LOCAL);
    caio_sees.status(Status::Connected);
    assert_eq!(caio_sees.texts(), ["fim"]);
    assert_eq!(
        caio_sees.chat.len(),
        2,
        "uma mensagem e uma rolagem pública"
    );

    // Todos veem o mesmo resultado sorteado pelo mestre.
    let open_roll = |s: &Seen| {
        s.chat
            .iter()
            .find(|e| matches!(e.body, Body::Roll(_)) && e.audience == Audience::Everyone)
            .cloned()
    };
    assert!(open_roll(&gm).is_some());
    assert_eq!(open_roll(&gm), open_roll(&ana_sees));
    assert_eq!(open_roll(&gm), open_roll(&caio_sees));

    // A recusa pode ter chegado antes do "fim" ou depois.
    let refused = |e: &Event| matches!(e, Event::Notice(n) if n.contains("Só o mestre"));
    if !ana_sees.all.iter().any(refused) {
        ana_sees.until(Duration::from_secs(5), |e| refused(e).then_some(()));
    }
}

#[test]
fn players_come_back_by_themselves_without_losing_messages() {
    let port = free_port();
    let fixed = NetMode::Loopback { port };
    let room = room();
    let (mut host, mut gm) = room.host(fixed);
    let invite = gm.invite();
    let (ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    let (_bia, mut bia_sees) = room.join(&invite, "Bia", 2, LOCAL);
    ana_sees.status(Status::Connected);
    bia_sees.status(Status::Connected);
    host.act(say("antes")).unwrap();
    ana_sees.text("antes");
    bia_sees.text("antes");

    let offline = host.go_offline().unwrap();
    room.rt.block_on(offline).unwrap();
    ana_sees.status(Status::Reconnecting { attempt: 1 });
    host.act(say("durante")).unwrap();
    host.act(roll(true)).unwrap();
    ana.act(say("não deve sair atrasada"));

    host.go_online(fixed).unwrap();
    ana_sees.status(Status::Connected);
    bia_sees.status(Status::Connected);
    host.act(say("depois")).unwrap();
    ana_sees.text("depois");
    bia_sees.text("depois");
    assert_eq!(ana_sees.texts(), ["antes", "durante", "depois"]);
    assert_eq!(
        bia_sees.chat.len(),
        3,
        "sem repetição e sem a rolagem secreta"
    );
    assert!(
        ana_sees
            .all
            .iter()
            .any(|e| matches!(e, Event::Notice(n) if n.contains("Não foi enviado")))
    );

    // O arquivo inteiro também sobrevive ao fechamento do aplicativo do mestre.
    drop(host);
    let path = std::fs::read_dir(room.dir.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let (mut host, rx) =
        HostSession::open(&path, catalog(), room.rt.handle().clone(), Arc::new(|| {})).unwrap();
    let mut gm = Seen::new(rx);
    host.go_online(fixed).unwrap();
    assert_eq!(gm.invite(), invite, "o convite continua valendo");
    ana_sees.status(Status::Connected);
    assert_eq!(gm.texts(), ["antes", "durante", "depois"]);
    ana.act(say("voltei"));
    gm.text("voltei");
}

#[test]
fn a_removed_player_leaves_and_cannot_return() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    let (_ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    ana_sees.status(Status::Connected);
    host.act(Action::Remove(player_id(1))).unwrap();
    assert!(ana_sees.ended().contains("removeu"));
    let (_again, mut sees) = room.join(&invite, "Outra", 1, LOCAL);
    assert!(sees.ended().contains("removeu"));

    host.act(Action::Readmit(player_id(1))).unwrap();
    let (_back, mut sees) = room.join(&invite, "Ana", 1, LOCAL);
    sees.status(Status::Connected);

    let mut forged = invite.clone();
    forged.token = [0; 16];
    let (_x, mut sees) = room.join(&forged, "Bia", 2, LOCAL);
    assert!(sees.ended().contains("convite"));
    host.act(Action::RenewInvite).unwrap();
    assert_ne!(gm.invite().token, invite.token);
}

/// Um cliente escrito à mão, para provar que o mestre não confia no aplicativo do jogador.
#[test]
fn the_host_survives_hostile_clients() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    room.rt.block_on(async {
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[7; 32]))
            .bind()
            .await
            .unwrap();
        let connect = || async {
            let conn = endpoint.connect(invite.host.clone(), ALPN).await.unwrap();
            let streams = conn.open_bi().await.unwrap();
            (conn, streams)
        };

        // Versão diferente: o mestre mostra a sua e encerra.
        let (_c, (mut send, mut recv)) = connect().await;
        send.write_all(b"MLRP\x63\x00").await.unwrap();
        let mut greeting = [0; 6];
        recv.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting[4..], VERSION.to_le_bytes());
        assert!(recv.read_exact(&mut [0]).await.is_err());

        let warned = || matches!(gm.rx.recv(), Ok(Event::Notice(n)) if n.contains("mais nova"));
        while !warned() {}

        // Agir antes de se apresentar.
        let (_c, (mut send, mut recv)) = connect().await;
        write_greeting(&mut send).await.unwrap();
        write_msg(
            &mut send,
            &PlayerMsg::Act {
                id: 1,
                action: say("invasão"),
            },
            MAX_FROM_PLAYER,
        )
        .await
        .unwrap();
        while recv.read_exact(&mut [0]).await.is_ok() {}

        // Entrar direito e então anunciar um quadro de 4 GB.
        let (_c, (mut send, mut recv)) = connect().await;
        write_greeting(&mut send).await.unwrap();
        let hello = PlayerMsg::Hello {
            token: invite.token,
            name: "Eva".into(),
            have: 0,
        };
        write_msg(&mut send, &hello, MAX_FROM_PLAYER).await.unwrap();
        recv.read_exact(&mut greeting).await.unwrap();
        let first: HostMsg = read_msg(&mut recv, MAX_FROM_HOST).await.unwrap();
        assert!(matches!(first, HostMsg::Welcome { .. }));
        // Rajada: o excesso é recusado, não gravado. O limite devolve 10 ações por segundo,
        // então um disco ocupado deixa passar mais.
        let start = std::time::Instant::now();
        for id in 0..60 {
            let act = PlayerMsg::Act {
                id,
                action: say("spam"),
            };
            write_msg(&mut send, &act, MAX_FROM_PLAYER).await.unwrap();
        }
        let (mut done, mut rejected) = (0, 0);
        while done + rejected < 60 {
            match read_msg::<HostMsg>(&mut recv, MAX_FROM_HOST).await.unwrap() {
                HostMsg::Done { .. } => done += 1,
                HostMsg::Rejected { .. } => rejected += 1,
                _ => {}
            }
        }
        let most = 21.0 + 10.0 * start.elapsed().as_secs_f32();
        assert!(
            done >= 20 && done as f32 <= most,
            "{done} aceitas, até {most}"
        );
        send.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        while read_msg::<HostMsg>(&mut recv, MAX_FROM_HOST).await.is_ok() {}
        endpoint.close().await;
    });

    // Depois de tudo isso a mesa segue funcionando.
    let (_ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    ana_sees.status(Status::Connected);
    host.act(say("tudo bem")).unwrap();
    ana_sees.text("tudo bem");
    assert!(!ana_sees.texts().contains(&"invasão"));
}

/// Lê a conexão byte a byte, como faria um jogador curioso com um programa próprio.
struct Tap {
    raw: Arc<Mutex<Vec<u8>>>,
    _endpoint: Endpoint,
    send: iroh::endpoint::SendStream,
}

impl Tap {
    fn join(rt: &Runtime, invite: &Invite, name: &str, key: u8) -> Self {
        let raw = Arc::new(Mutex::new(Vec::new()));
        let sink = raw.clone();
        let (endpoint, send) = rt.block_on(async {
            let endpoint = Endpoint::builder(presets::Minimal)
                .secret_key(SecretKey::from_bytes(&[key; 32]))
                .bind()
                .await
                .unwrap();
            let conn = endpoint.connect(invite.host.clone(), ALPN).await.unwrap();
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            write_greeting(&mut send).await.unwrap();
            let hello = PlayerMsg::Hello {
                token: invite.token,
                name: name.into(),
                have: 0,
            };
            write_msg(&mut send, &hello, MAX_FROM_PLAYER).await.unwrap();
            tokio::spawn(async move {
                let _conn = conn;
                let mut part = [0; 4096];
                while let Ok(Some(n)) = recv.read(&mut part).await {
                    sink.lock().unwrap().extend(&part[..n]);
                }
            });
            (endpoint, send)
        });
        Self {
            raw,
            _endpoint: endpoint,
            send,
        }
    }

    fn has(&self, text: &str) -> bool {
        let raw = self.raw.lock().unwrap();
        raw.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[track_caller]
    fn until(&self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.has(text) {
            assert!(Instant::now() < deadline, "{text} não chegou");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn png(filler: usize) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 0, 9, 0, 0, 0, 9]);
    png.extend((0..filler).map(|n| n as u8));
    png
}

/// Todos os arquivos de uma pasta, juntos.
fn on_disk(dir: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = file.path();
        if path.is_dir() {
            all.extend(on_disk(&path));
        } else {
            all.extend(std::fs::read(path).unwrap());
        }
    }
    all
}

#[test]
fn hidden_documents_never_reach_the_network_or_the_players_disk() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    let (open, secret, image, hidden_image) = host.table(|t| {
        let open = t.new_doc("Vila de Pedra", "PASTA-DO-MESTRE").unwrap();
        let secret = t.new_doc("TITULO-SECRETO", "PASTA-DO-MESTRE").unwrap();
        let image = t.add_image(&png(200_000)).unwrap();
        let hidden_image = t.add_image(&png(10)).unwrap();
        t.save_body(
            open,
            &format!("TEXTO-ABERTO [[TITULO-SECRETO]] ![x]({})", image.address()),
        )
        .unwrap();
        let body = format!("TEXTO-SECRETO ![x]({})", hidden_image.address());
        t.save_body(secret, &body).unwrap();
        t.set_access(open, Access::Players([player_id(1)].into()))
            .unwrap();
        (open, secret, image, hidden_image)
    });
    let mut ana = Tap::join(&room.rt, &invite, "Ana", 1);
    let bia = Tap::join(&room.rt, &invite, "Bia", 2);
    ana.until("TEXTO-ABERTO");
    // O nome dela aparece na lista de pessoas quando ela já tem lugar.
    bia.until("Bia");
    // Pedir direto pelo número também não adianta.
    room.rt.block_on(async {
        for id in [hidden_image, image] {
            write_msg(&mut ana.send, &PlayerMsg::GetImage(id), MAX_FROM_PLAYER)
                .await
                .unwrap();
        }
    });
    host.table(|t| {
        t.save_body(secret, "TEXTO-SECRETO mudado").unwrap();
        t.rename_doc(secret, "TITULO-SECRETO-2", "OUTRA-PASTA")
            .unwrap();
        t.show_doc(open).unwrap();
        t.set_access(open, Access::GmOnly).unwrap();
        t.save_body(open, "TEXTO-RECOLHIDO").unwrap();
    });
    host.act(say("MARCA-FINAL")).unwrap();
    ana.until("MARCA-FINAL");
    bia.until("MARCA-FINAL");
    bia.until("TEXTO-ABERTO");
    for tap in [&ana, &bia] {
        for text in ["SECRETO", "PASTA", "RECOLHIDO"] {
            assert!(!tap.has(text), "{text} passou pela rede");
        }
    }
    drop((ana, bia));

    // O jogador comum recebe só na memória; no disco dele ficam apenas as fichas.
    let home = tempfile::tempdir().unwrap();
    let mut library = Library::load(home.path());
    host.table(|t| {
        t.save_body(open, &format!("SO-NA-MEMORIA ![x]({})", image.address()))
            .unwrap();
        t.show_doc(open).unwrap();
    });
    let (caio, mut sees) = room.join(&invite, "Caio", 3, LOCAL);
    sees.until(Duration::from_secs(20), |e| match e {
        Event::Doc(d) => d.body.contains("SO-NA-MEMORIA").then_some(()),
        _ => None,
    });
    caio.want_image(image);
    caio.want_image(hidden_image);
    let missing = sees.until(Duration::from_secs(20), |e| match e {
        Event::Image { id, bytes } if *id == hidden_image => Some(bytes.is_none()),
        _ => None,
    });
    assert!(missing);
    let got = sees.all.iter().find_map(|e| match e {
        Event::Image {
            id,
            bytes: Some(bytes),
        } if *id == image => Some(bytes.to_vec()),
        _ => None,
    });
    assert_eq!(got, Some(png(200_000)), "a imagem chega inteira e em ordem");
    caio.act(Action::NewSheet {
        template: catalog().latest("quinta-edicao-2024").unwrap().reference(),
        name: "FICHA-DO-CAIO".into(),
        owner: None,
    });
    let sheet = sees.until(Duration::from_secs(20), |e| match e {
        Event::Sheet(s) => Some(s.sheet.clone()),
        _ => None,
    });
    let template = catalog().latest("quinta-edicao-2024").unwrap().clone();
    library.sync([1; 32], "Mina", &sheet, &template).unwrap();
    host.table(|t| t.set_access(open, Access::GmOnly).unwrap());
    sees.until(Duration::from_secs(20), |e| {
        (*e == Event::DocGone(open)).then_some(())
    });
    let disk = on_disk(home.path());
    let holds = |text: &str| disk.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(holds("FICHA-DO-CAIO"));
    assert!(!holds("SO-NA-MEMORIA") && !holds("Vila de Pedra"));
}

#[test]
fn a_sheet_edited_away_from_the_table_comes_back_for_review() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    let host_key = *invite.host.id.as_bytes();
    let home = tempfile::tempdir().unwrap();
    let mut library = Library::load(home.path());
    let template = catalog().latest("quinta-edicao-2024").unwrap().clone();
    let limit = Duration::from_secs(20);
    let strength = |n| Change::Field {
        field: "for".into(),
        value: Value::Number(n),
    };
    let sheet_event = |e: &Event| match e {
        Event::Sheet(s) => Some(s.sheet.clone()),
        _ => None,
    };

    let (ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    ana_sees.status(Status::Connected);
    let (_bia, mut bia_sees) = room.join(&invite, "Bia", 2, LOCAL);
    bia_sees.status(Status::Connected);
    ana.act(Action::NewSheet {
        template: template.reference(),
        name: "Lia".into(),
        owner: None,
    });
    let sheet = ana_sees.until(limit, sheet_event);
    ana.act(Action::EditSheet {
        sheet: sheet.id,
        change: strength(12),
    });
    let sheet = ana_sees.until(limit, sheet_event);
    library.sync(host_key, "Mina", &sheet, &template).unwrap();
    drop(ana);

    library
        .find(&host_key, sheet.id)
        .unwrap()
        .edit(strength(18))
        .unwrap();
    let (ana, mut ana_sees) = room.join(&invite, "Ana", 1, LOCAL);
    let same = ana_sees.until(limit, sheet_event);
    assert_eq!(same, sheet, "a sala continua com a versão combinada");
    let (id, draft) = library.drafts(&host_key).remove(0);
    ana.act(Action::Propose {
        sheet: id,
        draft: draft.id,
        changes: draft.changes,
    });
    let proposal = gm.until(limit, |e| match e {
        Event::Proposals(p) => p.first().cloned(),
        _ => None,
    });
    assert_eq!(proposal.changes[0].base, Some(Value::Number(12)));
    host.table(|t| t.decide(id, proposal.draft, &[true]).unwrap());
    let decision = ana_sees.until(limit, |e| match e {
        Event::Decided(d) => Some(*d),
        _ => None,
    });
    assert_eq!((decision.accepted, decision.refused), (1, 0));
    let last = ana_sees.all.iter().rev().find_map(sheet_event).unwrap();
    assert_eq!(last.values["for"], Value::Number(18));
    library.sync(host_key, "Mina", &last, &template).unwrap();
    library.decided(&host_key, id, decision.draft, 0).unwrap();
    assert!(library.drafts(&host_key).is_empty());
    assert_eq!(Library::load(home.path()).sheets[0].shown(), last);

    // A outra jogadora não soube de nada disso.
    host.act(say("fim")).unwrap();
    bia_sees.text("fim");
    assert!(bia_sees.all.iter().all(|e| sheet_event(e).is_none()));
}

/// Usa os servidores públicos do iroh, sem caminho direto: é o mais próximo de duas
/// redes diferentes que dá para testar em um computador só.
/// `cargo test -p moonlight-core --test online -- --ignored`
/// Mapa ruidoso, com um trecho reconhecível no meio do arquivo original.
fn noisy_map() -> Vec<u8> {
    let mut state = 7u32;
    let map = image::RgbImage::from_fn(1500, 1100, |x, _| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = (state >> 27) as u8;
        // Metade direita clara: é a que fica coberta.
        image::Rgb(if x < 700 {
            [n, 60 + n, n]
        } else {
            [220 + n; 3]
        })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    map.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn group(name: &str, count: u8) -> Seed {
    Seed {
        name: name.into(),
        count,
        size: Size::Medium,
        look: Default::default(),
        life: Some(moonlight_core::scene::Life::full(7777)),
        armor: Some(17),
        initiative: 3,
        monster: Some("MONSTRO-DA-BIBLIOTECA".into()),
        kind: None,
    }
}

fn board(e: &Event) -> Option<&BoardUpdate> {
    match e {
        Event::Board(b) => Some(b),
        _ => None,
    }
}

#[test]
fn what_is_covered_or_hidden_never_reaches_the_players() {
    let room = room();
    let (host, mut gm) = room.host(LOCAL);
    let invite = gm.invite();
    let (tap, limit) = (
        Tap::join(&room.rt, &invite, "Ana", 1),
        Duration::from_secs(20),
    );
    let (bia, mut sees) = room.join(&invite, "Bia", 2, LOCAL);
    sees.status(Status::Connected);
    tap.until("Bia");
    let original = noisy_map();
    let (scene, hero, foe) = host.table(|t| {
        let scene = t.new_scene("NOME-DA-CENA").unwrap();
        t.set_map(scene, Some(&original)).unwrap();
        let mut s = t.scene_list().scenes[0].clone();
        s.fogged = true;
        t.edit_scene(s).unwrap();
        let other = t.new_scene("CENA-FUTURA").unwrap();
        t.add_tokens(other, &[group("CHEFE-FUTURO", 1)], Pt::new(9, 9), false)
            .unwrap();
        t.look_at(Some(scene)).unwrap();
        let near = Pt::new(200, 200);
        let foe = t.add_tokens(scene, &[group("MONSTRO-VISTO", 1)], near, false);
        t.add_tokens(scene, &[group("MONSTRO-OCULTO", 1)], near, true)
            .unwrap();
        t.add_tokens(
            scene,
            &[group("MONSTRO-COBERTO", 1)],
            Pt::new(1300, 900),
            false,
        )
        .unwrap();
        let hero = t
            .add_tokens(scene, &[group("Heroína", 1)], near, false)
            .unwrap()[0];
        let mut token = t.find_token(hero).unwrap().clone();
        token.owner = Some(player_id(2));
        t.edit_token(token).unwrap();
        t.set_life_rule(LifeRule::Hidden).unwrap();
        let open = FogShape::Rect(Pt::new(0, 0), Pt::new(600, 600));
        t.paint_fog(scene, &open, true).unwrap();
        t.activate(Some(scene)).unwrap();
        (scene, hero, foe.unwrap()[0])
    });
    // Quatro pedaços têm algo revelado (600 passa de 512 nos dois eixos).
    let mut tiles = Vec::new();
    while tiles.len() < 4 {
        tiles.push(sees.until(limit, |e| match e {
            Event::Tile { index, bytes, .. } => Some((*index, bytes.clone())),
            _ => None,
        }));
    }
    for (index, bytes) in &tiles {
        let tile = image::load_from_memory(bytes).unwrap().into_rgb8();
        let left = index % 3 * 512;
        let top = index / 3 * 512;
        for (x, y, pixel) in tile.enumerate_pixels() {
            // A máscara tem 3 pontos de passo; a compressão borra até o bloco vizinho.
            if x + left > 620 || y + top > 620 {
                assert!(
                    pixel.0.iter().all(|c| *c < 24),
                    "vazou em {x},{y}: {pixel:?}"
                );
            }
        }
    }
    // O original tem que ser pedido por número, e nem assim sai.
    let map = sees
        .all
        .iter()
        .filter_map(board)
        .find_map(|b| b.scene.clone()?);
    let map = map.unwrap().map.unwrap();
    bia.want_image(map);
    let missing = sees.until(limit, |e| match e {
        Event::Image { id, bytes } if *id == map => Some(bytes.is_none()),
        _ => None,
    });
    assert!(missing);

    // Bia move a dela; não move a dos outros.
    bia.act(Action::MoveToken {
        token: foe,
        to: Pt::new(300, 300),
    });
    sees.until(limit, |e| matches!(e, Event::Notice(_)).then_some(()));
    bia.act(Action::MoveToken {
        token: hero,
        to: Pt::new(300, 300),
    });
    sees.until(limit, |e| {
        let moved = |t: &moonlight_core::scene::TokenView| t.id == hero && t.at.x > 280;
        board(e)?.tokens.iter().any(moved).then_some(())
    });
    host.act(say("MARCA-FINAL")).unwrap();
    tap.until("MARCA-FINAL");
    for text in ["NOME-DA-CENA", "CENA-FUTURA", "FUTURO", "MONSTRO", "IDAT"] {
        assert!(!tap.has(text), "{text} passou pela rede");
    }
    // Um trecho do arquivo original, de qualquer lugar dele.
    let raw = tap.raw.lock().unwrap();
    for at in (100..original.len() - 40).step_by(original.len() / 50) {
        let piece = &original[at..at + 24];
        assert!(!raw.windows(24).any(|w| w == piece), "o original vazou");
    }
    drop(raw);
    assert_eq!(scene, sees_scene(&sees));
}

fn sees_scene(sees: &Seen) -> SceneId {
    let scenes = sees.all.iter().filter_map(board);
    let last = scenes.filter_map(|b| b.scene.clone()).next_back();
    last.flatten().expect("há uma cena").id
}

/// Visão, cartas e som juntos: Ana só escuta a rede, Bia joga, cai e volta.
#[test]
fn unseen_rooms_hands_and_songs_stay_with_the_gm() {
    let port = free_port();
    let fixed = NetMode::Loopback { port };
    let room = room();
    let (mut host, mut gm) = room.host(fixed);
    let invite = gm.invite();
    let limit = Duration::from_secs(40);
    let tap = Tap::join(&room.rt, &invite, "Ana", 1);
    let (bia, mut sees) = room.join(&invite, "Bia", 2, LOCAL);
    sees.status(Status::Connected);
    tap.until("Bia");

    let song = |mark: &str| [b"ID3".as_slice(), mark.repeat(9000).as_bytes()].concat();
    let new_sound = |name: &str| Sound {
        id: SoundId::random(),
        name: name.into(),
        effect: false,
        millis: 600_000,
    };
    let [now, next, later] = ["TEMA-ATUAL", "TEMA-SEGUINTE", "TEMA-DO-TRAIDOR"].map(new_sound);
    let (deck, list, door) = host.table(|t| {
        let scene = t.new_scene("Covil").unwrap();
        t.set_map(scene, Some(&noisy_map())).unwrap();
        let mut s = t.scene_list().scenes[0].clone();
        s.vision = true;
        t.edit_scene(s).unwrap();
        let (top, a, b, end) = (0, 500, 600, 1100);
        let at = |y| Pt::new(700, y);
        t.add_walls(scene, &[at(top), at(a)], WallKind::Wall, false)
            .unwrap();
        t.add_walls(scene, &[at(b), at(end)], WallKind::Wall, false)
            .unwrap();
        let door = t.add_walls(scene, &[at(a), at(b)], WallKind::Door, true);
        let ids = t.add_tokens(scene, &[group("Heroína", 1)], Pt::new(600, 550), false);
        let mut token = t.find_token(ids.unwrap()[0]).unwrap().clone();
        token.owner = Some(player_id(2));
        t.edit_token(token).unwrap();
        t.add_tokens(scene, &[group("EMBOSCADA", 2)], Pt::new(900, 550), false)
            .unwrap();
        t.activate(Some(scene)).unwrap();

        let cards = (0..40).map(|n| Card {
            name: format!("CARTA-{n:02}-"),
            text: String::new(),
        });
        let deck = t
            .write_deck(None, "Destino", true, cards.collect())
            .unwrap();
        for (sound, mark) in [(&now, "ATUAL"), (&next, "SEGUINTE"), (&later, "TRAIDOR")] {
            t.add_sound(sound.clone(), &song(mark)).unwrap();
        }
        let list = Playlist {
            name: "LISTA-SECRETA".into(),
            tracks: vec![now.id, next.id, later.id],
            ..Playlist::new()
        };
        t.save_playlist(list.clone()).unwrap();
        t.play(list.id, None).unwrap();
        (deck, list, door.unwrap()[0])
    });
    bia.act(Action::DrawCards { deck, count: 3 });
    let hand = |e: &Event| match e {
        Event::Deck(view) if view.hand.len() == 3 => Some(view.hand.clone()),
        _ => None,
    };
    let cards = sees.until(limit, hand);
    let playing = |e: &Event| match e {
        Event::Music(Some(m)) => Some(m.clone()),
        _ => None,
    };
    let music = sees
        .all
        .iter()
        .find_map(playing)
        .unwrap_or_else(|| sees.until(limit, playing));
    assert_eq!((music.track, music.next), (now.id, Some(next.id)));
    let fetch = |sees: &mut Seen, id| {
        bia.want_sound(id);
        sees.until(limit, |e| match e {
            Event::Sound { id: got, bytes } if *got == id => Some(bytes.clone()),
            _ => None,
        })
    };
    assert_eq!(fetch(&mut sees, now.id).as_deref(), Some(&*song("ATUAL")));
    assert!(
        fetch(&mut sees, later.id).is_none(),
        "ainda não é a hora dela"
    );

    // Uma porta secreta fechada não chega a ninguém, nem o que há atrás.
    let boards = || sees.all.iter().filter_map(board);
    assert!(boards().all(|b| b.tokens.iter().all(|t| t.mine)));
    assert!(boards().all(|b| b.walls.is_empty()));

    // A rede cai e volta: a mão, a música e o que ela explorou continuam.
    let offline = host.go_offline().unwrap();
    room.rt.block_on(offline).unwrap();
    sees.until(limit, |e| {
        matches!(e, Event::Status(s) if *s != Status::Connected).then_some(())
    });
    host.go_online(fixed).unwrap();
    sees.status(Status::Connected);
    assert_eq!(sees.until(limit, hand), cards);
    assert_eq!(sees.until(limit, playing), music);
    host.act(Action::UseDoor(door)).unwrap();
    // Os dois monstros aparecem, sem o nome: ele nunca vai.
    let monsters = |e: &Event| {
        let new = board(e)?.tokens.iter().filter(|t| !t.mine).count();
        (new == 2).then_some(())
    };
    sees.until(limit, monsters);
    host.table(|t| t.delete_playlist(list.id)).unwrap();

    // O que Ana recebeu, byte a byte.
    let secrets = [
        "EMBOSCADA",
        "CARTA-",
        "TEMA-",
        "LISTA-SECRETA",
        "ATUALATUAL",
        "TRAIDORTRAIDOR",
        "Heroína",
    ];
    for text in secrets {
        assert!(!tap.has(text), "{text} passou pela rede");
    }
}

#[test]
fn a_player_returns_in_the_middle_of_a_combat() {
    let port = free_port();
    let fixed = NetMode::Loopback { port };
    let room = room();
    let (mut host, mut gm) = room.host(fixed);
    let invite = gm.invite();
    let limit = Duration::from_secs(40);
    let (ana, mut sees) = room.join(&invite, "Ana", 1, LOCAL);
    sees.status(Status::Connected);
    let hero: TokenId = host.table(|t| {
        let scene = t.new_scene("Covil").unwrap();
        t.activate(Some(scene)).unwrap();
        let ids = t
            .add_tokens(
                scene,
                &[group("Lia", 1), group("Lobo", 2)],
                Pt::new(500, 500),
                false,
            )
            .unwrap();
        let mut token = t.find_token(ids[0]).unwrap().clone();
        token.owner = Some(player_id(1));
        t.edit_token(token).unwrap();
        t.join_combat(scene, &ids).unwrap();
        t.set_initiative(ids[0], Some(40)).unwrap();
        t.next_turn().unwrap();
        ids[0]
    });
    let turn = |e: &Event| board(e)?.combat.clone().flatten()?.turn;
    assert_eq!(sees.until(limit, turn), hero);
    // A rede do mestre cai e volta, com o combate andando.
    let offline = host.go_offline().unwrap();
    room.rt.block_on(offline).unwrap();
    host.table(|t| {
        t.next_turn().unwrap();
        t.next_turn().unwrap();
        t.next_turn().unwrap();
    });
    sees.until(limit, |e| {
        matches!(e, Event::Status(s) if *s != Status::Connected).then_some(())
    });
    host.go_online(fixed).unwrap();
    sees.status(Status::Connected);
    let round = sees.until(limit, |e| {
        let combat = board(e)?.combat.clone().flatten()?;
        (combat.turn == Some(hero)).then_some(combat.round)
    });
    assert_eq!(round, 2);
    ana.act(Action::EndTurn);
    sees.until(limit, |e| {
        let combat = board(e)?.combat.clone().flatten()?;
        (combat.turn != Some(hero)).then_some(())
    });
}

#[test]
#[ignore = "precisa de internet"]
fn works_through_the_public_relay() {
    let room = room();
    let (host, mut gm) = room.host(NetMode::RelayOnly);
    let invite = gm.invite();
    assert!(
        invite.host.relay_urls().next().is_some(),
        "sem servidor de apoio"
    );
    let (ana, mut ana_sees) = room.join(&invite, "Ana", 1, NetMode::RelayOnly);
    ana_sees.status(Status::Connected);
    host.act(say("oi pela internet")).unwrap();
    ana_sees.text("oi pela internet");
    ana.act(say("resposta"));
    gm.text("resposta");
}
