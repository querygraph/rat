//! Scripts: single Rust source files under the same signature as the rest of the den, apart from its crates and packages.
//!
//!   scripts/index/NAME.json      a script's releases
//!   scripts/source/SHA256.rs     the text of one, which never changes
//!
//! Each release says in which dialect of Rust it is written. The keeper says so when the script comes in, and the signature
//! covers it. rat doesn't look into the text to see whether that is right. A dialect that rat doesn't know is refused
//! everywhere, never guessed. And rat only hands a script over. It never runs one.
use crate::den::{Client, Folder, Root, pretty};
use crate::manifest::check_name;
use crate::release::lookalike;
use crate::said::say;
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;

/// How `den yank` names one.
pub const PREFIX: &str = "script:";
/// The dialects that this rat knows.
const DIALECTS: [&str; 1] = ["rats"];
const MOST_BYTES: u64 = 1 << 20;

pub type Listed = BTreeMap<String, Summary>;

/// Search the signed list by dialect without fetching a script or its index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub index: String,
    pub latest: Option<Version>,
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dialect: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub versions: Vec<Release>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    /// Any text here, so that a rat which doesn't know a newer release's dialect can still read the older ones.
    pub dialect: String,
    pub sha256: String,
    pub bytes: u64,
    pub license: String,
    pub description: String,
    pub published: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yanked: Option<String>,
}

pub fn check_dialect(dialect: &str) -> Result<()> {
    if !DIALECTS.contains(&dialect) {
        bail!("rat doesn't know the dialect `{dialect}`. It knows {}", DIALECTS.join(", "));
    }
    Ok(())
}

pub fn index_path(name: &str) -> String {
    format!("scripts/index/{name}.json")
}

fn source_path(sha256: &str) -> String {
    format!("scripts/source/{sha256}.rs")
}

/// The text of a script, if it can be one.
fn text(bytes: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(bytes).ok().filter(|t| !t.contains('\0')).context("a script has to be UTF-8 text")?;
    if text.trim().is_empty() {
        bail!("the script is empty");
    }
    // `cargo script` reads what a file needs from a block between `---` at its top. A script here needs nothing but itself.
    let shebang = |line: &&str| line.starts_with("#!") && !line.starts_with("#![");
    let mut lines = text.trim_start_matches('\u{feff}').lines().enumerate().filter(|(n, line)| !(*n == 0 && shebang(line)));
    if lines.find(|(_, line)| !line.trim().is_empty()).is_some_and(|(_, line)| line.starts_with("---")) {
        bail!("the script has a header for Cargo, and it has to do without one");
    }
    Ok(text)
}

impl Index {
    fn read(bytes: &[u8], name: &str) -> Result<Index> {
        let index: Index = serde_json::from_slice(bytes).with_context(|| format!("can't read the index of the script `{name}`"))?;
        if index.name != name || index.versions.is_empty() {
            bail!("the index of the script `{name}` isn't about it");
        }
        Ok(index)
    }

    /// The newest release that wasn't yanked, and a finished one if there is any.
    pub(crate) fn best(&self) -> Option<&Release> {
        let live = || self.versions.iter().rev().filter(|r| r.yanked.is_none());
        live().find(|r| r.version.pre.is_empty()).or_else(|| live().next())
    }

    /// A release can be yanked, and nothing else about it can change.
    fn kept_by(&self, later: &Index) -> Result<()> {
        for was in &self.versions {
            let Some(is) = later.versions.iter().find(|r| r.version == was.version) else {
                bail!("the script {} {} is gone from the den, and a den never forgets a release", self.name, was.version);
            };
            if (Release { yanked: was.yanked.clone(), ..is.clone() }) != *was {
                bail!("the script {} {} changed after it was published", self.name, was.version);
            }
        }
        Ok(())
    }
}

/// The names of the files in one of the folders, without their ending.
fn stems(folder: &Folder, dir: &str, ending: &str) -> Result<Vec<String>> {
    let dir = folder.0.join("scripts").join(dir);
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut stems = vec![];
    for entry in std::fs::read_dir(&dir).with_context(|| format!("can't read {}", dir.display()))? {
        let name = entry?.file_name();
        let stem = name.to_str().and_then(|n| n.strip_suffix(ending));
        stems.push(stem.with_context(|| format!("{} doesn't belong in {}", name.to_string_lossy(), dir.display()))?.to_string());
    }
    stems.sort();
    Ok(stems)
}

pub(crate) fn names(folder: &Folder) -> Result<Vec<String>> {
    stems(folder, "index", ".json")
}

