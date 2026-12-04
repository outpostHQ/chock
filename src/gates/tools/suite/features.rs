//! The configured features that a run of one package keeps. cargo refuses a feature that no
//! selected package can take, so the workspace's whole list stops a run of one package.

use crate::project::workspace::{Dependency, Metadata, Package};

/// The options a run of `packages` passes: `--package` for `--workspace` or `--all`, and each
/// feature list cut to what they can take. The members are read only where there is a list to cut.
pub(super) fn options(
    options: &[String],
    packages: &[String],
    members: impl FnOnce() -> Result<Metadata, String>,
) -> Result<Vec<String>, String> {
    if packages.is_empty() {
        return Ok(options.to_vec());
    }
    let whole = |arg: &&String| matches!(arg.as_str(), "--workspace" | "--all");
    let kept: Vec<String> = options
        .iter()
        .filter(|arg| !whole(arg))
        .map(|arg| some_tests(arg))
        .collect();
    let listed = kept
        .iter()
        .any(|arg| arg.starts_with("--features") || arg == "-F");
    let kept = if listed {
        for_packages(kept, packages, &members()?)
    } else {
        kept
    };
    let named = packages
        .iter()
        .flat_map(|package| ["--package".to_string(), package.clone()]);
    Ok(named.chain(kept).collect())
}

/// A run of some packages may hold no test, though the whole suite must hold one.
fn some_tests(arg: &str) -> String {
    match arg {
        "--no-tests=fail" => "--no-tests=pass".to_string(),
        arg => arg.to_string(),
    }
}

/// `argv` with each feature list cut to what the packages it names with `-p` or `--package` can
/// take: a build of one package refuses the workspace's whole list. Unchanged where it names none.
pub(in crate::gates::tools) fn for_named(
    argv: &[impl AsRef<str>],
    metadata: Option<&Metadata>,
) -> Vec<String> {
    let argv: Vec<String> = argv.iter().map(|word| word.as_ref().to_string()).collect();
    let next = argv.iter().skip(1).map(Some).chain([None]);
    let named: Vec<String> = (argv.iter().zip(next))
        .filter_map(|(word, next)| match word.as_str() {
            "-p" | "--package" => next.cloned(),
            _ => word.strip_prefix("--package=").map(str::to_string),
        })
        .collect();
    // Where it names none, no member is selected and the list stays as it was.
    match metadata {
        Some(metadata) => for_packages(argv, &named, metadata),
        None => argv,
    }
}

/// `options` with each feature list cut to what the members `packages` names, by name or id, can
/// take by cargo's rule; unchanged where no member has a name, so that cargo's error names it.
fn for_packages(options: Vec<String>, packages: &[String], metadata: &Metadata) -> Vec<String> {
    let wanted: Vec<&str> = (packages.iter())
        .map(|package| package.split('@').next().unwrap_or(package))
        .collect();
    let members = &metadata.workspace_members;
    let selected: Vec<&Package> = (metadata.packages.iter())
        .filter(|it| wanted.contains(&it.name.as_str()) || packages.contains(&it.id))
        .filter(|it| members.is_empty() || members.contains(&it.id))
        .collect();
    if selected.is_empty() {
        return options;
    }
    let kept = |list: &str| -> String {
        let named = list.split([',', ' ']).filter(|it| !it.is_empty());
        let taken = named.filter(|it| selected.iter().any(|member| takes(member, it)));
        taken.collect::<Vec<&str>>().join(",")
    };
    let mut narrowed = Vec::new();
    let mut words = options.into_iter();
    while let Some(word) = words.next() {
        if let Some(list) = word.strip_prefix("--features=") {
            narrowed.extend(flagged("--features", &kept(list)));
        } else if matches!(word.as_str(), "--features" | "-F") {
            let list = words.next().unwrap_or_default();
            narrowed.extend(flagged(&word, &kept(&list)));
        } else {
            narrowed.push(word);
        }
    }
    narrowed
}

/// The flag and its list, or nothing where no feature is left: cargo needs no empty list.
fn flagged(flag: &str, list: &str) -> Vec<String> {
    if list.is_empty() {
        return Vec::new();
    }
    vec![flag.to_string(), list.to_string()]
}

