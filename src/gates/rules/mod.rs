//! Rules a project declares in its config that read the parsed source: `seams` (where a path or
//! crate may be used), `owners` (which file reads a value) and `calls` (which calls go together).

pub mod calls;
pub mod owners;
pub mod seams;

use std::collections::BTreeMap;

use syn::spanned::Spanned;
use syn::visit::Visit;

/// What each name a file's `use` items bring in stands for: `use std::env;` makes `env` stand for
/// `std::env`. A glob import names nothing, so a path through one stands for itself.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Aliases(BTreeMap<String, Vec<String>>);

impl Aliases {
    /// Every `use` in the file, nested modules too: a name is rarely brought in twice.
    pub(crate) fn of(file: &syn::File) -> Self {
        let named = used(file)
            .into_iter()
            .filter_map(|leaf| Some((leaf.called?, leaf.path)));
        let mut aliases = BTreeMap::new();
        aliases.extend(named);
        Self(aliases)
    }

    /// The full path a written path stands for, as segments. A path whose first name no `use`
    /// brings in, such as one under `crate` or a crate's own name, stands for itself.
    pub(crate) fn full(&self, path: &syn::Path) -> Vec<String> {
        let written = names(path);
        if path.leading_colon.is_some() {
            return written;
        }
        let aliased =
            (written.split_first()).and_then(|(first, rest)| Some((self.0.get(first)?, rest)));
        match aliased {
            Some((full, rest)) => full.iter().chain(rest).cloned().collect(),
            None => written,
        }
    }
}

/// One name a `use` ends in: `use a::{b as c, d::*}` ends in `a::b`, brought in as `c`, and in the
/// glob `a::d`. `self` names its prefix; a glob and `as _` bring in no name.
pub(crate) struct Leaf {
    pub(crate) path: Vec<String>,
    pub(crate) called: Option<String>,
    pub(crate) glob: bool,
    pub(crate) span: proc_macro2::Span,
}

impl Leaf {
    fn named(prefix: &[String], ident: &syn::Ident, called: &syn::Ident) -> Self {
        let path = if ident == "self" {
            prefix.to_vec()
        } else {
            longer(prefix, ident)
        };
        let called = if called == "self" {
            prefix.last().cloned()
        } else {
            Some(called.to_string())
        };
        Self {
            path,
            called: called.filter(|name| name != "_"),
            glob: false,
            span: ident.span(),
        }
    }
}

/// Every leaf of a `use` tree under a prefix, in the order written.
pub(crate) fn leaves(prefix: &[String], tree: &syn::UseTree, found: &mut Vec<Leaf>) {
    match tree {
        syn::UseTree::Path(path) => leaves(&longer(prefix, &path.ident), &path.tree, found),
        syn::UseTree::Name(name) => found.push(Leaf::named(prefix, &name.ident, &name.ident)),
        syn::UseTree::Rename(rename) => {
            found.push(Leaf::named(prefix, &rename.ident, &rename.rename));
        }
        syn::UseTree::Glob(glob) => found.push(Leaf {
            path: prefix.to_vec(),
            called: None,
            glob: true,
            span: glob.span(),
        }),
        syn::UseTree::Group(group) => {
            for item in &group.items {
                leaves(prefix, item, found);
            }
        }
    }
}

/// Every leaf of every `use` in a file, nested modules and test code too.
pub(crate) fn used(file: &syn::File) -> Vec<Leaf> {
    let mut found = Brought(Vec::new());
    found.visit_file(file);
    found.0
}

struct Brought(Vec<Leaf>);

impl<'ast> Visit<'ast> for Brought {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        leaves(&[], &node.tree, &mut self.0);
    }
}

/// A file's production items: a test module, function or impl is left out, and an inline module
/// gives its own production items in its place.
pub(crate) fn production(items: &[syn::Item]) -> Vec<&syn::Item> {
    let mut kept = Vec::new();
    for item in items {
        if let syn::Item::Mod(syn::ItemMod { attrs, .. })
        | syn::Item::Fn(syn::ItemFn { attrs, .. })
        | syn::Item::Impl(syn::ItemImpl { attrs, .. }) = item
            && is_test(attrs)
        {
            continue;
        }
        if let syn::Item::Mod(syn::ItemMod {
            content: Some((_, inner)),
            ..
        }) = item
        {
            kept.extend(production(inner));
        } else {
            kept.push(item);
        }
    }
    kept
}

