//! The expressions of pytest's options `-m` and `-k`, and what is known of one.

use serde::{Deserialize, Serialize};

/// What is known of a question about all tests of a module: yes for each of them, for none of
/// them, or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreeValued {
    True,
    False,
    Unknown,
}

impl ThreeValued {
    fn invert(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }
}

/// An expression of `-m` or `-k`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PytestFilterExpr {
    /// The name of a mark, or a part of a keyword.
    Atom(String),
    Not(Box<PytestFilterExpr>),
    And(Box<PytestFilterExpr>, Box<PytestFilterExpr>),
    Or(Box<PytestFilterExpr>, Box<PytestFilterExpr>),
}

/// The parentheses and the words `not`, `and` and `or` an expression may have: each of them can
/// put the rest one level deeper.
const MOST_NESTED: usize = 500;

impl PytestFilterExpr {
    /// `None` for an empty expression, which filters nothing, for one pytest refuses, for one that
    /// asks for the arguments of a mark (`device(serial="1")`), and for one with more than 500
    /// parentheses and operators.
    pub fn parse(input: &str) -> Option<Self> {
        let tokens = tokens(input)?;
        let nests = |token: &&&str| ["(", "not", "and", "or"].contains(*token);
        if tokens.iter().filter(nests).count() > MOST_NESTED {
            return None;
        }
        let mut parser = Parser { tokens, at: 0 };
        let expr = parser.any_of()?;
        (parser.at == parser.tokens.len()).then_some(expr)
    }

    /// The value of the expression, `atom` telling that of each name in it.
    pub fn eval(&self, atom: &impl Fn(&str) -> ThreeValued) -> ThreeValued {
        match self {
            Self::Atom(name) => atom(name),
            Self::Not(inner) => inner.eval(atom).invert(),
            Self::And(left, right) => left.eval(atom).and(right.eval(atom)),
            Self::Or(left, right) => {
                let neither = left.eval(atom).invert().and(right.eval(atom).invert());
                neither.invert()
            }
        }
    }
}

/// The parentheses and the words of `input`, `None` when it has anything else.
fn tokens(input: &str) -> Option<Vec<&str>> {
    let is_word = |c: char| c.is_alphanumeric() || "_:+-.[]\\/".contains(c);
    let mut found = Vec::new();
    let mut rest = input.trim_start();
    while let Some(first) = rest.chars().next() {
        let end = match first {
            '(' | ')' => 1,
            _ => rest.find(|c| !is_word(c)).unwrap_or(rest.len()),
        };
        if end == 0 {
            return None;
        }
        found.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some(found)
}

/// pytest's grammar: `not` binds before `and`, and `and` before `or`.
struct Parser<'i> {
    tokens: Vec<&'i str>,
    at: usize,
}

impl Parser<'_> {
    fn takes(&mut self, token: &str) -> bool {
        let is_next = self.tokens.get(self.at) == Some(&token);
        self.at += usize::from(is_next);
        is_next
    }

    fn any_of(&mut self) -> Option<PytestFilterExpr> {
        let mut left = self.all_of()?;
        while self.takes("or") {
            left = PytestFilterExpr::Or(Box::new(left), Box::new(self.all_of()?));
        }
        Some(left)
    }

    fn all_of(&mut self) -> Option<PytestFilterExpr> {
        let mut left = self.one()?;
        while self.takes("and") {
            left = PytestFilterExpr::And(Box::new(left), Box::new(self.one()?));
        }
        Some(left)
    }

    fn one(&mut self) -> Option<PytestFilterExpr> {
        if self.takes("not") {
            return Some(PytestFilterExpr::Not(Box::new(self.one()?)));
        }
        if self.takes("(") {
            let inner = self.any_of()?;
            return self.takes(")").then_some(inner);
        }
        let word = *self.tokens.get(self.at)?;
        self.at += 1;
        (![")", "and", "or"].contains(&word)).then(|| PytestFilterExpr::Atom(word.to_owned()))
    }
}
