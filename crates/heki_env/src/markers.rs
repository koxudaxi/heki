//! PEP 508 environment markers (<https://peps.python.org/pep-0508/#environment-markers>) read
//! against `project.requires-python` (<https://packaging.python.org/en/latest/specifications/pyproject-toml/#requires-python>):
//! a requirement whose marker is false for every Python the project supports installs nothing.
//! Only `python_version` and `python_full_version` are known; a marker that depends on anything
//! else, or that cannot be read, is undecided and the requirement stays.

use crate::VersionClause;

/// The Python releases `requires-python` admits, on a grid of majors 2 to 4, minors 0 to 99, and
/// patch levels 0 to 20.
pub(crate) struct Supported {
    releases: Vec<[u32; 3]>,
}

impl Supported {
    /// `None` when there is no specifier, it cannot be read, or it admits no release on the grid.
    pub(crate) fn of(spec: Option<&str>) -> Option<Self> {
        let clauses = (spec?.split(','))
            .map(VersionClause::parse)
            .collect::<Option<Vec<_>>>()?;
        let releases: Vec<[u32; 3]> = (2..=4u32)
            .flat_map(|major| (0..=99u32).map(move |minor| (major, minor)))
            .flat_map(|(major, minor)| (0..=20u32).map(move |patch| [major, minor, patch]))
            .filter(|release| clauses.iter().all(|c| c.admits(release)))
            .collect();
        (!releases.is_empty()).then_some(Self { releases })
    }

    /// Whether `marker` is false on every supported release. An undecided marker is not.
    pub(crate) fn never_holds(&self, marker: &str) -> bool {
        let Some(expr) = Parser::parse(marker) else {
            return false;
        };
        self.releases
            .iter()
            .all(|release| expr.eval(release) == Truth::False)
    }
}

/// Three-valued truth: `Unknown` stands for a comparison heki cannot decide.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Truth {
    True,
    False,
    Unknown,
}

impl Truth {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }
}

impl From<bool> for Truth {
    fn from(holds: bool) -> Self {
        if holds { Self::True } else { Self::False }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    Text(String),
    Word(String),
    Operator(String),
}

fn tokens(marker: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = marker.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '(' | ')' => {
                chars.next();
                out.push(if c == '(' { Token::Open } else { Token::Close });
            }
            '\'' | '"' => {
                chars.next();
                let mut text = String::new();
                loop {
                    match chars.next()? {
                        q if q == c => break,
                        other => text.push(other),
                    }
                }
                out.push(Token::Text(text));
            }
            '<' | '>' | '=' | '!' | '~' => {
                let mut op = String::new();
                while let Some(&o) = chars.peek().filter(|o| "<>=!~".contains(**o)) {
                    op.push(o);
                    chars.next();
                }
                out.push(Token::Operator(op));
            }
            c if c.is_alphanumeric() || c == '_' || c == '.' => {
                let mut word = String::new();
                while let Some(&w) = chars
                    .peek()
                    .filter(|w| w.is_alphanumeric() || **w == '_' || **w == '.')
                {
                    word.push(w);
                    chars.next();
                }
                out.push(Token::Word(word));
            }
            _ => return None,
        }
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Operand {
    Text(String),
    Variable(String),
}

#[derive(Debug, PartialEq, Eq)]
enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Compare(Operand, String, Operand),
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn parse(marker: &str) -> Option<Expr> {
        let mut parser = Self {
            tokens: tokens(marker)?,
            at: 0,
        };
        let expr = parser.or()?;
        (parser.at == parser.tokens.len()).then_some(expr)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += usize::from(token.is_some());
        token
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = self.tokens.get(self.at) == Some(&Token::Word(word.to_owned()));
        self.at += usize::from(found);
        found
    }

    fn or(&mut self) -> Option<Expr> {
        let mut parts = vec![self.and()?];
        while self.eat_word("or") {
            parts.push(self.and()?);
        }
        Some(Expr::Or(parts))
    }

    fn and(&mut self) -> Option<Expr> {
        let mut parts = vec![self.atom()?];
        while self.eat_word("and") {
            parts.push(self.atom()?);
        }
        Some(Expr::And(parts))
    }

    fn atom(&mut self) -> Option<Expr> {
        if self.tokens.get(self.at) == Some(&Token::Open) {
            self.at += 1;
            let inner = self.or()?;
            return (self.next()? == Token::Close).then_some(inner);
        }
        let left = self.operand()?;
        let operator = if self.eat_word("not") {
            self.eat_word("in").then(|| "not in".to_owned())?
        } else if self.eat_word("in") {
            "in".to_owned()
        } else {
            match self.next()? {
                Token::Operator(op) => op,
                _ => return None,
            }
        };
        Some(Expr::Compare(left, operator, self.operand()?))
    }

