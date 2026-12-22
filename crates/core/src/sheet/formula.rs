//! Expressões dos modelos de ficha: contas com inteiros e uma lista fixa de funções.
//! Não há laços, variáveis próprias nem acesso a nada além dos campos da ficha.

use std::fmt;

use super::template::is_id;

pub const MAX_CHARS: usize = 400;
const MAX_DEPTH: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func {
    Min,
    Max,
    /// `se(condição, então, senão)`; zero é falso.
    If,
    /// `escolha(n, a, b, c)`: o n-ésimo valor, ou 0.
    Pick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Number(i64),
    Field(String),
    /// `soma(lista.coluna)`.
    Sum(String, String),
    Negate(Box<Node>),
    Binary(Op, Box<Node>, Box<Node>),
    Call(Func, Vec<Node>),
}

/// Expressão já lida: só existe dentro dos limites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formula(Node);

/// Do que uma expressão depende.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dependency<'a> {
    Field(&'a str),
    Column(&'a str, &'a str),
}

/// Quem sabe o valor de cada campo.
pub trait Lookup {
    fn field(&self, id: &str) -> i64;
    fn sum(&self, list: &str, column: &str) -> i64;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaError(String);

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn error<T>(text: impl Into<String>) -> Result<T, FormulaError> {
    Err(FormulaError(text.into()))
}

struct Parser<'a> {
    rest: &'a str,
}

