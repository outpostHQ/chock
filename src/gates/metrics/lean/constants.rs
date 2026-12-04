//! Constants that repeat: one name declared again, with the same value or another, and a text
//! written out where a constant holds it. Two places may still mean two things: all are candidates.

use std::collections::BTreeMap;

use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Item, Lit, StaticMutability, UnOp};

use crate::gates::metrics::{duplication::gated_to_a_harness, prodlines};
use crate::run::report::{Finding, Place};

/// Fewest characters of a text that is worth a name of its own: a shorter one repeats by chance.
const TEXT: usize = 8;

/// A literal's value, so `1_000` and `1000` are one number, and a number is never a text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Text(String),
    Number(String),
}

impl Value {
    /// The value of a literal, its sign included; `None` for any other expression, and for a
    /// `bool`, a `char` or bytes, whose few values repeat by chance.
    fn of(expr: &Expr) -> Option<Self> {
        if let Expr::Unary(unary) = expr
            && matches!(unary.op, UnOp::Neg(_))
        {
            return match Self::of(&unary.expr) {
                Some(Self::Number(digits)) => Some(Self::Number(format!("-{digits}"))),
                _ => None,
            };
        }
        let Expr::Lit(lit) = expr else {
            return None;
        };
        match &lit.lit {
            Lit::Str(text) => Some(Self::Text(text.value())),
            Lit::Int(int) => Some(Self::Number(int.base10_digits().to_string())),
            Lit::Float(float) => Some(Self::Number(float.base10_digits().to_string())),
            Lit::Bool(_)
            | Lit::Char(_)
            | Lit::Byte(_)
            | Lit::ByteStr(_)
            | Lit::CStr(_)
            | Lit::Verbatim(_)
            | _ => None,
        }
    }

    fn shown(&self) -> String {
        match self {
            Self::Text(text) => format!("{text:?}"),
            Self::Number(digits) => digits.clone(),
        }
    }
}

/// A constant of a file or a module whose value is one literal. A constant in a function or an
/// `impl` is left out: its one function, or a trait, gives it the name.
#[derive(Debug)]
struct Declared {
    name: String,
    value: Value,
    file: String,
    line: u32,
}

impl Declared {
    fn place(&self, role: &str) -> Place {
        Place::at(role, &self.file, self.line).item(&self.name)
    }
}

/// A text written out in code, where a constant could be named.
#[derive(Debug)]
struct Written {
    text: String,
    file: String,
    line: u32,
}

/// The constants of every production file read, and the texts written out in them.
#[derive(Debug, Default)]
pub(super) struct Constants {
    declared: Vec<Declared>,
    written: Vec<Written>,
}

impl Constants {
    /// Adds one production file; one that does not parse adds nothing.
    pub(super) fn add(&mut self, shown: &str, src: &str) {
        if let Ok(file) = prodlines::parse_rust(src)
            && !gated_to_a_harness(&file.attrs)
        {
            Reader { shown, into: self }.visit_file(&file);
        }
    }

    /// One candidate for each name declared more than once, and for each text written out in code
    /// that a constant of the same tree holds.
    pub(super) fn candidates(&self) -> Vec<Finding> {
        let mut named: BTreeMap<&str, Vec<&Declared>> = BTreeMap::new();
        for it in self.declared.iter().filter(|it| says_what_it_is(&it.name)) {
            named.entry(&it.name).or_default().push(it);
        }
        let mut found: Vec<Finding> = named.values().filter_map(|all| again(all)).collect();
        found.extend(self.written_out());
        Finding::sort_by_place(&mut found);
        found
    }

