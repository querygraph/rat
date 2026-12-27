//! Roxified crates: published Rust crates, changed so that Rattle can check them.
//!
//! They live on a shelf of their own, which is also a Cargo registry, so that `rustc` builds the code that was proved:
//!   rox/config.json, rox/sl/ab/slab               what Cargo reads
//!   rox/crates/slab/0.4.12/SHA256.crate           the archive
//!   rox/copies/slab/0.4.12.json                   what it is a copy of, what changed, and who checked it
//!   rox/reports/SHA256.json                       Rox's own report, word for word
//!   rox/r2/config.json, rox/r2/sl/ab/slab, rox/r2/copies/slab/0.4.12.json
//!                                                 a second copy of the same version, made better, and so on with r3
//!
//! A published copy never changes, and Cargo has one archive for a version in a registry. So each revision is on a
//! registry of its own, and only the archives and the reports, whose names have their hashes, are together.
use crate::den::{Folder, Proof, Prover, Release, pretty};
use crate::manifest::{self, Cap, ROX};
use crate::pack::Files;
use crate::util;
use anyhow::{Context, Result, anyhow, bail};
use grotto_verdicts::{Verdicts, rox_check};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::Command;

const CRATES_IO: &str = "https://github.com/rust-lang/crates.io-index";
/// What the prover builds for.
pub const TARGET: &str = "x86_64-unknown-linux-gnu";
const AS_PUBLISHED: &str = "as-published-1";
/// Licences that let anyone share a changed copy. Rox uses the same idea.
const LICENSES: &[&str] = &[
    "MIT",
    "MIT-0",
    "Apache-2.0",
    "BSD-1-Clause",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "MPL-2.0",
    "0BSD",
    "Unlicense",
    "CC0-1.0",
    "BSL-1.0",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "NCSA",
];

/// What `rox roxify` leaves beside ROXIFIED.md, as roxified.json. It makes no claim about proofs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub format: String,
    pub original: Original,
    /// The version of Rox that made it, with this Rattle commit and prover.
    pub rox: String,
    pub rattle: String,
    pub prover: String,
    /// What was removed depends on the features and target that the project had, so a copy is for these.
    pub features: Vec<String>,
    pub target: String,
    pub changes: Vec<Edit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Original {
    pub name: String,
    pub version: Version,
    pub source: String,
    /// What crates.io says its archive hashes to.
    pub checksum: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub file: String,
    pub line: Option<u64>,
    /// `checked`: an operation now panics where the original has undefined behavior. `default`: an override went, and
    /// the trait's own method is used. `removed`: it is gone from the API.
    pub kind: String,
    pub item: Option<String>,
    pub why: String,
}

impl Edit {
    pub fn place(&self) -> String {
        let line = self.line.map_or(String::new(), |l| format!(":{l}"));
        self.item.as_ref().map_or(format!("{}{line}", self.file), |item| format!("{item}, {}{line}", self.file))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Copy {
    pub name: String,
    pub version: Version,
    pub sha256: String,
    pub published: u64,
    pub description: String,
    pub license: String,
    pub edition: String,
    pub root: String,
    pub has_build_script: bool,
    /// A procedural macro, which the compiler runs while it builds. Nothing can be proved about what that does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_macro: bool,
    /// Whether it has `unsafe` code. Then a proof counts only for builds like Rattle's: see `LIKE_RATTLE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsafe_code: Option<bool>,
    /// The other copies that it uses.
    pub dependencies: BTreeMap<String, VersionReq>,
    #[serde(flatten)]
    pub origin: Origin,
    /// Whether rat proved it, as it stands, to have no undefined behavior.
    pub proof: Option<Proof>,
    /// A proof with only other features than this record's, all of them in `also`. A Rattle project compiles it with the
    /// record's, so for one the crate isn't proved. A rat that doesn't know this field thinks the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proved_apart: Option<Proof>,
    pub records: Vec<Record>,
    /// Why Rattle can't compile it, if so. Rustc can, so it is still good for Cargo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfit: Option<String>,
    pub yanked: Option<String>,
    /// 1 for the first copy of this version. A better one gets the next number, and the old one stays.
    #[serde(default = "first", skip_serializing_if = "is_first")]
    pub revision: u32,
    /// What is better about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revised: Option<String>,
}

fn first() -> u32 {
    1
}

fn is_first(n: &u32) -> bool {
    *n == 1
}

/// What Rox's report counts. The report itself says which functions, and on what conditions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The hash of the report, which has its name.
    pub report: String,
    pub functions: usize,
    pub safe: usize,
    /// Safe if the parts that Rox set aside are.
    pub safe_if: usize,
    /// Safe, or safe if, but only for callers that meet what an `unsafe fn` requires.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub for_callers: usize,
    pub never_panics: usize,
    /// The features that Rox had on, if that is known and isn't what the copy says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
    /// The hash of the Rox program that made it, if the report says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// Why nobody should rely on it any more. It stays, since the den said it once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<String>,
    /// The changed copies that Rox read below the crate. With the originals its answers can be wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rests_on: Vec<Below>,
}

/// A copy of the den's that a report rests on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Below {
    pub name: String,
    pub version: Version,
    pub revision: u32,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Below {
    /// Its name, its version, and which copy of that if it isn't the first.
    pub fn shown(&self) -> String {
        let which = if self.revision == 1 { String::new() } else { format!(" (revision {})", self.revision) };
        format!("{} {}{which}", self.name, self.version)
    }
}

impl Record {
    /// What to add for functions that ask something of their callers.
    pub fn on_callers(&self) -> String {
        match self.for_callers {
            0 => String::new(),
            n => format!(" Another {n} can be safe only for callers that meet what the function requires."),
        }
    }
}

impl Copy {
    pub fn release(&self) -> Release {
        Release {
            version: self.version.clone(),
            sha256: self.sha256.clone(),
            published: self.published,
            description: self.description.clone(),
            license: self.license.clone(),
            repository: String::new(),
            dependencies: self.dependencies.iter().map(|(n, r)| (format!("{ROX}{n}"), r.clone())).collect(),
            caps: BTreeSet::from([Cap::Io]),
            proof: self.proof.clone(),
            yanked: self.yanked.clone(),
        }
    }

    /// Where the rest of rox/ has it.
    pub fn path(&self) -> String {
        format!("{}copies/{}/{}.json", shelf_of(self.revision), self.name, self.version)
    }

    /// The version, and which copy of it if it isn't the first.
    pub fn shown(&self) -> String {
        format!("{}{}", self.version, if self.revision == 1 { String::new() } else { format!(" (revision {})", self.revision) })
    }

    /// The author's own archive, which rat proved or Rox checked.
    pub fn as_published(&self) -> bool {
        self.origin.format == AS_PUBLISHED
    }

    /// What the copy says about itself has to fit.
    pub fn check(&self) -> Result<()> {
        let o = &self.origin;
        let same = self.sha256 == o.original.checksum;
        if self.as_published() != same || same != o.changes.is_empty() || (same && self.records.is_empty() && self.best_proof().is_none()) {
            bail!("{} {} doesn't say rightly whether it was changed", self.name, self.version);
        }
        if self.is_macro && (same || self.best_proof().is_some() || !self.records.is_empty()) {
            bail!("{} {} is a procedural macro, so it can only be a changed copy, with no proof and no report", self.name, self.version);
        }
        if self.proved_apart.as_ref().is_some_and(|p| p.covers_code != Some(true) || p.also.is_empty() || p.also.contains(&o.features)) {
            bail!("{} {} doesn't say rightly which features it was proved with", self.name, self.version);
        }
        Ok(())
    }

    /// Each set of features that Rattle accepted, with the proof that says so.
    fn sets(&self) -> impl Iterator<Item = (&Vec<String>, &Proof)> {
        let own = self.proof.iter().flat_map(|p| std::iter::once(&self.origin.features).chain(&p.also).map(move |s| (s, p)));
        own.chain(self.proved_apart.iter().flat_map(|p| p.also.iter().map(move |s| (s, p))))
    }

