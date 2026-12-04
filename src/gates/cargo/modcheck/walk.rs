//! What one file adds to the module graph: its `mod` declarations, guessed ones and `include!`s.

use std::collections::BTreeMap;

use syn::ext::IdentExt;
use syn::spanned::Spanned;

use super::{Decl, Site, expand, literal, normalise, scanned};
use crate::gates::source::targets::join;

/// Everything one file adds to the module graph. Parsed rather than matched: a `mod` in a string
/// literal or a comment is not a declaration.
pub(super) fn reaches(src: &str, base: &str, file_dir: &str) -> Result<Reaches, String> {
    let file = syn::parse_file(src).map_err(|e| format!("line {}: {e}", e.span().start().line))?;
    let mut walk = Walk {
        file_dir,
        found: Reaches::default(),
        macros: BTreeMap::new(),
    };
    walk.items(&file.items, base, file_dir);
    Ok(walk.found)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Reaches {
    pub(super) decls: Vec<Decl>,
    /// Declarations found in a macro's tokens, such as a `mod x;` inside `cfg_if!`, which `syn`
    /// does not parse.
    guessed: Vec<Decl>,
    /// Files spliced in with `include!`, carrying the including module's base, which is where their
    /// `mod`s resolve from.
    pub(super) spliced: Vec<Site>,
}

impl Reaches {
    /// Every declaration, with whether to report it when unresolved: only those written in source,
    /// since a name a macro built may legitimately match no file.
    pub(super) fn declarations(&self) -> Vec<(&Decl, bool)> {
        let source = self.decls.iter().map(|decl| (decl, true));
        let macros = self.guessed.iter().map(|decl| (decl, false));
        source.chain(macros).collect()
    }
}

/// Walks one file's items. `file_dir` stays fixed because `include!` resolves from the file
/// holding it, while `dir` moves with each inline `mod`.
struct Walk<'a> {
    file_dir: &'a str,
    found: Reaches,
    /// The arms of each `macro_rules!` seen so far, by name, for the calls after it.
    macros: BTreeMap<String, Vec<expand::Arm>>,
}

impl Walk<'_> {
    /// An inline `mod x { }` names no file but moves where its children, `#[path]` ones included,
    /// are looked for.
    fn items(&mut self, items: &[syn::Item], dir: &str, anchor: &str) {
        for item in items {
            if let syn::Item::Mod(item) = item {
                self.module(item, dir, anchor);
            } else if let syn::Item::Macro(item) = item {
                self.splice(&item.mac, dir);
                self.guess(&item.mac, dir);
                self.expand(item, dir);
            }
        }
    }

    fn module(&mut self, item: &syn::ItemMod, dir: &str, anchor: &str) {
        let name = item.ident.unraw().to_string();
        let redirects = redirects_from(&item.attrs, anchor);
        let Some((_, inner)) = &item.content else {
            self.found.decls.push(Decl {
                name,
                dir: dir.to_string(),
                redirects,
                line: u32::try_from(item.mod_token.span().start().line).unwrap_or(u32::MAX),
            });
            return;
        };
        let inner_dir = redirects.into_iter().next().unwrap_or(join(dir, &name));
        self.items(inner, &inner_dir, &inner_dir);
    }

    /// Records every `mod x;` in a macro's tokens; `cfg_if!` is a common way to declare one module
    /// per feature.
    fn guess(&mut self, mac: &syn::Macro, dir: &str) {
        if mac.path.is_ident("include") {
            return;
        }
        self.guessed(modules_in(&mac.tokens), mac, dir);
    }

    /// Keeps each `macro_rules!` for the calls after it, and records the modules each call to one
    /// declares, which resolve from the call.
    fn expand(&mut self, item: &syn::ItemMacro, dir: &str) {
        let mac = &item.mac;
        if let Some(name) = item
            .ident
            .as_ref()
            .filter(|_| mac.path.is_ident("macro_rules"))
        {
            self.macros
                .insert(name.to_string(), expand::arms(&mac.tokens));
            return;
        }
        let Some(arms) = mac
            .path
            .get_ident()
            .and_then(|name| self.macros.get(&name.to_string()))
        else {
            return;
        };
        let names = expand::modules(arms, &mac.tokens);
        self.guessed(names, mac, dir);
    }

    fn guessed(&mut self, names: Vec<String>, mac: &syn::Macro, dir: &str) {
        let line = u32::try_from(mac.path.span().start().line).unwrap_or(u32::MAX);
        for name in names {
            self.found.guessed.push(Decl {
                name,
                dir: dir.to_string(),
                redirects: Vec::new(),
                line,
            });
        }
    }

    /// Records the file an `include!("x.rs")` splices into this module, which rustc compiles though
    /// no `mod` names it.
    fn splice(&mut self, mac: &syn::Macro, dir: &str) {
        if !mac.path.is_ident("include") {
            return;
        }
        let Ok(named) = mac.parse_body::<syn::LitStr>() else {
            return;
        };
        self.found.spliced.push(Site {
            path: normalise(&join(self.file_dir, &named.value())),
            base: dir.to_string(),
        });
    }
}

/// Every path the `#[path]` attributes here could set, resolved from `anchor`, the directory of
/// the file holding them.
fn redirects_from(attrs: &[syn::Attribute], anchor: &str) -> Vec<String> {
    let written = attrs.iter().flat_map(redirects_of);
    written
        .map(|value| normalise(&join(anchor, &value)))
        .collect()
}

/// The paths one attribute sets: a plain `#[path]`, or every `path = "…"` in a `cfg_attr`, since
/// chock builds for no particular target.
fn redirects_of(attr: &syn::Attribute) -> Vec<String> {
    match &attr.meta {
        syn::Meta::NameValue(pair) if pair.path.is_ident("path") => {
            literal(&pair.value).into_iter().collect()
        }
        syn::Meta::List(list) if list.path.is_ident("cfg_attr") => redirects_in(&list.tokens),
        syn::Meta::Path(_) | syn::Meta::List(_) | syn::Meta::NameValue(_) => Vec::new(),
    }
}

/// Every `path = "…"` in a `cfg_attr`'s arguments, at any depth. Read from tokens because
/// `syn::Meta` holds those arguments as one opaque list.
fn redirects_in(tokens: &proc_macro2::TokenStream) -> Vec<String> {
    scanned(tokens, 3, &assigned_path, &redirects_in)
}

/// Every `mod x;` in a token stream, at any depth.
fn modules_in(tokens: &proc_macro2::TokenStream) -> Vec<String> {
    scanned(tokens, 3, &declared_module, &modules_in)
}

/// The text a `path = "…"` window sets.
fn assigned_path(window: &[proc_macro2::TokenTree]) -> Option<String> {
    let pair: syn::MetaNameValue = syn::parse2(window.iter().cloned().collect()).ok()?;
    pair.path
        .is_ident("path")
        .then(|| literal(&pair.value))
        .flatten()
}

fn declared_module(window: &[proc_macro2::TokenTree]) -> Option<String> {
    let [
        proc_macro2::TokenTree::Ident(keyword),
        proc_macro2::TokenTree::Ident(name),
        proc_macro2::TokenTree::Punct(end),
    ] = window
    else {
        return None;
    };
    (*keyword == "mod" && end.as_char() == ';').then(|| name.unraw().to_string())
}
