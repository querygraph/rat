//! `rat.toml`: data, never a program. A key that rat doesn't know is an error, not a guess.
use crate::{pack, util};
use anyhow::{Context, Result, bail};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const FILE: &str = "rat.toml";

/// What a package may do beyond computing. A project grants these by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cap {
    /// It has functions that may do any IO.
    Io,
    /// It calls code that Rattle can't see, whose contracts are assumed.
    Foreign,
    /// Its proofs rest on axioms.
    Axioms,
    /// Nobody has shown that its proofs check.
    Unproved,
}

impl std::fmt::Display for Cap {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Cap::Io => "io",
            Cap::Foreign => "foreign",
            Cap::Axioms => "axioms",
            Cap::Unproved => "unproved",
        })
    }
}

impl std::str::FromStr for Cap {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> Result<Cap> {
        Ok(match text {
            "io" => Cap::Io,
            "foreign" => Cap::Foreign,
            "axioms" => Cap::Axioms,
            "unproved" => Cap::Unproved,
            _ => bail!("no capability is called `{text}`: use io, foreign, axioms or unproved"),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<String, Dep>,
    /// Only for this package's own tests. Those who use it never see them.
    #[serde(default, rename = "dev-dependencies", skip_serializing_if = "BTreeMap::is_empty")]
    pub dev_dependencies: BTreeMap<String, Dep>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, BTreeSet<Cap>>,
    #[serde(default, skip_serializing_if = "Policy::is_default")]
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub den: Option<DenAt>,
    /// The package at the top of a workspace has the list of the others in the same file. `parse_shared` reads that.
    #[serde(default, skip_serializing)]
    pub workspace: Option<Members>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub version: Version,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repository: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Axioms that its proofs may use, such as `Prim.Axiom.lem`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axioms: Vec<String>,
    /// What `env!` and `option_env!` find when it is compiled.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Modules that its theorem leaves out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unproved: Vec<String>,
    /// A file in its folder that says what ran most when the program was last measured. Release builds use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Dep {
    Version(VersionReq),
    Table(DepTable),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<VersionReq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    /// A roxified crate: a published Rust crate, changed so that Rattle can check it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rox: Option<VersionReq>,
}

/// Roxified crates have names of their own, so nobody takes one for a scute.
pub const ROX: &str = "rox:";

impl Dep {
    /// The name that the den and the lock file use.
    pub fn key(&self, name: &str) -> String {
        match self {
            Dep::Table(DepTable { rox: Some(_), .. }) => format!("{ROX}{name}"),
            _ => name.to_string(),
        }
    }

    pub fn req(&self) -> VersionReq {
        match self {
            Dep::Version(req) => req.clone(),
            Dep::Table(table) => table.rox.clone().or(table.version.clone()).unwrap_or(VersionReq::STAR),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", default)]
pub struct Policy {
    /// How old an update has to be before rat picks it.
    pub cooldown_hours: u64,
    pub no_cooldown: BTreeSet<String>,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy { cooldown_hours: 72, no_cooldown: BTreeSet::new() }
    }
}

impl Policy {
    fn is_default(&self) -> bool {
        *self == Policy::default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenAt {
    pub url: String,
    pub key: String,
}

/// The rat.toml of a workspace: packages that share a lock file, and what only a whole project decides.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    pub workspace: Members,
    #[serde(default)]
    pub grants: BTreeMap<String, BTreeSet<Cap>>,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub den: Option<DenAt>,
    /// Whether the folder at the top is a package too.
    #[serde(skip)]
    pub is_package: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Members {
    /// Folders, and `FOLDER/*` for each package in one.
    pub members: Vec<String>,
}

/// Rattle's library and logic have these names, and a build holds each name once.
const TAKEN: &[&str] = &[
    "core",
    "os",
    "access",
    "heap",
    "global",
    "alloc",
    "std",
    "native",
    "text",
    "collections",
    "seplogic",
    "reals",
    "specs",
    "proofs",
    "lemmas",
    "ghost",
    "result",
    "rat",
    "rat_workspace",
    "rattle",
    "antt",
    "test",
];
const KEYWORDS: &[&str] = &[
    "as", "asm", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "abstract", "become", "box", "do", "final", "gen", "macro", "override", "priv", "try", "typeof", "unsized", "virtual",
    "yield", "data", "record", "module", "package", "open", "elim", "axiom", "abbrev", "unfold", "requires", "ensures", "total", "spec",
];

/// A package has one name: the one that source code writes.
pub fn check_name(name: &str) -> Result<()> {
    let ok = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !name.ends_with('_')
        && !name.contains("__");
    if !ok {
        bail!("`{name}` can't name a package: use lower-case letters, digits and single underscores, starting with a letter");
    }
    if TAKEN.contains(&name) || KEYWORDS.contains(&name) {
        bail!("`{name}` can't name a package: Rattle uses that word");
    }
    Ok(())
}

/// The name of a crate on crates.io.
pub fn check_crate(name: &str) -> Result<()> {
    let ok = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !ok {
        bail!("`{name}` can't name a crate");
    }
    if TAKEN.contains(&name) {
        bail!("`{name}` can't name a crate here: Rattle uses that word");
    }
    Ok(())
}

pub fn parse(text: &str) -> Result<Manifest> {
    let manifest: Manifest = toml::from_str(text).context("rat.toml has a mistake")?;
    let package = &manifest.package;
    check_name(&package.name)?;
    if let Some(root) = &package.root
        && !(pack::is_safe(root) && root.starts_with("src/") && (root.ends_with(".rt") || root.ends_with(".rs")))
    {
        bail!("`root` has to be a .rt or .rs file below src/, not {root}");
    }
    if let Some(profile) = package.profile.as_ref().filter(|p| !pack::is_safe(p)) {
        bail!("`profile` has to be a file in the package's folder, not {profile}");
    }
    for word in package.axioms.iter().chain(&package.unproved) {
        let first = word.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
        if !first || !word.chars().all(|c| c.is_alphanumeric() || "_.:-".contains(c)) {
            bail!("`{word}` names no axiom or module");
        }
    }
    for (key, value) in &package.env {
        let first = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        if !first || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            bail!("`{key}` in `env` can't name a variable");
        }
        // Bazel reads it from rat.lock, and knows only the plainest strings there.
        if value.len() > 1000 || !value.bytes().all(|b| (b' '..=b'~').contains(&b) && !b"\"\\".contains(&b)) {
            bail!("`{key}` in `env` has to be plain ASCII on one line, at most 1,000 characters, with no `\"` or `\\`");
        }
    }
    if let Some(name) = manifest.dev_dependencies.keys().find(|n| manifest.dependencies.contains_key(*n)) {
        bail!("`{name}` is in both [dependencies] and [dev-dependencies]. Tests can use both, so the first is enough.");
    }
    for (name, dep) in manifest.dependencies.iter().chain(&manifest.dev_dependencies) {
        if dep.key(name).starts_with(ROX) {
            check_crate(name)?
        } else {
            check_name(name)?
        }
        if *name == package.name {
            bail!("`{name}` depends on itself");
        }
        if let Dep::Table(table) = dep {
            if table.rox.is_some() {
                if *table != (DepTable { rox: table.rox.clone(), ..DepTable::default() }) {
                    bail!("`{name}` is roxified, so it takes only `rox`");
                }
                continue;
            }
            match (&table.path, &table.git, &table.rev) {
                (None, None, None) if table.version.is_some() => {}
                (Some(_), None, None) => {}
                (None, Some(url), Some(rev)) => {
                    if !["https://", "ssh://", "file://"].iter().any(|scheme| url.starts_with(scheme)) {
                        bail!("`{name}`: a git address starts with https:// or ssh://");
                    }
                    if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                        bail!("`{name}`: `rev` has to be a whole commit id, since a branch or tag can move");
                    }
                }
                _ => bail!("`{name}` needs one of `version`, `path`, `rox`, or `git` with `rev`"),
            }
        }
    }
    check_grants(&manifest.grants)?;
    Ok(manifest)
}

fn check_grants(grants: &BTreeMap<String, BTreeSet<Cap>>) -> Result<()> {
    grants.keys().try_for_each(|name| name.strip_prefix(ROX).map_or_else(|| check_name(name), check_crate))
}

/// The rat.toml of a workspace, if this is one.
pub fn parse_shared(text: &str) -> Result<Option<Shared>> {
    let mut table: toml::Table = toml::from_str(text).context("rat.toml has a mistake")?;
    if !table.contains_key("workspace") {
        return Ok(None);
    }
    // What is about the package at the top, `parse` reads.
    let is_package = table.remove("package").is_some();
    for name in ["dependencies", "dev-dependencies"] {
        if table.remove(name).is_some() && !is_package {
            bail!("a workspace has [{name}] only if the folder at the top is a package too, and there is no [package]");
        }
    }
    let shared = Shared { is_package, ..table.try_into().context("rat.toml has a mistake")? };
    for member in &shared.workspace.members {
        if is_package && ["src", "specs", "lemmas", "proofs"].contains(&member.split('/').next().unwrap_or_default()) {
            bail!("`{member}` is inside the package at the top, which would hold its files too. Move it to another folder.");
        }
        if !pack::is_safe(member.strip_suffix("/*").unwrap_or(member)) {
            bail!("`members` lists folders below this one, and FOLDER/* for each package in one, but not `{member}`");
        }
    }
    check_grants(&shared.grants)?;
    Ok(Some(shared))
}

fn text(dir: &Path) -> Result<String> {
    let path = dir.join(FILE);
    String::from_utf8(util::read(&path)?).with_context(|| format!("{} isn't UTF-8", path.display()))
}

pub fn load_shared(dir: &Path) -> Result<Option<Shared>> {
    parse_shared(&text(dir)?).with_context(|| format!("in {}", dir.join(FILE).display()))
}

pub fn load(dir: &Path) -> Result<Manifest> {
    parse(&text(dir)?).with_context(|| format!("in {}", dir.join(FILE).display()))
}

/// The den of a project in another language, whose rat.toml has nothing but `[den]`.
pub fn only_den(dir: &Path) -> Result<Option<DenAt>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Only {
        den: DenAt,
    }
    Ok(toml::from_str::<Only>(&text(dir)?).ok().map(|only| only.den))
}

/// The nearest folder with a manifest, from here up.
pub fn find() -> Result<PathBuf> {
    let here = std::env::current_dir()?;
    match here.ancestors().find(|dir| dir.join(FILE).is_file()) {
        Some(dir) => Ok(dir.to_path_buf()),
        None => bail!("there is no rat.toml here or above. `rat new NAME` starts a package, and `rat init` adopts this folder."),
    }
}

/// The file that the compiler starts from.
pub fn root(manifest: &Manifest, files: &pack::Files) -> Result<String> {
    if let Some(root) = &manifest.package.root {
        if !files.contains_key(root) {
            bail!("`{}` has no {root}", manifest.package.name);
        }
        return Ok(root.clone());
    }
    let found: Vec<&str> = ["src/lib.rt", "src/lib.rs", "src/main.rt", "src/main.rs"].into_iter().filter(|p| files.contains_key(*p)).collect();
    match found[..] {
        [one] => Ok(one.to_string()),
        [] => bail!("`{}` has no src/lib.rt or src/main.rt", manifest.package.name),
        _ => bail!("`{}` has {}. Keep one, or set `root`.", manifest.package.name, found.join(" and ")),
    }
}

pub fn is_program(root: &str) -> bool {
    root.ends_with("main.rt") || root.ends_with("main.rs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_it_does_not_know() {
        let ok = "[package]\nname = \"a\"\nversion = \"1.0.0\"\n";
        parse(ok).unwrap();
        for bad in [
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\nscripts = \"rm\"\n".to_string(),
            "[package]\nname = \"std\"\nversion = \"1.0.0\"\n".to_string(),
            "[package]\nname = \"A-b\"\nversion = \"1.0.0\"\n".to_string(),
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\nroot = \"src/../../x.rt\"\n".to_string(),
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\nprofile = \"../a.profile\"\n".to_string(),
            format!("{ok}[dependencies]\na = \"1\"\n"),
            format!("{ok}[dependencies]\nb = {{ git = \"https://x/y\", rev = \"main\" }}\n"),
            format!("{ok}[dependencies]\nb = {{ git = \"ext::sh -c x\", rev = \"{}\" }}\n", "a".repeat(40)),
            format!("{ok}[dependencies]\nb = {{ path = \"../b\", git = \"https://x/y\" }}\n"),
            format!("{ok}[grants]\nb = [\"everything\"]\n"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }
}
