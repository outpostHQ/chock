//! What each member's manifest and sources say about its features, and where the two disagree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;

use crate::project::workspace::{Metadata, Package};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::visit::Visit;

use super::{BUILD_SCRIPT, ENV_PREFIX, Tree};
use crate::gates::metrics::prodlines::{Gathered, parse_rust, visited};
use crate::gates::source::targets::{TARGET_DIRS, join};
use crate::project;
use crate::project::{MANIFEST, crate_dir};
use crate::run::report::Finding;

/// One site where a `cfg` names a feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Site {
    pub(super) feature: String,
    pub(super) line: u32,
}

/// What one package's own sources say about features.
#[derive(Debug, Default)]
struct Read<'t> {
    /// Each feature a `cfg` names, to the first line naming it in each file.
    cfgs: BTreeMap<String, BTreeMap<&'t str, u32>>,
    /// The `CARGO_FEATURE_…` variables this package's build script writes as literals.
    env: BTreeSet<String>,
}

/// Unreferenced and undeclared features of each workspace member. Read from `cargo metadata`, not
/// the TOML, so `dep:` and the features cargo adds for optional dependencies arrive resolved.
pub(super) fn faults(
    root: &Path,
    metadata_json: &str,
    tree: &Tree,
) -> Result<Vec<Finding>, String> {
    let metadata = Metadata::parse(metadata_json)?;
    let members = metadata.owners(root);
    let reads = sources(tree, &members)?;
    let silent = Read::default();
    let mut findings = Vec::new();
    for (dir, package) in &members {
        let read = reads.get(dir.as_str()).unwrap_or(&silent);
        findings.extend(unreferenced(package, read, &join(dir, MANIFEST)));
        findings.extend(undeclared(package, read));
    }
    Finding::sort_by_place(&mut findings);
    Ok(findings)
}

/// Whether another file in the tree `include!`s this one, matched by file name.
fn pulled_in(tree: &Tree, path: &str) -> bool {
    project::included_elsewhere(
        tree.iter().map(|(at, src)| (at.as_str(), src.as_str())),
        path,
    )
}

/// What each member's compiled sources say, in one pass over the tree. A crate file that does not
/// parse stops the gate rather than leaving a feature looking unread.
fn sources<'a, 't>(
    tree: &'t Tree,
    members: &'a [(String, &'a Package)],
) -> Result<BTreeMap<&'a str, Read<'t>>, String> {
    let dirs = homes(tree);
    let mine: BTreeSet<&str> = members.iter().map(|(dir, _)| dir.as_str()).collect();
    let mut reads: BTreeMap<&str, Read<'t>> = BTreeMap::new();
    for (path, src) in tree
        .iter()
        .filter(|(path, _)| Path::new(path).extension().is_some_and(|ext| ext == "rs"))
    {
        let Some((home, script)) = compiled_by(path, &dirs, &mine) else {
            continue;
        };
        let read = reads.entry(home).or_default();
        let parsed = super::super::parsed(cfg_sites(src), path, &dirs, || pulled_in(tree, path));
        let Some(found) = parsed? else {
            continue;
        };
        for site in found {
            let seen = read.cfgs.entry(site.feature).or_default();
            let first = seen.get(path.as_str()).copied().unwrap_or(u32::MAX);
            seen.insert(path.as_str(), first.min(site.line));
        }
        if script {
            read.env.extend(env_names(src));
        }
    }
    Ok(reads)
}

/// Every directory holding a manifest, deepest first. One that is no workspace member still owns
/// its files, which keeps a vendored or excluded crate out of the count.
fn homes(tree: &Tree) -> Vec<String> {
    let mut dirs: Vec<String> = tree.keys().filter_map(|path| crate_dir(path)).collect();
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.len()));
    dirs
}

/// The workspace member cargo compiles this file into, and whether it is that package's build
/// script; `None` when another package owns the file or cargo compiles it nowhere.
fn compiled_by<'a>(
    path: &str,
    dirs: &[String],
    members: &BTreeSet<&'a str>,
) -> Option<(&'a str, bool)> {
    let (home, rest) = dirs
        .iter()
        .find_map(|home| Some((home, project::under(path, home)?)))?;
    let owner = members.get(home.as_str()).copied()?;
    if rest == BUILD_SCRIPT {
        return Some((owner, true));
    }
    let compiled = TARGET_DIRS
        .iter()
        .any(|dir| project::under(rest, dir).is_some());
    compiled.then_some((owner, false))
}

/// Declared features that activate nothing and that nothing reaches. `default` and an optional
/// dependency's implicit feature are exempt.
fn unreferenced(package: &Package, read: &Read<'_>, manifest: &str) -> Vec<Finding> {
    let optional = package.optional();
    let reached = reached(package, read);
    package
        .features
        .iter()
        .filter(|(feature, activates)| {
            feature.as_str() != "default"
                && activates.is_empty()
                && !optional.contains(feature.as_str())
                && !reached.contains(feature.as_str())
        })
        .map(|(feature, _)| {
            let message = "declared but nothing reaches it — no cfg names it, \
                           it activates nothing, and no target requires it";
            Finding::at(manifest, message).item(&format!("{}: {feature}", package.name))
        })
        .collect()
}

