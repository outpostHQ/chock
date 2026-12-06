//! How deep blocks nest inside each function, ratcheted apart from the complexity score.

use super::prodlines::{for_each_source, keyed};
use crate::run::baseline::{Keys, Series};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind};

/// The `nesting` gate: how deep the blocks of each function nest.
pub const GATE: Gate = Gate::new(
    "nesting",
    Group::Quality,
    Kind::Ratchet {
        measure,
        keys: Keys::Items,
        unit: "level(s) past four",
    },
    "how deeply blocks nest inside a function, past a depth of four",
)
.reading(Reads::tree("nesting-v1"));

fn measure(ctx: &Ctx) -> Result<Series, String> {
    for_each_source(ctx, &past_shallow).map(keyed)
}

/// Depth a function may reach before it is keyed; shallower nesting is too common to be signal.
pub const SHALLOW: u32 = 4;

/// Each function of `src` that nests past [`SHALLOW`], with the levels it goes past it.
fn past_shallow(src: &str) -> Result<Vec<(String, u64)>, String> {
    let past = |(name, depth): (String, u32)| {
        let over = depth.checked_sub(SHALLOW).filter(|over| *over > 0)?;
        Some((name, u64::from(over)))
    };
    Ok(depths(src)?.into_iter().filter_map(past).collect())
}

/// Each named function and the depth of its deepest block; the body itself is depth one.
/// # Errors
/// When `src` does not parse as Rust.
pub fn depths(src: &str) -> Result<Vec<(String, u32)>, String> {
    let file = crate::gates::metrics::prodlines::parse_rust(src)?;
    Ok(crate::gates::metrics::complexity::bodies(&file)
        .into_iter()
        .map(|found| (found.name, deepest(found.block, 1)))
        .collect())
}

/// The deepest level under `block`, itself at depth `at`. Not a visitor, so it stops at closures.
fn deepest(block: &syn::Block, at: u32) -> u32 {
    block
        .stmts
        .iter()
        .map(|stmt| in_stmt(stmt, at))
        .max()
        .unwrap_or(at)
}

fn in_stmt(stmt: &syn::Stmt, at: u32) -> u32 {
    match stmt {
        syn::Stmt::Expr(expr, _) => in_expr(expr, at),
        syn::Stmt::Local(local) => local
            .init
            .as_ref()
            .map_or(at, |init| in_expr(&init.expr, at)),
        syn::Stmt::Macro(_) | syn::Stmt::Item(_) => at,
    }
}

fn in_expr(expr: &syn::Expr, at: u32) -> u32 {
    let deeper = at.saturating_add(1);
    match expr {
        syn::Expr::Block(inner) => deepest(&inner.block, deeper),
        syn::Expr::Unsafe(inner) => deepest(&inner.block, deeper),
        syn::Expr::Loop(inner) => deepest(&inner.body, deeper),
        syn::Expr::While(inner) => deepest(&inner.body, deeper).max(in_expr(&inner.cond, at)),
        syn::Expr::ForLoop(inner) => deepest(&inner.body, deeper).max(in_expr(&inner.expr, at)),
        syn::Expr::If(inner) => in_if(inner, at),
        syn::Expr::Match(inner) => {
            let arms = inner.arms.iter().map(|arm| in_expr(&arm.body, deeper));
            arms.max().unwrap_or(deeper).max(in_expr(&inner.expr, at))
        }
        syn::Expr::Try(inner) => in_expr(&inner.expr, at),
        syn::Expr::Return(inner) => inner.expr.as_ref().map_or(at, |e| in_expr(e, at)),
        syn::Expr::Let(inner) => in_expr(&inner.expr, at),
        syn::Expr::MethodCall(inner) => in_expr(&inner.receiver, at),
        // A closure or an async block lands here: not charged to the enclosing function, and
        // `bodies` does not list a closure on its own.
        syn::Expr::Array(_)
        | syn::Expr::Assign(_)
        | syn::Expr::Async(_)
        | syn::Expr::Await(_)
        | syn::Expr::Binary(_)
        | syn::Expr::Break(_)
        | syn::Expr::Call(_)
        | syn::Expr::Cast(_)
        | syn::Expr::Closure(_)
        | syn::Expr::Const(_)
        | syn::Expr::Continue(_)
        | syn::Expr::Field(_)
        | syn::Expr::Group(_)
        | syn::Expr::Index(_)
        | syn::Expr::Infer(_)
        | syn::Expr::Lit(_)
        | syn::Expr::Macro(_)
        | syn::Expr::Paren(_)
        | syn::Expr::Path(_)
        | syn::Expr::Range(_)
        | syn::Expr::RawAddr(_)
        | syn::Expr::Reference(_)
        | syn::Expr::Repeat(_)
        | syn::Expr::Struct(_)
        | syn::Expr::TryBlock(_)
        | syn::Expr::Tuple(_)
        | syn::Expr::Unary(_)
        | syn::Expr::Verbatim(_)
        | syn::Expr::Yield(_)
        | _ => at,
    }
}

