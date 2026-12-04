//! The documentation check: one `cargo doc` for the workspace, or one per package when two packages
//! share an output name, which cargo cannot document in one run.

use std::collections::BTreeMap;
use std::path::Path;

use crate::project::workspace::{Metadata, Package, Target};

use crate::exec;
use crate::run::{Ctx, Outcome};

pub(super) fn check(ctx: &Ctx) -> Result<Outcome, String> {
    let text = crate::project::metadata(&ctx.root)?;
    let members: Option<Metadata> = serde_json::from_str(&text).ok();
    let asked: Vec<String> = ctx.features.iter().chain(&ctx.build).cloned().collect();
    let flags = [("RUSTDOCFLAGS", "-D warnings")];
    checked(&ctx.root, &scopes(&text)?, &asked, &|args| {
        let args = super::suite::for_named(args, members.as_ref());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        exec::run_env("cargo", &args, &ctx.root, &flags).map_err(|e| e.to_string())
    })
}

fn scopes(metadata: &str) -> Result<Vec<Option<String>>, String> {
    let metadata: Metadata = serde_json::from_str(metadata)
        .map_err(|e| format!("cargo documentation metadata is unreadable: {e}"))?;
    let packages: Vec<&Package> = crate::gates::cargo::members(&metadata).collect();
    let mut owners = BTreeMap::new();
    let mut collision = false;
    for package in &packages {
        for target in package.targets.iter().filter(|t| documents(t)) {
            let name = target.name.replace('-', "_");
            if let Some(owner) = owners.insert(name, &package.id) {
                collision |= owner != &package.id;
            }
        }
    }
    Ok(if collision {
        packages.iter().map(|p| Some(p.id.clone())).collect()
    } else {
        vec![None]
    })
}

fn documents(target: &Target) -> bool {
    target.doc
        && target.kind.iter().any(|kind| {
            matches!(
                kind.as_str(),
                "bin" | "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
            )
        })
}

/// `--keep-going`, since cargo otherwise stops at the first package that fails and hides the rest.
fn invocation<'a>(package: Option<&'a str>, features: &'a [String]) -> Vec<&'a str> {
    let mut args = vec!["doc", "--no-deps", "--keep-going"];
    match package {
        Some(package) => args.extend(["-p", package]),
        None => args.push("--workspace"),
    }
    args.extend(features.iter().map(String::as_str));
    args
}

fn checked(
    root: &Path,
    scopes: &[Option<String>],
    features: &[String],
    run: &dyn Fn(&[&str]) -> Result<exec::Output, String>,
) -> Result<Outcome, String> {
    let mut outcomes = Vec::new();
    for scope in scopes {
        let out = run(&invocation(scope.as_deref(), features))?;
        let outcome = uncut(&out, root)?;
        // A failure nothing was read from carries the tool's own words, which a merge would drop.
        if super::unread(&outcome) {
            return Ok(outcome);
        }
        outcomes.push(outcome);
    }
    // Every package ran, so a failure in one does not hide the failures in the next.
    Ok(merged(outcomes))
}

/// One package's outcome, or an error where its output was cut.
fn uncut(out: &exec::Output, root: &Path) -> Result<Outcome, String> {
    if out.truncated {
        Err("documentation output was truncated, so not every diagnostic was read".into())
    } else {
        Ok(super::verdict(out, root))
    }
}