impl<'a> Parser<'a> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, token: &str) -> Result<(), FormulaError> {
        if self.eat(token) {
            Ok(())
        } else {
            error(format!("faltou “{token}” perto de “{}”", self.near()))
        }
    }

    fn near(&self) -> String {
        let near: String = self.rest.chars().take(12).collect();
        if near.is_empty() { "fim".into() } else { near }
    }

    fn take(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        self.rest = self.rest.trim_start();
        let end = self.rest.find(|c| !keep(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    fn word(&mut self) -> &'a str {
        self.take(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    fn compare(&mut self, depth: usize) -> Result<Node, FormulaError> {
        let left = self.sum(depth)?;
        // Os sinais de dois caracteres vêm antes.
        for (token, op) in [
            ("<=", Op::Le),
            (">=", Op::Ge),
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<", Op::Lt),
            (">", Op::Gt),
        ] {
            if self.eat(token) {
                let right = self.sum(depth)?;
                return Ok(Node::Binary(op, left.into(), right.into()));
            }
        }
        Ok(left)
    }

    fn sum(&mut self, depth: usize) -> Result<Node, FormulaError> {
        self.chain(depth, &[("+", Op::Add), ("-", Op::Sub)], |p, d| {
            p.chain(d, &[("*", Op::Mul), ("/", Op::Div)], Self::unit)
        })
    }

    fn chain(
        &mut self,
        depth: usize,
        ops: &[(&str, Op)],
        mut next: impl FnMut(&mut Self, usize) -> Result<Node, FormulaError>,
    ) -> Result<Node, FormulaError> {
        let mut left = next(self, depth)?;
        // Cada operador aprofunda a árvore, então também conta para o limite.
        let mut level = depth;
        while let Some((_, op)) = ops.iter().find(|(token, _)| self.eat(token)) {
            level += 1;
            if level > depth + MAX_DEPTH {
                return error("a conta tem parcelas demais");
            }
            left = Node::Binary(*op, left.into(), next(self, depth)?.into());
        }
        Ok(left)
    }

    fn unit(&mut self, depth: usize) -> Result<Node, FormulaError> {
        if depth > MAX_DEPTH {
            return error("a conta tem níveis demais");
        }
        if self.eat("-") {
            return Ok(Node::Negate(self.unit(depth + 1)?.into()));
        }
        if self.eat("(") {
            let inner = self.compare(depth + 1)?;
            self.expect(")")?;
            return Ok(inner);
        }
        let near = self.near();
        let word = self.word();
        if word.is_empty() {
            return error(format!("não entendi perto de “{near}”"));
        }
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            return match word.parse::<u32>() {
                Ok(n) => Ok(Node::Number(n.into())),
                Err(_) => error(format!("“{word}” não é um número válido")),
            };
        }
        if !self.eat("(") {
            return if is_id(word) {
                Ok(Node::Field(word.into()))
            } else {
                error(format!("“{word}” não é um nome de campo"))
            };
        }
        if word == "soma" {
            let list = self.word();
            self.expect(".")?;
            let column = self.word();
            self.expect(")")?;
            return Ok(Node::Sum(list.into(), column.into()));
        }
        let func = match word {
            "min" => Func::Min,
            "max" => Func::Max,
            "se" => Func::If,
            "escolha" => Func::Pick,
            _ => return error(format!("a função “{word}” não existe")),
        };
        let mut args = vec![self.compare(depth + 1)?];
        while self.eat(",") {
            args.push(self.compare(depth + 1)?);
        }
        self.expect(")")?;
        if args.len() < 2 || (func == Func::If && args.len() != 3) {
            return error(format!("“{word}” recebeu {} valores", args.len()));
        }
        Ok(Node::Call(func, args))
    }
}

/// Palavras que não podem ser nomes de campos.
pub const RESERVED: [&str; 5] = ["min", "max", "se", "escolha", "soma"];

impl Formula {
    pub fn parse(text: &str) -> Result<Self, FormulaError> {
        if text.chars().count() > MAX_CHARS {
            return error("a conta é longa demais");
        }
        let mut parser = Parser { rest: text };
        let node = parser.compare(0)?;
        if !parser.rest.trim().is_empty() {
            return error(format!("sobrou “{}”", parser.near()));
        }
        Ok(Self(node))
    }

    /// Chama `visit` para cada campo citado.
    pub fn dependencies<'a>(&'a self, visit: &mut impl FnMut(Dependency<'a>)) {
        fn walk<'a>(node: &'a Node, visit: &mut impl FnMut(Dependency<'a>)) {
            match node {
                Node::Number(_) => {}
                Node::Field(id) => visit(Dependency::Field(id)),
                Node::Sum(list, column) => visit(Dependency::Column(list, column)),
                Node::Negate(inner) => walk(inner, visit),
                Node::Binary(_, a, b) => {
                    walk(a, visit);
                    walk(b, visit);
                }
                Node::Call(_, args) => args.iter().for_each(|a| walk(a, visit)),
            }
        }
        walk(&self.0, visit);
    }

    /// Nunca falha: estouro para no limite e divisão por zero dá zero.
    pub fn eval(&self, fields: &impl Lookup) -> i64 {
        fn go(node: &Node, fields: &impl Lookup) -> i64 {
            match node {
                Node::Number(n) => *n,
                Node::Field(id) => fields.field(id),
                Node::Sum(list, column) => fields.sum(list, column),
                Node::Negate(inner) => go(inner, fields).saturating_neg(),
                Node::Binary(op, a, b) => {
                    let (a, b) = (go(a, fields), go(b, fields));
                    match op {
                        Op::Add => a.saturating_add(b),
                        Op::Sub => a.saturating_sub(b),
                        Op::Mul => a.saturating_mul(b),
                        Op::Div => floor_div(a, b),
                        Op::Lt => i64::from(a < b),
                        Op::Le => i64::from(a <= b),
                        Op::Gt => i64::from(a > b),
                        Op::Ge => i64::from(a >= b),
                        Op::Eq => i64::from(a == b),
                        Op::Ne => i64::from(a != b),
                    }
                }
                Node::Call(func, args) => match func {
                    Func::Min => args.iter().map(|a| go(a, fields)).min().unwrap_or(0),
                    Func::Max => args.iter().map(|a| go(a, fields)).max().unwrap_or(0),
                    Func::If => go(&args[if go(&args[0], fields) != 0 { 1 } else { 2 }], fields),
                    Func::Pick => usize::try_from(go(&args[0], fields))
                        .ok()
                        .filter(|n| *n > 0)
                        .and_then(|n| args.get(n))
                        .map_or(0, |a| go(a, fields)),
                },
            }
        }
        go(&self.0, fields)
    }
}

/// Divisão que arredonda para baixo, como pedem as regras: -1/2 é -1.
fn floor_div(a: i64, b: i64) -> i64 {
    match a.checked_div(b) {
        None => 0,
        Some(q) if a % b != 0 && (a < 0) != (b < 0) => q - 1,
        Some(q) => q,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Lookup for Fixed {
        fn field(&self, id: &str) -> i64 {
            match id {
                "for" => 7,
                "enorme" => i64::MAX,
                _ => 0,
            }
        }
        fn sum(&self, list: &str, column: &str) -> i64 {
            i64::from(list == "itens" && column == "peso") * 42
        }
    }

    fn eval(text: &str) -> i64 {
        Formula::parse(text)
            .unwrap_or_else(|e| panic!("{text}: {e}"))
            .eval(&Fixed)
    }

    #[test]
    fn follows_the_usual_precedence() {
        assert_eq!(eval("2 + 3 * 4 - 1"), 13);
        assert_eq!(eval("(2 + 3) * 4"), 20);
        assert_eq!(eval("10 - 3 - 2"), 5);
        assert_eq!(eval("-(2 - 5) * 2"), 6);
        assert_eq!(eval("1 + 1 == 2"), 1);
        assert_eq!(eval("(for >= 7) + (for < 7)"), 1);
    }

    #[test]
    fn division_rounds_down_and_never_fails() {
        assert_eq!(eval("(for - 10) / 2"), -2);
        assert_eq!(eval("(1 - 10) / 2"), -5);
        assert_eq!(eval("9 / 2"), 4);
        assert_eq!(eval("9 / 0"), 0);
        assert_eq!(eval("(0 - enorme - 1) / -1"), 0);
        assert_eq!(eval("enorme * enorme + 1"), i64::MAX);
    }

    #[test]
    fn functions_work() {
        assert_eq!(eval("min(3, for, 5)"), 3);
        assert_eq!(eval("max(3, for, 5)"), 7);
        assert_eq!(eval("se(for > 6, 1, 2)"), 1);
        assert_eq!(eval("escolha(2, 10, 20, 30)"), 20);
        assert_eq!(eval("escolha(0, 10, 20) + escolha(9, 10, 20)"), 0);
        assert_eq!(eval("escolha(-1, 10, 20)"), 0);
        assert_eq!(eval("soma(itens.peso) / 10"), 4);
    }

    #[test]
    fn refuses_anything_else() {
        for bad in [
            "",
            "2 +",
            "abrir(1, 2)",
            "for.x",
            "soma(itens)",
            "1; 2",
            "\"a\"",
            "min(1)",
            "se(1, 2)",
            "99999999999",
            "2d6",
            "A",
            "for = 3",
        ] {
            assert!(Formula::parse(bad).is_err(), "aceitou {bad:?}");
        }
        assert!(Formula::parse(&"(".repeat(200)).is_err());
        assert!(Formula::parse(&"-".repeat(300)).is_err());
        assert!(Formula::parse(&vec!["1"; 150].join("+")).is_err());
        assert!(Formula::parse(&"1".repeat(401)).is_err());
    }
}
