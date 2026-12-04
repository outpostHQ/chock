//! Blocking `std::fs`, `std::thread::sleep` and `std::net` calls inside an `async fn`, which stall
//! the executor's thread; skipped inside a wrapper such as `spawn_blocking` that offloads it.

use syn::Expr;
use syn::spanned::Spanned;
use syn::visit::Visit;

use crate::gates::rules::{Aliases, is_test, line_of, walk_production};
use crate::run::baseline::Keys;
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

use super::prodlines::{for_each_shipped, tallied};

/// The `blocking-async` gate: a blocking filesystem, sleep or network call inside an async fn.
pub const GATE: Gate = Gate::new(
    "blocking-async",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "call(s)",
    },
    "a blocking `std::fs`, `std::thread::sleep` or `std::net` call inside an `async fn`",
);

fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let read = for_each_shipped(ctx, &|src| hits(src))?;
    let (series, details) = tallied(read, "call");
    Ok(Measurement::detailed(series, details))
}

const BLOCKING_FS_FUNCTIONS: [&str; 14] = [
    "read_to_string",
    "read",
    "write",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "rename",
    "copy",
    "metadata",
    "read_dir",
    "canonicalize",
    "read_link",
];

const BLOCKING_NET_TYPES: [&str; 3] = ["TcpStream", "TcpListener", "UdpSocket"];

/// Functions that correctly offload a blocking call to its own thread; a call inside one of
/// these is not flagged.
const WRAPPERS: [&str; 3] = ["asyncify", "spawn_blocking", "block_in_place"];

/// Every blocking call inside an async fn, in a file's production code, by pattern and line.
fn hits(src: &str) -> Result<Vec<(&'static str, u32)>, String> {
    let with = |aliases| Blocking {
        aliases,
        asyncs: 0,
        wrappers: 0,
        hits: Vec::new(),
    };
    walk_production(src, with).map(|found| found.hits)
}

struct Blocking {
    /// What the file's `use` items bring in: a name from a crate other than `std` blocks nothing.
    aliases: Aliases,
    /// How many `async fn` ancestors this point in the walk sits inside; a sync fn nested inside
    /// one does not leave it, since an ancestor further up still is one.
    asyncs: u32,
    /// How many wrapper calls, such as `spawn_blocking`, this point sits inside the arguments of.
    wrappers: u32,
    hits: Vec<(&'static str, u32)>,
}

impl Blocking {
    fn within_async(&mut self, body: impl FnOnce(&mut Self)) {
        self.asyncs = self.asyncs.saturating_add(1);
        body(self);
        self.asyncs = self.asyncs.saturating_sub(1);
    }

    fn within_wrapper(&mut self, body: impl FnOnce(&mut Self)) {
        self.wrappers = self.wrappers.saturating_add(1);
        body(self);
        self.wrappers = self.wrappers.saturating_sub(1);
    }

    fn fn_item(
        &mut self,
        attrs: &[syn::Attribute],
        asyncness: Option<&syn::token::Async>,
        body: impl FnOnce(&mut Self),
    ) {
        if is_test(attrs) {
            return;
        }
        if asyncness.is_some() {
            self.within_async(body);
        } else {
            body(self);
        }
    }
}

impl<'ast> Visit<'ast> for Blocking {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.fn_item(&node.attrs, node.sig.asyncness.as_ref(), |me| {
            syn::visit::visit_item_fn(me, node);
        });
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.fn_item(&node.attrs, node.sig.asyncness.as_ref(), |me| {
            syn::visit::visit_impl_item_fn(me, node);
        });
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if node.default.is_some() {
            self.fn_item(&node.attrs, node.sig.asyncness.as_ref(), |me| {
                syn::visit::visit_trait_item_fn(me, node);
            });
        }
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if is_wrapper_call(node) {
            self.within_wrapper(|me| syn::visit::visit_expr_call(me, node));
            return;
        }
        if self.asyncs > 0
            && self.wrappers == 0
            && let Some(pattern) = self.std_path(node).and_then(|parts| classify(&parts))
        {
            self.hits.push((pattern, line_of(node.func.span())));
        }
        syn::visit::visit_expr_call(self, node);
    }