    /// The sets of features with which it is proved, and has code.
    pub fn proved_with(&self) -> impl Iterator<Item = &Vec<String>> {
        self.sets().filter(|(_, p)| p.covers_code != Some(false)).map(|(s, _)| s)
    }

    /// What Rattle said about it with these features.
    pub fn proof_with<'a>(&self, features: impl IntoIterator<Item = &'a String>) -> Option<&Proof> {
        let want: BTreeSet<&String> = features.into_iter().collect();
        self.sets().find(|(s, _)| s.iter().collect::<BTreeSet<_>>() == want).map(|(_, p)| p)
    }

    /// The proof that says the most.
    pub fn best_proof(&self) -> Option<&Proof> {
        self.proof.iter().chain(&self.proved_apart).find(|p| p.covers_code != Some(false)).or(self.proof.as_ref())
    }

    /// In a word. Rattle also accepts a crate that has no code of its own on Linux, and that proves nothing.
    pub fn status(&self) -> &'static str {
        match self.best_proof() {
            None if self.is_macro => "runs while building, not proved",
            None => "not proved",
            Some(p) if p.covers_code == Some(false) => "with nothing to prove on Linux",
            Some(_) => "proved",
        }
    }

    /// A later record of the same copy says all that this one says.
    pub fn kept_by(&self, later: &Copy) -> Result<()> {
        // A report may say later which features it was about, and never others. It can be withdrawn, and not come back.
        let same = |r: &Record, l: &Record| {
            let features = if r.features.is_none() { None } else { l.features.clone() };
            let withdrawn = if r.withdrawn.is_none() { None } else { l.withdrawn.clone() };
            Record { features, withdrawn, ..l.clone() } == *r
        };
        if later.path() != self.path()
            || later.sha256 != self.sha256
            || later.is_macro != self.is_macro
            || later.origin.features != self.origin.features
            || later.dependencies != self.dependencies
            || !self.records.iter().all(|r| later.records.iter().any(|l| same(r, l)))
        {
            bail!("roxified {} {} changed after it was published", self.name, self.shown());
        }
        Ok(())
    }

    /// What a report of Rox about this copy says of each function, in the form that Rox and Vox share.
    pub fn verdicts(&self, report: &[u8]) -> Result<Verdicts> {
        let unit = format!("{} {}{}", self.name, self.shown(), if self.as_published() { "" } else { ", roxified" });
        // The den overwrote the folder in the report, as that was on Rox's machine. The files start where the crate's root is.
        let folder = self.root.rsplit_once('/').map_or("", |r| r.0);
        rox_check::verdicts(&serde_json::from_slice(report)?, &unit, folder).map_err(|why| anyhow!("can't read Rox's report about {unit}. {why}"))
    }

    /// Rox's reports that still stand. The newest says the most.
    pub fn standing(&self) -> impl DoubleEndedIterator<Item = &Record> {
        self.records.iter().filter(|r| r.withdrawn.is_none())
    }

    pub fn removed(&self) -> usize {
        self.origin.changes.iter().filter(|c| c.kind == "removed").count()
    }
}

/// The folder below rox/ of a revision, which is a registry of its own.
pub fn shelf_of(revision: u32) -> String {
    if revision == 1 { String::new() } else { format!("r{revision}/") }
}

/// The revision whose record this path below rox/ is, with the crate's name and version.
pub fn record_path(path: &str) -> Option<(u32, &str, Version)> {
    let (revision, rest) = match path.split_once('/')? {
        ("copies", rest) => (1, rest),
        (shelf, rest) => (shelf.strip_prefix('r')?.parse().ok().filter(|n| *n > 1)?, rest.strip_prefix("copies/")?),
    };
    let (name, version) = rest.split_once('/')?;
    Some((revision, name, version.strip_suffix(".json")?.parse().ok()?))
}

pub fn archive_path(name: &str, version: &Version, sha256: &str) -> String {
    format!("crates/{name}/{version}/{sha256}.crate")
}

/// Where a report of Rox is, from the den's top.
pub fn report_path(sha256: &str) -> String {
    format!("rox/reports/{sha256}.json")
}

/// Where Cargo looks for a crate's index.
fn index_path(name: &str) -> String {
    let name = name.to_lowercase();
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

/// Whether the crate's own manifest makes it a procedural macro. That is what Cargo goes by.
pub fn is_macro(files: &Files) -> Result<bool> {
    let text = files.get("Cargo.toml").context("the crate has no Cargo.toml")?;
    let manifest: toml::Table = toml::from_str(std::str::from_utf8(text)?)?;
    let lib = manifest.get("lib").and_then(|l| l.as_table());
    Ok(lib.is_some_and(|l| ["proc-macro", "proc_macro"].iter().any(|k| l.get(*k).and_then(|v| v.as_bool()) == Some(true))))
}

/// Read a .crate, whose files are all in NAME-VERSION/.
pub fn unpack(bytes: &[u8], name: &str, version: &Version) -> Result<Files> {
    const MOST: u64 = 64 << 20;
    let top = format!("{name}-{version}/");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(MOST * 2));
    let (mut files, mut total, mut seen) = (Files::new(), 0, BTreeSet::new());
    for entry in tar.entries()? {
        let mut entry = entry.context("the crate is damaged")?;
        let path = entry.path()?.to_string_lossy().into_owned();
        let inside = path.strip_prefix(&top).unwrap_or("").to_string();
        let parts_ok = inside.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', '\0', ':']));
        if !parts_ok || entry.header().entry_type() != tar::EntryType::Regular || !seen.insert(inside.to_lowercase()) {
            bail!("the crate has an entry that rat won't unpack: {path}");
        }
        total += entry.size();
        if total > MOST {
            bail!("the crate is too large");
        }
        let mut content = vec![];
        entry.read_to_end(&mut content)?;
        files.insert(inside, content);
    }
    Ok(files)
}

/// Every file of the shelf that isn't an archive, by its hash.
pub fn shelf(den: &Path) -> Result<BTreeMap<String, String>> {
    fn walk(dir: &Path, inside: &str, found: &mut BTreeMap<String, String>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if inside.is_empty() { name.clone() } else { format!("{inside}/{name}") };
            if entry.file_type()?.is_dir() {
                if path != "crates" {
                    walk(&entry.path(), &path, found)?;
                }
            } else if !name.starts_with('.') && !name.ends_with(".html") {
                found.insert(path, util::sha256(&util::read(&entry.path())?));
            }
        }
        Ok(())
    }
    let mut found = BTreeMap::new();
    if den.join("rox").is_dir() {
        walk(&den.join("rox"), "", &mut found)?;
    }
    Ok(found)
}

pub fn copies(den: &Path) -> Result<Vec<Copy>> {
    let mut found = vec![];
    for path in shelf(den)?.keys().filter(|p| record_path(p).is_some()) {
        let copy: Copy = serde_json::from_slice(&util::read(&den.join("rox").join(path))?).with_context(|| format!("can't read rox/{path}"))?;
        if copy.path() != *path {
            bail!("rox/{path} is about {} {}", copy.name, copy.shown());
        }
        found.push(copy);
    }
    Ok(found)
}

/// The archive that crates.io has, by the hash that the copy names.
fn original(of: &Original, given: Option<&Path>) -> Result<Vec<u8>> {
    let place = util::cache()?.join("blobs").join(&of.checksum);
    let bytes = match (given, std::fs::read(&place)) {
        (Some(path), _) => util::read(path)?,
        (None, Ok(bytes)) => bytes,
        (None, Err(_)) => util::download(&format!("https://static.crates.io/crates/{0}/{0}-{1}.crate", of.name, of.version), 64 << 20)?,
    };
    if util::sha256(&bytes) != of.checksum {
        bail!("the original of {} {} isn't the one that roxified.json names", of.name, of.version);
    }
    util::write(&place, &bytes)?;
    Ok(bytes)
}

