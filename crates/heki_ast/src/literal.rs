//! The values the literals of a parsed tree write.

use ruff_python_ast::{
    BytesLiteral, Expr, ExprNumberLiteral, Number, StringFlags, StringLiteral, UnaryOp,
};
use ruff_text_size::TextRange;
use serde::{Deserialize, Serialize};

/// The value a literal writes ([`literal_value`]). Two are equal when Python reads the same value
/// of the same type: `0x10` and `16` are, `1`, `1.0` and `True` are not, nor `0.0` and `-0.0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum LiteralValue {
    None,
    Ellipsis,
    Bool(bool),
    Int(i64),
    /// An integer outside the range of [`Self::Int`], as Python's `hex()` writes it
    /// (`-0x10000000000000000`).
    BigInt(String),
    Float(LiteralFloat),
    /// `2j`. Python negates both parts of `-2j`, so its real part is `-0.0`.
    Complex {
        real: LiteralFloat,
        imag: LiteralFloat,
    },
    Str(String),
    Bytes(Vec<u8>),
    Tuple(Vec<LiteralValue>),
    List(Vec<LiteralValue>),
}

/// A `float` of a literal, kept, compared and saved by its bits: a format without infinity (JSON)
/// gives `1e999` back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LiteralFloat {
    bits: u64,
}

impl LiteralFloat {
    pub fn value(self) -> f64 {
        f64::from_bits(self.bits)
    }
}

impl From<f64> for LiteralFloat {
    fn from(value: f64) -> Self {
        Self {
            bits: value.to_bits(),
        }
    }
}

/// The levels of lists and tuples read. A format may limit how deep it reads (`serde_json` stops
/// at 128 levels, and a list takes two).
const MAX_DEPTH: usize = 48;

/// The most digits of a decimal integer Python compiles, as it is set up by default.
const MAX_DECIMAL_DIGITS: usize = 4300;

/// The longest text of a float read. The parser counts its exponent up to a limit, so the value it
/// gives one with tens of thousands of digits may be another than Python's.
const MAX_FLOAT_LENGTH: u32 = 400;

/// The value `expr` writes, as Python's `ast.literal_eval` reads it: `None`, `...`, a boolean, a
/// number with or without a sign, a string or bytes with its parts joined (`"a" "b"`), and a tuple
/// or list of these.
///
/// `None` says that the value is not told, and not that it is no constant. It is the answer for
/// - a name, an f-string, a set, a dict, and an operation (`1 + 2j`, `--1`, `-True`);
/// - lists and tuples nested deeper than 48 levels;
/// - a decimal integer of more than 4,300 digits, which Python refuses, and a float or imaginary
///   number written with more than 400 characters;
/// - a string whose value the parser's tree leaves open. It holds U+FFFD where an escape names a
///   lone surrogate (`"\ud800"`), so a string part with that character and an escape is one, and
///   so is a part in triple quotes with an escape and a carriage return: Python reads one that ends
///   a line as `\n`, as this does in a part without escapes.
pub fn literal_value(expr: &Expr) -> Option<LiteralValue> {
    value_within(expr, MAX_DEPTH)
}

fn value_within(expr: &Expr, depth: usize) -> Option<LiteralValue> {
    let items = |items: &[Expr]| -> Option<Vec<LiteralValue>> {
        let depth = depth.checked_sub(1)?;
        items.iter().map(|item| value_within(item, depth)).collect()
    };
    Some(match expr {
        Expr::NoneLiteral(_) => LiteralValue::None,
        Expr::EllipsisLiteral(_) => LiteralValue::Ellipsis,
        Expr::BooleanLiteral(b) => LiteralValue::Bool(b.value),
        Expr::NumberLiteral(n) => number(n, false)?,
        Expr::UnaryOp(signed) => {
            let negative = match signed.op {
                UnaryOp::USub => true,
                UnaryOp::UAdd => false,
                UnaryOp::Not | UnaryOp::Invert => return None,
            };
            number(signed.operand.as_number_literal_expr()?, negative)?
        }
        Expr::StringLiteral(s) => {
            LiteralValue::Str(s.value.iter().map(text_of).collect::<Option<_>>()?)
        }
        Expr::BytesLiteral(b) => {
            let parts: Option<Vec<_>> = b.value.iter().map(bytes_of).collect();
            LiteralValue::Bytes(parts?.concat())
        }
        Expr::Tuple(t) => LiteralValue::Tuple(items(&t.elts)?),
        Expr::List(l) => LiteralValue::List(items(&l.elts)?),
        _ => return None,
    })
}