/// Whether cargo takes `feature` for `member`: a feature or optional dependency of its own, the
/// same as `member/feat`, or `dep/feat` for a dependency that it declares.
fn takes(member: &Package, feature: &str) -> bool {
    let own = |name: &str| {
        member.features.contains_key(name)
            || (member.dependencies.iter()).any(|dep| dep.optional && in_toml(dep) == name)
    };
    let Some((dep, feat)) = feature.split_once('/') else {
        return own(feature);
    };
    // `dep?/feat` turns `feat` on only where something else turns `dep` on.
    let dep = dep.strip_suffix('?').unwrap_or(dep);
    (member.dependencies.iter()).any(|it| in_toml(it) == dep) || (dep == member.name && own(feat))
}

/// The name a manifest gives a dependency, which a feature uses: its rename, else its package.
fn in_toml(dep: &Dependency) -> &str {
    dep.rename.as_deref().unwrap_or(&dep.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace shaped like corbin's, as `cargo metadata --no-deps` reads it: `corbin` depends
    /// on `corbin-ui`, `corbin-ts` depends on neither, and `corbin-ui` has `test`.
    fn corbin() -> Metadata {
        serde_json::from_str(
            r#"{"workspace_members":["c","ui","ts"],"packages":[
                {"id":"c","name":"corbin","features":{"server":[],"test":[],"content":[]},
                 "dependencies":[{"name":"corbin-ui","kind":null},
                                 {"name":"tokio","rename":"rt","optional":true}]},
                {"id":"ui","name":"corbin-ui","features":{"test":[]},"dependencies":[]},
                {"id":"ts","name":"corbin-ts","features":{"docs":[]},
                 "dependencies":[{"name":"serde","kind":"dev"}]}]}"#,
        )
        .unwrap()
    }

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    const ASKED: &str = "--no-fail-fast --features corbin/server,corbin/test,corbin-ui/test,docs";

    #[test]
    fn one_package_keeps_only_the_features_cargo_lets_through_for_it() {
        let read = corbin();
        let both = "--no-fail-fast --features corbin/server,corbin/test,corbin-ui/test";
        let cases = [
            (ASKED, "corbin-ts", "--no-fail-fast --features docs"),
            (ASKED, "corbin", both),
            (
                ASKED,
                "corbin-ui@0.1.0",
                "--no-fail-fast --features corbin-ui/test",
            ),
            ("-F corbin/server --locked", "corbin-ts", "--locked"),
            (
                "--features=serde/derive,rt",
                "corbin-ts",
                "--features serde/derive",
            ),
            (ASKED, "nowhere", ASKED),
            (
                "--features rt,corbin/rt,rt?/full,x",
                "corbin",
                "--features rt,corbin/rt,rt?/full",
            ),
        ];
        for (asked, package, kept) in cases {
            let narrowed = for_packages(words(asked), &[package.to_string()], &read);
            assert_eq!(narrowed, words(kept), "{asked} under --package {package}");
        }
        let two = ["corbin-ts".to_string(), "corbin-ui".to_string()];
        let kept = "--no-fail-fast --features corbin-ui/test,docs";
        assert_eq!(
            for_packages(words(ASKED), &two, &read),
            words(kept),
            "what either takes"
        );
    }

    /// A build of the packages a command names, by name or by id, takes what they can.
    #[test]
    fn a_command_that_names_its_packages_takes_only_their_features() {
        let read = corbin();
        for (asked, kept) in [
            (
                "doc -p ts --features corbin/server,docs",
                "doc -p ts --features docs",
            ),
            ("build --package=ts -F docs", "build --package=ts -F docs"),
            (
                "test --package ui --features corbin/test",
                "test --package ui",
            ),
            (
                "doc --workspace --features corbin/test",
                "doc --workspace --features corbin/test",
            ),
        ] {
            assert_eq!(
                for_named(&words(asked), Some(&read)),
                words(kept),
                "{asked}"
            );
            assert_eq!(for_named(&words(asked), None), words(asked), "{asked}");
        }
    }

    #[test]
    fn each_package_is_named_and_a_run_of_some_may_find_no_test() {
        let unread = || Err("read the members".to_string());
        let asked = words("--workspace --no-tests=fail --locked");
        let two = ["a".to_string(), "b".to_string()];
        let named = words("--package a --package b --no-tests=pass --locked");
        assert_eq!(options(&asked, &two, unread), Ok(named));
        assert_eq!(
            options(&asked, &[], unread),
            Ok(asked.clone()),
            "the whole suite"
        );
    }
}