/// What the original offers and the copy doesn't, with no word about it. A copy can build alone and still lack what others
/// use, for example if a macro call that writes half of the API is gone.
fn lost(origin: &Origin, original: &Files, copy: &Files, root: &str) -> Result<Vec<String>> {
    let manifest = manifest::parse("[package]\nname = \"a\"\nversion = \"1.0.0\"\n")?;
    let read = |files: &Files, whose: &str| {
        let source = files.iter().filter(|(p, _)| !p.ends_with(".antt")).map(|(p, b)| (p.clone(), b.clone())).collect();
        crate::iface::read(&manifest, root, &source).with_context(|| format!("rat can't compare the {whose} with the other"))
    };
    let (old, new) = (read(original, "original")?, read(copy, "copy")?);
    // Rox names an impl by its whole head and a macro call by all of it, and other things by their path.
    let bare = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>().trim_end_matches(',').to_string();
    // In rat's own names, `::` without spaces only comes before a member.
    let last = |name: &str| bare(name.split(" #").next().unwrap_or("").rsplit("::").next().unwrap_or(""));
    let told: Vec<String> = origin
        .changes
        .iter()
        .filter_map(|c| c.item.as_deref())
        .map(|i| if i.contains("!(") || i.starts_with("impl") { bare(i) } else { last(i) })
        .collect();
    let said = |name: &str| {
        let name = last(name);
        told.iter().any(|t| *t == name || (name.ends_with('!') && t.starts_with(&name)))
    };
    // The members of an impl or a trait go with it. A module can have the name of something else, so it has to be exact.
    let with_it = |name: &str| {
        let Some((whole, _)) = name.rsplit_once("::") else { return false };
        let is_impl = last(whole).starts_with("impl") && whole.contains("impl ");
        let was_item = old.items.get(whole).is_some_and(|i| i.kind != "mod");
        (is_impl || was_item) && !new.items.contains_key(whole) && said(whole)
    };
    let gone = old.items.iter().filter(|(name, _)| !new.items.contains_key(*name) && !said(name) && !with_it(name));
    Ok(gone.map(|(name, item)| format!("{} {name}", item.kind)).collect())
}

/// Cargo silently ignores a version if a feature names something that its entry doesn't have.
fn check_entry(entry: &Value) -> Result<()> {
    let mut deps: BTreeMap<&str, bool> = BTreeMap::new();
    for dep in entry["deps"].as_array().into_iter().flatten() {
        *deps.entry(dep["name"].as_str().unwrap_or_default()).or_default() |= dep["optional"] == true;
    }
    let features = || ["features", "features2"].into_iter().filter_map(|key| entry[key].as_object()).flatten();
    let uses = || features().flat_map(|(name, uses)| uses.as_array().into_iter().flatten().filter_map(move |u| Some((name, u.as_str()?))));
    for (feature, used) in uses() {
        let fits = if let Some(dep) = used.strip_prefix("dep:") {
            deps.get(dep) == Some(&true)
        } else if let Some((dep, _)) = used.split_once('/') {
            dep.strip_suffix('?').map_or(deps.contains_key(dep), |dep| deps.get(dep) == Some(&true))
        } else {
            // An optional dependency is a feature too, unless `dep:` names it anywhere.
            let hidden = || uses().any(|(_, u)| u.strip_prefix("dep:") == Some(used));
            features().any(|(name, _)| name == used) || (deps.get(used) == Some(&true) && !hidden())
        };
        if !fits {
            bail!("the feature `{feature}` has `{used}`, which its index entry doesn't explain");
        }
    }
    Ok(())
}

/// Whether Cargo can find this copy, and would take it.
pub fn check_listed(den: &Path, copy: &Copy) -> Result<()> {
    let shelf = den.join("rox").join(shelf_of(copy.revision));
    if !shelf.join("config.json").is_file() {
        bail!("its registry has no config.json");
    }
    let text = String::from_utf8(util::read(&shelf.join(index_path(&copy.name)))?)?;
    let mut found = None;
    for line in text.lines() {
        let entry: Value = serde_json::from_str(line).with_context(|| format!("can't read the index entry of {}", copy.name))?;
        if entry["vers"] == copy.version.to_string() && found.replace(entry).is_some() {
            bail!("the index lists it twice");
        }
    }
    let entry = found.context("the index doesn't list it")?;
    if entry["name"] != copy.name || entry["cksum"] != copy.sha256 {
        bail!("the index lists another archive");
    }
    check_entry(&entry)
}

fn check_license(expression: &str) -> Result<()> {
    // `A OR B` needs one that we know, and `A AND B` needs both.
    let known = |word: &str| LICENSES.contains(&word.trim().trim_matches(['(', ')']).split(" WITH ").next().unwrap_or("").trim());
    let slashes = expression.replace('/', " OR ");
    if slashes.split(" AND ").all(|all| all.split(" OR ").any(known)) && !slashes.trim().is_empty() {
        return Ok(());
    }
    bail!("the licence `{expression}` isn't one that rat knows to allow a changed copy")
}

pub struct Given<'a> {
    pub unproved: bool,
    /// Somebody read what the copy leaves out, and it can go.
    pub smaller: bool,
    /// Don't even see whether Rattle compiles it, which takes Docker.
    pub untried: bool,
    /// The original's archive, if it isn't to come from crates.io.
    pub original: Option<&'a Path>,
    pub reports: &'a [std::path::PathBuf],
    /// Sets of features, for a crate as published: `std,alloc`, or `-` for none. If there are none, its default ones.
    pub features: &'a [String],
    /// What is better about it than about the copy that the den has.
    pub revise: Option<&'a str>,
    /// What is wrong with the reports that the den has about it.
    pub withdraw: Option<&'a str>,
    pub url: &'a str,
    /// How long a step of the proof may take.
    pub seconds: u32,
}

/// What crates.io says about `NAME@VERSION`, for a crate that needs no change.
fn published(spec: &str) -> Result<Origin> {
    let (name, version) = spec.split_once('@').with_context(|| format!("{spec} is no folder. A crate that needs no change is NAME@VERSION."))?;
    manifest::check_crate(name)?;
    let version = Version::parse(version).with_context(|| format!("{version} isn't a whole version"))?;
    let index = std::env::var("RAT_CRATES_IO").unwrap_or("https://index.crates.io".into());
    let from = format!("{}/{}", index.trim_end_matches('/'), index_path(name));
    let lines = String::from_utf8(util::download(&from, 64 << 20)?)?;
    let entries = lines.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let entry = entries.into_iter().find(|e| e["name"] == name && e["vers"] == version.to_string());
    let entry = entry.with_context(|| format!("crates.io has no {name} {version}"))?;
    if entry["yanked"] == true {
        bail!("{name} {version} is yanked on crates.io");
    }
    let checksum = entry["cksum"].as_str().unwrap_or_default().to_string();
    let original = Original { name: name.into(), version, source: format!("registry+{CRATES_IO}"), checksum };
    let none = String::new;
    Ok(Origin {
        format: AS_PUBLISHED.into(),
        original,
        rox: none(),
        rattle: none(),
        prover: none(),
        features: vec![],
        target: none(),
        changes: vec![],
    })
}

/// These features, and those that they turn on.
fn with_theirs(features: &Value, asked: &[String]) -> Vec<String> {
    let (mut on, mut open) = (BTreeSet::new(), asked.to_vec());
    while let Some(name) = open.pop() {
        if let Some(uses) = features[&name].as_array().filter(|_| !on.contains(&name)) {
            // `name/feature` turns on the optional dependency `name`, which can be a feature too.
            let named = |u: &str| u.split_once('/').map_or(u, |(name, _)| name).to_string();
            open.extend(uses.iter().filter_map(|u| u.as_str()).map(named));
            on.insert(name);
        }
    }
    on.into_iter().collect()
}