    /// A call whose result is awaited returns a future, which no blocking `std` call does.
    fn visit_expr_await(&mut self, node: &'ast syn::ExprAwait) {
        if let Expr::Call(call) = &*node.base
            && !is_wrapper_call(call)
        {
            syn::visit::visit_expr_call(self, call);
        } else {
            syn::visit::visit_expr_await(self, node);
        }
    }
}

impl Blocking {
    /// The callee's path as written, unless a `use` brings its first name in from outside `std`.
    fn std_path(&self, call: &syn::ExprCall) -> Option<Vec<String>> {
        let Expr::Path(path) = &*call.func else {
            return None;
        };
        let written = path_of(path)?;
        let full = self.aliases.full(&path.path);
        let elsewhere = full != written && full.first().is_none_or(|first| first != "std");
        (!elsewhere).then_some(written)
    }
}

fn is_wrapper_call(node: &syn::ExprCall) -> bool {
    let Expr::Path(path) = &*node.func else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|last| WRAPPERS.contains(&last.ident.to_string().as_str()))
}

/// The names of a path as written, unless it is qualified, as `<T as Trait>::f` is.
fn path_of(path: &syn::ExprPath) -> Option<Vec<String>> {
    let names = path.path.segments.iter();
    path.qself
        .is_none()
        .then(|| names.map(|segment| segment.ident.to_string()).collect())
}

fn classify(parts: &[String]) -> Option<&'static str> {
    if is_blocking_fs(parts) {
        Some("fs-in-async")
    } else if is_blocking_sleep(parts) {
        Some("sleep-in-async")
    } else if is_blocking_net(parts) {
        Some("net-in-async")
    } else {
        None
    }
}

fn is_blocking_fs(parts: &[String]) -> bool {
    match parts {
        [a, b, c] => a == "std" && b == "fs" && BLOCKING_FS_FUNCTIONS.contains(&c.as_str()),
        [a, b] => a == "fs" && BLOCKING_FS_FUNCTIONS.contains(&b.as_str()),
        _ => false,
    }
}

fn is_blocking_sleep(parts: &[String]) -> bool {
    match parts {
        [a, b, c] => a == "std" && b == "thread" && c == "sleep",
        [a, b] => a == "thread" && b == "sleep",
        _ => false,
    }
}

