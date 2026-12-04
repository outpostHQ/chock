//! The `manifest` gate: every dependency names an immutable version or revision. Existing unpinned
//! ones are debt keyed by package and dependency, so accepting one cannot hide a new one.

use crate::project::workspace::{Dependency, Metadata};

use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Inspection, Kind};

/// Counts the dependencies whose version or revision can still move.
pub const GATE: Gate = Gate::new(
    "manifest",
    Group::Quality,
    Kind::Debt {
        inspect,
        unit: "unpinned dependency declaration(s)",
    },
    "every dependency names an immutable version or revision",
)
.reading(Reads::cargo("manifest-v1"));

const MANIFEST: &str = "Cargo.toml";

fn inspect(ctx: &Ctx) -> Result<Inspection, String> {
    faults(&crate::project::metadata(&ctx.root)?).map(Inspection::debt)
}

/// The unpinned dependencies of workspace members, read from `cargo metadata` rather than the TOML
/// so inline tables, `[dependencies.x]` sections and workspace inheritance arrive resolved.
/// # Errors
/// Returns `Err` when the `cargo metadata` text does not parse.
pub fn faults(metadata_json: &str) -> Result<Vec<Finding>, String> {
    let metadata = Metadata::parse(metadata_json)?;
    let mut found = Vec::new();
    // A transitive dependency's manifest is not this project's to fix.
    for package in super::members(&metadata) {
        for dependency in &package.dependencies {
            if let Some(problem) = fault_in(dependency) {
                found.push(Finding::at(MANIFEST, &problem).item(&format!(
                    "{}: {}",
                    package.name,
                    dependency.key()
                )));
            }
        }
    }
    Ok(found)
}

fn fault_in(dependency: &Dependency) -> Option<String> {
    let source = dependency.source.as_deref().unwrap_or_default();
    if source.starts_with("git+") && !pinned_to_a_revision(source) {
        return Some(format!(
            "git dependency \"{}\" names no full commit revision, and a branch or tag can be force-pushed",
            dependency.key()
        ));
    }
    if source.starts_with("registry+") && dependency.req == "*" {
        return Some(format!(
            "registry dependency \"{}\" accepts any version, so two machines can resolve it differently",
            dependency.key()
        ));
    }
    None
}

/// True when a git source's only query parameter is `rev` holding a full 40-character hash. A short
/// rev is ambiguous, and a branch beside it can move.
#[must_use]
pub fn pinned_to_a_revision(source: &str) -> bool {
    let Some((_, query_and_fragment)) = source.split_once('?') else {
        return false;
    };
    let query = query_and_fragment.split('#').next().unwrap_or_default();
    // A second parameter leaves its `&` in the revision, which then is not a hash.
    let Some(("rev", revision)) = query.split_once('=') else {
        return false;
    };
    revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REV: &str = "0123456789abcdef0123456789abcdef01234567";

    fn metadata(dependencies: &str) -> String {
        format!(
            r#"{{"packages":[{{"id":"me","name":"demo","dependencies":[{dependencies}]}}],
               "workspace_members":["me"]}}"#
        )
    }

    fn dep(name: &str, req: &str, source: &str) -> String {
        format!(r#"{{"name":"{name}","req":"{req}","source":"{source}"}}"#)
    }

    /// A full revision and a real requirement pass; a path dependency carries no source, and a
    /// package outside the workspace is not this project's, so neither is judged.
    #[test]
    fn a_git_dependency_pinned_to_a_full_revision_passes() {
        let crates_io = dep("x", "*", "registry+https://crates.io");
        let package = format!(r#"{{"id":"other","name":"vendored","dependencies":[{crates_io}]}}"#);
        let outside = format!(r#"{{"packages":[{package}],"workspace_members":["me"]}}"#);
        let pinned = dep(
            "x",
            "*",
            &format!("git+https://example.com/x?rev={REV}#{REV}"),
        );
        let real = dep("x", "^1.2", "registry+https://crates.io");
        let path = r#"{"name":"x","req":"*","source":null}"#;
        for text in [metadata(&pinned), metadata(&real), metadata(path), outside] {
            assert_eq!(faults(&text).unwrap(), vec![], "{text}");
        }
    }

    /// A git dependency on a branch, or with no query at all, names no revision that stays put.
    #[test]
    fn a_git_dependency_on_a_branch_is_reported() {
        let why = "names no full commit revision, and a branch or tag can be force-pushed";
        for source in [
            "git+https://example.com/x?branch=main#abc",
            "git+https://example.com/x",
        ] {
            let found = faults(&metadata(&dep("x", "^1", source))).unwrap();
            let said = [format!("Cargo.toml: demo: x: git dependency \"x\" {why}")];
            assert_eq!(Finding::rendered(&found), said, "{source}");
        }
    }

    /// A short revision, one that is not hexadecimal, and one beside a branch, which moves, are
    /// each no pin.
    #[test]
    fn a_revision_alongside_a_branch_is_not_a_pin_because_the_branch_moves() {
        let unhex = format!("rev={}", "z".repeat(40));
        let (before, after) = (
            format!("branch=main&rev={REV}"),
            format!("rev={REV}&branch=main"),
        );
        for query in ["rev=0123456", &unhex, &before, &after] {
            let source = format!("git+https://e.com/x?{query}");
            assert!(!pinned_to_a_revision(&source), "{source}");
        }
    }

    #[test]
    fn a_registry_dependency_accepting_any_version_is_reported() {
        let found = faults(&metadata(&dep("x", "*", "registry+https://crates.io"))).unwrap();
        let shown = found.first().unwrap().render();
        assert!(shown.contains("accepts any version"), "{found:?}");
    }

    #[test]
    fn a_renamed_dependency_is_reported_under_the_name_the_manifest_uses() {
        let text = metadata(
            r#"{"name":"real","req":"*","source":"registry+https://crates.io","rename":"alias"}"#,
        );
        let found = faults(&text).unwrap();
        assert_eq!(found.first().unwrap().item.as_deref(), Some("demo: alias"));
    }

    #[test]
    fn every_offending_dependency_is_reported_not_only_the_first() {
        let text = metadata(&format!(
            "{},{}",
            dep("a", "*", "registry+https://crates.io"),
            dep("b", "^1", "git+https://e.com/b?branch=main")
        ));
        let found = faults(&text).unwrap();
        assert_eq!(crate::gates::testing::items(&found), ["demo: a", "demo: b"]);
    }

    #[test]
    fn declared_dependency_debt_has_stable_keys_without_a_line_number() {
        let text = metadata(&dep("unpinned", "*", "registry+https://crates.io"));
        let inspected = Inspection::debt(faults(&text).unwrap());
        assert_eq!(inspected.blockers, Vec::new());
        let item = inspected.debt.first().and_then(|it| it.item.as_deref());
        assert_eq!(item, Some("demo: unpinned"));
        assert_eq!(GATE.counts_in(), Some("unpinned dependency declaration(s)"));
    }

    #[test]
    fn manifest_metadata_that_is_not_json_is_refused_rather_than_read_as_clean() {
        assert!(faults("not json").is_err());
    }
}
