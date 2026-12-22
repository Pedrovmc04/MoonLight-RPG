//! Convite: um texto para copiar e colar com o endereço da sala e um segredo.

use data_encoding::BASE64URL_NOPAD;
use iroh::{EndpointAddr, TransportAddr};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const PREFIX: &str = "MOONLIGHT1-";
const MAX_CHARS: usize = 4096;
const MAX_ADDRS: usize = 12;

pub type Token = [u8; 16];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub host: EndpointAddr,
    pub token: Token,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("Este convite não é válido. Peça ao mestre para copiar de novo e cole o texto inteiro.")]
pub struct InvalidInvite;

impl Invite {
    pub fn new(mut host: EndpointAddr, token: Token) -> Self {
        // O endereço do servidor de apoio vale mais que os de IP: entra primeiro.
        let (relays, ips): (Vec<_>, Vec<_>) = host
            .addrs
            .into_iter()
            .partition(|a| matches!(a, TransportAddr::Relay(_)));
        host.addrs = relays.into_iter().chain(ips).take(MAX_ADDRS).collect();
        Self { host, token }
    }

    pub fn encode(&self) -> String {
        let bytes = postcard::to_stdvec(self).expect("convite sempre serializa");
        format!("{PREFIX}{}", BASE64URL_NOPAD.encode(&bytes))
    }

    pub fn decode(text: &str) -> Result<Self, InvalidInvite> {
        if text.len() > MAX_CHARS {
            return Err(InvalidInvite);
        }
        // Alguns mensageiros quebram o texto em linhas.
        let compact: String = text.split_whitespace().collect();
        let encoded = compact.strip_prefix(PREFIX).ok_or(InvalidInvite)?;
        let bytes = BASE64URL_NOPAD
            .decode(encoded.as_bytes())
            .map_err(|_| InvalidInvite)?;
        match postcard::take_from_bytes(&bytes) {
            Ok((invite, [])) => Ok(invite),
            _ => Err(InvalidInvite),
        }
    }
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;

    use super::*;

    fn sample() -> Invite {
        let addr = EndpointAddr::new(SecretKey::from_bytes(&[9; 32]).public())
            .with_relay_url("https://relay.example.test".parse().unwrap())
            .with_ip_addr("192.168.0.10:4000".parse().unwrap());
        Invite::new(addr, [5; 16])
    }

    #[test]
    fn round_trips_even_with_line_breaks() {
        let invite = sample();
        let text = invite.encode();
        assert_eq!(Invite::decode(&text), Ok(invite.clone()));
        let (a, b) = text.split_at(30);
        assert_eq!(Invite::decode(&format!("  {a}\r\n{b}\n")), Ok(invite));
    }

    #[test]
    fn rejects_damaged_invites() {
        let text = sample().encode();
        for cut in 0..text.len() {
            assert!(
                Invite::decode(&text[..cut]).is_err(),
                "aceitou corte em {cut}"
            );
        }
        assert!(Invite::decode(&format!("{text}AAAA")).is_err());
        assert!(Invite::decode("https://example.com").is_err());
        assert!(Invite::decode(&"A".repeat(5000)).is_err());
    }
}
