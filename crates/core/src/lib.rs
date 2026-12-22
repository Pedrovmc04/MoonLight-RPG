//! Núcleo do MoonLight-RPG: tudo que não é interface.
//!
//! O computador do mestre é a autoridade. [`table::Table`] valida cada ação, sorteia
//! os dados, grava no arquivo da sala e decide quem recebe o quê.

pub mod dice;
pub mod docs;
pub mod folders;
pub mod invite;
pub mod library;
pub mod light;
pub mod model;
pub mod net;
pub mod pieces;
pub mod protocol;
pub mod scene;
pub mod sheet;
pub mod sound;
pub mod srd;
pub mod store;
pub mod table;