/// What somebody asked for, as in `std,alloc`, with what that turns on.
fn feature_set(features: &Value, asked: &str) -> Result<Vec<String>> {
    let asked: Vec<String> = asked.split(',').map(str::trim).filter(|f| !f.is_empty() && *f != "-").map(str::to_string).collect();
    // Every crate has `default`, even if it doesn't list it.
    if let Some(unknown) = asked.iter().find(|f| *f != "default" && features[f.as_str()].is_null()) {
        bail!("it has no feature `{unknown}`");
    }
    Ok(with_theirs(features, &asked))
}

/// What `rox roxify` says about its copy.
fn roxified(dir: &Path) -> Result<Origin> {
    let origin: Origin = serde_json::from_slice(&util::read(&dir.join("roxified.json"))?).context("roxified.json has a mistake")?;
    if origin.format != "roxified-1" {
        bail!("roxified.json has the format {}, which this rat can't read", origin.format);
    }
    if origin.original.source != format!("registry+{CRATES_IO}") {
        bail!("its original isn't from crates.io");
    }
    if !dir.join("ROXIFIED.md").is_file() {
        bail!("there is no ROXIFIED.md, which tells a reader what changed");
    }
    if origin.changes.is_empty() {
        bail!("roxified.json lists no change. To shelve the original with Rox's report, give NAME@VERSION and --report.");
    }
    Ok(origin)
}