/// Walks a source's production items with the visitor that `with` makes from the file's `use`
/// aliases, and gives the visitor back.
/// # Errors
/// When the source does not parse.
pub(crate) fn walk_production<V>(src: &str, with: impl FnOnce(Aliases) -> V) -> Result<V, String>
where
    V: for<'ast> Visit<'ast>,
{
    let file = crate::gates::metrics::prodlines::parse_rust(src)?;
    let mut visitor = with(Aliases::of(&file));
    for item in production(&file.items) {
        visitor.visit_item(item);
    }
    Ok(visitor)
}

/// What `judge` finds in each production source, from the file as shown and what `read` gives.
/// # Errors
/// When the tree cannot be walked, or a compiled source cannot be read or parsed.
pub(crate) fn per_source<T>(
    ctx: &crate::run::Ctx,
    read: &dyn Fn(&str) -> Result<T, String>,
    judge: impl Fn(&str, T) -> Vec<crate::run::report::Finding>,
) -> Result<Vec<crate::run::report::Finding>, String> {
    let read = crate::gates::metrics::prodlines::for_each_source(ctx, read)?;
    Ok(read
        .into_iter()
        .flat_map(|(shown, found)| judge(&shown, found))
        .collect())
}

pub(crate) fn longer(prefix: &[String], ident: &syn::Ident) -> Vec<String> {
    let mut path = prefix.to_vec();
    path.push(ident.to_string());
    path
}

/// What a call calls: the full path of a path call, or the name alone of a method call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Callee {
    Path(Vec<String>),
    Method(String),
}

impl Callee {
    /// A call through a path, read through the file's aliases; a call of any other expression,
    /// such as a closure in a field, has no callee a rule can name.
    pub(crate) fn of(call: &syn::ExprCall, aliases: &Aliases) -> Option<Self> {
        let syn::Expr::Path(path) = &*call.func else {
            return None;
        };
        path.qself
            .is_none()
            .then(|| Self::Path(aliases.full(&path.path)))
    }
}

/// One call a rule can name: what it calls, the line it starts on, and where its arguments end.
pub(crate) struct Call {
    pub(crate) callee: Callee,
    pub(crate) line: u32,
    pub(crate) end: proc_macro2::LineColumn,
}

/// Hands the call `node` makes to `on` with its first argument, when a rule can name it: a path
/// call read through the aliases that `aliases` finds in `me`, or a method call. Then walks `node`.
pub(crate) fn each_call<'ast, V: Visit<'ast>>(
    me: &mut V,
    node: &'ast syn::Expr,
    aliases: fn(&V) -> &Aliases,
    on: fn(&mut V, Call, Option<&'ast syn::Expr>),
) {
    let made = if let syn::Expr::Call(call) = node {
        let line = line_of(call.paren_token.span.open());
        Callee::of(call, aliases(me)).map(|callee| (callee, line, call.paren_token, &call.args))
    } else if let syn::Expr::MethodCall(call) = node {
        let callee = Callee::Method(call.method.to_string());
        let line = line_of(call.method.span());
        Some((callee, line, call.paren_token, &call.args))
    } else {
        None
    };
    if let Some((callee, line, paren, args)) = made {
        let end = paren.span.close().end();
        on(me, Call { callee, line, end }, args.first());
    }
    syn::visit::visit_expr(me, node);
}

/// Each call listed under `key` as a pattern, in order. An empty list, an entry that names no call
/// and one that gives no `why` are refused.
pub(crate) fn listed_calls<T>(
    entries: &[T],
    key: &str,
    call_and_why: fn(&T) -> (&str, &str),
) -> Result<Vec<Pattern>, String> {
    crate::gates::listed(entries, "call", key)?;
    entries
        .iter()
        .map(|entry| {
            let (call, why) = call_and_why(entry);
            let pattern = Pattern::of(call)
                .ok_or_else(|| format!("the `{key}` entry `{call}` names no call"))?;
            if why.trim().is_empty() {
                return Err(format!("the `{key}` entry `{call}` gives no `why`"));
            }
            Ok(pattern)
        })
        .collect()
}

/// A call a rule names: `.name` a method call, `a::b` a path call that ends in those segments,
/// and a plain name either one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pattern {
    Method(String),
    Path(Vec<String>),
    Either(String),
}

impl Pattern {
    pub(crate) fn of(call: &str) -> Option<Self> {
        let call = call.trim();
        if let Some(method) = call.strip_prefix('.') {
            let plain =
                !method.is_empty() && method.chars().all(|c| c.is_alphanumeric() || c == '_');
            return plain.then(|| Self::Method(method.to_string()));
        }
        match segments(call).as_slice() {
            [] => None,
            [one] if !call.starts_with("::") => Some(Self::Either(one.clone())),
            path => Some(Self::Path(path.to_vec())),
        }
    }