/// The failures of every package that failed. Where none failed, the warnings of every package.
fn merged(outcomes: Vec<Outcome>) -> Outcome {
    let (passed, failed): (Vec<Outcome>, Vec<Outcome>) =
        outcomes.into_iter().partition(|outcome| outcome.passed);
    let findings = |of: Vec<Outcome>| {
        of.into_iter()
            .flat_map(|outcome| outcome.findings)
            .collect()
    };
    if failed.is_empty() {
        Outcome::noted(findings(passed))
    } else {
        Outcome::failed(findings(failed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(second: &str) -> String {
        format!(
            r#"{{"workspace_members":["first","second"],"packages":[{{"id":"first","targets":[{{"name":"same-name","kind":["bin"]}}]}},{{"id":"second","targets":[{second}]}}]}}"#
        )
    }

    #[test]
    fn duplicate_output_names_are_documented_in_separate_package_invocations() {
        let same = metadata(r#"{"name":"same_name","kind":["bin"]}"#);
        assert_eq!(
            scopes(&same).unwrap(),
            [Some("first".into()), Some("second".into())]
        );
        let other = metadata(r#"{"name":"different","kind":["lib"]}"#);
        assert_eq!(scopes(&other).unwrap(), [None]);
        let excluded = metadata(r#"{"name":"same-name","kind":["bin"],"doc":false}"#);
        assert_eq!(scopes(&excluded).unwrap(), [None]);
        let test = metadata(r#"{"name":"same-name","kind":["test"]}"#);
        assert_eq!(scopes(&test).unwrap(), [None]);
        assert!(scopes("not json").is_err());
    }

    /// A real crate that rustdoc has no warning for passes.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn a_real_crate_rustdoc_does_not_warn_of_passes() {
        let files = [
            ("Cargo.toml", crate::gates::testing::FIXTURE),
            ("src/lib.rs", "//! Docs.\n"),
        ];
        let checked = check(&Ctx::at(&crate::testdir::tree("doc-real", &files)));
        assert_eq!(checked, Ok(Outcome::passed()));
    }

    #[test]
    fn documentation_scopes_keep_all_feature_arguments() {
        let flags = ["--features".to_string(), "testkit".to_string()];
        for (package, scope) in [(None, "--workspace"), (Some("first"), "-p first")] {
            let asked = invocation(package, &flags).join(" ");
            let want = format!("doc --no-deps --keep-going {scope} --features testkit");
            assert_eq!(asked, want, "{scope}");
        }
    }

    #[test]
    fn every_package_is_checked_and_a_failure_never_becomes_a_partial_pass() {
        let scopes = [Some("first".into()), Some("second".into())];
        let calls = std::cell::RefCell::new(Vec::new());
        let run = crate::gates::testing::recorded(&calls, exec::Output::of(Some(0), "", ""));
        assert_eq!(
            checked(Path::new("/w"), &scopes, &[], &run).unwrap(),
            Outcome::passed()
        );
        assert_eq!(
            *calls.borrow(),
            [
                "doc --no-deps --keep-going -p first",
                "doc --no-deps --keep-going -p second"
            ]
        );
        let fail = |_: &[&str]| Ok(exec::Output::of(Some(1), "", "error: fixture failed"));
        assert!(
            !checked(Path::new("/w"), &scopes, &[], &fail)
                .unwrap()
                .passed
        );
        let cut = |_: &[&str]| {
            Ok(exec::Output {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                truncated: true,
            })
        };
        assert!(
            checked(Path::new("/w"), &scopes, &[], &cut)
                .unwrap_err()
                .contains("truncated")
        );
        assert!(
            checked(Path::new("/w"), &scopes, &[], &|_| Err(
                "spawn failed".into()
            ))
            .is_err()
        );
    }

    fn documented(package: &str) -> exec::Output {
        let (code, level) = match package {
            "clean" => (0, "warning"),
            _ => (101, "error"),
        };
        exec::Output::of(
            Some(code),
            "",
            &format!("{level}: unresolved link\n --> src/{package}.rs:7:5\n"),
        )
    }

    /// The false green this answers: the first package to fail ended the check before the rest ran.
    #[test]
    fn every_failing_package_is_listed_and_not_only_the_first() {
        let run = |args: &[&str]| Ok(documented(args.get(4).unwrap()));
        let places = |scopes: &[&str]| {
            let scopes: Vec<Option<String>> = scopes.iter().map(|s| Some((*s).into())).collect();
            let outcome = checked(Path::new("/w"), &scopes, &[], &run).unwrap();
            let files: Vec<String> = outcome.findings.into_iter().map(|f| f.file).collect();
            (outcome.passed, files)
        };
        assert_eq!(
            places(&["first", "clean", "second"]),
            (false, vec!["src/first.rs".into(), "src/second.rs".into()])
        );
        assert_eq!(places(&["clean"]), (true, vec!["src/clean.rs".into()]));
    }

    /// Two failing packages in one workspace run give two findings. The fake cargo, as the real
    /// one does, stops at the first failing package unless it is told `--keep-going`.
    #[test]
    fn one_workspace_run_names_every_failing_package() {
        let cargo = |args: &[&str]| {
            let first = "error: unresolved link\n --> crates/a/src/lib.rs:1:5\n";
            let rest = args
                .contains(&"--keep-going")
                .then_some("error: unresolved link\n --> crates/b/src/lib.rs:2:5\n");
            let said = format!("{first}{}", rest.unwrap_or_default());
            Ok(exec::Output::of(Some(101), "", &said))
        };
        let outcome = checked(Path::new("/w"), &[None], &[], &cargo).unwrap();
        let files: Vec<String> = outcome.findings.into_iter().map(|f| f.file).collect();
        assert!(!outcome.passed);
        assert_eq!(files, ["crates/a/src/lib.rs", "crates/b/src/lib.rs"]);
    }

    #[test]
    fn a_failure_nothing_was_read_from_ends_the_check_with_the_words_of_the_tool() {
        let calls = std::cell::Cell::new(0);
        let run = |_: &[&str]| {
            calls.set(calls.get() + 1);
            Ok(exec::Output::of(Some(101), "", "error: could not compile"))
        };
        let scopes = [Some("first".into()), Some("second".into())];
        let outcome = checked(Path::new("/w"), &scopes, &[], &run).unwrap();
        assert_eq!((outcome.passed, outcome.findings.len()), (false, 0));
        assert_eq!(outcome.said.as_deref(), Some("error: could not compile"));
        assert_eq!(calls.get(), 1);
    }
}
