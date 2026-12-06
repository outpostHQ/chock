//! What `cargo metadata` says about a workspace: one set of types every gate reads it through.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

/// The whole answer of `cargo metadata`, as far as a gate reads it.
#[derive(Debug, Default, Deserialize)]
pub struct Metadata {
    /// The directory that holds the workspace's root `Cargo.toml`.
    #[serde(default)]
    pub workspace_root: String,
    /// Where cargo builds: `CARGO_TARGET_DIR`, the cargo config, or the root's `target`.
    #[serde(default)]
    pub target_directory: String,
    /// The package id of each workspace member.
    #[serde(default)]
    pub workspace_members: Vec<String>,
    /// Every package in the dependency graph, the members included.
    pub packages: Vec<Package>,
}

impl Metadata {
    /// The answer `cargo metadata` printed as `json`.
    /// # Errors
    /// When `json` is not such an answer.
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json)
            .map_err(|e| format!("cargo metadata produced something unreadable: {e}"))
    }

    /// What `cargo metadata --no-deps` says of the workspace at `root`.
    /// # Errors
    /// When cargo cannot run or fails, or prints something unreadable.
    pub fn of(root: &std::path::Path) -> Result<Self, String> {
        Self::parse(&super::metadata(root)?)
    }

    /// Workspace members and their directories, deepest first so a nested member claims its files.
    #[must_use]
    pub fn owners(&self, root: &Path) -> Vec<(String, &Package)> {
        let mut members: Vec<(String, &Package)> = (self.packages.iter())
            .filter(|package| self.workspace_members.contains(&package.id))
            .filter_map(|package| Some((package.dir(root)?, package)))
            .collect();
        members.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.len()));
        members
    }
}

/// One package: a workspace member or a dependency.
#[derive(Debug, Default, Deserialize)]
pub struct Package {
    /// The id that `workspace_members` and the dependency graph name it by.
    pub id: String,
    /// The name its `Cargo.toml` gives it.
    #[serde(default)]
    pub name: String,
    /// The path of its `Cargo.toml`.
    #[serde(default)]
    pub manifest_path: String,
    /// Each feature, with the features and dependencies it turns on.
    #[serde(default)]
    pub features: BTreeMap<String, Vec<String>>,
    /// The dependencies its `Cargo.toml` declares.
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    /// Its library, binaries, tests, examples, benches and build script.
    #[serde(default)]
    pub targets: Vec<Target>,
    /// The Rust release its `rust-version` promises, as Cargo wrote it.
    #[serde(default)]
    pub rust_version: Option<String>,
    /// The registries it may go to; `Some(vec![])` is `publish = false`.
    #[serde(default)]
    pub publish: Option<Vec<String>>,
}

impl Package {
    /// The package directory relative to the root, or `None` when the package lies outside it.
    #[must_use]
    pub fn dir(&self, root: &Path) -> Option<String> {
        let manifest = super::relative(root, Path::new(&self.manifest_path));
        if manifest.starts_with('/') {
            return None;
        }
        super::crate_dir(&manifest)
    }
}

/// One dependency as a `Cargo.toml` declares it.
#[derive(Debug, Default, Deserialize)]
pub struct Dependency {
    /// The name of the package it asks for.
    pub name: String,
    /// The version requirement, such as `^1.0`.
    #[serde(default)]
    pub req: String,
    /// Where it comes from, such as a registry; `None` for a path dependency.
    #[serde(default)]
    pub source: Option<String>,
    /// The name the code uses for it, where `package = "..."` renames it.
    #[serde(default)]
    pub rename: Option<String>,
    /// Whether only a feature turns it on.
    #[serde(default)]
    pub optional: bool,
    /// `None` for a normal dependency, else `dev` or `build`.
    #[serde(default)]
    pub kind: Option<String>,
    /// The features of it that this dependency turns on.
    #[serde(default)]
    pub features: Vec<String>,
    /// Whether it keeps the default features of the package.
    #[serde(default)]
    pub uses_default_features: bool,
}

impl Dependency {
    /// The name the manifest and its features use: the rename when there is one.
    #[must_use]
    pub fn key(&self) -> &str {
        self.rename.as_deref().unwrap_or(&self.name)
    }
}

/// One target of a package, such as its library or a test. A key cargo leaves out is empty.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Target {
    /// The target's name, such as the binary's or the test file's.
    pub name: String,
    /// What it builds, such as `lib`, `bin`, `test` or `custom-build`.
    pub kind: Vec<String>,
    /// The features it needs before cargo builds it.
    #[serde(rename = "required-features")]
    pub required_features: Vec<String>,
    /// cargo omits `doc` for a target rustdoc documents, which is every one not opted out.
    #[serde(default = "documented")]
    pub doc: bool,
}

fn documented() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_that_is_no_answer_of_cargo_metadata_is_refused_by_name() {
        let refused = Metadata::parse(r#"{"packages": 3}"#).unwrap_err();
        assert!(
            refused.starts_with("cargo metadata produced something unreadable: "),
            "{refused}"
        );
    }

    #[test]
    fn a_field_cargo_leaves_out_takes_its_default_and_doc_defaults_to_documented() {
        let read: Metadata = serde_json::from_str(
            r#"{"packages":[{"id":"a","targets":[{"name":"a","kind":["lib"]}],
               "dependencies":[{"name":"serde","kind":"dev"}]}]}"#,
        )
        .unwrap();
        let package = read.packages.first().unwrap();
        assert_eq!((package.id.as_str(), package.publish.clone()), ("a", None));
        let target = package.targets.first().unwrap();
        assert_eq!(target.kind, ["lib"]);
        assert!(target.doc);
        let dependency = package.dependencies.first().unwrap();
        assert_eq!(dependency.kind.as_deref(), Some("dev"));
        assert_eq!(read.workspace_members, Vec::<String>::new());
    }
}
