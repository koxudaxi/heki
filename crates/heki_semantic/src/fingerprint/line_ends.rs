//! The line ends inside strings as Python reads them: `\n`, whatever the file has. The parser keeps
//! those of the file.

use heki_ast::raw_ast::visitor::transformer::{Transformer, walk_expr};
use heki_ast::raw_ast::{
    self as ast, AnyStringFlags, Expr, InterpolatedStringElement, InterpolatedStringLiteralElement,
    Stmt,
};
use heki_ast::{TextRange, parse_expression};
use std::borrow::Cow;

/// `text`, a part of a source file, with every line end as `\n`.
pub(crate) fn as_read(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Gives the strings of `body`, which was parsed from `source`, the values Python gives them.
pub(crate) fn read_strings(body: &mut [Stmt], source: &str) {
    LineEnds { source }.visit_body(body);
}

/// A `\r` in the value of a literal is a line end or stands for an escape (`\r`, `\x0d`, `\15`).
/// Only the parser tells them apart, so it reads a literal again whose source holds a line end too.
struct LineEnds<'s> {
    source: &'s str,
}

impl LineEnds<'_> {
    /// The source of a literal with `\n` for its line ends, if it has others.
    fn other_text(&self, range: TextRange) -> Option<String> {
        let text = self.source.get(range.to_std_range())?;
        text.contains('\r').then(|| as_read(text).into_owned())
    }

    fn visit_elements(&self, elements: &mut [InterpolatedStringElement], flags: AnyStringFlags) {
        for element in elements {
            match element {
                InterpolatedStringElement::Literal(literal) => self.visit_text(literal, flags),
                InterpolatedStringElement::Interpolation(field) => {
                    self.visit_expr(&mut field.expression);
                    if let Some(spec) = &mut field.format_spec {
                        self.visit_elements(&mut spec.elements, flags);
                    }
                }
            }
        }
    }

    /// The text between two fields of an f-string or a t-string.
    fn visit_text(&self, literal: &mut InterpolatedStringLiteralElement, flags: AnyStringFlags) {
        if literal.value.contains('\r')
            && let Some(text) = self.other_text(literal.range)
        {
            // The text may end in a quote or a backslash, which the field keeps from the closing
            // quotes.
            let prefix = if flags.is_raw_string() { "rf" } else { "f" };
            let quotes = ast::StringFlags::quote_str(flags);
            let read = parse_expression(&format!("{prefix}{quotes}{text}{{0}}{quotes}"));
            if let Some(text) = read.as_ref().and_then(heki_ast::fstring_head) {
                literal.value = text.into();
            }
        }
    }
}

impl Transformer for LineEnds<'_> {
    fn visit_expr(&self, expr: &mut Expr) {
        walk_expr(self, expr);
        // The value of several literals may be kept from before.
        if let Expr::StringLiteral(string) = expr
            && string.value.is_implicit_concatenated()
        {
            let parts = string.value.iter().cloned().collect();
            string.value = ast::StringLiteralValue::concatenated(parts);
        }
    }

    fn visit_string_literal(&self, literal: &mut ast::StringLiteral) {
        if literal.value.contains('\r')
            && let Some(text) = self.other_text(literal.range)
            && let Some(Expr::StringLiteral(read)) = parse_expression(&text)
        {
            literal.value = read.value.to_str().into();
        }
    }

    fn visit_bytes_literal(&self, literal: &mut ast::BytesLiteral) {
        if literal.value.contains(&b'\r')
            && let Some(text) = self.other_text(literal.range)
            && let Some(Expr::BytesLiteral(read)) = parse_expression(&text)
        {
            literal.value = read.value.bytes().collect();
        }
    }

    fn visit_f_string(&self, string: &mut ast::FString) {
        self.visit_elements(&mut string.elements, string.flags.into());
    }

    fn visit_t_string(&self, string: &mut ast::TString) {
        self.visit_elements(&mut string.elements, string.flags.into());
    }
}

#[cfg(test)]
mod tests {
    use crate::{SemanticModel, analyze_module, semantic_fingerprint};
    use heki_ast::{ParsedModule, parse_module};
    use heki_env::{PythonVersion, RuntimeProfile};