/// Put a folder that `rox roxify` made on the shelf, or an original: NAME@VERSION.
pub fn publish(folder: &Folder, dir: &Path, given: &Given) -> Result<Copy> {
    let as_is = !dir.is_dir();
    let mut origin = if as_is { published(&dir.to_string_lossy())? } else { roxified(dir)? };
    if as_is && given.reports.is_empty() && given.unproved {
        bail!("a crate as published needs a proof or a --report. Without either, the den would say no more than crates.io does.");
    }
    if !as_is && !given.features.is_empty() {
        bail!("roxified.json says which features the copy is for, so --features is only for a crate as published");
    }
    if given.features.len() > 1 && given.unproved {
        bail!("only a proof can be about several sets of features");
    }
    if !util::is_sha256(&origin.original.checksum) {
        bail!("the original's checksum has to be the SHA-256 that crates.io gives");
    }
    // Cargo reads the manifest, in a copy, so that nothing is written in the project.
    let work = tempfile::tempdir()?;
    let place = work.path().join("crate");
    let original = original(&origin.original, given.original)?;
    let theirs = unpack(&original, &origin.original.name, &origin.original.version)?;
    if as_is {
        // Settings for Cargo and rustup in there could run a program.
        for (path, bytes) in theirs.iter().filter(|(p, _)| !p.starts_with(".cargo/") && !p.starts_with("rust-toolchain")) {
            util::write(&place.join(path), bytes)?;
        }
    } else {
        copy_dir(dir, &place)?;
    }
    let cargo = |args: &[&str]| -> Result<Vec<u8>> {
        let done = Command::new("cargo").args(args).current_dir(&place).output().context("`rat den rox` needs cargo")?;
        if !done.status.success() {
            bail!("cargo {}: {}", args[0], String::from_utf8_lossy(&done.stderr).trim());
        }
        Ok(done.stdout)
    };
    let read: Value = serde_json::from_slice(&cargo(&["metadata", "--no-deps", "--offline", "--format-version", "1"])?)?;
    let package = &read["packages"][0];
    let word = |key: &str| package[key].as_str().unwrap_or_default().to_string();
    let (name, version) = (word("name"), Version::parse(&word("version"))?);
    manifest::check_crate(&name)?;
    if (&name, &version) != (&origin.original.name, &origin.original.version) {
        bail!(
            "it is {name} {version}, but its original is {} {}. Cargo only takes a copy with the same name and version.",
            origin.original.name,
            origin.original.version
        );
    }
    check_license(&word("license"))?;
    let has_text = std::fs::read_dir(&place)?.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().to_uppercase();
        ["LICENSE", "LICENCE", "COPYING", "UNLICENSE"].iter().any(|w| name.starts_with(w))
    });
    if !has_text {
        bail!("the original's licence files are missing");
    }
    let targets = package["targets"].as_array().cloned().unwrap_or_default();
    let of_kind = |kind: &str| targets.iter().find(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == kind)));
    let is_macro = of_kind("proc-macro").is_some();
    let lib = of_kind("lib").or(of_kind("proc-macro")).context("it has no library")?;
    if is_macro && as_is {
        bail!("it is a procedural macro. Nothing is proved or checked about those, so the den has only the ones that were changed.");
    }
    if is_macro && (!given.unproved || !given.reports.is_empty()) {
        bail!("it is a procedural macro, which runs while Cargo builds, so it can have no proof and no report. --unproved shelves it, and says so.");
    }
    let real = place.canonicalize()?;
    let source = Path::new(lib["src_path"].as_str().unwrap_or_default());
    let root = source.strip_prefix(&real).or_else(|_| source.strip_prefix(&place)).context("its library is outside its folder")?;
    let root = root.to_string_lossy().into_owned();

    let mut sets = vec![];
    let archive = if as_is {
        for asked in given.features {
            let set = feature_set(&package["features"], asked)?;
            if !sets.contains(&set) {
                sets.push(set);
            }
        }
        if sets.is_empty() {
            sets.push(with_theirs(&package["features"], &["default".into()]));
        }
        origin.features = sets[0].clone();
        original
    } else {
        cargo(&["package", "--quiet", "--no-verify", "--allow-dirty", "--exclude-lockfile", "--offline", "--target-dir", "../made"])?;
        util::read(&work.path().join(format!("made/package/{name}-{version}.crate")))?
    };
    let files = unpack(&archive, &name, &version)?;
    for needed in ["roxified.json", "ROXIFIED.md", root.as_str()] {
        if !files.contains_key(needed) && !as_is {
            bail!("Cargo leaves {needed} out of the crate. See `include` and `exclude` in its Cargo.toml.");
        }
    }
    let sha256 = util::sha256(&archive);
    let lost = if as_is { vec![] } else { lost(&origin, &theirs, &files, &root)? };
    if !lost.is_empty() {
        bail!(
            "the original has these, and the copy doesn't, though roxified.json says nothing about it:\n  {}\nA project that uses them can't build with this copy.",
            lost.join("\n  ")
        );
    }

    let shelf = folder.0.join("rox");
    let all = copies(&folder.0)?;
    let theirs: Vec<Copy> = all.iter().filter(|c| c.name == name && c.version == version).cloned().collect();
    let known = theirs.iter().find(|k| k.sha256 == sha256);
    let last = theirs.iter().map(|k| k.revision).max().unwrap_or(0);
    let revised = given.revise.map(|why| why.trim().to_string()).filter(|_| known.is_none() && last > 0);
    if known.is_none() && last > 0 && revised.is_none() {
        bail!(
            "the den already has another roxified {name} {version}, and a published copy never changes. `--revise WHY` puts this one beside it, as revision {}.",
            last + 1
        );
    }
    let gone: Vec<String> = origin.changes.iter().filter(|c| c.kind == "removed").map(|c| format!("{}: {}", c.place(), c.why)).collect();
    if known.is_none() && !gone.is_empty() && !given.smaller {
        bail!(
            "the copy leaves these out:\n  {}\nWhat is left can look safe because the hard part is gone. Read them, and give --smaller if the crate is still good without.",
            gone.join("\n  ")
        );
    }
    if revised.as_ref().is_some_and(String::is_empty) || (given.revise.is_some() && last == 0) {
        bail!("{}", if last == 0 { "there is no copy in the den to revise" } else { "say what is better about it: --revise WHY" });
    }
    let revision = known.map_or(last + 1, |k| k.revision);
    if let Some(known) = known {
        // Rattle projects compile it with these, and nothing in rat.lock would tell them of others.
        origin.features = known.origin.features.clone();
        if given.features.is_empty() {
            sets.clear();
        }
    }
    let registry = shelf.join(shelf_of(revision));
    let mut written = vec![];
    let mut records = known.map_or(vec![], |k| k.records.clone());
    if let Some(why) = given.withdraw {
        if why.trim().is_empty() || records.iter().all(|r| r.withdrawn.is_some()) {
            bail!("{}", if why.trim().is_empty() { "say what is wrong with the reports: --withdraw WHY" } else { "there is no report to withdraw" });
        }
        for old in records.iter_mut().filter(|r| r.withdrawn.is_none()) {
            old.withdrawn = Some(why.trim().to_string());
        }
    }
    for path in given.reports {
        let bytes = util::read(path)?;
        let mut report: Value = serde_json::from_slice(&bytes).with_context(|| format!("{} isn't JSON", path.display()))?;
        // It names a folder on the publisher's machine, which is nobody's business.
        report["folder"] = json!("src");
        let bytes = pretty(&report)?;
        let mut record = record(&report, &files, &root, &bytes).with_context(|| format!("in {}", path.display()))?;
        record.rests_on = below(&report, &name, &all).with_context(|| format!("in {}", path.display()))?;
        for low in &record.rests_on {
            if all.iter().any(|c| (&c.name, &c.version, c.revision) == (&low.name, &low.version, low.revision) && c.yanked.is_some()) {
                bail!("{} rests on {}, which is yanked", path.display(), low.shown());
            }
        }
        written.push((shelf.join(format!("reports/{}.json", record.report)), bytes));
        match records.iter().find(|r| r.report == record.report) {
            Some(old) if old.withdrawn.is_some() => bail!("{} is a report that was withdrawn", path.display()),
            Some(_) => {}
            None => records.push(record),
        }
    }
    // A feature turns an optional dependency on with `dep:name` or `name/feature`, but not with `name?/feature`.
    let optional = |set: &[String]| -> BTreeSet<&str> {
        let on = with_theirs(&package["features"], set);
        let uses = on.iter().flat_map(|f| package["features"][f].as_array().into_iter().flatten()).filter_map(|u| u.as_str());
        let named = uses.filter_map(|u| u.strip_prefix("dep:").or(u.split_once('/').map(|u| u.0).filter(|n| !n.ends_with('?'))));
        named.collect()
    };
    let wanted = optional(&origin.features);
    let (mut dependencies, mut listed) = (BTreeMap::new(), vec![]);
    for dep in package["dependencies"].as_array().into_iter().flatten() {
        // Dev-dependencies are listed too, as crates.io does, since a feature can name one. Cargo takes one that has only
        // a path out of the crate.
        if dep["kind"] == "dev" && dep["path"].is_string() && dep["req"] == "*" {
            continue;
        }
        let req = VersionReq::parse(dep["req"].as_str().unwrap_or("*"))?;
        let dep_name = dep["name"].as_str().unwrap_or_default();
        if (dep["optional"] != true || wanted.contains(dep["rename"].as_str().unwrap_or(dep_name)))
            && dep["kind"].is_null()
            && dep["target"].is_null()
        {
            dependencies.insert(dep_name.to_string(), req.clone());
        }
        listed.push(json!({
            "name": dep["rename"].as_str().unwrap_or(dep_name), "req": req.to_string(), "features": dep["features"],
            "optional": dep["optional"], "default_features": dep["uses_default_features"], "target": dep["target"],
            "kind": dep["kind"].as_str().unwrap_or("normal"), "registry": CRATES_IO,
            "package": dep["rename"].as_str().map(|_| dep_name),
        }));
    }
    let (plain, newer): (serde_json::Map<_, _>, serde_json::Map<_, _>) =
        package["features"].as_object().cloned().unwrap_or_default().into_iter().partition(|(_, uses)| {
            !uses.as_array().into_iter().flatten().filter_map(|u| u.as_str()).any(|u| u.starts_with("dep:") || u.contains("?/"))
        });
    let line = json!({
        "name": name, "vers": version, "deps": listed, "cksum": sha256, "features": plain, "features2": newer, "v": 2,
        "yanked": false, "links": package["links"], "rust_version": package["rust_version"],
    });
    check_entry(&line).with_context(|| format!("Cargo would ignore {name} {version}"))?;
    let index = registry.join(index_path(&name));
    let old = std::fs::read_to_string(&index).unwrap_or_default();
    let others = old.lines().filter(|l| serde_json::from_str::<Value>(l).is_ok_and(|l| l["vers"] != version.to_string()));
    let mut lines: Vec<String> = others.map(str::to_string).collect();
    lines.push(line.to_string());
    let mut copy = Copy {
        proof: None,
        proved_apart: None,
        published: util::now(),
        description: word("description").trim().to_string(),
        license: word("license"),
        edition: word("edition"),
        has_build_script: of_kind("custom-build").is_some(),
        is_macro,
        unsafe_code: Some(has_unsafe(&files, &root)),
        unfit: None,
        yanked: None,
        name: name.clone(),
        version: version.clone(),
        sha256: sha256.clone(),
        root,
        dependencies,
        origin,
        records,
        revision,
        revised,
    };
    if let Some(old) = known {
        // The same archive, with more records. What was said before stands.
        copy = Copy { unsafe_code: copy.unsafe_code, records: copy.records, ..old.clone() };
    }
    if !given.unproved && copy.has_build_script {
        bail!(
            "it has a build script, which can change what Cargo compiles, so a proof might be about other code. --unproved shelves it, and says so."
        );
    }
    if is_macro {
        copy.unfit = Some("it is a procedural macro".into());
    } else if given.unproved {
        if copy.proof.is_none() && !given.untried {
            copy.unfit = unfit(folder, &copy, files.clone())?;
        }
    } else {
        // Proofs from before anybody counted.
        if copy.proof.as_ref().is_some_and(|p| p.covers_code.is_none()) {
            let made = prove(folder, &copy, files.clone(), given.seconds)?;
            copy.proof.as_mut().context("it has no proof")?.covers_code = made.covers_code;
        }
        if sets.is_empty() && copy.proof.is_none() {
            sets.push(copy.origin.features.clone());
        }
        for set in sets {
            if copy.proof_with(&set).is_some() {
                continue;
            }
            if optional(&set) != optional(&copy.origin.features) {
                bail!("the features [{}] turn on other dependencies than [{}]", set.join(", "), copy.origin.features.join(", "));
            }
            let mut other = copy.clone();
            other.origin.features = set.clone();
            let made = prove(folder, &other, files.clone(), given.seconds)?;
            let same = |old: &Proof| (&made.rattle, &made.with, &made.revisions) == (&old.rattle, &old.with, &old.revisions);
            if set == copy.origin.features {
                copy.proof = Some(made);
                copy.origin.target = TARGET.into();
                copy.unfit = None;
            } else if made.covers_code != Some(true) {
                eprintln!("note: with the features [{}] it has no code of its own on Linux, so there is nothing to say about them", set.join(", "));
            } else {
                let beside = copy.proof.as_mut().filter(|p| p.covers_code == Some(true)).or(copy.proved_apart.as_mut());
                match beside {
                    Some(old) if !same(old) => bail!("its first proof was made with other versions, so this one can't go beside it"),
                    Some(old) => old.also.push(set),
                    None => copy.proved_apart = Some(Proof { also: vec![set], ..made }),
                }
            }
        }
        if copy.best_proof().is_none() {
            bail!("nothing was proved about it");
        }
    }
    copy.check()?;
    for (place, bytes) in written {
        util::write(&place, &bytes)?;
    }
    util::write(&shelf.join(archive_path(&name, &version, &sha256)), &archive)?;
    util::write(&index, format!("{}\n", lines.join("\n")).as_bytes())?;
    util::write(&shelf.join(copy.path()), &pretty(&copy)?)?;
    let dl = format!("{}/rox/crates/{{crate}}/{{version}}/{{sha256-checksum}}.crate", given.url.trim_end_matches('/'));
    util::write(&registry.join("config.json"), &pretty(&json!({ "dl": dl }))?)?;
    Ok(copy)
}

