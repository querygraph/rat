//! Soundness modules. The worker compiles and checks them away from the signing key.
//! Rat checks the report against the files and serves both as published. Theorems
//! concern the named models. None is a certificate for the JAR or its compiler.
use crate::den::{Client, Folder, Root};
use crate::shelf::{self, Language, Listed, Report as _};
use crate::util;
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const FORMAT: &str = "rat-soundness-1";
const MOST_BYTES: u64 = 64 << 20;

pub struct Soundness;
pub type Index = shelf::Index<Release>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub module: String,
    pub origin: String,
    pub license: String,
    pub description: String,
    pub files: BTreeMap<String, String>,
    pub report: String,
    pub published: u64,
    pub yanked: Option<String>,
}

/// A recheck cannot move a release to another project or substitute other bytes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Inputs {
    module: String,
    origin: String,
    files: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub format: String,
    pub name: String,
    pub version: Version,
    pub module: String,
    pub origin: String,
    pub license: String,
    pub description: String,
    #[serde(rename = "compiler")]
    pub built_with: String,
    pub checker: String,
    pub files: BTreeMap<String, String>,
    pub claims: Vec<Claim>,
    pub tests: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub name: String,
    pub statement: String,
    pub scope: String,
    pub evidence: String,
}

impl shelf::Release for Release {
    type Version = Version;
    type Files = Inputs;

    fn version(&self) -> &Version {
        &self.version
    }

    fn files(&self) -> Inputs {
        Inputs { module: self.module.clone(), origin: self.origin.clone(), files: self.files.clone() }
    }

