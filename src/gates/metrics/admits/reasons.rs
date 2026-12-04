//! `.chock/escapes.json`: the escapes a person keeps, each listed by its file and its line, with
//! the reason it stays.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::run::report::Finding;

/// The file, from the root of the project.
pub(super) const FILE: &str = ".chock/escapes.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    text: String,
    reason: String,
}

/// Each kept escape as its file and its trimmed line, with the entries left that keep one.
#[derive(Debug, Default)]
pub(super) struct Kept(BTreeMap<(String, String), u64>);

impl Kept {
    /// What the file keeps, and nothing with no file. A file that does not parse, or an entry
    /// without a reason, leaves no escape that can be judged.
    pub(super) fn read(root: &Path) -> Result<Self, String> {
        let entries: Vec<Entry> = crate::gates::metrics::parsed_if_there(root, FILE, |text| {
            serde_json::from_str(text).map_err(|e| format!("{FILE}: {e}"))
        })?;
        let mut kept = Self::default();
        for Entry { path, text, reason } in entries {
            if reason.trim().is_empty() {
                return Err(format!(
                    "{FILE}: the entry for `{path}` that keeps `{text}` gives no reason; write why \
                     the escape stays"
                ));
            }
            let count = kept.0.entry((path, text.trim().to_string())).or_default();
            *count = count.saturating_add(1);
        }
        Ok(kept)
    }

    /// Whether an entry keeps the escape on `line` of `path`. Each entry keeps one escape.
    pub(super) fn take(&mut self, path: &str, line: &str) -> bool {
        match self.0.get_mut(&(path.to_string(), line.trim().to_string())) {
            Some(left) if *left > 0 => {
                *left = left.saturating_sub(1);
                true
            }
            _ => false,
        }
    }

    /// Each entry that kept no escape: its escape is gone, or its line reads otherwise now.
    pub(super) fn unused(self) -> Vec<Finding> {
        let left = self.0.into_iter().filter(|(_, left)| *left > 0);
        let fault = |((path, text), left): ((String, String), u64)| {
            let message = format!(
                "{left} entry(s) for `{path}` keep `{text}`, and no escape there is left for them; \
                 take each one out, or copy the escape's line again"
            );
            Finding::at(FILE, &message)
        };
        left.map(fault).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a tree of `files` keeps.
    fn kept(files: &[(&str, &str)]) -> Result<Kept, String> {
        let held = crate::testdir::Held::tree("gate-admits-reasons", files);
        Kept::read(&held.root)
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_entry_keeps_one_escape_and_one_left_over_is_a_fault() {
        let json = r#"[
            {"path": "a.rs", "text": "  kani::assume(x < 3);", "reason": "bounds the input"},
            {"path": "a.rs", "text": "kani::assume(x < 3);", "reason": "bounds it again"},
            {"path": "b.lean", "text": "axiom c : False", "reason": "gone since"}
        ]"#;
        let mut kept = kept(&[(FILE, json)]).unwrap();
        assert!(kept.take("a.rs", "    kani::assume(x < 3);"));
        assert!(kept.take("a.rs", "kani::assume(x < 3);"));
        assert!(!kept.take("a.rs", "kani::assume(x < 3);"));
        assert!(!kept.take("b.rs", "axiom c : False"));
        let left = "1 entry(s) for `b.lean` keep `axiom c : False`, and no escape there is left for \
                    them; take each one out, or copy the escape's line again";
        assert_eq!(kept.unused(), [Finding::at(FILE, left)]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn no_file_keeps_nothing_and_a_bad_file_or_a_blank_reason_judges_nothing() {
        assert_eq!(kept(&[("a.rs", "")]).unwrap().unused(), []);
        let blank = r#"[{"path": "a.rs", "text": "x", "reason": " "}]"#;
        let refused = kept(&[(FILE, blank)]).unwrap_err();
        assert!(refused.contains("gives no reason"), "{refused}");
        let unknown = r#"[{"path": "a.rs", "text": "x", "reason": "r", "why": "w"}]"#;
        let refused = kept(&[(FILE, unknown)]).unwrap_err();
        assert!(refused.contains("unknown field `why`"), "{refused}");
        assert!(kept(&[(FILE, "{")]).unwrap_err().starts_with(FILE));
        let folder = kept(&[(".chock/escapes.json/a", "")]);
        assert!(folder.unwrap_err().starts_with(FILE));
    }
}
