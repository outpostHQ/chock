//! The `wiring` gate: reports gates that would pass on this tree but are switched off.

use crate::project::config::Config;
use crate::run::baseline::Baseline;
use crate::run::report::{Finding, Verdict};
use crate::run::{self, Ctx, Gate, Group, Kind, Outcome};

/// Fails a default gate that is off where it would pass on this tree.
pub const GATE: Gate = Gate::new(
    "wiring",
    Group::Setup,
    Kind::Binary(check),
    "every gate that would pass on this tree, and is not opt-in, is switched on",
);

fn check(ctx: &Ctx) -> Result<Outcome, String> {
    let Some(config) =
        crate::project::document::read::<Config>(&ctx.root).map_err(|e| e.to_string())?
    else {
        return Err(format!(
            "no {} — run `chock init --local`",
            crate::project::config::FILE
        ));
    };
    let found = unwired(&config, ctx, &|gate, ctx| run::run_one(gate, ctx).verdict);
    if found.is_empty() {
        return Ok(Outcome::passed());
    }
    Ok(Outcome::failed(found))
}

/// The gates `unwired` names at `root` in the context a run builds, so `init` switches on what
/// this gate would refuse. None where `wiring` is off: there the choice is the project's.
pub(crate) fn passing_and_off(root: &std::path::Path, config: &Config) -> Vec<String> {
    if !config.is_on(GATE.name) {
        return Vec::new();
    }
    unwired(
        config,
        &Ctx {
            vcs: crate::project::vcs::holding(root, Some(config)),
            root: root.to_path_buf(),
            baseline: Baseline::of(root),
            ..Ctx::from_config(Some(config))
        },
        &|gate, ctx| run::run_one(gate, ctx).verdict,
    )
    .into_iter()
    .filter_map(|finding| finding.item)
    .collect()
}

/// Switched-off gates that would pass. Only gates that need no compile are tried, and not this one.
fn unwired(
    config: &Config,
    ctx: &Ctx,
    verdict: &dyn Fn(&'static Gate, &Ctx) -> Verdict,
) -> Vec<Finding> {
    super::registry()
        .iter()
        .filter(|gate| !gate.builds && gate.name != GATE.name)
        // Opt-in gates are a choice, and several need a tool that cannot be installed everywhere.
        .filter(|gate| !matches!(gate.group, Group::Instrument | Group::OptIn))
        .filter(|gate| !config.is_on(gate.name))
        .filter(|gate| verdict(gate, ctx) == Verdict::Pass)
        .map(|gate| Finding::at("", "passes on this tree and is switched off").item(gate.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `unwired` offers in a scratch tree where the gates `on` are switched on and every
    /// gate it tries ends as `verdict`.
    fn offered(on: &[&str], verdict: Verdict) -> Vec<Finding> {
        let dir = crate::testdir::make("wiring");
        unwired(&Config::of(on.iter().copied()), &Ctx::at(&dir), &|_, _| {
            verdict
        })
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_passes_and_is_switched_off_is_reported_by_name() {
        let names = crate::gates::testing::items(&offered(&["slop"], Verdict::Pass));
        assert!(names.contains(&"modcheck".to_string()), "{names:?}");
        assert!(!names.contains(&"slop".to_string()), "{names:?}");
    }

    /// A failing gate is debt that `init --local` deliberately leaves off, and a gate that could
    /// not run says nothing about the tree.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_would_fail_or_could_not_run_is_not_reported() {
        for verdict in [Verdict::Tripped, Verdict::CannotRun] {
            assert_eq!(offered(&[], verdict), vec![], "{verdict:?}");
        }
    }

    /// A gate that costs a compile, an opt-in gate, and this gate itself.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_costs_a_compile_or_is_a_choice_is_never_offered() {
        let names = crate::gates::testing::items(&offered(&[], Verdict::Pass));
        let expensive = ["test", "lint", "msrv", "codeslop", "binsize"];
        let chosen = ["padding", "hazards", "unreferenced", "history", "miri"];
        for never in expensive.into_iter().chain(chosen).chain([GATE.name]) {
            assert!(!names.contains(&never.to_string()), "{never}: {names:?}");
        }
    }
}