    /// Each constant's text that code writes out again.
    fn written_out(&self) -> Vec<Finding> {
        let mut held: BTreeMap<&str, &Declared> = BTreeMap::new();
        for it in &self.declared {
            if let Value::Text(text) = &it.value
                && worth_a_name(text)
            {
                held.entry(text).or_insert(it);
            }
        }
        let shadow = |(text, constant): (&str, &Declared)| {
            let mut at = self.written.iter().filter(|written| written.text == text);
            let first = at.next()?;
            let said = format!("the constant `{}` holds this text", constant.name);
            let mut finding = Finding::at(&first.file, &said).line(first.line).candidate();
            let others = at.map(|more| Place::at("also written", &more.file, more.line));
            finding.places = std::iter::once(constant.place("constant"))
                .chain(others)
                .collect();
            finding.fix = Some(format!("name `{}` in place of the text", constant.name));
            Some(finding)
        };
        held.into_iter().filter_map(shadow).collect()
    }
}

/// Whether a constant's name is more than one word. `MAX` or `NAME` is what any module may call
/// its own; `MAX_CAPTURE_BYTES` in two modules is most often one thing.
fn says_what_it_is(name: &str) -> bool {
    name.trim_matches('_').contains('_')
}

/// Whether a text is long enough to repeat on purpose, and more than one word: a word is what any
/// table or match may hold.
fn worth_a_name(text: &str) -> bool {
    text.chars().count() >= TEXT && text.contains(|c: char| !c.is_alphanumeric() && c != '_')
}

/// What the declarations of one name repeat: the value, or a different one.
fn again(all: &[&Declared]) -> Option<Finding> {
    let (first, others) = all.split_first()?;
    let other = others.first()?;
    let drifted = others.iter().any(|it| it.value != first.value);
    let (said, fix) = if drifted {
        (
            "this constant has another value elsewhere",
            format!(
                "if they are one thing, keep one declaration; here it is {}",
                first.value.shown()
            ),
        )
    } else {
        (
            "this constant is declared again with the same value",
            format!("keep one declaration, and name it in `{}`", other.file),
        )
    };
    let mut finding = Finding::at(&first.file, said)
        .line(first.line)
        .item(&first.name)
        .candidate();
    let place = |it: &&Declared| it.place(&format!("declared as {}", it.value.shown()));
    finding.places = others.iter().map(place).collect();
    finding.fix = Some(fix);
    Some(finding)
}

fn line_of(span: proc_macro2::Span) -> u32 {
    u32::try_from(span.start().line).unwrap_or(u32::MAX)
}

/// Reads one file's production items into `Constants`.
struct Reader<'a> {
    shown: &'a str,
    into: &'a mut Constants,
}