    fn analyzed(source: &str) -> (ParsedModule, SemanticModel) {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);
        (module, model)
    }

    fn fingerprint(source: &str) -> blake3::Hash {
        let (module, model) = analyzed(source);
        semantic_fingerprint(&module, source, &model)
    }

    /// Sources with a line end wherever Python takes one, inside and outside of strings.
    const SOURCES: [&str; 25] = [
        "if x:\n    # one\n    y = (1,\n\n  2)\n\x0c\nz = 1 + \\\n  2\n",
        "'''doc\n'''\ndef f():\n    '''doc\n    '''\n    return '''a\nb'''\n",
        "x = '''a\nb''', r'''a\nb''', u'''a\nb''', b'''a\nb''', rb'''a\nb'''\n",
        // A line end behind a backslash is no part of the string, and one in a raw string is.
        "x = 'a\\\nb', '''a\\\nb\n''', r'''a\\\nb''', '''a\\\\\nb''', b'''a\\\nb\n'''\n",
        // Escapes for `\r` beside line ends.
        "x = '''\\r\n\\n\\x0d\n\\15\\015\n\\157\\u000d\n\\U0000000d\n\\N{CARRIAGE RETURN}\n\\z\n'''\n",
        "x = b'''\\r\n\\x0d\n\\15\n\\u000d\n'''\n",
        "x = r'''\\r\n'''\n",
        "x = '\\r', b'\\r', f'\\r{y}', t'{y:\\r}\\r'\n",
        "x = \"\"\"'\\r\n\"'\"\"\", '''\\'''\\r\n\"'''\n",
        "x = '''a\n''' 'b' \"c\\r\" '''\n'''\n",
        "x = '''a\n''' f'''b\n\\r{y}''' '''c\n\\r'''\n",
        "if __name__ == '''a\n''' 'b\\r': x\n",
        // Fields, their format specifications, and the text of a field with `=`.
        "x = f'''a\n{y}\n\\r'{{\n}}{z:\\r\n>{w}\n}''\n{\nv\n =}\n'''\n",
        "x = rf'''a\n\\r{y:\\r\n}\\\n'''\n",
        "x = f'''\\r\n\\{y}\\N{CARRIAGE RETURN}\n\"{z}\"'''\n",
        "x = f'''{'''a\n\\r'''}{f'''{y}\n\\r'''}'''\n",
        "x = f\"\"\"'\n\\r{y}\"\"\", f'''\\'\n\\r{y}'''\n",
        "x = f'{y:a\\\nb}\\r' f'''c\n'''\n",
        // PEP 750: a template keeps the text of its fields.
        "x = t'''a\n\\r{\ny  # b\n}{z!r:\n\\r}'''\n",
        "x = rt'''a\n\\r{f(\n'''b\n''')}'''\n",
        // Texts the hash takes from the source.
        "x = u'''a\n\\r''', '''\\ud800\n\\r''', f'''\\ud800\n\\r{y}'''\n",
        "match x:\n    case '''a\n\\r''': y\n    case {'''b\n''': 1}: z\n",
        "@d('''a\n''')\ndef f[T: '''b\n'''](x: '''c\n''' = '''d\n''') -> '''e\n''': ...\n",
        "class C('''a\n''', x='''b\n'''):\n    y: '''c\n''' = [z for z in '''d\n''']\n",
        "lambda x='''a\n''': {**x, '''b\n''': (yield '''c\n''')}\n",
    ];

    #[test]
    fn line_ends_do_not_change_a_fingerprint() {
        for source in SOURCES {
            let read = fingerprint(source);
            let mixed: String = (source
                .split_inclusive('\n')
                .zip(["\r\n", "\r", "\n"].iter().cycle()))
            .map(|(line, end)| line.replace('\n', end))
            .collect();
            for file in [
                source.replace('\n', "\r\n"),
                source.replace('\n', "\r"),
                mixed,
            ] {
                assert_eq!(fingerprint(&file), read, "{file:?}");
            }
        }
    }

    /// `\r` written as an escape is a `\r` when the module runs, whatever the line ends are.
    #[test]
    fn an_escape_is_no_line_end() {
        for (a, b) in [
            ("'''\\r\r\n'''", "'''\\n\r\n'''"),
            ("'''\\r\r\n'''", "'''\n\r\n'''"),
            ("b'''\\x0d\r\n'''", "b'''\\n\r\n'''"),
            ("f'''\\r\r\n{x}'''", "f'''\\n\r\n{x}'''"),
            ("f'''{x:\\r\r\n}'''", "f'''{x:\\n\r\n}'''"),
            ("rt'''\\r\r\n{x}'''", "t'''\\r\r\n{x}'''"),
        ] {
            let of = |string: &str| fingerprint(&format!("x = {string}\r\n"));
            assert_ne!(of(a), of(b), "{a:?} {b:?}");
        }
    }

    /// The hash is one of the tree it is given: the source is not parsed again.
    #[test]
    fn a_source_with_carriage_returns_is_parsed_once() {
        let (module, model) = analyzed("x = 1\n");
        assert_eq!(
            semantic_fingerprint(&module, "y = 2\r\n", &model),
            fingerprint("x = 1\n")
        );
    }
}
