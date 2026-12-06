//! The canonical form that the `duplication` gate compares functions on: a hash per syntax node,
//! with names, literal values and attributes erased.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::discriminant;

use syn::visit::{Visit, visit_expr_closure, visit_pat_ident, visit_signature};
use syn::{Attribute, Block, Signature};

use super::{SEED, Shape, hash_text, mix, numbered, path_text};
use crate::gates::rules::visit_each;

/// The canonical form of one function, signature included.
#[must_use]
pub(super) fn shape(sig: &Signature, body: &Block) -> Shape {
    let mut form = Form::default();
    form.open(numbered("fn", 0));
    form.visit_signature(sig);
    form.visit_block(body);
    let digest = form.close();
    form.nodes.sort_unstable();
    Shape {
        digest,
        nodes: form.nodes,
        statements: body.stmts.len(),
    }
}

/// The canonical form under construction: the hash of the node open now, those of the nodes it
/// sits in, and the finished ones.
#[derive(Debug, Default)]
struct Form {
    top: u64,
    above: Vec<u64>,
    nodes: Vec<u64>,
    names: HashMap<String, u64>,
}

impl Form {
    fn open(&mut self, tag: u64) {
        self.above
            .push(std::mem::replace(&mut self.top, mix(SEED, tag)));
    }

    /// Closes the open node: it joins the multiset, and folds into its parent so that a node's
    /// hash covers everything below it.
    fn close(&mut self) -> u64 {
        let hash = std::mem::replace(&mut self.top, self.above.pop().unwrap_or(SEED));
        self.nodes.push(hash);
        self.top = mix(self.top, hash);
        hash
    }

    fn walk(&mut self, tag: u64, into: impl FnOnce(&mut Self)) {
        self.open(tag);
        into(self);
        self.close();
    }

    fn leaf(&mut self, tag: u64) {
        self.walk(tag, |_| {});
    }

    /// Folds the keyword modifiers a node carries, such as `mut` or `async`, into the open node, then
    /// walks the node. A leading bit keeps lists of different lengths apart.
    fn note<'a, N>(&mut self, present: &[&dyn Present], node: &'a N, walk: fn(&mut Self, &'a N)) {
        let bits = present
            .iter()
            .fold(1, |bits, it| (bits << 1) | u64::from(it.present()));
        self.top = mix(self.top, bits);
        walk(self, node);
    }

    /// An identifier becomes the position it was first seen at, so renaming a function and all its
    /// locals changes nothing, while `a + a` stays apart from `a + b`.
    fn placeholder(&mut self, name: &str) -> u64 {
        let next = u64::try_from(self.names.len()).unwrap_or(u64::MAX);
        *self.names.entry(name.to_string()).or_insert(next)
    }
}

/// A keyword modifier that a node either carries or lacks.
trait Present {
    fn present(&self) -> bool;
}

impl<T> Present for Option<T> {
    fn present(&self) -> bool {
        self.is_some()
    }
}

impl Present for bool {
    fn present(&self) -> bool {
        *self
    }
}

/// The visits of node kinds the form labels: a `walk` is one step with its children inside, and a
/// `leaf` is labelled by its kind alone.
macro_rules! labelled {
    ($($visit:ident($node:ident, $family:literal) => $how:ident),* $(,)?) => {
        $(
            fn $visit(&mut self, node: &'ast syn::$node) {
                labelled!(@$how self, $visit, label($family, node), node);
            }
        )*
    };
    (@walk $form:ident, $visit:ident, $label:expr, $node:ident) => {
        $form.walk($label, |form| syn::visit::$visit(form, $node))
    };
    (@leaf $form:ident, $visit:ident, $label:expr, $node:ident) => {
        $form.leaf($label)
    };
}

impl<'ast> Visit<'ast> for Form {
    // A leaf keeps its kind and loses its text: a literal keeps its type and loses its value.
    labelled!(
        visit_expr(Expr, "expr") => walk,
        visit_stmt(Stmt, "stmt") => walk,
        visit_pat(Pat, "pat") => walk,
        visit_type(Type, "type") => walk,
        visit_item(Item, "item") => walk,
        visit_member(Member, "member") => walk,
        visit_bin_op(BinOp, "binop") => leaf,
        visit_un_op(UnOp, "unop") => leaf,
        visit_range_limits(RangeLimits, "range") => leaf,
        visit_lit(Lit, "lit") => leaf,
    );

    /// A tuple field is a position, not a literal: `.0` and `.1` name different fields.
    fn visit_index(&mut self, node: &'ast syn::Index) {
        self.leaf(numbered("index", u64::from(node.index)));
    }

    fn visit_ident(&mut self, node: &'ast proc_macro2::Ident) {
        let seen = self.placeholder(&node.to_string());
        self.leaf(numbered("name", seen));
    }

    fn visit_lifetime(&mut self, node: &'ast syn::Lifetime) {
        let seen = self.placeholder(&node.ident.to_string());
        self.leaf(numbered("lifetime", seen));
    }

    /// Attributes are ignored, so copies differing only by `#[inline]` still match.
    fn visit_attribute(&mut self, _node: &'ast Attribute) {}

    /// A macro is opaque below its name, which is kept verbatim.
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.leaf(hash_text(
            label("macro", &node.delimiter),
            &path_text(&node.path),
        ));
    }

    // `&mut` is not `&`, in an expression or in a type, and neither is a node of its own.
    visit_each!(
        [
            visit_expr_reference(ExprReference),
            visit_type_reference(TypeReference)
        ],
        |me, node, walk| me.note(&[&node.mutability], node, walk)
    );

    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        self.note(&[&node.by_ref, &node.mutability], node, visit_pat_ident);
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.note(
            &[&node.constness, &node.asyncness, &node.capture],
            node,
            visit_expr_closure,
        );
    }

    fn visit_signature(&mut self, node: &'ast Signature) {
        let unsafety = matches!(node.safety, syn::Safety::Unsafe(_));
        let safety = matches!(node.safety, syn::Safety::Safe(_));
        let present: [&dyn Present; 5] = [
            &node.constness,
            &node.asyncness,
            &unsafety,
            &safety,
            &node.variadic,
        ];
        self.note(&present, node, visit_signature);
    }
}

/// A node's label: which syn enum it came from, and which variant of it. The variant is read as a
/// discriminant rather than matched, because `syn::Expr` is `#[non_exhaustive]` and grows.
fn label<T>(family: &str, node: &T) -> u64 {
    let mut hasher = Fnv(hash_text(SEED, family));
    discriminant(node).hash(&mut hasher);
    hasher.finish()
}

/// A `Hasher` so that a syn discriminant and a raw number mix through the same function.
struct Fnv(u64);

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0 = bytes
            .iter()
            .fold(self.0, |state, byte| mix(state, u64::from(*byte)));
    }
}