fn number(literal: &ExprNumberLiteral, negative: bool) -> Option<LiteralValue> {
    let float = |value: f64| LiteralFloat::from(if negative { -value } else { value });
    Some(match &literal.value {
        Number::Int(int) => {
            let small = int.as_u64().and_then(|size| {
                let size = i128::from(size);
                i64::try_from(if negative { -size } else { size }).ok()
            });
            match small {
                Some(small) => LiteralValue::Int(small),
                None => {
                    let sign = if negative { "-" } else { "" };
                    LiteralValue::BigInt(format!("{sign}0x{}", hex_digits(&int.to_string())?))
                }
            }
        }
        _ if literal.range.len().to_u32() > MAX_FLOAT_LENGTH => return None,
        Number::Float(value) => LiteralValue::Float(float(*value)),
        Number::Complex { real, imag } => LiteralValue::Complex {
            real: float(*real),
            imag: float(*imag),
        },
    })
}

/// The hexadecimal digits of the integer `token` writes in any base, which is not zero.
fn hex_digits(token: &str) -> Option<String> {
    let token = token.replace('_', "").to_ascii_lowercase();
    let based = |prefix: &str, bits: u32| {
        let digits = token.strip_prefix(prefix)?.chars();
        let digits = digits.filter_map(|c| c.to_digit(16));
        let bits: Vec<u32> = digits
            .flat_map(|digit| (0..bits).rev().map(move |bit| digit >> bit & 1))
            .collect();
        let number = |bits: &[u32]| bits.iter().fold(0, |number, bit| number << 1 | bit);
        Some(bits.rchunks(4).rev().map(number).collect::<Vec<u32>>())
    };
    let nibbles = (based("0x", 4).or_else(|| based("0o", 3)))
        .or_else(|| based("0b", 1))
        .or_else(|| decimal_nibbles(&token))?;
    let digits = nibbles.into_iter().skip_while(|nibble| *nibble == 0);
    Some(digits.filter_map(|n| char::from_digit(n, 16)).collect())
}

/// The value of the decimal `digits` in base 16, the first digit first.
fn decimal_nibbles(digits: &str) -> Option<Vec<u32>> {
    if digits.len() > MAX_DECIMAL_DIGITS {
        return None;
    }
    // In base 2^32, the last digit first.
    let mut number: Vec<u32> = Vec::new();
    for digit in digits.chars() {
        let mut carry = u64::from(digit.to_digit(10)?);
        for part in &mut number {
            let next = u64::from(*part) * 10 + carry;
            *part = next as u32;
            carry = next >> 32;
        }
        if carry > 0 {
            number.push(carry as u32);
        }
    }
    let nibbles = |part: u32| (0..8).rev().map(move |at| part >> (4 * at) & 0xf);
    Some(number.into_iter().rev().flat_map(nibbles).collect())
}

fn text_of(part: &StringLiteral) -> Option<String> {
    let read = Read::of(part.range, part.flags, part.value.len());
    // The parser puts U+FFFD where an escape names a surrogate.
    if read != Read::AsWritten && part.value.contains(char::REPLACEMENT_CHARACTER) {
        return None;
    }
    match read {
        Read::AsWritten if part.value.contains('\r') => {
            Some(part.value.replace("\r\n", "\n").replace('\r', "\n"))
        }
        Read::Unclear if part.value.contains('\r') => None,
        _ => Some(part.value.to_string()),
    }
}