    pub(crate) fn calls(&self, callee: &Callee) -> bool {
        match (self, callee) {
            (Self::Path(path), Callee::Path(full)) => full.ends_with(path),
            (Self::Either(name), Callee::Path(full)) => full.last() == Some(name),
            (Self::Method(name) | Self::Either(name), Callee::Method(method)) => name == method,
            (Self::Method(_), Callee::Path(_)) | (Self::Path(_), Callee::Method(_)) => false,
        }
    }
}

/// The names of a parsed path's segments: `std::env::var` is `std`, `env` and `var`.
pub(crate) fn names(path: &syn::Path) -> Vec<String> {
    let segments = path.segments.iter();
    segments.map(|segment| segment.ident.to_string()).collect()
}

/// A path such as `std::env::var` as its segments; a leading `::` is dropped.
pub(crate) fn segments(path: &str) -> Vec<String> {
    path.split("::")
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect()
}

/// Runs `body` with the counter that `depth` picks out of `me` one higher, then lowers it again.
pub(crate) fn deeper<T>(me: &mut T, depth: fn(&mut T) -> &mut u32, body: impl FnOnce(&mut T)) {
    let level = depth(me);
    *level = level.saturating_add(1);
    body(me);
    let level = depth(me);
    *level = level.saturating_sub(1);
}

/// The line a span starts on, as a finding gives it.
pub(crate) fn line_of(span: proc_macro2::Span) -> u32 {
    u32::try_from(span.start().line).unwrap_or(u32::MAX)
}

