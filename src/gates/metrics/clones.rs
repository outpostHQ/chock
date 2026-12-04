//! `.clone()` abuse: one chained on another, or made on every pass through a loop. A clone whose
//! source goes unused after it, clippy's own `redundant_clone` already catches more precisely.

use super::prodlines::shipped_hits;
use crate::gates::rules::{deeper, is_test, line_of, visit_each, walk_production};
use crate::run::Gate;
use crate::run::Group;
use crate::run::Kind;
use crate::run::baseline::Keys;
use syn::visit::Visit;
use syn::{Expr, ExprForLoop, ExprMethodCall};

/// The `clone-abuse` gate: a `.clone()` chained on another, or inside a loop.
pub const GATE: Gate = Gate::new(
    "clone-abuse",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure: |ctx| shipped_hits(ctx, &hits, "clone"),
        keys: Keys::Items,
        unit: "clone(s)",
    },
    "a `.clone()` chained on another clone, or made on every pass through a loop",
);

/// Every abusive `.clone()` in a file's production code, by pattern and line.
fn hits(src: &str) -> Result<Vec<(&'static str, u32)>, String> {
    walk_production(src, |_| Clones::default()).map(|found| found.hits)
}

#[derive(Default)]
struct Clones {
    /// How many loops this point in the walk sits inside; a closure or a nested function defined
    /// in a loop does not leave it, since calling the clone still costs one pass.
    depth: u32,
    hits: Vec<(&'static str, u32)>,
}

impl<'ast> Visit<'ast> for Clones {
    visit_each!(|me, node, walk| if !is_test(&node.attrs) {
        walk(me, node);
    });

    /// What a `for` iterates is worked out once, before the first pass; its pattern and its body
    /// run on every pass.
    fn visit_expr_for_loop(&mut self, node: &'ast ExprForLoop) {
        node.attrs
            .iter()
            .for_each(|attr| self.visit_attribute(attr));
        self.visit_expr(&node.expr);
        deeper(
            self,
            |it| &mut it.depth,
            |me| {
                me.visit_pat(&node.pat);
                me.visit_block(&node.body);
            },
        );
    }

    visit_each!(
        [visit_expr_while(ExprWhile), visit_expr_loop(ExprLoop)],
        |me, node, walk| deeper(me, |it| &mut it.depth, |me| walk(me, node))
    );

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        if node.method == "clone" {
            let chained = matches!(
                &*node.receiver,
                Expr::MethodCall(inner) if inner.method == "clone"
            );
            let pattern = if chained {
                Some("clone-chain")
            } else if self.depth > 0 {
                Some("clone-in-loop")
            } else {
                None
            };
            if let Some(pattern) = pattern {
                self.hits.push((pattern, line_of(node.method.span())));
            }
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_chained_on_a_clone_or_made_on_every_pass_of_a_loop_is_abuse() {
        // A clone made on another clone is a chain; one made once is neither pattern.
        let chain = "fn f(a: &A) -> A {\n    a.clone().clone()\n}\n";
        let once = "fn f(a: &A) -> A {\n    a.clone()\n}\n";
        let chain_in_method = "struct S;\nimpl S {\n    fn f(&self, a: &A) -> A {\n        \
                               a.clone().clone()\n    }\n}\n";
        let other_call = "fn f(a: &A) -> A {\n    a.other()\n}\n";
        let once_then_more = "fn f(a: &A) -> A {\n    a.clone()\n}\nfn g() -> u8 {\n    1 + 1\n}\n";
        // A clone in a `for`, a `while`, a `loop` or a closure made in one runs every pass.
        let in_for = "fn f(a: &A, xs: &[u8]) {\n    for _ in xs {\n        \
                      let _ = a.clone();\n    }\n}\n";
        let in_while = "fn f(a: &A, mut n: u8) {\n    while n > 0 {\n        \
                        let _ = a.clone();\n        n -= 1;\n    }\n}\n";
        let in_loop = "fn f(a: &A) {\n    loop {\n        let _ = a.clone();\n        break;\n    \
                       }\n}\n";
        let in_closure = "fn f(a: &A, xs: &[u8]) {\n    for _ in xs {\n        \
                          let g = || a.clone();\n        g();\n    }\n}\n";
        let after_loop = "fn f(a: &A, xs: &[u8]) {\n    for _ in xs {}\n    let _ = a.clone();\n\
                          }\n";
        let chain_in_for = "fn f(a: &A, xs: &[u8]) {\n    for _ in xs {\n        \
                            let _ = a.clone().clone();\n    }\n}\n";
        // `for x in xs.clone()` clones once; inside another loop, once on each of its passes.
        let cloned_source = "fn f(xs: &V) {\n    for _ in xs.clone() {\n        g();\n    }\n}\n";
        let source_in_loop = "fn f(xs: &V) {\n    loop {\n        for _ in xs.clone() {}\n    }\n\
                              }\n";
        let source_in_for = "fn f(xs: &V) {\n    for _ in xs {\n        \
                             for _ in xs.clone() {}\n    }\n}\n";
        // A clone in test code is not counted.
        let tokio_test = "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t(a: &[A]) {\n    \
                          for x in a {\n        x.clone();\n    }\n}\n";
        let test_fn = "#[test]\nfn t(a: &A) {\n    for _ in 0..1 {\n        \
                       let _ = a.clone().clone();\n    }\n}\n";
        let test_method = "struct S;\nimpl S {\n    #[test]\n    fn t(&self, a: &A) {\n        \
                           let _ = a.clone().clone();\n    }\n}\n";
        crate::gates::metrics::hits_each(
            hits,
            &[
                (chain, &[("clone-chain", 2)]),
                (once, &[]),
                (chain_in_method, &[("clone-chain", 4)]),
                (other_call, &[]),
                (once_then_more, &[]),
                (in_for, &[("clone-in-loop", 3)]),
                (in_while, &[("clone-in-loop", 3)]),
                (in_loop, &[("clone-in-loop", 3)]),
                (in_closure, &[("clone-in-loop", 3)]),
                (after_loop, &[]),
                (chain_in_for, &[("clone-chain", 3), ("clone-in-loop", 3)]),
                (cloned_source, &[]),
                (source_in_loop, &[("clone-in-loop", 3)]),
                (source_in_for, &[("clone-in-loop", 3)]),
                (tokio_test, &[]),
                (test_fn, &[]),
                (test_method, &[]),
            ],
        );
    }
}