    fn published(&self) -> u64 {
        self.published
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn report(&self) -> &str {
        &self.report
    }

    fn yanked(&self) -> &Option<String> {
        &self.yanked
    }

    fn yanked_mut(&mut self) -> &mut Option<String> {
        &mut self.yanked
    }
}

fn plain(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

impl shelf::Report for Report {
    type Release = Release;

    fn read(bytes: &[u8]) -> Result<Self> {
        let r: Report = serde_json::from_slice(bytes).context("can't read the Soundness module report")?;
        ensure!(r.format == FORMAT, "expected {FORMAT}");
        ensure!(Soundness::is_name(&r.name), "invalid Soundness module name `{}`", r.name);
        ensure!(r.module.split_once('/').is_some_and(|(p, m)| Soundness::is_name(p) && Soundness::is_name(m)), "expected project/module");
        ensure!(r.version.build.is_empty(), "a module release cannot carry SemVer build metadata");
        ensure!([&r.origin, &r.description, &r.license, &r.built_with, &r.checker].iter().all(|s| plain(s)), "missing or invalid module metadata");
        ensure!(r.checker.len() <= 80, "checker name is too long for a Den count");
        ensure!(!r.files.is_empty(), "a Soundness module needs files");
        let mut seen = BTreeSet::new();
        for (name, hash) in &r.files {
            let file = name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
                && !name.ends_with('.');
            ensure!(file && seen.insert(name.to_ascii_lowercase()), "invalid or ambiguous module file `{name}`");
            ensure!(util::is_sha256(hash), "invalid SHA-256 for {name}");
        }
        let mut names = BTreeSet::new();
        for claim in &r.claims {
            ensure!(plain(&claim.name) && names.insert(&claim.name), "missing or repeated model claim name");
            ensure!(plain(&claim.statement) && plain(&claim.scope), "{} needs a statement and a scope", claim.name);
            ensure!(r.files.contains_key(&claim.evidence), "no evidence file for {}", claim.name);
        }
        Ok(r)
    }

    fn name(&self) -> &str {
        &self.name
    }

    // As for Vox, the count identifies the checker and the compiler separately.
    fn compiler(&self) -> &str {
        &self.checker
    }

    fn on(&self) -> String {
        self.built_with.clone()
    }

    fn release(&self, report: String, published: u64) -> Release {
        Release {
            version: self.version.clone(),
            module: self.module.clone(),
            origin: self.origin.clone(),
            license: self.license.clone(),
            description: self.description.clone(),
            files: self.files.clone(),
            report,
            published,
            yanked: None,
        }
    }

    fn follows(&self, last: &Report) -> Result<()> {
        ensure!(self.version > last.version, "{} {} isn't newer than {}", self.name, self.version, last.version);
        ensure!(self.origin == last.origin && self.module == last.module, "{} has changed its origin or module", self.name);
        Ok(())
    }

    fn asks(&self, last: Option<&Report>) -> BTreeSet<String> {
        if last.is_some_and(|old| !self.lost(old).is_empty()) { BTreeSet::from(["contracts".into()]) } else { BTreeSet::new() }
    }

    fn lost(&self, last: &Report) -> Vec<String> {
        let mut lost = vec![];
        for old in &last.claims {
            if !self.claims.iter().any(|c| c.name == old.name && c.statement == old.statement && c.scope == old.scope) {
                lost.push(format!("model claim {} ({})", old.name, old.scope));
            }
        }
        if self.tests < last.tests {
            lost.push(format!("{} fewer test cases", last.tests - self.tests));
        }
        lost
    }
}

pub fn path(name: &str, version: &Version, file: &str) -> String {
    format!("soundness/pkg/{name}/{version}/{file}")
}

/// Assemble the whole directory before making it visible. Never merge with or overwrite an older one.
fn install(to: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    ensure!(!to.try_exists()?, "{} already exists", to.display());
    let parent = to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let assembled = stage.path().join("module");
    fs::create_dir(&assembled)?;
    write(&assembled)?;
    fs::rename(&assembled, to).with_context(|| format!("can't install {}", to.display()))
}

fn entries(at: &Path) -> Result<BTreeSet<String>> {
    ensure!(fs::symlink_metadata(at)?.is_dir(), "{} must be a directory", at.display());
    fs::read_dir(at)?.map(|entry| entry?.file_name().into_string().ok().context("invalid file name")).collect()
}

/// Write the same bytes we checked. A directory with even one extra file isn't the published module.
fn check(at: &Path, files: &BTreeMap<String, String>, copy_to: Option<&Path>) -> Result<()> {
    ensure!(entries(at)?.iter().eq(files.keys()), "{} has missing or unlisted files", at.display());
    for (name, wanted) in files {
        let source = at.join(name);
        ensure!(fs::symlink_metadata(&source)?.is_file(), "{} must be a regular file", source.display());
        let bytes = util::read_most(&source, MOST_BYTES)?;
        ensure!(util::sha256(&bytes) == *wanted, "{} differs from the Soundness report", source.display());
        if let Some(to) = copy_to {
            util::write(&to.join(name), &bytes)?;
        }
    }
    Ok(())
}

impl Language for Soundness {
    const PREFIX: &'static str = "soundness:";
    const FOLDER: &'static str = "soundness";
    const KIND: &'static str = "Soundness module";
    type Release = Release;
    type Report = Report;

    fn is_name(name: &str) -> bool {
        name.starts_with(|c: char| c.is_ascii_lowercase()) && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c))
    }

    fn compiler(said: &str) -> &str {
        said
    }

    fn built_by(with: &BTreeMap<String, String>) -> Result<String> {
        with.get("proscala").filter(|s| plain(s)).cloned().context("a failed Soundness count needs the compiler in with.proscala")
    }

    fn listed(root: &Root) -> &Listed {
        &root.soundness
    }

    fn listed_mut(root: &mut Root) -> &mut Listed {
        &mut root.soundness
    }

    fn store(folder: &Folder, from: &Path, report: &Report) -> Result<()> {
        let at = folder.0.join("soundness/pkg").join(&report.name);
        let version = report.version.to_string();
        let copy = |dest: &Path| check(&from.join("files"), &report.files, Some(dest));
        if at.try_exists()? {
            ensure!(fs::symlink_metadata(&at)?.is_dir(), "{} must be a directory", at.display());
            install(&at.join(version), copy)
        } else {
            // A failed first submission must not leave an unindexed package behind.
            install(&at, |dest| copy(&dest.join(version)))
        }
    }

