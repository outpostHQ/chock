//! Where a gate runs: from a step on, as one word says it, or at only the steps a list names.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::project::config::Stage;

/// The steps that run a gate: a word such as `"push"` names the first step, and each later step runs
/// it too; a list such as `["commit"]` names the steps alone. `manual` is no step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placed {
    /// This step and each later one.
    From(Stage),
    /// Only these steps, each once, in the order they run.
    At(Vec<Stage>),
}

/// The steps a hook or a CI job runs. `manual` is none of them.
const STEPS: [Stage; 3] = [Stage::Commit, Stage::Push, Stage::Ci];

impl Placed {
    /// Whether this step runs the gate. `manual` is no step, so it runs nothing.
    #[must_use]
    pub fn runs_at(&self, step: Stage) -> bool {
        step != Stage::Manual
            && match self {
                Placed::From(first) => *first <= step,
                Placed::At(steps) => steps.contains(&step),
            }
    }

    /// The steps that run the gate, from the first.
    #[must_use]
    pub fn steps(&self) -> Vec<Stage> {
        STEPS
            .into_iter()
            .filter(|step| self.runs_at(*step))
            .collect()
    }

    /// The first step that runs the gate, or `manual` where no step does.
    #[must_use]
    pub fn first(&self) -> Stage {
        self.steps().first().copied().unwrap_or(Stage::Manual)
    }

    /// The same steps less CI, for a gate whose tool CI cannot install.
    #[must_use]
    pub fn without_ci(self) -> Self {
        if self.runs_at(Stage::Ci) {
            let mut steps = self.steps();
            steps.retain(|step| *step != Stage::Ci);
            Placed::At(steps)
        } else {
            self
        }
    }

    /// The steps joined by commas, or `manual` where no step runs the gate.
    #[must_use]
    pub fn name(&self) -> String {
        let names: Vec<&str> = self.steps().iter().map(|step| step.name()).collect();
        if names.is_empty() {
            Stage::Manual.name().to_string()
        } else {
            names.join(",")
        }
    }

    /// What `chock stage` was given: one word, or steps joined by commas.
    /// # Errors
    /// The text names a word that is not a stage, no stage at all, or `manual` beside a step.
    pub fn named(text: &str) -> Result<Self, String> {
        if text.contains(',') {
            Self::only(text)
        } else {
            stage(text).map(Placed::From)
        }
    }

    /// The steps `text` names, joined by commas; one word names that step alone, as `--only` asks.
    /// # Errors
    /// As `named`.
    pub fn only(text: &str) -> Result<Self, String> {
        listed(text.split(','))
    }
}

/// The stage a word names.
fn stage(word: &str) -> Result<Stage, String> {
    Stage::named(word).ok_or_else(|| {
        format!("`{word}` is not a stage; the stages are commit, push, ci and manual")
    })
}

/// The steps a list names, each once and in the order they run. `manual` stands alone.
fn listed<'a>(words: impl IntoIterator<Item = &'a str>) -> Result<Placed, String> {
    let mut steps = words
        .into_iter()
        .map(stage)
        .collect::<Result<Vec<_>, _>>()?;
    steps.sort();
    steps.dedup();
    match steps.as_slice() {
        [] => Err("name a stage: commit, push, ci or manual".to_string()),
        [Stage::Manual] => Ok(Placed::From(Stage::Manual)),
        named if named.contains(&Stage::Manual) => {
            Err("`manual` is no step, so it cannot go with another".to_string())
        }
        _ => Ok(Placed::At(steps)),
    }
}

impl Serialize for Placed {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Placed::From(first) => serializer.serialize_str(first.name()),
            Placed::At(steps) => serializer.collect_seq(steps.iter().map(|step| step.name())),
        }
    }
}

/// A word or a list, as the config holds them.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Word(String),
    Steps(Vec<String>),
}

