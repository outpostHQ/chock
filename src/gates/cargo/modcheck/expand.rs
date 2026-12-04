//! The modules a call to one of a file's own `macro_rules!` declares: a `mod $m;` in the first arm
//! that matches declares one module for each identifier the call binds to `$m`.

use proc_macro2::{TokenStream, TokenTree};

use matcher::{Miss, matched};

mod matcher;

/// One arm of a `macro_rules!`: the shape a call must have, and each variable that a `mod $v;` in
/// the body declares as a module.
#[derive(Debug)]
pub(super) struct Arm {
    matcher: Vec<TokenTree>,
    modules: Vec<String>,
}

/// The arms of a `macro_rules!` body, `(matcher) => { body }` each, in order.
pub(super) fn arms(tokens: &TokenStream) -> Vec<Arm> {
    trees(tokens)
        .split(|tree| is_punct(tree, ';'))
        .filter_map(|arm| match arm {
            [
                TokenTree::Group(matcher),
                arrow,
                head,
                TokenTree::Group(body),
            ] if is_punct(arrow, '=') && is_punct(head, '>') => Some(Arm {
                matcher: trees(&matcher.stream()),
                modules: declared(&body.stream()),
            }),
            _ => None,
        })
        .collect()
}

/// The module names a call with `tokens` declares, from the first arm that matches all of them.
pub(super) fn modules(arms: &[Arm], tokens: &TokenStream) -> Vec<String> {
    let input = trees(tokens);
    let mut bound = Vec::new();
    let chosen = arms
        .iter()
        .map(|arm| {
            bound.clear();
            (arm, matched(&arm.matcher, &input, &mut bound))
        })
        .take_while(|(_, outcome)| !matches!(outcome, Err(Miss::Unreadable)))
        .find(|(_, outcome)| matches!(outcome, Ok(used) if *used == input.len()));
    let Some((arm, _)) = chosen else {
        return Vec::new();
    };
    bound
        .into_iter()
        .filter(|(variable, _)| arm.modules.contains(variable))
        .map(|(_, name)| name)
        .collect()
}

/// Every variable a `mod $v;` names in a body, at any depth.
fn declared(tokens: &TokenStream) -> Vec<String> {
    let variable = |window: &[TokenTree]| match window {
        [
            TokenTree::Ident(keyword),
            dollar,
            TokenTree::Ident(variable),
            end,
        ] if *keyword == "mod" && is_punct(dollar, '$') && is_punct(end, ';') => {
            Some(variable.to_string())
        }
        _ => None,
    };
    super::scanned(tokens, 4, &variable, &declared)
}

fn is_punct(tree: &TokenTree, char: char) -> bool {
    matches!(tree, TokenTree::Punct(punct) if punct.as_char() == char)
}

fn trees(tokens: &TokenStream) -> Vec<TokenTree> {
    tokens.clone().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The modules a call with `call` declares, given the body of a `macro_rules!`.
    fn names(rules: &str, call: &str) -> Vec<String> {
        modules(&arms(&rules.parse().unwrap()), &call.parse().unwrap())
    }

    /// Each case is a macro's arm, a call, and the modules the call declares through that arm,
    /// which it does only where it has the arm's shape.
    #[test]
    fn a_call_declares_modules_only_where_it_has_the_arms_shape() {
        let separated = "($($m:ident),*) => { $(mod $m;)* };";
        let (once, group) = (
            "($($m:ident)?) => { $(mod $m;)? };",
            "([$m:ident]) => { mod $m; };",
        );
        let literal = "(\"kind\" $m:ident) => { mod $m; };";
        let kinds = "($a:literal $b:literal $c:literal $l:lifetime $t:tt $m:ident) => { mod $m; };";
        for (rules, call, declared) in [
            (kinds, "-1 true \"s\" 'a { any } name", &["name"][..]),
            (separated, "a, b", &["a", "b"]),
            (separated, "a, b,", &[]),
            (once, "a", &["a"]),
            (once, "a b", &[]),
            ("($($m:ident)+) => { $(mod $m;)+ };", "", &[]),
            (group, "[a]", &["a"]),
            (group, "(a)", &[]),
            (literal, "\"kind\" a", &["a"]),
            (literal, "\"other\" a", &[]),
            (literal, "kind a", &[]),
            ("($m:ident) => { mod $m; };", "r#async", &["async"]),
        ] {
            assert_eq!(names(rules, call), declared, "{rules} with {call}");
        }
    }

    #[test]
    fn an_arm_the_matcher_cannot_read_stops_the_search() {
        let stopped =
            |arm: &str| names(&format!("{arm} ($($m:ident)*) => {{ $(mod $m;)* }};"), "x");
        assert_eq!(stopped("($e:expr) => {};"), Vec::<String>::new());
        assert_eq!(stopped("($($e:expr),*) => {};"), Vec::<String>::new());
        assert_eq!(stopped("($($m:ident)) => {};"), Vec::<String>::new());
    }
}