/// The features something reaches: a `cfg`, another feature activating it, a target's
/// `required-features`, or a build script reading its `CARGO_FEATURE_` variable.
fn reached<'a>(package: &'a Package, read: &'a Read<'_>) -> BTreeSet<&'a str> {
    let listed = package
        .features
        .values()
        .flatten()
        // `dep:serde` and `serde/derive` name a dependency, not a feature of this manifest.
        .filter(|entry| !entry.contains('/') && !entry.starts_with("dep:"))
        .map(String::as_str);
    let required = package
        .targets
        .iter()
        .flat_map(|target| target.required_features.iter().map(String::as_str));
    let scripted = package
        .features
        .keys()
        .filter(|feature| read.env.contains(&env_name(feature)))
        .map(String::as_str);
    read.cfgs
        .keys()
        .map(String::as_str)
        .chain(listed)
        .chain(required)
        .chain(scripted)
        .collect()
}

/// The build-script variable for a feature: `slow-tests` becomes `CARGO_FEATURE_SLOW_TESTS`.
fn env_name(feature: &str) -> String {
    format!(
        "{ENV_PREFIX}{}",
        feature.to_ascii_uppercase().replace('-', "_")
    )
}

/// `cfg`s naming a feature their package does not declare, so the code behind them never compiles.
/// Reported once per file, at the first site.
fn undeclared(package: &Package, read: &Read<'_>) -> Vec<Finding> {
    let declared = package.declares();
    read.cfgs
        .iter()
        .filter(|(feature, _)| !declared.contains(feature.as_str()))
        .flat_map(|(feature, sites)| {
            sites.iter().map(move |(file, line)| {
                let message = format!(
                    "no [features] entry and no optional dependency of \"{}\" declares it, \
                     so this cfg is never true",
                    package.name
                );
                Finding::at(file, &message).line(*line).item(feature)
            })
        })
        .collect()
}

/// Every feature a `cfg` in one file names. Parsed rather than matched, so a `cfg` in a string or
/// comment names nothing.
pub(super) fn cfg_sites(src: &str) -> Result<Vec<Site>, String> {
    Ok(visited(&parse_rust(src)?, Gathered::<Site>(Vec::new())).0)
}

/// The names of the paths whose tokens are a condition, and how the tokens under any other path
/// are read.
type Reader = (&'static [&'static str], fn(TokenStream, &mut Vec<Site>));

impl<'ast> Visit<'ast> for Gathered<Site> {
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if let syn::Meta::List(list) = &attr.meta {
            self.read(&list.path, &list.tokens, (&["cfg", "cfg_attr"], |_, _| {}));
        }
        syn::visit::visit_attribute(self, attr);
    }

    /// Reads `cfg!(…)` as a condition and scans any other macro body, which `syn` leaves as
    /// tokens, for a `cfg` (`cfg_if!`, `macro_rules!`).
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.read(&mac.path, &mac.tokens, (&["cfg"], gated));
        syn::visit::visit_macro(self, mac);
    }
}

impl Gathered<Site> {
    /// Reads `tokens` as a condition under a path `names` holds, and through `other` under any other.
    fn read(&mut self, path: &syn::Path, tokens: &TokenStream, (names, other): Reader) {
        let condition = names.iter().any(|name| path.is_ident(name));
        let reader = if condition { named } else { other };
        reader(tokens.clone(), &mut self.0);
    }
}

/// Every `feature = "…"` in one condition at any depth; one under `not` still counts as named.
fn named(tokens: TokenStream, out: &mut Vec<Site>) {
    super::each_literal(tokens, "feature", &mut |value, keyed| {
        if keyed {
            out.extend(site_of(value));
        }
    });
}

/// The feature a string literal names, at its line; `None` for a literal of another kind.
fn site_of(value: proc_macro2::Literal) -> Option<Site> {
    let line = u32::try_from(value.span().start().line).unwrap_or(u32::MAX);
    let syn::Lit::Str(text) = syn::Lit::new(value) else {
        return None;
    };
    let feature = text.value();
    Some(Site { feature, line })
}

/// Finds each `cfg` or `cfg_attr` in loose macro tokens and reads its condition.
fn gated(tokens: TokenStream, out: &mut Vec<Site>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        let cfg = matches!(tree, TokenTree::Ident(name) if name == "cfg" || name == "cfg_attr");
        if let TokenTree::Group(group) = tree {
            gated(group.stream(), out);
        } else if cfg && let Some(condition) = condition(&trees, at) {
            named(condition, out);
        }
    }
}

/// The parenthesised condition after a `cfg` ident, stepping over the `!` of the macro form.
fn condition(trees: &[TokenTree], at: usize) -> Option<TokenStream> {
    let next = trees.get(at.wrapping_add(1))?;
    let bang = matches!(next, TokenTree::Punct(bang) if bang.as_char() == '!');
    let holder = if bang {
        trees.get(at.wrapping_add(2))?
    } else {
        next
    };
    let TokenTree::Group(group) = holder else {
        return None;
    };
    (group.delimiter() == Delimiter::Parenthesis).then(|| group.stream())
}

/// Every `CARGO_FEATURE_…` string literal in a build script. Tokens, not the syntax tree, because
/// the name is often passed to a macro rather than `env::var`.
fn env_names(src: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    // Only a source that parsed reaches here, so its tokens always lex.
    let tokens = TokenStream::from_str(src).unwrap_or_default();
    super::each_literal(tokens, "", &mut |value, _| {
        if let syn::Lit::Str(text) = syn::Lit::new(value)
            && text.value().starts_with(ENV_PREFIX)
        {
            names.insert(text.value());
        }
    });
    names
}