    fn check_files(folder: &Folder, index: &Index, _: &[Report]) -> Result<()> {
        let at = folder.0.join("soundness/pkg").join(&index.name);
        ensure!(entries(&at)? == index.versions.iter().map(|r| r.version.to_string()).collect(), "unexpected versions for {}", index.name);
        for r in &index.versions {
            check(&at.join(r.version.to_string()), &r.files, None)?;
        }
        Ok(())
    }

    fn check_rest(folder: &Folder) -> Result<()> {
        let at = folder.0.join("soundness/pkg");
        if at.try_exists()? {
            ensure!(entries(&at)?.into_iter().eq(shelf::names::<Self>(folder)?), "unlisted Soundness modules");
        }
        Ok(())
    }
}

pub fn is_report(from: &Path) -> Result<bool> {
    let bytes = util::read_most(&from.join("report.json"), 16 << 20)?;
    let header: serde_json::Value = serde_json::from_slice(&bytes).context("can't read report.json")?;
    if let Some(format) = header["format"].as_str().filter(|s| s.starts_with("rat-soundness-")) {
        ensure!(format == FORMAT, "expected {FORMAT}");
        return Ok(true);
    }
    Ok(false)
}

fn find(client: &mut Client, name: &str) -> Result<Index> {
    ensure!(Soundness::is_name(name), "invalid Soundness module name");
    shelf::fetch::<Soundness>(client, name)?.with_context(|| format!("the den has no Soundness module `{name}`"))
}

/// Fetch a byte-for-byte intake directory. Rat never runs code from the release.
pub fn fetch(client: &mut Client, name: &str, version: Option<&str>, destination: &Path) -> Result<()> {
    let name = name.strip_prefix(Soundness::PREFIX).unwrap_or(name);
    let index = find(client, name)?;
    let release = match version {
        Some(v) => index.versions.iter().find(|r| r.version.to_string() == v).with_context(|| format!("no {name} {v}"))?,
        None => shelf::best(&index).context("no available release")?,
    };
    ensure!(release.yanked.is_none(), "{name} {} was yanked", release.version);
    let hash = &release.report;
    let bytes = client.report(&shelf::report_path::<Soundness>(hash), hash)?;
    let report = Report::read(&bytes)?;
    ensure!(report.name == name && report.release(hash.clone(), release.published) == *release, "release differs from its report");
    install(destination, |out| {
        util::write(&out.join("report.json"), &bytes)?;
        for (file, hash) in &report.files {
            let file_bytes = client.report(&path(name, &report.version, file), hash)?;
            util::write(&out.join("files").join(file), &file_bytes)?;
        }
        Ok(())
    })?;
    println!("Fetched soundness:{name} {} to {}", release.version, destination.display());
    Ok(())
}

