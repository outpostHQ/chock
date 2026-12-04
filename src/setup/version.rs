//! Reads an installed tool's version: from `cargo install --list` where cargo installed it,
//! otherwise from its `--version` output.

/// A crate's version in `cargo install --list`. Only unindented `<crate> v<version>:` lines count,
/// since the indented lines beneath them name binaries.
#[must_use]
pub fn from_cargo_listing(listing: &str, crate_name: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        if line.starts_with(char::is_whitespace) {
            return None;
        }
        let rest = line.strip_prefix(crate_name)?.strip_prefix(" v")?;
        let version = rest.trim_suffix(':');
        version.split_whitespace().next().map(str::to_string)
    })
}

/// Where cargo's listing says a crate came from: the text in parentheses after its version. A git
/// or a path install has one; a crates.io install has none.
#[must_use]
pub fn source_in_listing<'a>(listing: &'a str, crate_name: &str) -> Option<&'a str> {
    listing.lines().find_map(|line| {
        let rest = line.strip_prefix(crate_name)?.strip_prefix(" v")?;
        let (_, source) = rest.split_once(" (")?;
        source.rsplit_once(')').map(|(source, _)| source)
    })
}

/// The first three-part version in a tool's `--version` output.
#[must_use]
pub fn from_version_output(output: &str) -> Option<String> {
    let mut before = None;
    for (start, next) in output.char_indices() {
        if next.is_ascii_digit()
            && !matches!(before, Some('0'..='9' | '.'))
            && let Some(version) = output.get(start..).and_then(semver_at)
        {
            return Some(version.to_string());
        }
        before = Some(next);
    }
    None
}

/// The `digits.digits.digits` run `text` starts with, or `None` if it starts with no such run.
fn semver_at(text: &str) -> Option<&str> {
    let mut rest = text;
    for component in 0..3 {
        if component > 0 {
            rest = rest.strip_prefix('.')?;
        }
        let after = rest.trim_start_matches(|next: char| next.is_ascii_digit());
        if after.len() == rest.len() {
            return None;
        }
        rest = after;
    }
    // A fourth component cannot be compared against a three-part pin.
    let digit = |after: &str| after.starts_with(|next: char| next.is_ascii_digit());
    if rest.strip_prefix('.').is_some_and(digit) {
        return None;
    }
    text.strip_suffix(rest)
}

/// Two `major.minor.patch` versions in order. `None` where either has another shape, such as a
/// pre-release, since chock cannot tell which of two such pins is the newer.
#[must_use]
pub fn compare(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let parts = |version: &str| {
        let mut each = version.split('.').map(|part| part.parse::<u64>().ok());
        let three = [each.next()??, each.next()??, each.next()??];
        each.next().is_none().then_some(three)
    };
    Some(parts(a)?.cmp(&parts(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "\
cargo-crap v0.4.3:
    cargo-crap
cargo-nextest v0.9.143:
    cargo-nextest
kani-verifier v0.67.0:
    cargo-kani
    kani
";

    #[test]
    fn versions_compare_by_number_and_only_in_three_parts() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        assert_eq!(compare("0.1.0", "0.1.1"), Some(Less));
        assert_eq!(compare("0.10.0", "0.9.9"), Some(Greater));
        assert_eq!(compare("1.2.3", "1.2.3"), Some(Equal));
        for odd in ["0.2.0-beta.1", "1.2", "1.2.3.4", ""] {
            assert_eq!(compare(odd, "0.1.0"), None, "{odd}");
            assert_eq!(compare("0.1.0", odd), None, "{odd}");
        }
    }

    /// A crate the listing holds yields its version; any other name yields nothing.
    #[test]
    fn a_listed_crate_yields_the_version_beside_its_name_and_no_other_name_does() {
        for (name, want, case) in [
            ("cargo-nextest", Some("0.9.143"), "a listed crate"),
            ("cargo-deny", None, "a crate the listing does not hold"),
            ("kani", None, "an indented binary name"),
            ("cargo", None, "a name that only prefixes another"),
        ] {
            assert_eq!(from_cargo_listing(LISTING, name).as_deref(), want, "{case}");
        }
    }

    /// The version in a tool's output is its first number of three whole parts, with no build hash,
    /// date, pre-release or fourth part read into it.
    #[test]
    fn a_tool_s_output_yields_its_first_three_part_version_and_nothing_else() {
        for (said, want) in [
            ("cargo-deny 0.20.2", Some("0.20.2")),
            ("Version: 0.0.2", Some("0.0.2")),
            ("0.9.2", Some("0.9.2")),
            (
                "cargo-nextest 0.9.143 (60fa45f63 2026-08-04)",
                Some("0.9.143"),
            ),
            ("", None),
            ("1.23", None),
            ("0.0.0", Some("0.0.0")),
            ("tool 0.0.0", Some("0.0.0")),
            ("é0.0.0", Some("0.0.0")),
            ("0.0.0é", Some("0.0.0")),
            ("tool 1.2", None),
            ("tool 1.2.3 (abc1234 2026-01-02)", Some("1.2.3")),
            ("built 2026-08-04", None),
            ("tool 1.2.3.4", None),
            ("py3lint 2.0.1", Some("2.0.1")),
            ("command not found", None),
            ("tool 1.2.3.", Some("1.2.3")),
            ("tool 1.2.3.x", Some("1.2.3")),
            ("tool 1.2.3-rc1", Some("1.2.3")),
        ] {
            assert_eq!(from_version_output(said).as_deref(), want, "{said:?}");
        }
        assert_eq!(
            (semver_at("10.0.1 (x)"), semver_at("1.2.3.4")),
            (Some("10.0.1"), None)
        );
        assert_eq!(semver_at("1.x.3"), None, "a part with no digits");
    }
}
