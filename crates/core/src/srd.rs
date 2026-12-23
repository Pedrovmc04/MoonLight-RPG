//! Monstros e magias do System Reference Document 5.2.1, em inglês como no original.
//!
//! O arquivo foi extraído do documento oficial, publicado sob CC-BY-4.0. O crédito exigido
//! aparece nas Configurações e em cada entrada aberta.

use std::sync::LazyLock;

use serde::Deserialize;

use crate::{
    docs::fold,
    scene::{Life, Look, Seed, Size},
};

#[derive(Debug, Deserialize)]
pub struct Monster {
    pub id: String,
    #[serde(rename = "nome")]
    pub name: String,
    /// Tamanho, tipo e tendência, como no documento.
    #[serde(rename = "tipo")]
    pub kind: String,
    #[serde(rename = "tamanho")]
    pub size: Size,
    #[serde(rename = "ca")]
    pub armor: i32,
    #[serde(rename = "vida")]
    pub life: i32,
    #[serde(rename = "iniciativa")]
    pub initiative: i32,
    /// Nível de desafio: `1/4`, `10`.
    #[serde(rename = "nd")]
    pub challenge: String,
    #[serde(rename = "pagina")]
    pub page: u32,
    /// Bloco inteiro, em Markdown.
    #[serde(rename = "texto")]
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct Spell {
    pub id: String,
    #[serde(rename = "nome")]
    pub name: String,
    /// Zero para truques.
    #[serde(rename = "nivel")]
    pub level: u8,
    #[serde(rename = "escola")]
    pub school: String,
    pub classes: String,
    #[serde(rename = "pagina")]
    pub page: u32,
    #[serde(rename = "texto")]
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct Srd {
    #[serde(rename = "monstros")]
    pub monsters: Vec<Monster>,
    #[serde(rename = "magias")]
    pub spells: Vec<Spell>,
}

static SRD: LazyLock<Srd> = LazyLock::new(|| {
    let mut srd: Srd = serde_json::from_str(include_str!("../../../assets/srd-5.2.1.json"))
        .expect("a biblioteca que vem com o programa é válida");
    srd.monsters.sort_by_key(|m| fold(&m.name));
    srd.spells.sort_by_key(|s| fold(&s.name));
    srd
});

pub fn srd() -> &'static Srd {
    &SRD
}

impl Srd {
    pub fn monster(&self, id: &str) -> Option<&Monster> {
        self.monsters.iter().find(|m| m.id == id)
    }

    pub fn spell(&self, id: &str) -> Option<&Spell> {
        self.spells.iter().find(|s| s.id == id)
    }
}

impl Monster {
    pub fn seed(&self, count: u8) -> Seed {
        Seed {
            name: self.name.clone(),
            count,
            size: self.size,
            look: Look::default(),
            life: Some(Life::full(self.life)),
            armor: Some(self.armor),
            initiative: self.initiative,
            monster: Some(self.id.clone()),
            kind: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_library_is_complete_and_usable() {
        let srd = srd();
        assert_eq!((srd.monsters.len(), srd.spells.len()), (330, 339));
        let mut ids: HashSet<_> = srd.monsters.iter().map(|m| &m.id).collect();
        assert_eq!(ids.len(), 330);
        ids.extend(srd.spells.iter().map(|s| &s.id));
        for monster in &srd.monsters {
            assert!(monster.seed(50).fits(), "{}", monster.name);
            let line = format!("**AC** {}", monster.armor);
            assert!(monster.text.contains(&line), "{}", monster.name);
            assert!(monster.text.contains("\n## "), "{}", monster.name);
        }
        for spell in &srd.spells {
            assert!(spell.level <= 9 && spell.text.contains("**Casting Time:**"));
        }
        let aboleth = srd.monster("aboleth").unwrap();
        assert_eq!(
            (aboleth.armor, aboleth.life, &*aboleth.challenge),
            (17, 150, "10")
        );
        assert_eq!(aboleth.size, Size::Large);
        assert_eq!(srd.spell("fireball").unwrap().level, 3);
    }
}