pub(crate) fn index(folder: &Folder, name: &str) -> Result<Option<Index>> {
    check_name(name)?;
    let path = folder.0.join(index_path(name));
    path.exists().then(|| Index::read(&util::read(&path)?, name)).transpose()
}

fn save(folder: &Folder, index: &Index) -> Result<()> {
    util::write(&folder.0.join(index_path(&index.name)), &pretty(index)?)
}

/// What `rat den script` was told about a new one.
pub struct New<'a> {
    pub name: &'a str,
    pub version: Version,
    pub dialect: &'a str,
    pub license: &'a str,
    pub about: &'a str,
}

/// Put a release into the den. It is there for others once the den is signed.
pub fn take(folder: &Folder, file: &Path, new: New) -> Result<Release> {
    check_name(new.name)?;
    check_dialect(new.dialect)?;
    if new.license.trim().is_empty() || new.about.trim().is_empty() {
        bail!("--license and --about have to say something");
    }
    if file.extension().is_none_or(|e| e != "rs") {
        bail!("{} isn't a .rs file", file.display());
    }
    let bytes = util::read_most(file, MOST_BYTES)?;
    text(&bytes).with_context(|| format!("in {}", file.display()))?;
    let had = index(folder, new.name)?;
    if had.is_none()
        && let Some(near) = names(folder)?.iter().find(|other| lookalike(new.name, other))
    {
        bail!("`{}` looks too much like the script `{near}`, which the den has", new.name);
    }
    let mut index = had.unwrap_or_else(|| Index { name: new.name.into(), versions: vec![] });
    if let Some(last) = index.versions.last().filter(|last| last.version >= new.version) {
        bail!("the den has the script {} {} already, and a new release needs a higher number", new.name, last.version);
    }
    let release = Release {
        version: new.version,
        dialect: new.dialect.into(),
        sha256: util::sha256(&bytes),
        bytes: bytes.len() as u64,
        license: new.license.trim().into(),
        description: new.about.trim().into(),
        published: util::now(),
        yanked: None,
    };
    util::write(&folder.0.join(source_path(&release.sha256)), &bytes)?;
    index.versions.push(release.clone());
    save(folder, &index)?;
    Ok(release)
}

pub fn yank(folder: &Folder, name: &str, version: &Version, why: String) -> Result<()> {
    let mut index = index(folder, name)?.with_context(|| format!("the den has no script `{name}`"))?;
    let release = index.versions.iter_mut().find(|r| r.version == *version);
    release.with_context(|| format!("the den has no script {name} {version}"))?.yanked = Some(why);
    save(folder, &index)
}

/// The scripts' part of den.json.
pub fn summaries(folder: &Folder) -> Result<Listed> {
    let mut listed = Listed::new();
    for name in names(folder)? {
        let index = index(folder, &name)?.context("no index")?;
        let best = index.best();
        let shown = best.or(index.versions.last()).context("no script versions")?;
        let hash = util::sha256(&util::read(&folder.0.join(index_path(&name)))?);
        let summary =
            Summary { index: hash, latest: best.map(|r| r.version.clone()), description: shown.description.clone(), dialect: shown.dialect.clone() };
        listed.insert(name, summary);
    }
    Ok(listed)
}

/// Check every script of a den, and that they only grew since `base`. Says how many releases there are.
pub fn check(folder: &Folder, base: Option<&Folder>) -> Result<usize> {
    let (names, mut sources, mut count) = (names(folder)?, BTreeSet::new(), 0);
    for (n, name) in names.iter().enumerate() {
        if let Some(near) = names[n + 1..].iter().find(|other| lookalike(name, other)) {
            bail!("the scripts `{name}` and `{near}` look too much alike");
        }
        let index = index(folder, name)?.context("no index")?;
        if index.versions.windows(2).any(|w| w[0].version >= w[1].version) {
            bail!("{} isn't in order", index_path(name));
        }
        for release in &index.versions {
            check_release(folder, release).with_context(|| format!("in the script {name} {}", release.version))?;
            sources.insert(release.sha256.clone());
            count += 1;
        }
    }
    if let Some(stray) = stems(folder, "source", ".rs")?.iter().find(|s| !sources.contains(*s)) {
        bail!("{} belongs to no script", source_path(stray));
    }
    if let Some(base) = base {
        for name in self::names(base)? {
            let old = self::index(base, &name)?.context("no index")?;
            let new = self::index(folder, &name)?;
            old.kept_by(&new.with_context(|| format!("the script `{name}` is gone, and a den never forgets a script"))?)?;
        }
    }
    Ok(count)
}