fn is_blocking_net(parts: &[String]) -> bool {
    match parts {
        [a, b, c, ..] if a == "std" => b == "net" && BLOCKING_NET_TYPES.contains(&c.as_str()),
        [a, b, ..] if a == "net" => BLOCKING_NET_TYPES.contains(&b.as_str()),
        [a, ..] => BLOCKING_NET_TYPES.contains(&a.as_str()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocking_std_call_is_caught_only_in_production_async_code_outside_a_wrapper() {
        // A blocking `std::fs`, sleep or `std::net` call, fully qualified or short.
        let fs_path = "async fn f() {\n    std::fs::read_to_string(\"x\").unwrap();\n}\n";
        let fs_used = "use std::fs;\nasync fn f() {\n    fs::read_to_string(\"x\").unwrap();\n}\n";
        let sleep = "async fn f() {\n    std::thread::sleep(std::time::Duration::ZERO);\n}\n";
        let net_path = "async fn f() {\n    std::net::TcpStream::connect(\"a\").unwrap();\n}\n";
        let net_type = "use std::net::TcpStream;\nasync fn f() {\n    \
                        TcpStream::connect(\"a\").unwrap();\n}\n";
        // A bare fs function brought in by name, and a callee that is no path, are not caught.
        let fs_by_name = "use std::fs::read_to_string;\nasync fn f() {\n    \
                          read_to_string(\"x\").unwrap();\n}\n";
        let field_call = "async fn f(obj: &Obj) {\n    (obj.callback)();\n}\n";
        // An awaited call is no blocking std call, but its arguments may be.
        let awaited = "async fn f() {\n    TcpListener::bind(&a).await.unwrap();\n}\n";
        let argument = "async fn f() {\n    send(std::fs::read(\"x\")).await;\n}\n";
        let unawaited = "async fn f() {\n    let l = TcpListener::bind(&a);\n}\n";
        // Outside an async fn, or wrapped in `spawn_blocking`, a call blocks no executor.
        let sync_fn = "fn f() {\n    std::fs::read_to_string(\"x\").unwrap();\n}\n";
        let wrapped = "async fn f() {\n    \
                       spawn_blocking(|| std::fs::read_to_string(\"x\")).await.unwrap();\n}\n";
        // A sync fn nested in an async one does not leave the async context.
        let nested = "async fn f() {\n    fn helper() {\n        \
                      std::fs::read(\"x\").unwrap();\n    }\n    helper();\n}\n";
        // A test async fn or method is not counted; an async method or default body is.
        let test_fn = "#[test]\nasync fn t() {\n    std::fs::read(\"x\").unwrap();\n}\n";
        let test_method = "struct S;\nimpl S {\n    #[test]\n    async fn t(&self) {\n        \
                           std::fs::read(\"x\").unwrap();\n    }\n}\n";
        let method = "struct S;\nimpl S {\n    async fn f(&self) {\n        \
                      std::fs::read(\"x\").unwrap();\n    }\n}\n";
        let default_body = "trait T {\n    async fn f(&self) {\n        \
                            std::fs::read(\"x\").unwrap();\n    }\n}\n";
        let no_body = "trait T {\n    async fn f(&self);\n}\n";
        let no_call = "async fn f() -> u8 {\n    1 + 1\n}\n";
        crate::gates::metrics::hits_each(
            hits,
            &[
                (fs_path, &[("fs-in-async", 2)]),
                (fs_used, &[("fs-in-async", 3)]),
                (sleep, &[("sleep-in-async", 2)]),
                (net_path, &[("net-in-async", 2)]),
                (net_type, &[("net-in-async", 3)]),
                (fs_by_name, &[]),
                (field_call, &[]),
                (awaited, &[]),
                (argument, &[("fs-in-async", 2)]),
                (unawaited, &[("net-in-async", 2)]),
                (sync_fn, &[]),
                (wrapped, &[]),
                (nested, &[("fs-in-async", 3)]),
                (test_fn, &[]),
                (test_method, &[]),
                (method, &[("fs-in-async", 4)]),
                (default_body, &[("fs-in-async", 3)]),
                (no_body, &[]),
                (no_call, &[]),
            ],
        );
    }

    #[test]
    fn a_name_brought_in_from_outside_std_blocks_nothing() {
        let call = "async fn f() {\n    let l = TcpListener::bind(&a);\n    fs::read(\"x\");\n}\n";
        let tokio = format!("use tokio::net::TcpListener;\nuse tokio::fs;\n{call}");
        assert_eq!(hits(&tokio).unwrap(), Vec::<(&str, u32)>::new());
        let std = format!("use std::net::TcpListener;\nuse std::fs;\n{call}");
        let both = [("net-in-async", 4), ("fs-in-async", 5)];
        assert_eq!(hits(&std).unwrap(), both);
    }

    #[test]
    fn a_path_of_no_segments_is_never_a_blocking_net_type() {
        assert!(!is_blocking_net(&[]));
    }

    fn parts(segments: &[&str]) -> Vec<String> {
        segments.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn is_blocking_net_classifies_every_arm_by_its_prefix_and_length() {
        assert!(is_blocking_net(&parts(&["std", "net", "TcpStream"])));
        assert!(!is_blocking_net(&parts(&["std", "io", "TcpStream"])));
        assert!(is_blocking_net(&parts(&["net", "TcpStream"])));
        assert!(!is_blocking_net(&parts(&["other", "TcpStream"])));
        assert!(is_blocking_net(&parts(&["TcpStream"])));
        assert!(!is_blocking_net(&parts(&["Other"])));
    }
}