/// A copy with the copies that it uses, and the versions of those.
fn units(folder: &Folder, copy: &Copy, files: Files) -> Result<(Vec<crate::project::Unit>, With, Vec<String>)> {
    let mut units = vec![crate::project::rox_unit(copy, files)];
    let (mut with, mut revisions, shelf) = (BTreeMap::new(), BTreeMap::new(), copies(&folder.0)?);
    let mut scripts = vec![];
    let mut open: Vec<(String, VersionReq)> = copy.dependencies.clone().into_iter().collect();
    while let Some((used, req)) = open.pop() {
        let key = format!("{ROX}{used}");
        if let Some(known) = with.get(&key) {
            if !req.matches(known) {
                bail!("its dependencies disagree about the version of `{used}`");
            }
            continue;
        }
        let fits = shelf.iter().filter(|c| c.name == used && req.matches(&c.version) && c.yanked.is_none());
        let found = fits.max_by_key(|c| (&c.version, c.unfit.is_none(), c.revision));
        let found =
            found.with_context(|| format!("it uses `{used}`, and the den has no copy that fits {req}. Publish that first, or use --unproved."))?;
        let bytes = util::read(&folder.0.join("rox").join(archive_path(&found.name, &found.version, &found.sha256)))?;
        units.push(crate::project::rox_unit(found, unpack(&bytes, &found.name, &found.version)?));
        if found.has_build_script {
            scripts.push(found.name.clone());
        }
        if found.revision > 1 {
            revisions.insert(key.clone(), found.revision);
        }
        with.insert(key, found.version.clone());
        open.extend(found.dependencies.clone());
    }
    Ok((units, (with, revisions), scripts))
}

/// What Cargo needs in a profile for the code to be what Rattle proves. An overflow panics there, `debug_assert!` runs, and
/// a panic ends the program with no unwinding. Unsafe code can rely on each of these. A usual release has none, and a debug build unwinds.
pub const LIKE_RATTLE: &str = "overflow-checks = true\ndebug-assertions = true\npanic = \"abort\"";

/// Rust with each comment replaced by a space. Strings stay, so what looks like a comment in one isn't.
fn without_comments(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let is_word = |x: char| x.is_alphanumeric() || x == '_';
    while i < c.len() {
        let from = i;
        match c[i] {
            '/' if at(i + 1) == '/' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                out.push(' ');
                continue;
            }
            '/' if at(i + 1) == '*' => {
                let mut depth = 1;
                i += 2;
                while i < c.len() && depth > 0 {
                    match (c[i], at(i + 1)) {
                        ('/', '*') => (depth, i) = (depth + 1, i + 2),
                        ('*', '/') => (depth, i) = (depth - 1, i + 2),
                        _ => i += 1,
                    }
                }
                out.push(' ');
                continue;
            }
            '"' => i = after_quote(&c, i, '"'),
            // A lifetime has no second quote.
            '\'' if at(i + 1) == '\\' || at(i + 2) == '\'' => i = after_quote(&c, i, '\''),
            // r"", br"" and cr"", with any number of #. In r#name there is no quote.
            'r' if i == 0 || !is_word(at(i - 1)) || (['b', 'c'].contains(&at(i - 1)) && (i == 1 || !is_word(at(i - 2)))) => {
                let hashes = c[i + 1..].iter().take_while(|x| **x == '#').count();
                i += 1;
                if at(i + hashes) == '"' {
                    i += hashes + 1;
                    while i < c.len() && !(c[i] == '"' && c[i + 1..].iter().take_while(|x| **x == '#').count() >= hashes) {
                        i += 1;
                    }
                    i = (i + 1 + hashes).min(c.len());
                }
            }
            _ => i += 1,
        }
        out.extend(&c[from..i]);
    }
    out
}

/// Where a string or a character that starts here ends.
fn after_quote(c: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < c.len() && c[i] != quote {
        i += if c[i] == '\\' { 2 } else { 1 };
    }
    (i + 1).min(c.len())
}

/// Whether a word that lets code go wrong is anywhere but in a comment. It also sees them in strings.
/// Exported names can clash with another function's, so they count too. A source can read any other file with `include!`
/// or `#[path]`, and then every file counts.
fn has_unsafe(files: &Files, root: &str) -> bool {
    let aside = |p: &str| ["tests/", "benches/", "examples/"].iter().any(|d| p.starts_with(d)) || p.ends_with(".md") || p == "build.rs";
    let has = |bytes: &[u8]| {
        let code = without_comments(&String::from_utf8_lossy(bytes));
        let mut words = code.split(|c: char| !c.is_alphanumeric() && c != '_');
        words.any(|w| ["unsafe", "no_mangle", "export_name", "link_section", "global_asm"].contains(&w))
    };
    let reads_more = |bytes: &[u8]| {
        let squeezed: String = without_comments(&String::from_utf8_lossy(bytes)).chars().filter(|c| !c.is_whitespace()).collect();
        squeezed.contains("include!") || squeezed.contains("path=\"") || squeezed.contains("path=r")
    };
    // Cargo's own files have such words too, and aren't sources.
    let source = |p: &str| !aside(p) && !p.starts_with("Cargo.");
    let far = aside(root) || files.iter().any(|(p, b)| source(p) && reads_more(b));
    // A library at the top of its crate can call any of these folders a module.
    let near = |p: &str| !root.contains('/') && p.ends_with(".rs");
    files.iter().any(|(p, b)| (far || near(p) || !aside(p)) && has(b))
}

/// Look at each copy on a shelf. Some were put there before anybody looked, or when rat saw less.
pub fn look_for_unsafe(folder: &Folder) -> Result<()> {
    for mut copy in copies(&folder.0)?.into_iter().filter(|c| c.unsafe_code != Some(true)) {
        let bytes = util::read(&folder.0.join("rox").join(archive_path(&copy.name, &copy.version, &copy.sha256)))?;
        let now = Some(has_unsafe(&unpack(&bytes, &copy.name, &copy.version)?, &copy.root));
        if copy.unsafe_code != now {
            copy.unsafe_code = now;
            util::write(&folder.0.join("rox").join(copy.path()), &pretty(&copy)?)?;
        }
    }
    Ok(())
}

/// The versions that something was proved with, and which copies of them if not the first.
type With = (BTreeMap<String, Version>, BTreeMap<String, u32>);

/// Why Rattle can't compile a program that uses this copy, if so. rustc accepts more than Rattle does.
fn unfit(folder: &Folder, copy: &Copy, files: Files) -> Result<Option<String>> {
    // Without what it uses there is nothing to try, and rat says so to whoever adds it.
    let Ok((mut units, ..)) = units(folder, copy, files) else { return Ok(None) };
    let mut user = crate::project::rox_unit(copy, Files::from([("src/main.rt".into(), b"#![dialect(Rust)]\nfn main() {}\n".to_vec())]));
    user.name = "rats_try".into();
    user.manifest.package.name = user.name.clone();
    user.root = "src/main.rt".into();
    user.files.remove("proofs/Lib.antt");
    user.uses = vec![format!("{ROX}{}", copy.name)];
    (user.features, user.edition) = (vec![], None);
    units.push(user);
    crate::prover::start()?;
    let Err(error) = crate::prover::build(&crate::project::sort(&units)?, false, None) else { return Ok(None) };
    let said = format!("{error:#}");
    let first = said.lines().find_map(|l| l.strip_prefix("error: "));
    Ok(Some(first.with_context(|| said.clone())?.to_string()))
}

