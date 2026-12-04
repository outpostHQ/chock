//! The walk from every target root along each `mod`, `#[path]` and `include!`.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

use super::walk::reaches;
use super::{Decl, Reach, Site, Tree, WAIVER, normalise};
use crate::gates::source::targets::join;
use crate::project;
use crate::run::report::Finding;

/// Follows each `mod`, `#[path]` and `include!` from every target root of `crates`.
pub(super) fn walked(tree: &Tree, crates: &[String]) -> Result<Reach, String> {
    let mut reach = Reach::default();
    let mut queue: VecDeque<Site> = crates
        .iter()
        .flat_map(|dir| roots(tree, dir))
        .map(|path| Site {
            base: base_dir(&path, Role::CrateRoot),
            path,
        })
        .collect();

    while let Some(site) = queue.pop_front() {
        let held = tree.0.get_key_value(site.path.as_str());
        if !reach.reached.insert(site.path) {
            continue;
        }
        let Some((path, Some(src))) = held else {
            continue;
        };
        if src.contains(WAIVER) {
            reach.waived.push(site.base);
            continue;
        }
        let read = reaches(src, &site.base, &beside(path));
        let Some(found) = super::super::parsed(read, path, crates, || pulled_in(tree, path))?
        else {
            continue;
        };
        for (decl, reportable) in found.declarations() {
            let named = sites(tree, decl);
            if named.is_empty() && reportable {
                reach.absent.push(absent(path, decl));
            }
            queue.extend(named);
        }
        queue.extend(found.spliced);
    }
    Ok(reach)
}

/// A blocker: `cargo fmt --all` aborts on a `mod` with no file, breaking every commit hook.
fn absent(owner: &str, decl: &Decl) -> Finding {
    let looked_for = if decl.redirects.is_empty() {
        format!("{} or {}", flat(decl), nested(decl))
    } else {
        decl.redirects.join(" or ")
    };
    Finding::at(owner, &format!("names no file — looked for {looked_for}"))
        .line(decl.line)
        .item(&decl.name)
}

/// Whether another file in the tree `include!`s this one, matched by file name.
fn pulled_in(tree: &Tree, path: &str) -> bool {
    let read = tree
        .0
        .iter()
        .filter_map(|(at, src)| Some((at.as_str(), src.as_deref()?)));
    project::included_elsewhere(read, path)
}

/// Every file cargo compiles as a crate root of its own: the library, the build script, and each
/// binary, integration test, example and benchmark target.
fn roots(tree: &Tree, dir: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for name in ["src/lib.rs", "src/main.rs", "build.rs"] {
        let path = join(dir, name);
        if tree.has(&path) {
            out.insert(path);
        }
    }
    for holder in ["src/bin", "tests", "examples", "benches"] {
        let holder = join(dir, holder);
        out.extend(
            tree.paths()
                .filter_map(|path| Some((path, project::under(path, &holder)?)))
                .filter(|(_, rest)| is_target(rest))
                .map(|(path, _)| path.to_string()),
        );
    }
    out.extend(manifest_targets(tree, dir));
    out
}

/// A target directory holds one root per `x.rs` and one per `x/main.rs`; anything deeper is a
/// module of one of those, not a target of its own.
fn is_target(rest: &str) -> bool {
    match rest.split_once('/') {
        None => Path::new(rest).extension().is_some_and(|ext| ext == "rs"),
        Some((_, tail)) => tail == "main.rs",
    }
}

/// Every `path = "…rs"` a manifest names, in any table. Over-collecting can only excuse a file,
/// never accuse one.
fn manifest_targets(tree: &Tree, dir: &str) -> Vec<String> {
    // A manifest that is not UTF-8 names no target.
    let manifest = tree.get(&join(dir, "Cargo.toml")).unwrap_or_default();
    manifest
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("path")?;
            rest.starts_with([' ', '=']).then_some(rest)
        })
        .filter_map(quoted)
        .filter(|value| Path::new(value).extension().is_some_and(|ext| ext == "rs"))
        .map(|value| normalise(&join(dir, &value)))
        .collect()
}

/// The first double-quoted run in a line.
fn quoted(text: &str) -> Option<String> {
    let (_, rest) = text.split_once('"')?;
    let (inside, _) = rest.split_once('"')?;
    Some(inside.to_string())
}

/// Where each of a declaration's files sends the walk next.
fn sites(tree: &Tree, decl: &Decl) -> Vec<Site> {
    resolve(tree, decl)
        .into_iter()
        .map(|path| Site {
            base: base_dir(&path, Role::Module),
            path,
        })
        .collect()
}

/// Every file a declaration names that the tree holds. `x.rs` is tried before `x/mod.rs`, the order
/// rustc resolves them in; a `cfg_attr` redirect names one file per target, so all of them count.
fn resolve(tree: &Tree, decl: &Decl) -> Vec<String> {
    if !decl.redirects.is_empty() {
        return decl
            .redirects
            .iter()
            .filter(|path| tree.has(path))
            .cloned()
            .collect();
    }
    [flat(decl), nested(decl)]
        .into_iter()
        .find(|path| tree.has(path))
        .into_iter()
        .collect()
}

fn flat(decl: &Decl) -> String {
    normalise(&join(&decl.dir, &format!("{}.rs", decl.name)))
}

fn nested(decl: &Decl) -> String {
    normalise(&join(&decl.dir, &format!("{}/mod.rs", decl.name)))
}

/// What a source file is to its crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// A target root, such as `src/lib.rs` or `src/main.rs`.
    CrateRoot,
    /// A module file that a `mod` declaration reaches.
    Module,
}

/// Where a file's children live. A crate root and a `mod.rs` share their own directory; every other
/// module file owns the directory named after it.
pub(super) fn base_dir(path: &str, role: Role) -> String {
    if role == Role::CrateRoot || stem(path) == "mod" {
        return beside(path);
    }
    path.trim_suffix(".rs").to_string()
}

/// The directory the file itself sits in, which is the anchor a top-level `#[path]` resolves from.
fn beside(path: &str) -> String {
    path.rsplit_once('/')
        .map_or(String::new(), |(dir, _)| dir.to_string())
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.trim_suffix(".rs")
}
