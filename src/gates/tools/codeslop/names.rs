//! Short names with a long life: a binding of one or two characters still read more than a few
//! lines below where it was bound, so its reader has to keep it in mind that far.

use proc_macro2::{Literal, Span, TokenStream, TokenTree};
use syn::punctuated::Punctuated;
use syn::visit::Visit;

use crate::gates::metrics::lean::{Resume, placeholders};

/// The most lines below its binding where a short name may still be read.
pub(crate) const REACH: u32 = 5;

/// The longest name, in characters, that is short.
const SHORT: usize = 2;

/// Short names every Rust reader knows, wherever they are bound.
const KNOWN: [&str; 6] = ["tx", "rx", "cx", "io", "id", "ok"];

/// Short names a reader knows only as the binding of a `for` loop.
const COUNTERS: [&str; 3] = ["i", "j", "k"];

/// Where a pattern binds its names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    /// The pattern of a `for` loop, where `COUNTERS` are known names.
    ForLoop,
    /// Any other pattern.
    Elsewhere,
}

/// The line of each short binding last read more than `REACH` lines below it, within its scope.
/// A `let`, closure, `match` arm, `if let`, `while let` and `for` each bind.
#[must_use]
pub(crate) fn lines(file: &syn::File) -> Vec<u32> {
    let mut names = Names::default();
    names.visit_file(file);
    names
        .bindings
        .iter()
        .filter(|binding| binding.counts && binding.last.saturating_sub(binding.line) > REACH)
        .map(|binding| binding.line)
        .collect()
}

#[derive(Default)]
struct Names {
    /// The bindings of each open scope, innermost last; a later one shadows an earlier one.
    scopes: Vec<Vec<usize>>,
    bindings: Vec<Binding>,
    /// How many macro calls deep the walk is; there a string's `{name}` reads `name`.
    in_macro: usize,
}

struct Binding {
    name: String,
    line: u32,
    /// The last line that reads it, or its own line while nothing does.
    last: u32,
    /// False for a name every reader knows.
    counts: bool,
}

impl Names {
    fn scoped(&mut self, within: impl FnOnce(&mut Self)) {
        self.scopes.push(Vec::new());
        within(self);
        self.scopes.pop();
    }

    /// Brings each short name `pat` binds into the innermost scope. The cases of an or-pattern
    /// bind the same names, so a name binds once.
    fn bind(&mut self, pat: &syn::Pat, site: Site) {
        let mut idents = Vec::new();
        bound(pat, &mut idents);
        let first = self.bindings.len();
        for ident in idents {
            let name = unraw(ident);
            let seen = (self.bindings.iter().skip(first)).any(|bound| bound.name == name);
            if !short(&name) || seen {
                continue;
            }
            let known = KNOWN.contains(&name.as_str())
                || (site == Site::ForLoop && COUNTERS.contains(&name.as_str()));
            let line = line_of(ident.span());
            let index = self.bindings.len();
            self.bindings.push(Binding {
                name,
                line,
                last: line,
                counts: !known,
            });
            // A block, a closure, an arm or a loop always opens the scope a pattern binds in.
            let mut outside = Vec::new();
            self.scopes.last_mut().unwrap_or(&mut outside).push(index);
        }
    }

    /// Marks the binding `name` resolves to here as read on `line`.
    fn read(&mut self, name: &str, line: u32) {
        let bindings = &self.bindings;
        let found = self
            .scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .copied()
            .find(|at| {
                bindings
                    .get(*at)
                    .is_some_and(|binding| binding.name == name)
            });
        if let Some(binding) = found.and_then(|at| self.bindings.get_mut(at)) {
            binding.last = binding.last.max(line);
        }
    }