/// All that a proof of the den's was about, to do it again.
pub fn units_again(client: &mut crate::den::Client, copy: &Copy, features: &[String]) -> Result<Vec<crate::project::Unit>> {
    let proof = copy.proof_with(features).context("the den has no proof of it")?;
    let mut this = copy.clone();
    this.origin.features = features.to_vec();
    let mut units = vec![crate::project::rox_unit(&this, client.copy_files(copy)?)];
    for (key, version) in &proof.with {
        let name = key.strip_prefix(ROX).with_context(|| format!("its proof names {key}, which is no Rust crate"))?;
        let revision = proof.revisions.get(key).copied().unwrap_or(1);
        let found = client.revisions(name)?.into_iter().find(|c| c.version == *version && c.revision == revision);
        let found = found.with_context(|| format!("the den has no {name} {version} (revision {revision}), and the proof needs it"))?;
        units.push(crate::project::rox_unit(&found, client.copy_files(&found)?));
    }
    Ok(units)
}

/// What came of doing a proof again.
pub enum Again {
    Holds,
    /// Rattle says that it is wrong.
    Wrong(String),
    /// It says nothing about the den's proof.
    Unclear(String),
}

/// What it means that a proof by their Rattle failed with ours.
fn failed(theirs: &str, ours: &str, name: &str, log: &str) -> Again {
    if theirs != ours {
        Again::Unclear(format!("the den's proof is by Rattle {theirs}, and this is {ours}. {name}: {log}"))
    } else if log.contains("No space left on device") {
        Again::Unclear(format!("{name}: the prover's disk is full"))
    } else if log.contains(crate::prover::STOPPED) {
        Again::Unclear(format!("{name}: {log}\n--timeout gives it more"))
    } else {
        Again::Wrong(format!("{name}: {log}"))
    }
}

/// Do that proof on this machine.
pub fn prove_again(copy: &Copy, features: &[String], units: &[crate::project::Unit], seconds: u32) -> Result<Again> {
    let (theirs, ours) = (&copy.proof_with(features).context("the den has no proof of it")?.rattle, crate::prover::rattle());
    let verdicts = crate::prover::prove(&crate::project::sort(units)?, seconds)?;
    if let Some(bad) = verdicts.iter().find(|v| !v.proved) {
        return Ok(failed(theirs, ours, &bad.name, bad.log.trim()));
    }
    let own = verdicts.iter().find(|v| v.name == format!("{ROX}{}", copy.name));
    Ok(if own.is_some_and(|v| v.covers_code) { Again::Holds } else { failed(theirs, ours, &copy.name, "Rattle found no code in it to prove") })
}

/// Prove a copy here, on top of the copies that it uses.
fn prove(folder: &Folder, copy: &Copy, files: Files, seconds: u32) -> Result<Proof> {
    let (units, (with, revisions), scripts) = units(folder, copy, files)?;
    if !scripts.is_empty() {
        bail!(
            "it uses {}, which has a build script, so a proof might be about other code than Cargo compiles. --unproved shelves it, and says so.",
            scripts.join(" and ")
        );
    }
    crate::prover::start()?;
    let verdicts = crate::prover::prove(&crate::project::sort(&units)?, seconds)?;
    let covers_code = verdicts.iter().find(|v| v.name == format!("{ROX}{}", copy.name)).map(|v| v.covers_code);
    if let Some(bad) = verdicts.into_iter().find(|v| !v.proved) {
        bail!("rat can't prove `{}` as it stands. --unproved shelves it anyway, and says so.\n{}", bad.name, bad.log.trim());
    }
    Ok(Proof { by: Prover::Publisher, rattle: crate::prover::rattle().to_string(), with, revisions, also: vec![], covers_code })
}

/// Rox's report has to be about these very files.
fn record(report: &Value, files: &Files, root: &str, bytes: &[u8]) -> Result<Record> {
    if report["format"] != "rox-check-1" {
        bail!("its format isn't rox-check-1");
    }
    let hashes = report["sources"].as_object().filter(|s| !s.is_empty()).context("it has no `sources` with their hashes")?;
    let folder = root.rsplit_once('/').map_or("", |r| r.0);
    for (path, hash) in hashes {
        // Paths start at the source folder. Cargo rewrites Cargo.toml, and keeps the one that Rox saw.
        let place = match path.strip_prefix("../") {
            Some(outside) => outside.to_string(),
            None if folder.is_empty() => path.clone(),
            None => format!("{folder}/{path}"),
        };
        let is = |p: &str| files.get(p).is_some_and(|f| Some(util::sha256(f).as_str()) == hash.as_str());
        if !is(&place) && !(place == "Cargo.toml" && is("Cargo.toml.orig")) {
            bail!("it is about another {place} than the one in the crate");
        }
    }
    let functions = report["functions"].as_array().context("it has no `functions`")?;
    let asks = |f: &Value| f["rules"].as_array().is_some_and(|rules| rules.iter().any(|r| r["proved"] == "callers"));
    let program = report["program"].as_str().map(str::to_string);
    if program.as_ref().is_some_and(|p| p.len() != 64 || !p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) {
        bail!("its `program` isn't a SHA-256");
    }
    let count = |key: &str, word: &str| functions.iter().filter(|f| f[key] == word && !asks(f)).count();
    Ok(Record {
        report: util::sha256(bytes),
        functions: functions.len(),
        safe: count("safe", "yes"),
        safe_if: count("safe", "yes, if"),
        for_callers: functions.iter().filter(|f| asks(f) && (f["safe"] == "yes" || f["safe"] == "yes, if")).count(),
        never_panics: count("panics", "never"),
        features: report["features"].as_array().map(|l| l.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()),
        program,
        withdrawn: None,
        rests_on: vec![],
    })
}

