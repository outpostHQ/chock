//! `.clone()` abuse: one chained on another, or made on every pass through a loop. A clone whose
//! source goes unused after it, clippy's own `redundant_clone` already catches more precisely.

use syn::visit::Visit;
use syn::{Expr, ExprForLoop, ExprLoop, ExprMethodCall, ExprWhile};

use crate::gates::rules::{is_test, line_of};
use crate::run::baseline::Keys;
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

use super::prodlines::{IntoHits, for_each_shipped, tallied, visited};

/// The `clone-abuse` gate: a `.clone()` chained on another, or inside a loop.
pub const GATE: Gate = Gate::new(
    "clone-abuse",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "clone(s)",
    },
    "a `.clone()` chained on another clone, or made on every pass through a loop",
);

fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let read = for_each_shipped(ctx, &|src| hits(src))?;
    let (series, details) = tallied(read, "clone");
    Ok(Measurement::detailed(series, details))
}

/// Every abusive `.clone()` in a file's production code, by pattern and line.
fn hits(src: &str) -> Result<Vec<(&'static str, u32)>, String> {
    visited(
        src,
        Clones {
            depth: 0,
            hits: Vec::new(),
        },
    )
}

struct Clones {
    /// How many loops this point in the walk sits inside; a closure or a nested function defined
    /// in a loop does not leave it, since calling the clone still costs one pass.
    depth: u32,
    hits: Vec<(&'static str, u32)>,
}

impl IntoHits for Clones {
    fn into_hits(self) -> Vec<(&'static str, u32)> {
        self.hits
    }
}

impl Clones {
    fn within_loop(&mut self, body: impl FnOnce(&mut Self)) {
        self.depth = self.depth.saturating_add(1);
        body(self);
        self.depth = self.depth.saturating_sub(1);
    }
}

impl<'ast> Visit<'ast> for Clones {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if !is_test(&node.attrs) {
            syn::visit::visit_item_fn(self, node);
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if !is_test(&node.attrs) {
            syn::visit::visit_impl_item_fn(self, node);
        }
    }

    /// What a `for` iterates is worked out once, before the first pass; its pattern and its body
    /// run on every pass.
    fn visit_expr_for_loop(&mut self, node: &'ast ExprForLoop) {
        node.attrs
            .iter()
            .for_each(|attr| self.visit_attribute(attr));
        self.visit_expr(&node.expr);
        self.within_loop(|me| {
            me.visit_pat(&node.pat);
            me.visit_block(&node.body);
        });
    }

    fn visit_expr_while(&mut self, node: &'ast ExprWhile) {
        self.within_loop(|me| syn::visit::visit_expr_while(me, node));
    }

    fn visit_expr_loop(&mut self, node: &'ast ExprLoop) {
        self.within_loop(|me| syn::visit::visit_expr_loop(me, node));
    }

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