    fn operand(&mut self) -> Option<Operand> {
        match self.next()? {
            Token::Text(text) => Some(Operand::Text(text)),
            Token::Word(name) => Some(Operand::Variable(name)),
            _ => None,
        }
    }
}

impl Expr {
    fn eval(&self, release: &[u32; 3]) -> Truth {
        match self {
            Self::Or(parts) => (parts.iter()).fold(Truth::False, |t, p| t.or(p.eval(release))),
            Self::And(parts) => (parts.iter()).fold(Truth::True, |t, p| t.and(p.eval(release))),
            Self::Compare(left, op, right) => compare(left, op, right, release),
        }
    }
}

/// The version a marker variable holds on `release`: `python_version` is the minor version,
/// `python_full_version` the release. Any other variable is not known.
fn variable(name: &str, release: &[u32; 3]) -> Option<Vec<u32>> {
    match name {
        "python_version" => Some(release[..2].to_vec()),
        "python_full_version" => Some(release.to_vec()),
        _ => None,
    }
}

fn dotted(version: &[u32]) -> String {
    let parts: Vec<String> = version.iter().map(u32::to_string).collect();
    parts.join(".")
}

fn compare(left: &Operand, op: &str, right: &Operand, release: &[u32; 3]) -> Truth {
    let (name, op, text, text_first) = match (left, right) {
        (Operand::Variable(v), Operand::Text(t)) => (v, op, t, false),
        (Operand::Text(t), Operand::Variable(v)) => (v, op, t, true),
        _ => return Truth::Unknown,
    };
    let Some(version) = variable(name, release) else {
        return Truth::Unknown;
    };
    if matches!(op, "in" | "not in") {
        // PEP 508: `in` is substring containment of the right operand's text.
        let shown = dotted(&version);
        let inside = if text_first {
            shown.contains(text.as_str())
        } else {
            text.contains(&shown)
        };
        return Truth::from((op == "in") == inside);
    }
    let op = if text_first {
        match swapped(op) {
            Some(op) => op,
            None => return Truth::Unknown,
        }
    } else {
        op
    };
    let digits_only = {
        let digits = text.strip_suffix(".*").unwrap_or(text);
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
    };
    match VersionClause::parse(&format!("{op}{text}")) {
        Some(clause) if digits_only => Truth::from(clause.admits(&version)),
        _ => Truth::Unknown,
    }
}

/// The operator that reads the same with its operands exchanged.
fn swapped(op: &str) -> Option<&'static str> {
    Some(match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        "==" => "==",
        "!=" => "!=",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_decided_over_the_supported_range() {
        let supported = Supported::of(Some(">=3.12")).unwrap();
        for (marker, never) in [
            ("python_version < '3.12'", true),
            ("python_version<'3.12'", true),
            (
                "python_version < \"3.12\" and sys_platform == 'win32'",
                true,
            ),
            ("'3.12' > python_version", true),
            ("python_version <= '3.11' or python_version < '3.9'", true),
            ("python_version >= '3.12'", false),
            ("python_version < '3.13'", false),
            ("python_version < '3.12' or sys_platform == 'win32'", false),
            ("python_full_version < '3.12.2'", false),
            ("python_full_version < '3.12.0'", true),
            ("python_full_version < '3.13.0'", false),
            ("python_version == '3.11'", true),
            ("python_version != '3.12'", false),
            ("python_version in '3.9 3.10 3.11'", true),
            ("python_version not in '3.9 3.10 3.11'", false),
            ("(python_version < '3.9')", true),
            ("python_version < '3.12' and (", false),
            ("python_version < '3.12", false),
            ("python_version < '3.12rc1'", false),
            ("extra == 'dev'", false),
            ("", false),
            ("python_version", false),
            ("python_version 'x'", false),
            ("python_version < '3.12' @", false),
            ("(python_version < '3.9'", false),
            ("(python_version < '3.9' 'x'", false),
            ("python_version not '3'", false),
            ("< < '3'", false),
            ("'3.12' ~= python_version", false),
            ("'3.1' in python_version", false),
            ("'3.12' < python_version", false),
            ("python_version < 'x'", false),
            ("'a' < 'b'", false),
        ] {
            assert_eq!(supported.never_holds(marker), never, "{marker:?}");
        }
    }

    #[test]
    fn the_range_decides_which_markers_can_hold() {
        let supported = Supported::of(Some(">=3.9,<3.12")).unwrap();
        assert!(supported.never_holds("python_version >= '3.12'"));
        assert!(!supported.never_holds("python_version < '3.10'"));
        assert!(Supported::of(None).is_none());
        assert!(Supported::of(Some("not a specifier")).is_none());
        assert!(Supported::of(Some(">=3.12,<3.11")).is_none());
    }
}