/// A counted line number as a finding's `u32`, saturating.
pub(crate) fn line_number(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

/// Whether an item is test code: gated on `test`, or a test function such as `#[test]` or
/// `#[tokio::test]`, whose attribute path ends in `test`.
pub(crate) fn is_test(attrs: &[syn::Attribute]) -> bool {
    let marks_a_test = |attr: &syn::Attribute| {
        let last = attr.path().segments.last();
        last.is_some_and(|segment| segment.ident == "test")
    };
    crate::gates::metrics::prodlines::is_test_gated(attrs) || attrs.iter().any(marks_a_test)
}

/// Writes the `Visit` methods of the listed `syn` node kinds, or of functions and methods, with one
/// body: `$me` is the visitor, `$node` the node, and `$walk` the `syn` walk into its children.
macro_rules! visit_each {
    (|$me:ident, $node:ident, $walk:pat_param| $body:expr $(,)?) => {
        $crate::gates::rules::visit_each!(
            [visit_item_fn(ItemFn), visit_impl_item_fn(ImplItemFn)],
            |$me, $node, $walk| $body
        );
    };
    ([$($visit:ident($kind:ident) $(as $with:pat_param = $arg:expr)?),+ $(,)?], |$me:ident, $node:ident, $walk:pat_param| $body:expr $(,)?) => {
        $(
            fn $visit(&mut self, $node: &'ast syn::$kind) {
                let ($me, $walk) = (self, syn::visit::$visit::<Self>);
                $(let $with = $arg;)?
                $body
            }
        )+
    };
}
pub(crate) use visit_each;

#[cfg(test)]
mod tests {
    use super::*;

    fn full(src: &str, written: &str) -> String {
        let file = syn::parse_file(src).unwrap();
        let path: syn::Path = syn::parse_str(written).unwrap();
        Aliases::of(&file).full(&path).join("::")
    }

    #[test]
    fn a_path_is_read_through_the_names_its_file_brings_in() {
        let uses = "use std::env;\nuse std::process::{Command as Cmd, self};\n\
                    use iroh::{endpoint::{self}, Endpoint};\nuse tokio::*;\nuse a::Trait as _;\n\
                    mod inner { use std::fs::read; }\n";
        for (written, stands) in [
            ("env::var", "std::env::var"),
            ("Cmd::new", "std::process::Command::new"),
            ("process::exit", "std::process::exit"),
            ("endpoint::Builder", "iroh::endpoint::Builder"),
            ("Endpoint", "iroh::Endpoint"),
            ("read", "std::fs::read"),
            ("spawn", "spawn"),
            ("::env::var", "env::var"),
            ("crate::env", "crate::env"),
            ("iroh::Endpoint", "iroh::Endpoint"),
        ] {
            assert_eq!(full(uses, written), stands, "{written}");
        }
        assert_eq!(segments("::std::env:: var"), ["std", "env", "var"]);
        assert_eq!(segments(""), Vec::<String>::new());
    }

    #[test]
    fn a_pattern_names_a_method_a_path_by_its_last_segments_or_either() {
        let path = |full: &str| Callee::Path(segments(full));
        let method = |name: &str| Callee::Method(name.to_string());
        let calls = |pattern: &str, callee: &Callee| Pattern::of(pattern).unwrap().calls(callee);
        assert!(calls(".delete", &method("delete")));
        assert!(!calls(".delete", &path("store::delete")));
        assert!(calls("delete", &method("delete")));
        assert!(calls("delete", &path("store::delete")));
        assert!(!calls("delete", &path("store::delete::all")));
        assert!(calls("store::delete", &path("crate::store::delete")));
        assert!(!calls("store::delete", &path("delete")));
        assert!(!calls("store::delete", &method("delete")));
        assert!(calls("::delete", &path("a::delete")));
        assert!(!calls("::delete", &method("delete")));
        for refused in ["", " ", "::", ".", ".a::b", ".a b"] {
            assert_eq!(Pattern::of(refused), None, "{refused:?}");
        }
        let src = "use std::env::var as read;\nfn f() { read(\"A\"); (g.h)(); <T>::new(); }";
        let file = syn::parse_file(src).unwrap();
        let aliases = Aliases::of(&file);
        let mut callees = Vec::new();
        for expr in body(&file) {
            if let syn::Expr::Call(call) = expr {
                callees.push(Callee::of(call, &aliases));
            }
        }
        assert_eq!(callees, [Some(path("std::env::var")), None, None]);
    }

    fn body(file: &syn::File) -> Vec<&syn::Expr> {
        let Some(syn::Item::Fn(function)) = file.items.last() else {
            return Vec::new();
        };
        function
            .block
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                syn::Stmt::Expr(expr, _) => Some(expr),
                syn::Stmt::Local(_) | syn::Stmt::Item(_) | syn::Stmt::Macro(_) => None,
            })
            .collect()
    }

    #[test]
    fn test_code_is_an_item_gated_on_test_or_a_test_function() {
        let attrs = |src: &str| syn::parse_str::<syn::ItemFn>(src).unwrap().attrs;
        assert!(is_test(&attrs("#[test]\nfn t() {}")));
        assert!(is_test(&attrs("#[cfg(test)]\nfn t() {}")));
        assert!(is_test(&attrs(
            "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t() {}"
        )));
        assert!(!is_test(&attrs("#[tokio::main]\nasync fn t() {}")));
        assert!(!is_test(&attrs("#[inline]\nfn t() {}")));
        let item = syn::parse_str::<syn::ItemFn>("\n\nfn f() {}").unwrap();
        assert_eq!(line_of(item.sig.ident.span()), 3);
    }

    #[test]
    fn production_items_leave_out_test_code_and_open_inline_modules() {
        let file = syn::parse_file(
            "fn kept() {}\n#[test]\nfn case() {}\n#[cfg(test)]\nimpl A {}\n\
             #[cfg(test)]\nmod tests { fn t() {} }\n\
             mod inner { fn deep() {} #[test] fn deep_case() {} }\nmod outside;\nimpl B {}\n",
        )
        .unwrap();
        let kept: Vec<String> = production(&file.items)
            .iter()
            .map(|item| quote::ToTokens::to_token_stream(item).to_string())
            .collect();
        let kept = kept.join(" | ");
        assert_eq!(
            kept,
            "fn kept () { } | fn deep () { } | mod outside ; | impl B { }"
        );
    }

    #[test]
    fn a_use_ends_in_each_path_it_names() {
        let item: syn::ItemUse =
            syn::parse_str("use a::{b as c,\nd::*, e::{self}, f as _};").unwrap();
        let mut found = Vec::new();
        leaves(&[], &item.tree, &mut found);
        let read: Vec<(String, Option<&str>, bool, u32)> = found
            .iter()
            .map(|leaf| {
                let called = leaf.called.as_deref();
                (leaf.path.join("::"), called, leaf.glob, line_of(leaf.span))
            })
            .collect();
        let named = |path: &str, called, glob, line| (path.to_string(), called, glob, line);
        assert_eq!(
            read,
            [
                named("a::b", Some("c"), false, 1),
                named("a::d", None, true, 2),
                named("a::e", Some("e"), false, 2),
                named("a::f", None, false, 2),
            ]
        );
    }
}