/// The `else` arm is read at the `if`'s own depth, so an `else if` chain stays one level deep.
fn in_if(node: &syn::ExprIf, at: u32) -> u32 {
    let body = deepest(&node.then_branch, at.saturating_add(1));
    let otherwise = node
        .else_branch
        .as_ref()
        .map_or(at, |(_, expr)| in_expr(expr, at));
    body.max(otherwise).max(in_expr(&node.cond, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth_of(src: &str) -> u32 {
        depths(src).unwrap().first().map(|(_, d)| *d).unwrap()
    }

    #[test]
    fn a_function_body_with_nothing_nested_in_it_is_one_level_deep() {
        assert_eq!(depth_of("fn f() { g(); }\n"), 1);
    }

    #[test]
    fn each_block_a_reader_steps_into_is_another_level() {
        assert_eq!(depth_of("fn f() { if a { g(); } }\n"), 2);
        assert_eq!(depth_of("fn f() { if a { if b { g(); } } }\n"), 3);
        assert_eq!(depth_of("fn f() { for x in y { while z { g(); } } }\n"), 3);
        for (src, depth) in [
            ("{ g(); } unsafe { g(); } loop { g(); }", 2),
            ("return if a { g() } else { h() };", 2),
            ("if let Some(x) = unsafe { g() } { h(); }", 2),
            ("let y = unsafe { g() }.h();", 2),
            ("let x = match a { _ => if b { g() } else { h() } }?;", 3),
            ("println!(); fn inner() { if a { g(); } }", 1),
        ] {
            assert_eq!(depth_of(&format!("fn f() {{ {src} }}")), depth, "{src}");
        }
    }

    #[test]
    fn an_else_if_chain_is_as_deep_as_one_if() {
        assert_eq!(
            depth_of("fn f() { if a { g(); } else if b { g(); } else if c { g(); } }\n"),
            2
        );
    }

    #[test]
    fn a_match_arm_is_one_level_below_the_match() {
        assert_eq!(depth_of("fn f() { match a { A => g(), B => h() } }\n"), 2);
        assert_eq!(
            depth_of("fn f() { match a { A => if b { g() }, B => h() } }\n"),
            3
        );
    }

    #[test]
    fn a_closure_body_does_not_deepen_the_function_holding_it() {
        assert_eq!(
            depth_of("fn f() { let g = |x| { if a { if b { h(); } } }; }\n"),
            1
        );
    }

    #[test]
    fn the_deepest_branch_is_the_one_reported_not_the_last() {
        assert_eq!(
            depth_of("fn f() { if a { if b { if c { g(); } } } if d { h(); } }\n"),
            4
        );
    }

    #[test]
    fn every_function_in_a_file_is_measured() {
        let found = depths("fn a() { if x { g(); } }\nfn b() { g(); }\n").unwrap();
        assert_eq!(found, vec![("a".to_string(), 2), ("b".to_string(), 1)]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_gate_keys_each_function_past_four_levels_and_stops_at_a_file_the_parser_rejects() {
        use crate::testdir::{Held, UNPARSABLE, rows};
        assert!(depths("fn f( {\n").is_err());
        let deep = "fn deep() { if a { if b { if c { if d { g(); } } } } }\nfn flat() { g(); }\n";
        let ctx = Held::tree("nesting-gate", &[("src/lib.rs", deep)]);
        assert_eq!(rows(&measure(&ctx).unwrap()), [("src/lib.rs#deep", 1)]);
        let error = measure(&Held::tree("nesting-unparsable", &UNPARSABLE)).unwrap_err();
        assert!(error.starts_with("src/lib.rs: "), "{error}");
    }
}