fn check_release(folder: &Folder, release: &Release) -> Result<()> {
    check_dialect(&release.dialect)?;
    if release.license.trim().is_empty() || release.description.trim().is_empty() {
        bail!("its license or its description says nothing");
    }
    if !util::is_sha256(&release.sha256) {
        bail!("it has no proper hash");
    }
    let bytes = util::read_most(&folder.0.join(source_path(&release.sha256)), MOST_BYTES)?;
    if util::sha256(&bytes) != release.sha256 || bytes.len() as u64 != release.bytes {
        bail!("its text isn't the one that the index names");
    }
    text(&bytes).map(|_| ())
}

/// No script that the older list has went or changed.
pub fn grew(old: &Root, new: &Root, read: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<()> {
    for (name, was) in &old.scripts {
        let is = &new.scripts[name];
        if was.index != is.index {
            Index::read(&read(&was.index)?, name)?.kept_by(&Index::read(&read(&is.index)?, name)?)?;
        }
    }
    Ok(())
}

fn fetch_index(client: &mut Client, name: &str) -> Result<Index> {
    let want = client.root()?.scripts.get(name).map(|s| s.index.clone()).with_context(|| format!("the den has no script `{name}`"))?;
    let path = index_path(name);
    let (bytes, kept) = client.index_file(&path, &want).with_context(|| format!("can't get the index of the script `{name}`"))?;
    let index = Index::read(&bytes, name)?;
    if let Some(old) = kept.and_then(|k| Index::read(&k, name).ok()) {
        old.kept_by(&index)?;
    }
    client.keep_index(&path, &bytes)?;
    Ok(index)
}

/// Read only the signed index. Retrieving source is a separate request.
pub fn info(client: &mut Client, name: &str, json: bool) -> Result<()> {
    check_name(name)?;
    let index = fetch_index(client, name)?;
    if json {
        return say("info-script-1", serde_json::to_value(index)?);
    }
    println!("script:{name}");
    for release in index.versions.iter().rev() {
        let state = release.yanked.as_ref().map_or(String::new(), |why| format!("  yanked: {why}"));
        println!("  {}  {}  {}  {} bytes{state}", release.version, release.dialect, release.license, release.bytes);
        println!("  {}\n  sha256 {}", release.description, release.sha256);
    }
    if let Some(top) = index.best() {
        println!("\nrat script {name}@{} --dialect {}", top.version, top.dialect);
    }
    Ok(())
}

/// What `rat script` was asked for.
pub struct Asked<'a> {
    /// NAME for the newest release, or NAME@VERSION.
    pub name: &'a str,
    pub dialect: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub json: bool,
}

/// Hand over the exact text of a script, on stdout or in a new file.
pub fn hand_over(mut client: Client, asked: &Asked) -> Result<()> {
    let (name, version) = match asked.name.split_once('@') {
        Some((name, version)) => (name, Some(Version::parse(version).with_context(|| format!("`{version}` is no version"))?)),
        None => (asked.name, None),
    };
    check_name(name)?;
    if let Some(dialect) = asked.dialect {
        check_dialect(dialect)?;
    }
    let index = fetch_index(&mut client, name)?;
    let release = match &version {
        Some(version) => index.versions.iter().find(|r| r.version == *version).with_context(|| format!("the den has no script {name} {version}"))?,
        None => index.best().with_context(|| format!("every release of the script {name} was yanked"))?,
    };
    let at = format!("the script {name} {}", release.version);
    check_dialect(&release.dialect).with_context(|| format!("{at} needs a newer rat"))?;
    if let Some(dialect) = asked.dialect.filter(|d| *d != release.dialect) {
        bail!("{at} is in the dialect `{}`, not `{dialect}`", release.dialect);
    }
    let bytes = client.report(&source_path(&release.sha256), &release.sha256).with_context(|| format!("can't get {at}"))?;
    let source = text(&bytes).with_context(|| format!("in {at}"))?;
    if let Some(why) = &release.yanked {
        eprintln!("warning: {at} was yanked: {why}");
    }
    if let Some(output) = asked.output {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(output);
        file.and_then(|mut f| f.write_all(&bytes)).with_context(|| format!("can't write {} as a new file", output.display()))?;
    }
    if asked.json {
        let mut about = serde_json::to_value(release)?;
        about["name"] = name.into();
        about["source"] = source.into();
        return say("script-1", about);
    }
    if asked.output.is_none() {
        let mut out = std::io::stdout().lock();
        out.write_all(&bytes)?;
        out.flush()?;
    }
    Ok(())
}