    /// Visits `body` in a scope of its own, where each of `pats` binds first, and then the guard of
    /// a guarded one.
    fn bound_in<'p>(&mut self, pats: impl IntoIterator<Item = &'p syn::Pat>, body: &syn::Expr) {
        self.scoped(|names| {
            for pat in pats {
                names.bind(pat, Site::Elsewhere);
                if let syn::Pat::Guard(guarded) = pat {
                    names.conditions(&guarded.guard);
                }
            }
            names.visit_expr(body);
        });
    }

    /// Visits `body` in a scope of its own, where `enter` binds first.
    fn scoped_block(&mut self, enter: impl FnOnce(&mut Self), body: &syn::Block) {
        self.scoped(|names| {
            enter(names);
            names.visit_block(body);
        });
    }

    /// The condition of an `if` or a `while`: each `let` in it binds for the rest of the chain and
    /// for the body.
    fn conditions(&mut self, cond: &syn::Expr) {
        if let syn::Expr::Let(binding) = cond {
            self.visit_expr(&binding.expr);
            self.bind(&binding.pat, Site::Elsewhere);
        } else if let syn::Expr::Binary(chain) = cond
            && matches!(chain.op, syn::BinOp::And(_))
        {
            self.conditions(&chain.left);
            self.conditions(&chain.right);
        } else {
            self.visit_expr(cond);
        }
    }

    /// A macro's arguments, walked as expressions where they parse as a list of them, and read
    /// name by name where they do not.
    fn arguments(&mut self, tokens: &TokenStream) {
        let list = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        self.in_macro = self.in_macro.saturating_add(1);
        match syn::parse::Parser::parse2(list, tokens.clone()) {
            Ok(exprs) => exprs.iter().for_each(|expr| self.visit_expr(expr)),
            Err(_) => self.idents(tokens),
        }
        self.in_macro = self.in_macro.saturating_sub(1);
    }

    fn idents(&mut self, tokens: &TokenStream) {
        for tree in tokens.clone() {
            match tree {
                TokenTree::Group(group) => self.idents(&group.stream()),
                TokenTree::Ident(ident) => self.read(&unraw(&ident), line_of(ident.span())),
                TokenTree::Literal(literal) => self.formatted(&literal),
                TokenTree::Punct(_) => {}
            }
        }
    }

    /// Each `{name}` a format string reads, on its own line.
    fn formatted(&mut self, token: &Literal) {
        let text = token.to_string();
        if !text.ends_with('"') {
            return;
        }
        let start = line_of(token.span());
        for (at, line) in (0_u32..).zip(text.split('\n')) {
            for name in inline(line) {
                self.read(name, start.saturating_add(at));
            }
        }
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_item(&mut self, node: &'ast syn::Item) {
        // An item reads no local of the code around it.
        let outer = std::mem::take(&mut self.scopes);
        syn::visit::visit_item(self, node);
        self.scopes = outer;
    }

    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.scoped(|names| syn::visit::visit_block(names, node));
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        if let Some(init) = &node.init {
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
        self.bind(&node.pat, Site::Elsewhere);
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.bound_in(&node.inputs, &node.body);
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.visit_expr(&node.expr);
        self.scoped_block(|names| names.bind(&node.pat, Site::ForLoop), &node.body);
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.scoped_block(|names| names.conditions(&node.cond), &node.then_branch);
        if let Some((_, otherwise)) = &node.else_branch {
            self.visit_expr(otherwise);
        }
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.scoped_block(|names| names.conditions(&node.cond), &node.body);
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.bound_in([&node.pat], &node.body);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if let Some(ident) = node.path.get_ident().filter(|_| node.qself.is_none()) {
            self.read(&unraw(ident), line_of(ident.span()));
        }
        syn::visit::visit_expr_path(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.arguments(&node.tokens);
    }

    fn visit_lit_str(&mut self, node: &'ast syn::LitStr) {
        if self.in_macro > 0 {
            self.formatted(&node.token());
        }
    }
}

/// Every name `pat` binds, in the order written.
fn bound<'p>(pat: &'p syn::Pat, out: &mut Vec<&'p syn::Ident>) {
    match pat {
        syn::Pat::Ident(named) => {
            out.push(&named.ident);
            if let Some((_, inner)) = &named.subpat {
                bound(inner, out);
            }
        }
        syn::Pat::Guard(guarded) => bound(&guarded.pat, out),
        syn::Pat::Paren(inner) => bound(&inner.pat, out),
        syn::Pat::Reference(inner) => bound(&inner.pat, out),
        syn::Pat::Type(typed) => bound(&typed.pat, out),
        syn::Pat::Or(either) => either.cases.iter().for_each(|case| bound(case, out)),
        syn::Pat::Slice(slice) => slice.elems.iter().for_each(|elem| bound(elem, out)),
        syn::Pat::Tuple(tuple) => tuple.elems.iter().for_each(|elem| bound(elem, out)),
        syn::Pat::TupleStruct(tuple) => tuple.elems.iter().for_each(|elem| bound(elem, out)),
        syn::Pat::Struct(fields) => fields
            .fields
            .iter()
            .for_each(|field| bound(&field.pat, out)),
        // A constant, literal, macro, path, range, rest or wildcard binds nothing, and a shape a
        // later syn adds binds nothing chock can see.
        syn::Pat::Const(_)
        | syn::Pat::Lit(_)
        | syn::Pat::Macro(_)
        | syn::Pat::Path(_)
        | syn::Pat::Range(_)
        | syn::Pat::Rest(_)
        | syn::Pat::Verbatim(_)
        | syn::Pat::Wild(_)
        | _ => {}
    }
}