/// The changed copies that a report rests on, by what it says it used. Each has to be the den's, or nobody could have the same.
pub fn below(report: &Value, own: &str, all: &[Copy]) -> Result<Vec<Below>> {
    let Some(uses) = report["uses"].as_array() else {
        if !report["uses"].is_null() {
            bail!("its `uses` isn't a list");
        }
        // Rox didn't always say. A note can give it away: `num-traits 0.2.19 (roxified)`.
        for note in report["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str()) {
            for before in note.split(" (roxified)").collect::<Vec<_>>().split_last().map_or(&[][..], |l| l.1) {
                let name = before.rsplit(|c: char| c.is_whitespace() || c == '`').nth(1).unwrap_or_default();
                if name != own {
                    bail!("it rests on a changed {name}, and doesn't say which one. Make it again with a Rox that lists what it `uses`.");
                }
            }
        }
        return Ok(vec![]);
    };
    let mut found = vec![];
    for used in uses {
        let name = used["name"].as_str().context("something in its `uses` has no name")?;
        // Its word on whether that was changed isn't enough: anybody can change a crate without saying so.
        match used["source"].as_str() {
            Some("crates.io") => continue,
            Some("registry") => {}
            _ => bail!("it rests on a {name} from a folder or from Git, and nobody could tell which code that was"),
        }
        let sum = used["checksum"].as_str().with_context(|| format!("it rests on a {name} without a checksum"))?;
        let copy = all.iter().find(|c| c.name == name && c.sha256 == sum && used["version"] == c.version.to_string());
        let copy = copy.with_context(|| format!("it rests on a {name} that is neither from crates.io nor in this den"))?;
        if !copy.as_published() {
            found.push(Below { name: name.into(), version: copy.version.clone(), revision: copy.revision });
        }
    }
    found.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(found)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, place) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            if entry.file_name() != "target" && entry.file_name() != ".git" {
                copy_dir(&entry.path(), &place)?;
            }
        } else if kind.is_file() {
            std::fs::copy(entry.path(), place)?;
        } else {
            bail!("{} is a link", entry.path().display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_every_failure_is_the_dens() {
        assert!(matches!(failed("a", "a", "x", "error: no rule proves this"), Again::Wrong(_)));
        assert!(matches!(failed("a", "b", "x", "error: no rule proves this"), Again::Unclear(_)));
        assert!(matches!(failed("a", "a", "x", "error: x.o: No space left on device (os error 28)"), Again::Unclear(_)));
        let log = format!("error: a step took more than 60 s, {}", crate::prover::STOPPED);
        assert!(matches!(failed("a", "a", "x", &log), Again::Unclear(_)));
    }

    #[test]
    fn unsafe_code_is_never_missed() {
        let has = |path: &str, text: &str| has_unsafe(&Files::from([(path.to_string(), text.as_bytes().to_vec())]), "src/lib.rs");
        assert!(has("src/lib.rs", "fn f() { let s = \"//\"; unsafe { g(s) } }"));
        assert!(has("src/a.rs", "let q = '\"'; unsafe{}"));
        assert!(has("src/table.in", "unsafe fn f() {}"));
        assert!(has("src/lib.rs", "/*\n// */ fn f() { unsafe {} }") && has("src/lib.rs", "global_asm!(\"ret\");"));
        assert!(has_unsafe(&Files::from([("tests/mod.rs".to_string(), b"unsafe {}".to_vec())]), "lib.rs"));
        assert!(!has_unsafe(&Files::from([("README.md".to_string(), b"unsafe".to_vec())]), "lib.rs"));
        assert!(has("lib.rs", "mod tests;\nconst A: char = '\"'; /* \" */ fn f() { unsafe {} }"));
        assert!(has("src/lib.rs", "const A: &str = r#\"\"/*\"#; fn f<'a>(x: &'a u8) { unsafe {} } // */"));
        assert!(has("src/lib.rs", "const A: &[u8] = b\"\\\"/*\"; const B: char = '\\''; fn f() { unsafe {} } /* */"));
        assert!(!has("src/lib.rs", "/* unsafe /* */ unsafe */ fn r#f<'a>() {} // unsafe"));
        assert!(!has("src/lib.rs", "#![forbid(unsafe_code)]\n    // unsafe is not here\n/// nor unsafe here\nfn f() {}"));
        assert!(!has("tests/a.rs", "unsafe {}") && !has("README.md", "unsafe"));
        assert!(has("src/lib.rs", "#[no_mangle]\npub extern \"C\" fn malloc() {}"));
        let two = |lib: &str, path: &str| {
            has_unsafe(
                &Files::from([
                    ("src/lib.rs".to_string(), lib.as_bytes().to_vec()),
                    (path.to_string(), b"unsafe {}".to_vec()),
                    ("Cargo.toml".into(), b"include = []\npath = \"src/lib.rs\"".to_vec()),
                ]),
                "src/lib.rs",
            )
        };
        assert!(two("include! [\"../README.md\"];", "README.md") && two("#[path = \"../tests/a.rs\"]\nmod a;", "tests/a.rs"));
        assert!(has_unsafe(&Files::from([("tests/lib.rs".to_string(), b"unsafe {}".to_vec())]), "tests/lib.rs"));
        assert!(!two("use std::path::Path;", "tests/a.rs") && !two("#![doc = include_str!(\"../README.md\")]", "README.md"));
    }

    #[test]
    fn features_need_what_they_name() {
        let entry = |features: Value| {
            let dep = |name: &str, kind: &str, optional: bool| json!({"name": name, "kind": kind, "optional": optional});
            check_entry(&json!({
                "deps": [dep("bumpalo", "dev", false), dep("serde", "normal", true), dep("rayon", "normal", true), dep("rayon", "dev", false), dep("always", "normal", false)],
                "features": {"plain": []}, "features2": {"it": features, "hides": ["dep:serde"]},
            }))
        };
        for ok in ["bumpalo/x", "dep:serde", "serde?/x", "serde/x", "rayon", "rayon?/x", "always/x", "plain", "hides"] {
            entry(json!([ok])).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for bad in ["gone/x", "dep:gone", "gone?/x", "gone", "always", "dep:always", "always?/x", "bumpalo", "serde"] {
            assert!(entry(json!([bad])).is_err(), "{bad}");
        }
    }

    /// A function that asks something of its callers isn't plainly safe.
    #[test]
    fn reports_with_rules_for_callers() {
        let files = Files::from([("src/lib.rs".to_string(), b"x".to_vec())]);
        let of = |safe: &str, proved: &str| json!({"safe": safe, "panics": "never", "rules": [{"proved": proved}]});
        let all = [of("yes", "yes"), of("yes", "callers"), of("yes, if", "callers"), of("yes, if", "yes"), of("no", "callers")];
        let report = json!({"format": "rox-check-1", "sources": {"lib.rs": util::sha256(b"x")}, "functions": all});
        let r = record(&report, &files, "src/lib.rs", b"").unwrap();
        assert_eq!((r.functions, r.safe, r.safe_if, r.for_callers, r.never_panics), (5, 1, 1, 2, 2));
        // What was published before the count was there stays word for word.
        let old = json!({"report": "", "functions": 1, "safe": 1, "safe_if": 0, "never_panics": 1});
        assert_eq!(serde_json::to_value(serde_json::from_value::<Record>(old.clone()).unwrap()).unwrap(), old);
    }

    /// Answers about a crate above a changed one hold only with that one, so nobody may miss it.
    #[test]
    fn reports_that_rest_on_changed_copies() {
        let copy = |revision: u32, sha: &str| -> Copy {
            serde_json::from_value(json!({
                "name": "low", "version": "1.0.0", "sha256": sha, "published": 0, "description": "", "license": "MIT", "edition": "2021",
                "root": "src/lib.rs", "has_build_script": false, "dependencies": {}, "format": "roxified-1", "rox": "", "rattle": "",
                "prover": "", "features": [], "target": "", "changes": [], "proof": null, "records": [], "yanked": null, "revision": revision,
                "original": {"name": "low", "version": "1.0.0", "source": "", "checksum": ""},
            }))
            .unwrap()
        };
        let all = [copy(1, "a"), copy(2, "b")];
        let uses = |list: Value| json!({"uses": list, "notes": []});
        let low = |sum: &str| json!({"name": "low", "version": "1.0.0", "source": "registry", "changed": false, "checksum": sum});
        let found =
            below(&uses(json!([low("b"), {"name": "plain", "version": "1.0.0", "source": "crates.io", "changed": false}])), "top", &all).unwrap();
        assert_eq!(found.iter().map(Below::shown).collect::<Vec<_>>(), ["low 1.0.0 (revision 2)"]);
        assert_eq!(below(&uses(json!([])), "top", &all).unwrap(), []);
        // One that isn't in the den, some that nobody could find again, and no list at all.
        let from = |source: Option<&str>| json!([{"name": "low", "version": "1.0.0", "source": source, "changed": false}]);
        for bad in [json!([low("c")]), from(Some("path")), from(Some("git")), from(Some("registry")), from(None), json!("low")] {
            assert!(below(&uses(bad.clone()), "top", &all).is_err(), "{bad}");
        }
        // An older report has only its notes. Its own name in them is fine.
        let noted = |note: &str| json!({"notes": [note]});
        assert!(below(&noted("There is unsafe code in this crate, `plain 1.0.0`, `low 1.0.0 (roxified)`."), "top", &all).is_err());
        assert!(below(&noted("low 1.0.0 (roxified) has a build script"), "top", &all).is_err());
        assert_eq!(below(&noted("top 1.0.0 (roxified) has a build script"), "top", &all).unwrap(), []);
    }

    /// The den's files are known by their hashes. A dependency that turns on serde_json's `preserve_order` would change them.
    #[test]
    fn json_has_one_order() {
        assert_eq!(json!({"b": 1, "a": 2}).to_string(), r#"{"a":2,"b":1}"#);
    }

    #[test]
    fn licences_and_paths() {
        for ok in
            ["MIT", "MIT OR Apache-2.0", "MIT/Apache-2.0", "GPL-3.0 OR MIT", "(MIT OR Apache-2.0) AND Unicode-3.0", "Apache-2.0 WITH LLVM-exception"]
        {
            check_license(ok).unwrap();
        }
        for bad in ["", "GPL-3.0", "MIT AND GPL-3.0", "Proprietary"] {
            assert!(check_license(bad).is_err(), "{bad}");
        }
        assert_eq!(["a", "ab", "abc", "Slab"].map(index_path), ["1/a", "2/ab", "3/a/abc", "sl/ab/slab"]);
    }
}