impl Reader<'_> {
    /// A file's or a module's own items; a constant deeper than these is not declared.
    fn items(&mut self, items: &[Item]) {
        for item in items {
            if let Item::Const(it) = item {
                self.declare(&it.ident, &it.expr, &it.attrs);
            } else if let Item::Static(it) = item
                && matches!(it.mutability, StaticMutability::None)
            {
                self.declare(&it.ident, &it.expr, &it.attrs);
            }
        }
    }

    fn declare(&mut self, name: &syn::Ident, expr: &Expr, attrs: &[Attribute]) {
        // A `cfg` gives one name one value on each platform, on purpose.
        let conditional = attrs.iter().any(|attr| attr.path().is_ident("cfg"));
        if let Some(value) = Value::of(expr).filter(|_| !conditional) {
            self.into.declared.push(Declared {
                name: name.to_string(),
                value,
                file: self.shown.to_string(),
                line: line_of(name.span()),
            });
        }
    }
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_file(&mut self, node: &'ast syn::File) {
        self.items(&node.items);
        visit::visit_file(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if gated_to_a_harness(&node.attrs) {
            return;
        }
        if let Some((_, items)) = &node.content {
            self.items(items);
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if !gated_to_a_harness(&node.attrs) {
            visit::visit_item_fn(self, node);
        }
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if !gated_to_a_harness(&node.attrs) {
            visit::visit_item_impl(self, node);
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if !gated_to_a_harness(&node.attrs) {
            visit::visit_impl_item_fn(self, node);
        }
    }

    // A declaration is the one place that should write its value.
    fn visit_item_const(&mut self, _node: &'ast syn::ItemConst) {}
    fn visit_item_static(&mut self, _node: &'ast syn::ItemStatic) {}
    fn visit_impl_item_const(&mut self, _node: &'ast syn::ImplItemConst) {}
    fn visit_trait_item_const(&mut self, _node: &'ast syn::TraitItemConst) {}

    /// An attribute's text is not code.
    fn visit_attribute(&mut self, _node: &'ast Attribute) {}

    fn visit_expr_lit(&mut self, node: &'ast syn::ExprLit) {
        if let Lit::Str(text) = &node.lit {
            self.into.written.push(Written {
                text: text.value(),
                file: self.shown.to_string(),
                line: line_of(text.span()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::report::Grade;

    /// Each candidate as `file:line item: message`, its places and its fix.
    fn told(files: &[(&str, &str)]) -> Vec<String> {
        let mut constants = Constants::default();
        for (shown, src) in files {
            constants.add(shown, src);
        }
        let shown = |finding: Finding| {
            assert_eq!(finding.grade, Grade::Candidate);
            let places: Vec<String> = finding.places.iter().map(Place::render).collect();
            let line = finding.line.unwrap_or_default();
            let item = finding.item.unwrap_or_default();
            let fix = finding.fix.unwrap_or_default();
            format!(
                "{}:{line} {item}: {}; {}; {fix}",
                finding.file,
                finding.message,
                places.join(", ")
            )
        };
        constants.candidates().into_iter().map(shown).collect()
    }

    /// What is told of these files, named `src/a.rs`, `src/b.rs` and `src/c.rs`.
    fn of(sources: &[&str]) -> String {
        let names = ["src/a.rs", "src/b.rs", "src/c.rs"];
        let files: Vec<(&str, &str)> = names.into_iter().zip(sources.iter().copied()).collect();
        told(&files).join("\n")
    }

    #[test]
    fn a_constant_declared_again_is_told_once_with_where_the_others_are() {
        let second = "\npub static DAY_MS: u64 = 86400000;\n";
        let third = "mod inner {\n    const DAY_MS: u64 = 0x526_5C00;\n}\n";
        let said = "src/a.rs:1 DAY_MS: this constant is declared again with the same value; \
                    declared as 86400000: src/b.rs:2 DAY_MS, declared as 86400000: src/c.rs:2 \
                    DAY_MS; keep one declaration, and name it in `src/b.rs`";
        assert_eq!(
            of(&["const DAY_MS: u64 = 86_400_000;\n", second, third]),
            said
        );
    }

    #[test]
    fn a_constant_with_another_value_elsewhere_names_both_values() {
        let (here, there) = (
            "const LINE_BYTES: i32 = -1;\n",
            "const LINE_BYTES: &str = \"1\";\n",
        );
        let said = "src/a.rs:1 LINE_BYTES: this constant has another value elsewhere; declared as \
                    \"1\": src/b.rs:1 LINE_BYTES; if they are one thing, keep one declaration; \
                    here it is -1";
        assert_eq!(of(&[here, there]), said);
    }

    #[test]
    fn a_number_is_its_value_and_sign_and_never_a_text() {
        let pairs = [
            ("1.50", "1.5", true),
            ("1_000u64", "1000", true),
            ("-1", "1", false),
            ("\"1\"", "1", false),
            ("-1", "-1", true),
            ("\"a\"", "\"a\"", true),
        ];
        for (one, two, same) in pairs {
            let value = |text: &str| Value::of(&syn::parse_str(text).unwrap()).unwrap();
            let equal = match (value(one), value(two)) {
                (Value::Number(one), Value::Number(two)) if one.contains('.') => {
                    one.trim_end_matches('0') == two
                }
                (one, two) => one == two,
            };
            assert_eq!(equal, same, "{one} {two}");
        }
        for text in [
            "true", "'a'", "b\"a\"", "f(1)", "-\"a\"", "!1", "-true", "A",
        ] {
            assert_eq!(Value::of(&syn::parse_str(text).unwrap()), None, "{text}");
        }
    }

    /// A name of one word is what any module may call its own, and the other cases give one name a
    /// value for each trait, platform or test, or declare no constant.
    #[test]
    fn a_name_that_may_mean_two_things_is_not_compared() {
        for other in [
            "const MAX: u8 = 2;\nconst _MAX_: u8 = 2;\n",
            "#[cfg(test)]\nmod tests {\n    const LINE_BYTES: usize = 2;\n}\n",
            "impl A {\n    const LINE_BYTES: u8 = 2;\n}\ntrait B {\n    const LINE_BYTES: u8 = 2;\n}\n",
            "#[cfg(windows)]\nconst LINE_BYTES: u8 = 2;\nfn a() {\n    const LINE_BYTES: u8 = 2;\n}\n",
            "static mut LINE_BYTES: usize = 2;\nconst LINE_BYTES: usize = 1 + 1;\n",
            "#![cfg(test)]\nconst LINE_BYTES: usize = 2;\n",
            "const LINE_BYTES usize = 2;\n",
        ] {
            let one = "const LINE_BYTES: usize = 1;\nconst MAX: u8 = 1;\n";
            assert_eq!(of(&[one, other]), "", "{other}");
        }
    }

    const HELD: &str = "const MANIFEST: &str = \"Cargo.toml\";\n";

    #[test]
    fn a_text_written_out_where_a_constant_holds_it_is_told_once_with_every_place() {
        let written = "fn a(x: &str) -> bool {\n    x == \"Cargo.toml\"\n}\n\
                       impl A {\n    fn b(x: &str) -> u8 {\n        match x {\n            \
                       \"Cargo.toml\" => 1,\n            _ => 2,\n        }\n    }\n}\n\
                       mod c {\n    fn d() -> &'static str {\n        \"Cargo.toml\"\n    }\n}\n";
        let said = "src/b.rs:2 : the constant `MANIFEST` holds this text; constant: src/a.rs:1 \
                    MANIFEST, also written: src/b.rs:7, also written: src/b.rs:14; name `MANIFEST` \
                    in place of the text";
        assert_eq!(of(&[HELD, written]), said);
    }

    #[test]
    fn a_text_that_is_no_second_copy_of_a_constant_is_not_told() {
        for other in [
            "#[path = \"Cargo.toml\"]\nmod a;\n",
            "fn a() {\n    println!(\"Cargo.toml\");\n}\n",
            "#[test]\nfn a() {\n    b(\"Cargo.toml\");\n}\n",
            "#[cfg(test)]\nmod a {\n    fn b() {\n        c(\"Cargo.toml\");\n    }\n}\n",
            "#[cfg(test)]\nimpl A {\n    fn b() {\n        c(\"Cargo.toml\");\n    }\n}\n",
            "impl A {\n    #[cfg(test)]\n    fn b() {\n        c(\"Cargo.toml\");\n    }\n}\n",
            "impl A {\n    const B: &str = \"Cargo.toml\";\n}\nstatic A: &str = \"Cargo.toml\";\n",
            "trait A {\n    const B: &str = \"Cargo.toml\";\n}\n",
            "fn a() {\n    b(\"cargo.toml\");\n}\n",
        ] {
            assert_eq!(of(&[HELD, other]), "", "{other}");
        }
    }

    #[test]
    fn a_text_worth_a_name_is_long_enough_and_more_than_one_word() {
        let worth = ["Cargo.toml", "is repea", "a-b-c-d-"];
        assert!(worth.into_iter().all(worth_a_name));
        let short = ["is repe", "", "a.rs", "identifier", "snake_case_word"];
        assert!(!short.into_iter().any(worth_a_name));
    }

    #[test]
    fn a_name_says_what_it_is_when_it_is_two_words() {
        assert!(says_what_it_is("LINE_BYTES"));
        assert!(
            !["MAX", "_MAX", "MAX_", "_"]
                .into_iter()
                .any(says_what_it_is)
        );
    }
}