/// One or two characters, not `_`-led and not capitalised, which is a constant or a variant.
fn short(name: &str) -> bool {
    let lower = name.chars().next().is_some_and(char::is_lowercase);
    lower && name.chars().count() <= SHORT
}

fn unraw(ident: &syn::Ident) -> String {
    let name = ident.to_string();
    name.strip_prefix("r#").map(str::to_string).unwrap_or(name)
}

fn line_of(span: Span) -> u32 {
    u32::try_from(span.start().line).unwrap_or(u32::MAX)
}

/// The names a line of a format string reads inline, as `{name}` or `{name:?}`. `{{` is a brace.
fn inline(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for placeholder in placeholders(line, Resume::Inside) {
        let after = placeholder.strip_prefix('{').unwrap_or_default();
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let name = after.get(..end).unwrap_or_default();
        let closed = after
            .get(end..)
            .is_some_and(|tail| tail.starts_with(['}', ':']));
        if closed && !name.is_empty() {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(source: &str) -> Vec<u32> {
        lines(&syn::parse_file(source).unwrap())
    }

    /// Contract: `let v` last read 6 lines below counts, at its own line; 5 lines below does not.
    /// Mutant: `> REACH` as `>= REACH` counts the 5 too.
    #[test]
    fn a_short_name_read_six_lines_below_its_let_counts_and_five_lines_below_does_not() {
        let source = "fn far() {\n    let v = 1;\n    a();\n    a();\n    a();\n    a();\n    a();\n    b(v);\n}\n\
                      fn near() {\n    let v = 1;\n    a();\n    a();\n    a();\n    a();\n    b(v);\n}\n";
        assert_eq!(found(source), vec![2]);
    }

    /// A closure, a match arm, an `if let`, a `while let`, each `let` of a chain, a guard, a `let ...
    /// else`, a `let` with no value and a typed closure input each bind.
    #[test]
    fn each_pattern_of_a_closure_an_arm_a_condition_or_a_let_binds() {
        let gap = "        a();\n".repeat(5);
        let arms = format!(
            "fn f() {{\n    let _ = |x| {{\n{gap}        b(x)\n    }};\n\
             match g() {{\n        Some(m) => {{\n{gap}        b(m)\n        }}\n        None => {{}}\n    }}\n\
             if let Some(n) = g() {{\n{gap}        b(n);\n    }}\n\
             while let Some(w) = g() {{\n{gap}        b(w);\n    }}\n}}\n"
        );
        // An `else` reads outside the `if`. Mutant: a chain read as one expression binds neither
        // `p` nor `q`.
        let chain = [
            "fn f() {\n    let Some(e) = g() else {\n        return;\n    };\n",
            "    if let Some(p) = g() && let Some(q) = h(p) && ready() {\n",
            &gap,
            "        b(q);\n    } else {\n        b(e);\n    }\n",
            "    match g() {\n        Some(m) if m > 0 => {\n",
            &gap,
            "            b(m)\n        }\n        _ => {}\n    }\n}\n",
        ]
        .concat();
        // Mutant: a typed pattern that binds nothing loses `x`.
        let typed = [
            "fn f() {\n    let v;\n    let _ = |x: u8| {\n",
            &gap,
            "        b(x)\n    };\n    b(v);\n}\n",
        ];
        let cases: [(String, &[u32]); 3] = [
            (arms, &[2, 11, 21, 29]),
            (chain, &[2, 5, 16]),
            (typed.concat(), &[2, 3]),
        ];
        for (source, want) in cases {
            assert_eq!(found(&source), want, "{source}");
        }
    }

    /// Tokens that are no list of expressions are read one by one, into groups and strings, and
    /// `{{t}}` reads no `t`. Mutant: a reader that skips groups loses `w`.
    #[test]
    fn a_macro_that_holds_no_expressions_is_read_token_by_token() {
        let source = "fn f() {\n    let v = 1;\n    let w = 2;\n    let u = 3;\n    let t = 4;\n    \
                      a();\n    a();\n    a();\n    a();\n    a();\n    made!(v => (w) 1 \"{u}\");\n    \
                      println!(\"{{t}} {}\", 1);\n}\n";
        assert_eq!(found(source), vec![2, 3, 4]);
    }

    #[test]
    fn each_shape_of_pattern_binds_each_name_written_in_it() {
        let written = "a @ Some(b) | (c, (k), &d, [e, ..], S { g, h: i }, T(j), 1, _)";
        let pat = syn::parse::Parser::parse_str(syn::Pat::parse_multi, written).unwrap();
        let mut names = Vec::new();
        bound(&pat, &mut names);
        let names: Vec<String> = names.iter().map(ToString::to_string).collect();
        assert_eq!(names, ["a", "b", "c", "k", "d", "e", "g", "i", "j"]);
    }

    /// A guard or a type around a pattern binds the names inside it. Mutant: deleting either arm
    /// of `bound` binds nothing there.
    #[test]
    fn a_guarded_case_and_a_typed_input_bind_the_names_inside() {
        let names = |pat: &syn::Pat| {
            let mut out = Vec::new();
            bound(pat, &mut out);
            out.iter().map(ToString::to_string).collect::<Vec<String>>()
        };
        let arm: syn::Arm = syn::parse_str("Some(l) if l > 0 => {}").unwrap();
        assert_eq!(names(&arm.pat), ["l"]);
        let input: syn::FnArg = syn::parse_str("t: u8").unwrap();
        let syn::FnArg::Typed(typed) = input else {
            panic!("`t: u8` is typed")
        };
        assert_eq!(names(&syn::Pat::Type(typed)), ["t"]);
    }

    /// Known names, a `for` counter, `_`, three letters, a capital, a closed block, a bare string
    /// and a nested item never count; a counter bound by `let`, a shadow and a macro's read do.
    #[test]
    fn each_short_name_counts_only_where_it_is_read_far_below_its_binding() {
        let known = "fn f() {\n    let (tx, rx, cx, io, id, ok, _v) = g();\n    for i in 0..3 {\n        a();\n        a();\n        a();\n        a();\n        a();\n        b(i);\n    }\n    a();\n    a();\n    b((tx, rx, cx, io, id, ok, _v));\n}\n";
        let counter = "fn f() {\n    let i = 1;\n    a();\n    a();\n    a();\n    a();\n    a();\n    b(i);\n}\n";
        let long = "fn f() {\n    let abc = 1;\n    let N = 2;\n    a();\n    a();\n    a();\n    a();\n    a();\n    std::mem::drop((abc, N));\n}\n";
        let block = "fn f() {\n    {\n        let v = 1;\n        b(v);\n    }\n    a();\n    a();\n    a();\n    a();\n    b(v);\n}\n";
        let shadowed = "fn f() {\n    let v = 1;\n    let v = v + 1;\n    a();\n    a();\n    a();\n    a();\n    a();\n    a();\n    b(v);\n}\n";
        let in_macro = "fn f() {\n    let v = 1;\n    let w = 2;\n    a();\n    a();\n    a();\n    a();\n    a();\n    println!(\"{v}\");\n    made!(w => w);\n}\n";
        let bare = "fn f() {\n    let v = 1;\n    a();\n    a();\n    a();\n    a();\n    a();\n    let _ = \"{v}\";\n}\n";
        let item = "fn f() {\n    let v = 1;\n    b(v);\n    fn g() {\n        a();\n        a();\n        a();\n        a();\n        b(v);\n    }\n}\n";
        let cases: [(&str, &[u32]); 8] = [
            (known, &[]),
            (counter, &[2]),
            (long, &[]),
            (block, &[]),
            (shadowed, &[3]),
            (in_macro, &[2, 3]),
            (bare, &[]),
            (item, &[]),
        ];
        for (source, want) in cases {
            assert_eq!(found(source), want, "{source}");
        }
    }
}
