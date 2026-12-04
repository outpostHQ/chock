//! Whether a workflow names the code it runs by an identifier its owner cannot move: a full commit
//! SHA for an action or a reusable workflow, a `sha256` digest for a container image.

/// How a `uses:` value names the code a step or a job runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pin {
    /// `$/path`: the same repository at the running commit; `./path`: the checked-out workspace.
    Local,
    /// `owner/repo[/path]@` and 40 hexadecimal digits: one commit.
    Commit,
    /// `docker://image@sha256:` and 64 hexadecimal digits: one image.
    Digest,
    /// A tag, a branch, a short SHA or any other name that its owner can point at new code.
    Movable,
}

/// How `uses` names its code.
pub(super) fn action(uses: &[u8]) -> Pin {
    if uses.starts_with(b"./") || uses.starts_with(b"$/") {
        return Pin::Local;
    }
    if let Some(reference) = uses.strip_prefix(b"docker://") {
        return if image(reference) {
            Pin::Digest
        } else {
            Pin::Movable
        };
    }
    match after_last_at(uses) {
        Some(version) if hex(version, 40) => Pin::Commit,
        _ => Pin::Movable,
    }
}

/// Whether a container `image` names one image by its `sha256` digest.
pub(super) fn image(reference: &[u8]) -> bool {
    after_last_at(reference)
        .and_then(|version| version.strip_prefix(b"sha256:"))
        .is_some_and(|digits| hex(digits, 64))
}

/// What follows the last `@`, when a name stands before it.
fn after_last_at(value: &[u8]) -> Option<&[u8]> {
    match value.iter().rposition(|&byte| byte == b'@') {
        Some(at) if at > 0 => at.checked_add(1).and_then(|next| value.get(next..)),
        _ => None,
    }
}

/// Whether `digits` is exactly `count` hexadecimal digits.
fn hex(digits: &[u8], count: usize) -> bool {
    digits.len() == count && digits.iter().all(u8::is_ascii_hexdigit)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{DIGEST, SHA};
    use super::*;

    fn pin(uses: &str) -> Pin {
        action(uses.as_bytes())
    }

    /// A full commit sha pins an action or a reusable workflow, and only a digest pins a docker
    /// action; a path in the same repository is local, and a tag, branch or short sha can move.
    #[test]
    fn a_full_commit_sha_pins_an_action_and_a_reusable_workflow() {
        let (short, near) = (SHA.get(..7).unwrap(), SHA.get(..39).unwrap());
        let cases = [
            (format!("actions/checkout@{SHA}"), Pin::Commit),
            (
                format!("org/repo/.github/workflows/build.yml@{SHA}"),
                Pin::Commit,
            ),
            (
                format!("org/repo/sub/dir@{}", SHA.to_uppercase()),
                Pin::Commit,
            ),
            ("actions/checkout@v4".into(), Pin::Movable),
            ("cargo-bins/cargo-binstall@main".into(), Pin::Movable),
            (format!("actions/checkout@{short}"), Pin::Movable),
            (format!("actions/checkout@{SHA}0"), Pin::Movable),
            (format!("actions/checkout@{near}g"), Pin::Movable),
            ("actions/checkout".into(), Pin::Movable),
            (format!("@{SHA}"), Pin::Movable),
            ("./.github/actions/setup".into(), Pin::Local),
            ("$/.github/actions/setup".into(), Pin::Local),
            ("$/.github/workflows/build.yml".into(), Pin::Local),
            ("$.github/actions/setup@v1".into(), Pin::Movable),
            (format!("docker://alpine@{DIGEST}"), Pin::Digest),
            ("docker://alpine:3.20".into(), Pin::Movable),
            (format!("docker://alpine:3.20@{DIGEST}"), Pin::Digest),
        ];
        for (uses, want) in cases {
            assert_eq!(pin(&uses), want, "{uses}");
        }
    }

    #[test]
    fn an_image_pins_only_by_a_whole_sha256_digest() {
        assert!(image(format!("ghcr.io/org/image@{DIGEST}").as_bytes()));
        assert!(!image(b"node:20"));
        assert!(!image(
            format!("node@{}", DIGEST.get(..70).unwrap()).as_bytes()
        ));
        assert!(!image(
            format!("node@sha512:{}", DIGEST.get(7..).unwrap()).as_bytes()
        ));
        assert!(!image(DIGEST.as_bytes()));
    }
}
