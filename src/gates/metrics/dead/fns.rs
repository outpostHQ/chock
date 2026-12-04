//! Which functions something outside the crate calls, through `main`, an attribute or a trait,
//! where no call graph or token scan sees the call.

use quote::ToTokens;
use syn::visit::Visit;

use crate::gates::rules::{line_of, visit_each};

/// With a `name`, whether something outside the crate calls a function so called, and the tokens
/// of each body; with none, each private function, since a `pub` one may be called from outside.
#[derive(Default)]
pub(super) struct Fns<'a> {
    pub(super) name: Option<&'a str>,
    pub(super) found: bool,
    pub(super) bodies: Vec<proc_macro2::TokenStream>,
    pub(super) defined: Vec<(String, u32)>,
}

impl<'ast> Visit<'ast> for Fns<'_> {
    visit_each!(|me, node, walk| {
        me.take(&node.vis, &node.sig, &node.attrs, &node.block);
        walk(me, node);
    });

    /// A trait method is called through the trait, which no call graph or token scan sees; a block
    /// bound to another language is called from there.
    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let of_trait = node.trait_.is_some();
        match self.name {
            Some(wanted) => self.found |= of_trait && names_a_method(node, wanted),
            None if of_trait || bound_to_another_language(&node.attrs) => return,
            None => {}
        }
        syn::visit::visit_item_impl(self, node);
    }
}

impl Fns<'_> {
    /// Notes a function called `name`, or a private one where no name is looked for.
    fn take(
        &mut self,
        vis: &syn::Visibility,
        sig: &syn::Signature,
        attrs: &[syn::Attribute],
        block: &syn::Block,
    ) {
        let Some(wanted) = self.name else {
            let name = sig.ident.to_string();
            if matches!(vis, syn::Visibility::Inherited) && !called_from_outside(&name, attrs) {
                self.defined.push((name, line_of(sig.ident.span())));
            }
            return;
        };
        if sig.ident == wanted {
            self.found |= called_from_outside(wanted, attrs);
            self.bodies.push(block.to_token_stream());
        }
    }
}

fn names_a_method(block: &syn::ItemImpl, name: &str) -> bool {
    block
        .items
        .iter()
        .any(|item| matches!(item, syn::ImplItem::Fn(method) if method.sig.ident == name))
}

/// Whether `name` is `main`, or its attributes export it, hand it to a harness or another language,
/// or allow `dead_code`.
fn called_from_outside(name: &str, attrs: &[syn::Attribute]) -> bool {
    name == "main" || attrs.iter().any(excuses)
}

/// Attributes that hand a function to something outside this crate: an exported symbol, a bench,
/// kani, or bounded-proof harness, a binding another language calls, or a `no_std` runtime hook.
const BY_NAME: [&str; 11] = [
    "no_mangle",
    "panic_handler",
    "alloc_error_handler",
    "export_name",
    "bench",
    "proof",
    "bounded",
    "pyfunction",
    "pymodule",
    "wasm_bindgen",
    "napi",
];

/// Attributes on an `impl` block that hand every method in it to another language, or to a
/// checker: proofhouse's `#[design]` runs each `#[action]`, `#[invariant]` and `#[reach]`.
pub(super) const BY_BLOCK: [&str; 6] = [
    "design",
    "pymethods",
    "pyclass",
    "wasm_bindgen",
    "napi",
    "napi_derive",
];

/// Whether a block's attributes hand its methods outside the crate, as `#[pymethods]` does.
fn bound_to_another_language(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|last| BY_BLOCK.contains(&last.ident.to_string().as_str()))
    })
}

/// The last word of a path: `no_mangle` for `#[no_mangle]`.
fn last_word(path: &syn::Path) -> Option<String> {
    path.segments.last().map(|last| last.ident.to_string())
}

/// The word an attribute goes by. Edition 2024 writes an exported symbol as `#[unsafe(no_mangle)]`,
/// so `unsafe(..)` goes by the export it wraps, and by nothing when it wraps no export.
fn word_of(attr: &syn::Attribute) -> Option<String> {
    let word = last_word(attr.path())?;
    if word != "unsafe" {
        return Some(word);
    }
    let list = attr.meta.require_list().ok()?;
    let inner: syn::Meta = list.parse_args().ok()?;
    last_word(inner.path()).filter(|word| matches!(word.as_str(), "no_mangle" | "export_name"))
}

fn excuses(attr: &syn::Attribute) -> bool {
    let Some(word) = word_of(attr) else {
        return false;
    };
    if word == "allow" || word == "expect" {
        return attr
            .meta
            .require_list()
            .is_ok_and(|list| list.tokens.to_string().contains("dead_code"));
    }
    BY_NAME.contains(&word.as_str()) || word.ends_with("test") || word.starts_with("proc_macro")
}
