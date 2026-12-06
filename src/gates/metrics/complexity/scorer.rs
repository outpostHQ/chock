//! The score of one body by Campbell's rules: what each structure costs, deeper ones more.

use crate::gates::rules::visit_each;
use syn::visit::Visit;
use syn::{BinOp, Expr, ExprBinary, ExprIf};

#[derive(Default)]
pub(super) struct Scorer {
    pub(super) score: u32,
    nesting: u32,
    /// The function being scored, so a call to itself is recognised as recursion.
    name: String,
    method: bool,
    pub(super) recursive: bool,
}

impl Scorer {
    /// A scorer for the body of `found`, which knows its name so a call to itself is recursion.
    pub(super) fn of(found: &super::Body<'_>) -> Self {
        Self {
            name: found.name.clone(),
            method: found.method,
            ..Self::default()
        }
    }

    /// A structure costs one, plus one for each structure it sits inside.
    fn structure(&mut self) {
        self.score = self.score.saturating_add(self.nesting.saturating_add(1));
    }

    /// Walks what a structure owns one nesting level deeper.
    fn nested(&mut self, walk: impl FnOnce(&mut Self)) {
        self.nesting = self.nesting.saturating_add(1);
        walk(self);
        self.nesting = self.nesting.saturating_sub(1);
    }

    /// The `if` pays the nesting increment; each `else if` and `else` after it costs a flat one.
    fn chain(&mut self, node: &ExprIf, increment: u32) {
        self.score = self.score.saturating_add(increment.saturating_add(1));
        self.visit_expr(&node.cond);
        self.nested(|s| s.visit_block(&node.then_branch));
        match node.else_branch.as_ref().map(|(_, e)| &**e) {
            Some(Expr::If(next)) => self.chain(next, 0),
            Some(other) => {
                self.score = self.score.saturating_add(1);
                self.nested(|s| s.visit_expr(other));
            }
            None => {}
        }
    }

    /// The operators of one boolean expression in source order. An operand that is not part of the
    /// run is visited as usual, so a parenthesised group becomes a run of its own.
    fn operators(&mut self, node: &ExprBinary, ops: &mut Vec<Logic>) {
        self.operand(&node.left, ops);
        ops.extend(logic(&node.op));
        self.operand(&node.right, ops);
    }

    fn operand(&mut self, expr: &Expr, ops: &mut Vec<Logic>) {
        if let Expr::Binary(inner) = expr
            && logic(&inner.op).is_some()
        {
            self.operators(inner, ops);
        } else {
            self.visit_expr(expr);
        }
    }
}

impl<'ast> Visit<'ast> for Scorer {
    /// Recursion costs one in total. A free function recurses by its bare name; a method only
    /// through `Self::` or `self.`, since a bare name inside a method is another function.
    fn visit_expr(&mut self, node: &'ast Expr) {
        if let Expr::Call(call) = node
            && let Expr::Path(called) = &*call.func
        {
            self.recursive |= match crate::gates::rules::names(&called.path).as_slice() {
                [only] => !self.method && *only == self.name,
                [owner, own] => self.method && owner == "Self" && *own == self.name,
                _ => false,
            };
        }
        // A loop costs one and holds its body one level deeper; `while let` is a `while`.
        let (head, body) = if let Expr::Loop(it) = node {
            (None, &it.body)
        } else if let Expr::While(it) = node {
            (Some(&*it.cond), &it.body)
        } else if let Expr::ForLoop(it) = node {
            (Some(&*it.expr), &it.body)
        } else {
            return syn::visit::visit_expr(self, node);
        };
        self.structure();
        if let Some(head) = head {
            self.visit_expr(head);
        }
        self.nested(|s| s.visit_block(body));
    }

    fn visit_expr_if(&mut self, node: &'ast ExprIf) {
        self.chain(node, self.nesting);
    }

    /// A `match` costs one however many arms it has.
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.structure();
        self.visit_expr(&node.expr);
        self.nested(|s| {
            for arm in &node.arms {
                s.visit_arm(arm);
            }
        });
    }

    /// A run of `&&` or `||` costs one however long it is, and a change of operator starts another.
    /// A run takes no nesting increment.
    fn visit_expr_binary(&mut self, node: &'ast ExprBinary) {
        if logic(&node.op).is_none() {
            syn::visit::visit_expr_binary(self, node);
            return;
        }
        let mut ops = Vec::new();
        self.operators(node, &mut ops);
        self.score = self.score.saturating_add(runs(&ops));
    }

    /// A labelled `break` or `continue` costs one; an unlabelled one costs nothing.
    fn visit_expr_break(&mut self, node: &'ast syn::ExprBreak) {
        self.score = self.score.saturating_add(u32::from(node.label.is_some()));
        syn::visit::visit_expr_break(self, node);
    }

    fn visit_expr_continue(&mut self, node: &'ast syn::ExprContinue) {
        self.score = self.score.saturating_add(u32::from(node.label.is_some()));
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let on_self = matches!(&*node.receiver, Expr::Path(path) if path.path.is_ident("self"));
        self.recursive |= self.method && on_self && node.method == self.name;
        syn::visit::visit_expr_method_call(self, node);
    }

    /// A closure, or a function nested in a body, costs nothing itself but deepens what it holds.
    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.nested(|s| s.visit_expr(&node.body));
    }

    visit_each!(|me, node, _| me.nested(|s| s.visit_block(&node.block)));
}

/// The two operators cognitive complexity counts. `&` and `|` are arithmetic, not control flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Logic {
    And,
    Or,
}

fn logic(op: &BinOp) -> Option<Logic> {
    if let BinOp::And(_) = op {
        return Some(Logic::And);
    }
    matches!(op, BinOp::Or(_)).then_some(Logic::Or)
}

fn runs(ops: &[Logic]) -> u32 {
    let changes = ops.array_windows().filter(|[a, b]| a != b).count();
    u32::try_from(changes.saturating_add(usize::from(!ops.is_empty()))).unwrap_or(u32::MAX)
}
