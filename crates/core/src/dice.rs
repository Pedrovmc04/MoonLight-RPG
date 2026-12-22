//! Expressões de dados: `2d6+3`, `1d20 vantagem`, `d%`.

use std::fmt;

use rand::{Rng, RngExt};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_INPUT_CHARS: usize = 100;
pub const MAX_TERMS: usize = 20;
/// Total de dados sorteados em uma rolagem, já contando a vantagem.
pub const MAX_DICE: u32 = 100;
pub const MAX_SIDES: u32 = 1000;
pub const MAX_MODIFIER: u32 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Normal,
    Advantage,
    Disadvantage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TermKind {
    Dice { count: u32, sides: u32 },
    Flat(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Term {
    negative: bool,
    kind: TermKind,
}

/// Expressão já validada: só existe dentro dos limites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    terms: Vec<Term>,
    mode: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Die {
    pub value: u32,
    /// `false` para o dado descartado pela vantagem ou desvantagem.
    pub kept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RolledTerm {
    Dice {
        negative: bool,
        sides: u32,
        dice: Vec<Die>,
    },
    Flat(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roll {
    pub expr: String,
    pub mode: Mode,
    pub terms: Vec<RolledTerm>,
    pub total: i64,
    /// O que foi rolado, quando veio de uma ficha.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiceError {
    #[error("Escreva uma rolagem, por exemplo 2d6+3.")]
    Empty,
    #[error("A rolagem é longa demais (máximo de {MAX_INPUT_CHARS} caracteres).")]
    TooLong,
    #[error("Não entendi a rolagem perto de “{0}”. Exemplo: 2d6+3.")]
    Syntax(String),
    #[error("Use de 1 a {MAX_DICE} dados por rolagem, contando os da vantagem.")]
    DiceCount,
    #[error("Cada dado precisa ter de 2 a {MAX_SIDES} lados.")]
    Sides,
    #[error("O modificador máximo é {MAX_MODIFIER}.")]
    Modifier,
    #[error("Use no máximo {MAX_TERMS} parcelas na rolagem.")]
    TooManyTerms,
    #[error("Vantagem e desvantagem precisam de um 1d20 na rolagem.")]
    ModeNeedsD20,
}

struct Scanner<'a> {
    rest: &'a str,
}

impl Scanner<'_> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, options: &[char]) -> Option<char> {
        let c = self.rest.chars().next().filter(|c| options.contains(c))?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// Número decimal. Estouro vira `u32::MAX`, que nenhum limite aceita.
    fn number(&mut self) -> Option<u32> {
        let end = self
            .rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(self.rest.len());
        let (digits, rest) = self.rest.split_at(end);
        if digits.is_empty() {
            return None;
        }
        self.rest = rest;
        Some(digits.parse().unwrap_or(u32::MAX))
    }

    fn syntax(&self) -> DiceError {
        let near: String = self.rest.chars().take(12).collect();
        DiceError::Syntax(if near.is_empty() { "fim".into() } else { near })
    }
}

impl Expr {
    /// Lê a expressão. `vantagem` ou `desvantagem` pode vir no final.
    pub fn parse(input: &str) -> Result<Self, DiceError> {
        if input.chars().count() > MAX_INPUT_CHARS {
            return Err(DiceError::TooLong);
        }
        let lower = input.trim().to_lowercase();
        let (body, mode) = split_mode(&lower);
        let mut s = Scanner { rest: body };
        s.skip_space();
        if s.rest.is_empty() {
            return Err(DiceError::Empty);
        }

        let mut terms = Vec::new();
        let mut negative = s.eat(&['+', '-']) == Some('-');
        loop {
            s.skip_space();
            terms.push(Term {
                negative,
                kind: parse_term(&mut s)?,
            });
            if terms.len() > MAX_TERMS {
                return Err(DiceError::TooManyTerms);
            }
            s.skip_space();
            if s.rest.is_empty() {
                break;
            }
            negative = match s.eat(&['+', '-']) {
                Some(sign) => sign == '-',
                None => return Err(s.syntax()),
            };
        }
        Self { terms, mode }.validated()
    }

    pub fn with_mode(mut self, mode: Mode) -> Result<Self, DiceError> {
        self.mode = mode;
        self.validated()
    }

    fn validated(self) -> Result<Self, DiceError> {
        if self.mode != Mode::Normal && !self.terms.iter().any(|t| t.kind.is_single_d20()) {
            return Err(DiceError::ModeNeedsD20);
        }
        let dice: u32 = self
            .terms
            .iter()
            .map(|t| match t.kind {
                TermKind::Dice { .. } if self.doubles(t) => 2,
                TermKind::Dice { count, .. } => count,
                TermKind::Flat(_) => 0,
            })
            .sum();
        if dice > MAX_DICE {
            return Err(DiceError::DiceCount);
        }
        Ok(self)
    }

    fn doubles(&self, term: &Term) -> bool {
        self.mode != Mode::Normal && term.kind.is_single_d20()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Dobra a quantidade de dados, sem tocar nos números fixos: é o dano crítico.
    pub fn double_dice(mut self) -> Result<Self, DiceError> {
        for term in &mut self.terms {
            if let TermKind::Dice { count, .. } = &mut term.kind {
                *count *= 2;
            }
        }
        self.validated()
    }

    pub fn roll(&self, rng: &mut (impl Rng + ?Sized)) -> Roll {
        let mut total = 0i64;
        let terms = self
            .terms
            .iter()
            .map(|term| {
                let sign = if term.negative { -1 } else { 1 };
                match term.kind {
                    TermKind::Flat(n) => {
                        let value = sign * i64::from(n);
                        total += value;
                        RolledTerm::Flat(value)
                    }
                    TermKind::Dice { count, sides } => {
                        let count = if self.doubles(term) { 2 } else { count };
                        let mut dice: Vec<Die> = (0..count)
                            .map(|_| Die {
                                value: rng.random_range(1..=sides),
                                kept: true,
                            })
                            .collect();
                        if self.doubles(term) {
                            let first_wins = match self.mode {
                                Mode::Disadvantage => dice[0].value <= dice[1].value,
                                _ => dice[0].value >= dice[1].value,
                            };
                            dice[usize::from(first_wins)].kept = false;
                        }
                        total += sign
                            * dice
                                .iter()
                                .filter(|d| d.kept)
                                .map(|d| i64::from(d.value))
                                .sum::<i64>();
                        RolledTerm::Dice {
                            negative: term.negative,
                            sides,
                            dice,
                        }
                    }
                }
            })
            .collect();
        Roll {
            expr: self.to_string(),
            mode: self.mode,
            terms,
            total,
            label: None,
        }
    }
}

impl TermKind {
    fn is_single_d20(self) -> bool {
        self == Self::Dice {
            count: 1,
            sides: 20,
        }
    }
}

fn split_mode(input: &str) -> (&str, Mode) {
    // "desvantagem" termina em "vantagem", por isso vem antes.
    for (word, mode) in [
        ("desvantagem", Mode::Disadvantage),
        ("vantagem", Mode::Advantage),
    ] {
        if let Some(rest) = input.strip_suffix(word) {
            let rest = rest.trim_end();
            return (rest.strip_suffix("com").unwrap_or(rest), mode);
        }
    }
    (input, Mode::Normal)
}

fn parse_term(s: &mut Scanner) -> Result<TermKind, DiceError> {
    let count = s.number();
    if s.eat(&['d']).is_none() {
        let flat = count.ok_or_else(|| s.syntax())?;
        return if flat > MAX_MODIFIER {
            Err(DiceError::Modifier)
        } else {
            Ok(TermKind::Flat(flat))
        };
    }
    let count = count.unwrap_or(1);
    let sides = if s.eat(&['%']).is_some() {
        100
    } else {
        s.number().ok_or_else(|| s.syntax())?
    };
    if !(1..=MAX_DICE).contains(&count) {
        return Err(DiceError::DiceCount);
    }
    if !(2..=MAX_SIDES).contains(&sides) {
        return Err(DiceError::Sides);
    }
    Ok(TermKind::Dice { count, sides })
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, term) in self.terms.iter().enumerate() {
            match (i, term.negative) {
                (0, false) => {}
                (_, true) => f.write_str("-")?,
                (_, false) => f.write_str("+")?,
            }
            match term.kind {
                TermKind::Dice { count, sides } => write!(f, "{count}d{sides}")?,
                TermKind::Flat(n) => write!(f, "{n}")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rand::{SeedableRng, rngs::StdRng};

    use super::*;

    fn canon(input: &str) -> String {
        Expr::parse(input).unwrap().to_string()
    }

    #[test]
    fn reads_common_expressions() {
        assert_eq!(canon("2d6+3"), "2d6+3");
        assert_eq!(canon(" D20 "), "1d20");
        assert_eq!(canon("1d8 + 2D6 - 1"), "1d8+2d6-1");
        assert_eq!(canon("-d4+10"), "-1d4+10");
        assert_eq!(canon("d%"), "1d100");
        assert_eq!(canon("7"), "7");
    }

    #[test]
    fn reads_the_mode_suffix() {
        assert_eq!(
            Expr::parse("1d20+5 vantagem").unwrap().mode(),
            Mode::Advantage
        );
        assert_eq!(
            Expr::parse("d20 com desvantagem").unwrap().mode(),
            Mode::Disadvantage
        );
        assert_eq!(
            Expr::parse("2d6 vantagem").unwrap_err(),
            DiceError::ModeNeedsD20
        );
    }

    #[test]
    fn rejects_bad_syntax() {
        for bad in [
            "2d", "d", "2d6+", "2d6 3", "2 3", "abc", "2d6++3", "1d6*2", "2x6", "١d6",
        ] {
            assert!(
                matches!(Expr::parse(bad), Err(DiceError::Syntax(_))),
                "{bad:?} deveria falhar: {:?}",
                Expr::parse(bad)
            );
        }
        assert_eq!(Expr::parse("  "), Err(DiceError::Empty));
        assert_eq!(Expr::parse("vantagem"), Err(DiceError::Empty));
    }

    #[test]
    fn enforces_limits() {
        assert!(Expr::parse("100d1000").is_ok());
        assert_eq!(Expr::parse("101d6"), Err(DiceError::DiceCount));
        assert_eq!(Expr::parse("0d6"), Err(DiceError::DiceCount));
        assert_eq!(Expr::parse("60d6+60d6"), Err(DiceError::DiceCount));
        assert_eq!(Expr::parse("99d6+1d20 vantagem"), Err(DiceError::DiceCount));
        assert_eq!(Expr::parse("99999999999d6"), Err(DiceError::DiceCount));
        assert_eq!(Expr::parse("1d1001"), Err(DiceError::Sides));
        assert_eq!(Expr::parse("1d1"), Err(DiceError::Sides));
        assert_eq!(Expr::parse("1d99999999999"), Err(DiceError::Sides));
        assert_eq!(Expr::parse("1000001"), Err(DiceError::Modifier));
        assert_eq!(
            Expr::parse(&["1"; 21].join("+")),
            Err(DiceError::TooManyTerms)
        );
        assert_eq!(Expr::parse(&"1".repeat(101)), Err(DiceError::TooLong));
    }

    #[test]
    fn totals_match_the_dice_and_stay_in_range() {
        let expr = Expr::parse("3d6-1d4+2").unwrap();
        let mut rng = StdRng::seed_from_u64(1);
        for _ in 0..2000 {
            let roll = expr.roll(&mut rng);
            let sum: i64 = roll
                .terms
                .iter()
                .map(|t| match t {
                    RolledTerm::Flat(n) => *n,
                    RolledTerm::Dice {
                        negative,
                        dice,
                        sides,
                    } => {
                        assert!(dice.iter().all(|d| (1..=*sides).contains(&d.value)));
                        let s: i64 = dice.iter().map(|d| i64::from(d.value)).sum();
                        if *negative { -s } else { s }
                    }
                })
                .sum();
            assert_eq!(roll.total, sum);
            assert!((3 - 4 + 2..=18 - 1 + 2).contains(&roll.total));
        }
    }

    #[test]
    fn every_face_comes_up_about_equally() {
        let expr = Expr::parse("100d6").unwrap();
        let mut rng = StdRng::seed_from_u64(7);
        let mut faces = [0u32; 6];
        for _ in 0..600 {
            for term in expr.roll(&mut rng).terms {
                if let RolledTerm::Dice { dice, .. } = term {
                    dice.iter().for_each(|d| faces[d.value as usize - 1] += 1);
                }
            }
        }
        assert!(
            faces.iter().all(|n| (9_500..=10_500).contains(n)),
            "{faces:?}"
        );
    }

    #[test]
    fn advantage_keeps_the_right_die_and_leaves_the_rest_alone() {
        let mut rng = StdRng::seed_from_u64(3);
        for (mode, pick) in [
            (Mode::Advantage, u32::max as fn(u32, u32) -> u32),
            (Mode::Disadvantage, u32::min),
        ] {
            let expr = Expr::parse("1d20+1d4").unwrap().with_mode(mode).unwrap();
            for _ in 0..500 {
                let roll = expr.roll(&mut rng);
                let [
                    RolledTerm::Dice { dice: d20, .. },
                    RolledTerm::Dice { dice: d4, .. },
                ] = &roll.terms[..]
                else {
                    panic!("parcelas inesperadas")
                };
                let kept: Vec<_> = d20.iter().filter(|d| d.kept).collect();
                assert_eq!((d20.len(), kept.len(), d4.len()), (2, 1, 1));
                assert_eq!(kept[0].value, pick(d20[0].value, d20[1].value));
                assert_eq!(roll.total, i64::from(kept[0].value + d4[0].value));
            }
        }
    }
}