impl<'de> Deserialize<'de> for Placed {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let read = match Written::deserialize(deserializer)? {
            Written::Word(word) => stage(&word).map(Placed::From),
            Written::Steps(words) => listed(words.iter().map(String::as_str)),
        };
        read.map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Stage; 4] = Stage::ALL;

    fn runs(placed: &Placed) -> Vec<bool> {
        ALL.iter().map(|step| placed.runs_at(*step)).collect()
    }

    /// A word runs the gate at its step and at each later one; a list runs it at its steps alone.
    #[test]
    fn a_word_runs_from_its_step_on_and_a_list_runs_at_its_steps_alone() {
        let cases = [
            (
                Placed::From(Stage::Commit),
                [true, true, true, false],
                "commit,push,ci",
            ),
            (
                Placed::From(Stage::Push),
                [false, true, true, false],
                "push,ci",
            ),
            (Placed::From(Stage::Ci), [false, false, true, false], "ci"),
            (Placed::From(Stage::Manual), [false; 4], "manual"),
            (
                Placed::At(vec![Stage::Commit]),
                [true, false, false, false],
                "commit",
            ),
            (
                Placed::At(vec![Stage::Push]),
                [false, true, false, false],
                "push",
            ),
            (
                Placed::At(vec![Stage::Commit, Stage::Ci]),
                [true, false, true, false],
                "commit,ci",
            ),
            (Placed::At(Vec::new()), [false; 4], "manual"),
        ];
        for (placed, steps, name) in cases {
            assert_eq!(
                (runs(&placed), placed.name()),
                (steps.to_vec(), name.to_string())
            );
            let first = ALL
                .into_iter()
                .zip(steps)
                .find_map(|(step, runs)| runs.then_some(step));
            assert_eq!(placed.first(), first.unwrap_or(Stage::Manual), "{name}");
        }
    }

    /// One word keeps its meaning; commas or `--only` name the steps themselves.
    #[test]
    fn what_stage_is_given_is_a_word_or_the_steps_themselves() {
        assert_eq!(Placed::named("push"), Ok(Placed::From(Stage::Push)));
        assert_eq!(Placed::only("push"), Ok(Placed::At(vec![Stage::Push])));
        let both = Placed::At(vec![Stage::Commit, Stage::Ci]);
        assert_eq!(
            Placed::named("ci,commit,ci"),
            Ok(both),
            "in order, each once"
        );
        assert_eq!(Placed::only("manual"), Ok(Placed::From(Stage::Manual)));
        let not = "`later` is not a stage; the stages are commit, push, ci and manual";
        assert_eq!(Placed::named("later"), Err(not.to_string()));
        assert_eq!(
            Placed::named("commit,later"),
            Err(not.to_string()),
            "a list too"
        );
        let alone = "`manual` is no step, so it cannot go with another".to_string();
        assert_eq!(Placed::named("manual,ci"), Err(alone));
        assert_eq!(
            listed([]),
            Err("name a stage: commit, push, ci or manual".to_string())
        );
    }

    /// CI leaves only the steps it took; a gate that ran in CI alone then runs at no step.
    #[test]
    fn a_gate_ci_cannot_run_keeps_its_other_steps() {
        let commit = Placed::From(Stage::Commit).without_ci();
        assert_eq!(commit, Placed::At(vec![Stage::Commit, Stage::Push]));
        assert_eq!(Placed::From(Stage::Ci).without_ci().steps(), []);
        let local = Placed::At(vec![Stage::Push]);
        assert_eq!(local.clone().without_ci(), local, "nothing to take");
    }

    #[test]
    fn the_config_holds_a_word_or_a_list_and_reads_back_what_it_wrote() {
        for placed in [
            Placed::From(Stage::Ci),
            Placed::At(vec![Stage::Commit, Stage::Push]),
        ] {
            let text = serde_json::to_string(&placed).unwrap();
            assert_eq!(
                serde_json::from_str::<Placed>(&text).unwrap(),
                placed,
                "{text}"
            );
        }
        assert_eq!(
            serde_json::to_string(&Placed::From(Stage::Ci)).unwrap(),
            r#""ci""#
        );
        let read = |text: &str| serde_json::from_str::<Placed>(text).map_err(|e| e.to_string());
        assert_eq!(
            read(r#"["push","commit"]"#),
            Ok(Placed::At(vec![Stage::Commit, Stage::Push]))
        );
        assert!(
            read(r#"["soon"]"#)
                .unwrap_err()
                .contains("`soon` is not a stage")
        );
        assert!(read("[]").unwrap_err().contains("name a stage"));
        assert!(read("3").is_err(), "a number is neither a word nor a list");
    }
}