pub fn info(client: &mut Client, name: &str, as_json: bool) -> Result<()> {
    let index = find(client, name)?;
    let proofs = client.proofs()?;
    let key = Soundness::in_counts(name);
    let top = shelf::best(&index).or(index.versions.last()).context("no releases")?;
    let version = top.version.to_string();
    let counts = || proofs.counted(&key, &version);
    let hash = counts().filter_map(|c| c.report.as_ref()).next_back().unwrap_or(&top.report);
    let report = shelf::fetch_report::<Soundness>(client, hash)?;
    ensure!(
        report.name == name
            && report.version == top.version
            && report.files == top.files
            && report.module == top.module
            && report.origin == top.origin,
        "the latest report belongs to a different module or release"
    );
    if as_json {
        let mut said = json!(index);
        for (release, shown) in index.versions.iter().zip(said["versions"].as_array_mut().context("no versions")?) {
            shown["counts"] = json!(proofs.counted(&key, &release.version.to_string()).collect::<Vec<_>>());
        }
        said["latest_report"] = json!(report);
        said["proof_scope"] = json!("model");
        return crate::said::say("info-soundness-1", said);
    }
    println!("{key} {version}  {}\n  {}\n  {}  {}", report.module, report.description, report.origin, report.license);
    for r in index.versions.iter().rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |why| format!("  yanked: {why}"));
        println!("  {}  {}  report {}{yanked}", r.version, util::date(r.published), r.report);
    }
    println!("Latest successful report {hash}\n  Built with {}\n  Checker {}\n  {} test cases", report.built_with, report.checker, report.tests);
    println!("  {}. No proof of the JVM executable.", crate::count(report.claims.len(), "model claim"));
    for c in &report.claims {
        println!("  {}  {}\n    Scope {}\n    Evidence {}", c.name, c.statement, c.scope, c.evidence);
    }
    for count in counts() {
        let outcome = count.report.clone().unwrap_or_else(|| format!("failed: {}", count.why));
        println!("  Recheck {}  {} on {}  {outcome}", count.when(), count.compiler, count.on);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> serde_json::Value {
        json!({
            "format":FORMAT, "name":"sample-core", "version":"0.1.0", "module":"sample/core",
            "origin":"https://example.org/project", "license":"Apache-2.0", "description":"Test module",
            "compiler":"Proscala 1", "checker":"Lean 4", "files":{"Model.lean": util::sha256(b"model")},
            "claims":[{"name":"unchanged", "statement":"Identity", "scope":"pure model", "evidence":"Model.lean"}],
            "tests":5
        })
    }

    #[test]
    fn reject_ambiguous_files_and_unbound_evidence() {
        let invalid = |r: serde_json::Value| assert!(Report::read(r.to_string().as_bytes()).is_err());
        for file in ["../elsewhere", "model.lean", "nested/file", "."] {
            let mut r = example();
            r["files"][file] = json!(util::sha256(b"extra"));
            invalid(r);
        }
        let mut r = example();
        r["claims"][0]["evidence"] = json!("Other.lean");
        invalid(r);
        let mut r = example();
        r["claims"][0]["scope"] = json!("");
        invalid(r);
        let mut r = example();
        r["claims"][0]["name"] = json!("");
        invalid(r);
    }

    #[test]
    fn origin_is_fixed_and_losing_a_claim_requires_review() -> Result<()> {
        let old = Report::read(example().to_string().as_bytes())?;
        let mut new = Report::read(example().to_string().as_bytes())?;
        assert!(new.follows(&old).is_err());
        new.version = Version::new(0, 2, 0);
        new.follows(&old)?;
        assert!(new.asks(Some(&old)).is_empty());
        new.claims[0].scope = "positive inputs only".into();
        assert!(new.asks(Some(&old)).contains("contracts"));
        new.claims.clear();
        assert!(new.asks(Some(&old)).contains("contracts"));
        new.origin = "https://example.org/another".into();
        assert!(new.follows(&old).is_err());
        Ok(())
    }

    #[test]
    fn intake_is_atomic_and_counts_are_bound_to_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = Folder(temp.path().join("den"));
        let from = temp.path().join("intake");
        let report = from.join("report.json");
        let file = from.join("files/Model.lean");
        let mut r = example();
        util::write(&report, r.to_string().as_bytes())?;
        util::write(&file, b"other")?;
        assert!(shelf::take::<Soundness>(&folder, &from, &[]).is_err());
        assert!(!folder.0.join("soundness/pkg/sample-core").exists());
        Soundness::check_rest(&folder)?;
        util::write(&file, b"model")?;
        let (name, _) = shelf::take::<Soundness>(&folder, &from, &[])?;
        let shelf = shelf::of("soundness:sample-core").unwrap().0;
        assert_eq!(shelf.check(&folder, None)?, 1);
        let (_, count) = shelf::recount::<Soundness>(&folder, &from)?;
        assert_eq!((count.compiler.as_str(), count.on.as_str()), ("Lean 4", "Proscala 1"));
        r["files"]["Model.lean"] = json!(util::sha256(b"other"));
        util::write(&report, r.to_string().as_bytes())?;
        assert!(shelf::recount::<Soundness>(&folder, &from).is_err());
        util::write(&folder.0.join(path(&name, &Version::new(0, 1, 0), "Model.lean")), b"other")?;
        assert!(shelf.check(&folder, None).is_err());
        Ok(())
    }
}
