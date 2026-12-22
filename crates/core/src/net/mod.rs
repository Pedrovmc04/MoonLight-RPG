//! Rede por iroh: conexão direta entre os computadores quando possível, com
//! servidores de apoio quando o roteador não deixa. Tudo é criptografado.

mod host;
mod player;

use std::{net::Ipv4Addr, time::Duration};

use iroh::{
    Endpoint, SecretKey,
    endpoint::{IdleTimeout, QuicTransportConfig, RecvStream, SendStream, VarInt, presets},
};
use tokio::time::{sleep, timeout};

pub use host::HostSession;
pub use player::PlayerSession;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Por onde a conexão pode passar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetMode {
    #[default]
    Internet,
    /// Só este computador, sem servidores externos. Porta 0 escolhe uma livre.
    Loopback { port: u16 },
    /// Só pelos servidores de apoio, como quando a conexão direta é impossível.
    RelayOnly,
}

async fn bind(mode: NetMode, key: [u8; 32], alpns: Vec<Vec<u8>>) -> Result<Endpoint, String> {
    // Quem fecha e reabre logo em seguida pode achar a porta ainda presa pelo sistema.
    for _ in 0..10 {
        if let Ok(endpoint) = bind_once(mode, key, alpns.clone()).await {
            return Ok(endpoint);
        }
        sleep(Duration::from_millis(200)).await;
    }
    bind_once(mode, key, alpns).await
}

async fn bind_once(mode: NetMode, key: [u8; 32], alpns: Vec<Vec<u8>>) -> Result<Endpoint, String> {
    let builder = match mode {
        NetMode::Internet => Endpoint::builder(presets::N0),
        NetMode::RelayOnly => Endpoint::builder(presets::N0).clear_ip_transports(),
        NetMode::Loopback { port } => Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, port))
            .map_err(|e| e.to_string())?,
    };
    // Uma conexão morta é percebida em até 15 s.
    let transport = QuicTransportConfig::builder()
        .max_idle_timeout(Some(IdleTimeout::from(VarInt::from_u32(15_000))))
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .build();
    builder
        .secret_key(SecretKey::from_bytes(&key))
        .alpns(alpns)
        .transport_config(transport)
        .bind()
        .await
        .map_err(|e| e.to_string())
}

/// Encerra o envio e espera o outro lado receber as últimas mensagens.
async fn finish(send: &mut SendStream) {
    if send.finish().is_ok() {
        let _ = timeout(Duration::from_secs(2), send.stopped()).await;
    }
}

type Streams = (SendStream, RecvStream);

/// Identidade nova para um jogador.
pub fn new_key() -> [u8; 32] {
    rand::random()
}