fn bytes_of(part: &BytesLiteral) -> Option<Vec<u8>> {
    let value = &*part.value;
    if !value.contains(&b'\r') {
        return Some(value.to_vec());
    }
    match Read::of(part.range, part.flags, value.len()) {
        Read::AsWritten => Some(
            (0..value.len())
                .filter(|i| !(value[*i] == b'\r' && value.get(i + 1) == Some(&b'\n')))
                .map(|i| if value[i] == b'\r' { b'\n' } else { value[i] })
                .collect(),
        ),
        Read::Unclear => None,
        Read::Escaped => Some(value.to_vec()),
    }
}

/// How the value the parser gives a part of a string came from its text, as far as the tree tells:
/// Python reads the `\r` of a line end as `\n`, and the parser keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// The part has no escapes, and each `\r` ends a line.
    AsWritten,
    /// It has escapes, and holds no line end: each `\r` is an escape.
    Escaped,
    /// It has escapes, and a `\r` may be either.
    Unclear,
}

impl Read {
    /// For a part at `range` whose value has `len` bytes.
    fn of(range: TextRange, flags: impl StringFlags, len: usize) -> Self {
        let written = range.len() - flags.opener_len() - flags.closer_len();
        // Every escape is longer than what it stands for.
        if written.to_usize() == len {
            Self::AsWritten
        } else if flags.is_triple_quoted() {
            Self::Unclear
        } else {
            Self::Escaped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LiteralValue::{
        self, BigInt, Bool, Bytes, Complex, Ellipsis, Float, Int, List, Str, Tuple,
    };
    use super::{MAX_DECIMAL_DIGITS, MAX_DEPTH, MAX_FLOAT_LENGTH, literal_value};
    use crate::parse_expression;

    fn value(source: &str) -> Option<LiteralValue> {
        literal_value(&parse_expression(source).unwrap())
    }

    fn text(value: &str) -> Option<LiteralValue> {
        Some(Str(value.to_owned()))
    }

    fn bytes(value: &[u8]) -> Option<LiteralValue> {
        Some(Bytes(value.to_vec()))
    }

    fn big(value: &str) -> Option<LiteralValue> {
        Some(BigInt(value.to_owned()))
    }

    fn complex(real: f64, imag: f64) -> LiteralValue {
        Complex {
            real: real.into(),
            imag: imag.into(),
        }
    }

    #[test]
    fn values_are_those_python_reads() {
        for (source, expected) in [
            ("None", LiteralValue::None),
            ("...", Ellipsis),
            ("True", Bool(true)),
            ("False", Bool(false)),
            ("0x_ff", Int(255)),
            ("-1", Int(-1)),
            ("+1", Int(1)),
            ("-0", Int(0)),
            ("9223372036854775807", Int(i64::MAX)),
            ("-9223372036854775808", Int(i64::MIN)),
            ("1.5", Float(1.5.into())),
            ("-0.0", Float((-0.0).into())),
            ("1e999", Float(f64::INFINITY.into())),
            ("2j", complex(0.0, 2.0)),
            ("-2j", complex(-0.0, -2.0)),
            ("()", Tuple(vec![])),
            ("(1)", Int(1)),
            ("1,", Tuple(vec![Int(1)])),
            (
                "[(-1, True), [None]]",
                List(vec![
                    Tuple(vec![Int(-1), Bool(true)]),
                    List(vec![LiteralValue::None]),
                ]),
            ),
        ] {
            assert_eq!(value(source), Some(expected), "{source}");
        }
        assert_ne!(value("0.0"), value("-0.0"));
        assert_ne!(value("1"), value("1.0"));
        assert_ne!(value("1"), value("True"));
        assert_eq!(super::LiteralFloat::from(0.5).value(), 0.5);
    }

    #[test]
    fn a_float_is_read_up_to_a_length() {
        let digits = MAX_FLOAT_LENGTH as usize - "e-399".len();
        let one = format!("1{}e-{}", "0".repeat(digits - 1), digits - 1);
        assert_eq!(one.len(), MAX_FLOAT_LENGTH as usize);
        assert_eq!(value(&one), Some(Float(1.0.into())));
        // The first of them is 0.0 in Python and 1.0 in the tree.
        let far = format!("1{}e-655360", "0".repeat(65_536));
        for source in [&far, &format!("-{far}j"), &format!("{one}j")] {
            assert_eq!(value(source), None);
        }
    }

    #[test]
    fn a_large_integer_has_one_text_in_every_base() {
        for source in [
            "18446744073709551616",
            "18_446_744_073_709_551_616",
            "0X1_0000_0000_0000_0000",
            "0x00010000000000000000",
            "0o2000000000000000000000",
            &format!("0b1{}", "0".repeat(64)),
        ] {
            assert_eq!(value(source), big("0x10000000000000000"), "{source}");
        }
        assert_eq!(value("9223372036854775808"), big("0x8000000000000000"));
        assert_eq!(value("-9223372036854775809"), big("-0x8000000000000001"));
        assert_eq!(
            value("-123456789012345678901234567890"),
            big("-0x18ee90ff6c373e0ee4e3f0ad2")
        );
        let nines = |count| value(&"9".repeat(count));
        assert!(nines(MAX_DECIMAL_DIGITS).is_some());
        assert_eq!(nines(MAX_DECIMAL_DIGITS + 1), None);
        let digits = "9".repeat(MAX_DECIMAL_DIGITS + 1);
        assert_eq!(value(&format!("0x{digits}")), big(&format!("0x{digits}")));
    }

    #[test]
    fn strings_are_joined_and_read_line_ends_as_python_does() {
        for (source, expected) in [
            (r#""a" 'b' r"\d" u"\n""#, text("ab\\d\n")),
            ("'''a\r\nb\rc'''", text("a\nb\nc")),
            ("r'a\\\r\nb'", text("a\\\nb")),
            (r"'\r\n'", text("\r\n")),
            ("'a\\\r\nb\\r'", text("ab\r")),
            (r"'''a\n'''", text("a\n")),
            ("'''a\r\n\\n'''", None),
            ("'\u{fffd}'", text("\u{fffd}")),
            (r"'\ud800'", None),
            (r"'a' '\udcff'", None),
            (r#"b"\xff\0" b'a'"#, bytes(b"\xff\0a")),
            ("b'''a\r\nb\rc'''", bytes(b"a\nb\nc")),
            (r"b'\r\n'", bytes(b"\r\n")),
            (r"b'''a\n'''", bytes(b"a\n")),
            ("b'''a\r\n\\n'''", None),
        ] {
            assert_eq!(value(source), expected, "{source:?}");
        }
    }

    #[test]
    fn other_expressions_have_no_value() {
        for source in [
            "x", "f'a'", "t'a'", "'a' f'b'", "{1}", "{}", "1 + 2j", "--1", "-True", "~1", "not 1",
            "[x]", "(1, *y)",
        ] {
            assert_eq!(value(source), None, "{source}");
        }
    }

    #[test]
    fn a_value_is_read_to_a_fixed_depth_and_saved() {
        let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(value(&nested(MAX_DEPTH + 1)), None);
        for source in [
            &nested(MAX_DEPTH),
            "[None, ..., True, -1, 1e999, -0.0, -2j, 'é', b'\\xff', (), 0x10000000000000000]",
        ] {
            let value = value(source).unwrap();
            let saved = serde_json::to_string(&value).unwrap();
            let read: LiteralValue = serde_json::from_str(&saved).unwrap();
            assert_eq!(read, value, "{saved}");
        }
    }
}
