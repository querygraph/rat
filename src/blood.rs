//! Blood packages in a den: a second language, on a shelf of its own under the same signature.
//!
//!   blood/index/NAME.json        its releases
//!   blood/reports/SHA256.json    what the den found when it checked one, word for word
//!   blood/git/NAME.git/          a plain Git repository, which the ordinary `blood pkg add` reads
//!
//! The checks need Blood, and they run the package's own tests. So they run somewhere else, in a container with no network and
//! no key, and leave report.json and source.bundle. rat takes those in and keeps the den's rules, which need no compiler.
//!
//! A repository has one commit for each release, with no parent. So a new release adds objects and never replaces one.
use crate::count;
use crate::den::{Folder, Summary, pretty};
use crate::proofs::Proofs;
use crate::proving;
use crate::release::lookalike;
use crate::site::{self, View, e};
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How rat and the record of proofs name a Blood package.
pub const PREFIX: &str = "blood:";
pub const HOME: &str = "https://den.blood.fast";
/// The packages that come with Blood.
const OWN: &str = include_str!("../assets/blood-packages.txt");
const MOST_BYTES: u64 = 32 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub versions: Vec<Release>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    /// The commit under the tag vVERSION in the den's repository, and Blood's hash of its files.
    pub commit: String,
    pub hash: String,
    pub published: u64,
    pub description: String,
    /// Where the author has it, and the author's commit with the same files.
    pub repository: String,
    pub source: String,
    /// What a program has to grant it.
    pub caps: BTreeSet<String>,
    /// Whether it runs C code.
    pub ffi: bool,
    pub report: String,
    pub yanked: Option<String>,
}

/// What the checks found.
#[derive(Debug, Deserialize)]
pub struct Report {
    name: String,
    version: Version,
    tag: String,
    commit: String,
    hash: String,
    author_url: String,
    author_commit: String,
    caps: BTreeSet<String>,
    ffi: bool,
    compiler: String,
    /// The signature of each public item.
    api: BTreeSet<String>,
    tests: Tests,
    safety: Safety,
    contracts: Vec<Contract>,
    /// Files with unsafe code, or that call other languages.
    #[serde(default)]
    native_or_unsafe: BTreeSet<String>,
    #[serde(default)]
    summary: String,
}

#[derive(Debug, Deserialize)]
struct Tests {
    native: Run,
    /// In Blood's interpreter.
    vm: Run,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Run {
    picked: usize,
    passed: usize,
    stopped_after_seconds: Option<u32>,
}

/// The overflow and bounds checks in its own code. Blood proves some before the program runs, and the others stop it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Safety {
    proved: usize,
    total: usize,
    at_run_time: Vec<String>,
    /// Functions that Blood's prover left out. Their checks aren't in the numbers above.
    skipped_functions: usize,
    unavailable: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Contract {
    requires: usize,
    ensures: usize,
}

fn is_name(name: &str) -> bool {
    let word =
        |w: &str| w.starts_with(|c: char| c.is_ascii_lowercase()) && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    name.len() <= 64 && name.split('.').all(word)
}

fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether Blood's `^` keeps these two apart.
fn breaking(old: &Version, new: &Version) -> bool {
    old.major != new.major || (old.major == 0 && old.minor != new.minor)
}

impl Report {
    fn read(bytes: &[u8]) -> Result<Report> {
        let report: Report = serde_json::from_slice(bytes).context("can't read the report about a Blood package")?;
        report.check()?;
        Ok(report)
    }

    fn check(&self) -> Result<()> {
        let at = format!("{} {}", self.name, self.version);
        if !is_name(&self.name) {
            bail!("`{}` can't name a Blood package here: use lower-case words joined by dots", self.name);
        }
        let first = self.name.split('.').next().unwrap_or_default();
        if OWN.split_whitespace().any(|own| own == first) {
            bail!("`{first}` is the name of a package that comes with Blood");
        }
        if !self.version.pre.is_empty() || !self.version.build.is_empty() || self.tag != format!("v{}", self.version) {
            bail!("the tag of {at} has to be v and its version, three numbers");
        }
        if !is_commit(&self.commit) || !is_commit(&self.author_commit) || !self.hash.strip_prefix("blake3:").is_some_and(util::is_sha256) {
            bail!("the report about {at} names no commit or hash");
        }
        let plain = |text: &str| !text.contains(|c: char| c.is_whitespace() || c.is_control() || "@\"'<>`".contains(c));
        if !self.author_url.starts_with("https://") || !plain(&self.author_url) || self.caps.iter().any(|c| !plain(c)) {
            bail!("the report about {at} has an address or a permission that isn't one");
        }
        let (native, vm) = (&self.tests.native, &self.tests.vm);
        if native.passed != native.picked || native.stopped_after_seconds.is_some() {
            bail!("the tests of {at} don't pass");
        }
        if vm.stopped_after_seconds.is_none() && (vm.passed != vm.picked || vm.picked != native.picked) {
            bail!("the tests of {at} don't pass in Blood's interpreter");
        }
        if self.safety.unavailable.is_none() && self.safety.proved + self.safety.at_run_time.len() != self.safety.total {
            bail!("the report about {at} counts its safety checks wrongly");
        }
        Ok(())
    }

    /// The rules between a release and the one before it.
    fn follows(&self, last: &Report) -> Result<()> {
        if self.version <= last.version {
            bail!("{} {} isn't newer than {}", self.name, self.version, last.version);
        }
        if self.author_url != last.author_url {
            bail!("{} comes from {}, and this release doesn't", self.name, last.author_url);
        }
        if let Some(gone) = last.api.difference(&self.api).next().filter(|_| !breaking(&last.version, &self.version)) {
            bail!("{} {} changes or removes `{gone}`, so its number has to say that it breaks something", self.name, self.version);
        }
        Ok(())
    }

    /// What it may do that the release before it might not. A person says yes to each.
    fn asks(&self, last: Option<&Report>) -> BTreeSet<String> {
        let had = |cap: &String| last.is_some_and(|l| l.caps.contains(cap));
        let mut asks: BTreeSet<String> = self.caps.iter().filter(|c| !had(c)).cloned().collect();
        if self.ffi && !last.is_some_and(|l| l.ffi) {
            asks.insert("ffi".into());
        }
        if !self.native_or_unsafe.is_empty() && !last.is_some_and(|l| !l.native_or_unsafe.is_empty()) {
            asks.insert("unsafe".into());
        }
        asks
    }

    fn release(&self, report: String, published: u64) -> Release {
        Release {
            version: self.version.clone(),
            commit: self.commit.clone(),
            hash: self.hash.clone(),
            published,
            description: self.summary.clone(),
            repository: self.author_url.clone(),
            source: self.author_commit.clone(),
            caps: self.caps.clone(),
            ffi: self.ffi,
            report,
            yanked: None,
        }
    }

    fn contracts(&self) -> (usize, usize) {
        self.contracts.iter().fold((0, 0), |(r, e), c| (r + c.requires, e + c.ensures))
    }

    fn compiler(&self) -> &str {
        self.compiler.split(" (").next().unwrap_or_default()
    }

    /// Each kind of check and what came of it, as text that needs no escaping but `e`.
    fn said(&self) -> Vec<(&'static str, String)> {
        let (native, vm, safety) = (&self.tests.native, &self.tests.vm, &self.safety);
        let tested = match native.picked {
            0 => "It has no tests.".into(),
            n if vm.stopped_after_seconds.is_none() => {
                format!("The den ran {} itself, compiled and in Blood’s interpreter, and all passed.", count(n, "test"))
            }
            n => format!("The den ran {} itself, compiled, and all passed. The interpreter ran out of time.", count(n, "test")),
        };
        let left = safety.at_run_time.len();
        let skipped = safety.skipped_functions;
        let mut safe = match (&safety.unavailable, safety.total) {
            (Some(_), _) => "Not measured.".into(),
            (None, 0) if skipped > 0 => "Blood’s prover found no overflow or bounds check in what it read.".into(),
            (None, 0) => "Its own code needs no overflow or bounds check.".into(),
            (None, n) if left == 0 && skipped > 0 => {
                format!("Blood proved the {} that it looked at in advance.", count(n, "overflow and bounds check"))
            }
            (None, n) if left == 0 => format!("Blood proved all {} in advance.", count(n, "overflow and bounds check")),
            (None, n) => {
                let proved = safety.proved;
                format!("Blood proved {proved} of {} in advance. The other {left} can stop the program.", count(n, "overflow and bounds check"))
            }
        };
        if safety.unavailable.is_none() && skipped > 0 {
            safe += &format!(" It skipped {}, so nothing is known about the checks there.", count(skipped, "function"));
        }
        let stated = match self.contracts() {
            (0, 0) => "It states none.".into(),
            (r, e) => {
                format!("{} and {}, checked while the program runs. Nobody has proved them.", count(r, "precondition"), count(e, "postcondition"))
            }
        };
        vec![("Tested", tested), ("Safety", safe), ("Contracts", stated)]
    }
}

pub fn index(folder: &Folder, name: &str) -> Result<Option<Index>> {
    let path = folder.0.join(index_path(name));
    if !is_name(name) || !path.exists() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&util::read(&path)?).with_context(|| format!("can't read {}", path.display()))?))
}

pub fn index_path(name: &str) -> String {
    format!("blood/index/{name}.json")
}

fn names(folder: &Folder) -> Result<Vec<String>> {
    let dir = folder.0.join("blood/index");
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut names = vec![];
    for entry in std::fs::read_dir(dir)? {
        names.extend(entry?.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string));
    }
    names.sort();
    Ok(names)
}

/// The newest release that wasn't yanked.
pub fn best(index: &Index) -> Option<&Release> {
    index.versions.iter().rfind(|r| r.yanked.is_none())
}

/// What den.json says about each of them.
pub fn summaries(folder: &Folder) -> Result<BTreeMap<String, Summary>> {
    let mut all = BTreeMap::new();
    for name in names(folder)? {
        let bytes = util::read(&folder.0.join(index_path(&name)))?;
        let index: Index = serde_json::from_slice(&bytes)?;
        let top = best(&index);
        let description = top.or(index.versions.last()).map_or(String::new(), |r| r.description.clone());
        all.insert(name, Summary { index: util::sha256(&bytes), latest: top.map(|r| r.version.clone()), description });
    }
    Ok(all)
}

fn report(folder: &Folder, release: &Release) -> Result<Report> {
    let bytes = util::read(&folder.0.join(format!("blood/reports/{}.json", release.report)))?;
    if util::sha256(&bytes) != release.report {
        bail!("the report {} was changed", release.report);
    }
    Report::read(&bytes)
}

fn repository(folder: &Folder, name: &str) -> PathBuf {
    folder.0.join(format!("blood/git/{name}.git"))
}

/// Git with none of this machine's settings, and without the upkeep that it does after some commands. That would pack the
/// objects anew, while a file in the den has to stay as it is.
fn git(repo: &Path, args: &[&str]) -> Result<String> {
    git_reading(repo, args, Stdio::null())
}

fn git_reading(repo: &Path, args: &[&str], from: Stdio) -> Result<String> {
    let done = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "maintenance.auto=false", "-c", "gc.auto=0", "-c", "core.multiPackIndex=false"])
        .arg("--git-dir")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(from)
        .output()
        .context("rat needs `git`")?;
    if !done.status.success() {
        bail!("git {}: {}", args[0], String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

/// The files of a commit are plain ones, and say the name and version that the report has.
fn check_files(repo: &Path, report: &Report) -> Result<()> {
    let at = format!("{} {}", report.name, report.version);
    let listed = git(repo, &["ls-tree", "-r", "-z", &report.commit])?;
    let files: Vec<(&str, &str)> = listed.split('\0').filter_map(|l| l.split_once('\t')).collect();
    if let Some((_, odd)) = files.iter().find(|(kind, _)| !kind.starts_with("100644 blob") && !kind.starts_with("100755 blob")) {
        bail!("{odd} in {at} isn't a plain file");
    }
    if !files.iter().any(|(_, path)| path.starts_with("LICENSE") && !path.contains('/')) {
        bail!("{at} has no LICENSE file");
    }
    let manifest = git(repo, &["cat-file", "blob", &format!("{}:package.blood", report.commit)]).context("no package.blood")?;
    let says = |key: &str, value: &str| {
        let close = |text: &str| text.trim_start().strip_prefix('"').and_then(|t| t.split_once('"')).is_some_and(|(is, _)| is == value);
        manifest.lines().any(|l| l.trim_start().strip_prefix(key).and_then(|l| l.strip_prefix(':')).is_some_and(close))
    };
    if !says("name", &report.name) || !says("version", &report.version.to_string()) {
        bail!("the package.blood of {at} has another name or version");
    }
    Ok(())
}

/// What a repository has to list, so that Git reads it from any web server.
fn refs(index: &Index) -> String {
    let newest = index.versions.last().map_or(String::new(), |r| format!("{}\trefs/heads/main\n", r.commit));
    let mut tags: Vec<String> = index.versions.iter().map(|r| format!("{}\trefs/tags/v{}\n", r.commit, r.version)).collect();
    tags.sort_by(|a, b| a.split_once('\t').cmp(&b.split_once('\t')).then_with(|| a.cmp(b)));
    tags.sort_by_key(|t| t.split_once('\t').map(|(_, name)| name.to_string()));
    newest + &tags.concat()
}

fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let place = to.join(entry.file_name());
        if entry.file_type()?.is_dir() { copy_folder(&entry.path(), &place)? } else { std::fs::copy(entry.path(), place).map(|_| ())? }
    }
    Ok(())
}

/// A copy of the den's repository of a package with one more release in it.
fn with_release(old: &Path, new: &Path, bundle: &Path, report: &Report) -> Result<()> {
    if old.exists() {
        copy_folder(old, new)?;
    } else {
        git(new, &["init", "-q", "--bare", "--initial-branch=main", &new.to_string_lossy()])?;
    }
    for dir in ["hooks", "branches", "info/exclude", "description"] {
        let path = new.join(dir);
        if path.is_dir() {
            std::fs::remove_dir_all(path)?
        } else if path.exists() {
            std::fs::remove_file(path)?
        }
    }
    // Git takes a folder for a repository only with these two, and a web server or an archive can lose empty ones.
    std::fs::create_dir_all(new.join("refs/heads"))?;
    std::fs::create_dir_all(new.join("objects/pack"))?;
    let tag = format!("refs/tags/{}", report.tag);
    let bundle = std::fs::canonicalize(bundle).with_context(|| format!("can't read {}", bundle.display()))?;
    let packs = || -> Result<BTreeSet<PathBuf>> { Ok(std::fs::read_dir(new.join("objects/pack"))?.flatten().map(|f| f.path()).collect()) };
    let before = packs()?;
    let settings = ["-c", "fetch.fsckObjects=true"];
    let fetch = ["fetch", "-q", "--no-tags", "--no-write-fetch-head", &bundle.to_string_lossy(), &format!("{tag}:{tag}")].map(str::to_string);
    git(new, &settings.into_iter().chain(fetch.iter().map(String::as_str)).collect::<Vec<_>>())?;
    let (is, parents) = (git(new, &["rev-parse", &tag])?, git(new, &["rev-list", "--count", &tag])?);
    if is.trim() != report.commit || parents.trim() != "1" {
        bail!("the bundle doesn't have the one commit that the report is about");
    }
    // Every object becomes a file of its own. Git asks for that first, and where it has to look for a pack instead, the
    // answers "not found" on the way there can stop it: Apple's Git hangs when they come compressed over HTTP/2.
    let aside = new.with_extension("packs");
    std::fs::create_dir_all(&aside)?;
    for file in packs()?.difference(&before) {
        std::fs::rename(file, aside.join(file.file_name().context("no name")?))?;
    }
    for file in std::fs::read_dir(&aside)?.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "pack")) {
        git_reading(new, &["unpack-objects", "-q", "--strict"], std::fs::File::open(file)?.into())?;
    }
    check_files(new, report)?;
    git(new, &["update-ref", "refs/heads/main", &report.commit])?;
    git(new, &["pack-refs", "--all", "--prune"])?;
    git(new, &["update-server-info"])?;
    Ok(())
}

/// Take in a release that was checked: `from` has report.json and source.bundle. `approve` has what a person said yes to.
pub fn take(folder: &Folder, from: &Path, approve: &[String]) -> Result<(String, Release)> {
    let (bytes, bundle) = (util::read(&from.join("report.json"))?, from.join("source.bundle"));
    if std::fs::metadata(&bundle).with_context(|| format!("can't read {}", bundle.display()))?.len() > MOST_BYTES {
        bail!("it has more than {} MiB", MOST_BYTES >> 20);
    }
    let new = Report::read(&bytes)?;
    let (name, all) = (new.name.clone(), names(folder)?);
    if let Some(near) = all.iter().find(|other| **other != name && lookalike(&name, other)) {
        bail!("`{name}` looks too much like `{near}`, which the den has");
    }
    let mut index = index(folder, &name)?.unwrap_or_else(|| Index { name: name.clone(), versions: vec![] });
    let last = index.versions.last().map(|r| report(folder, r)).transpose()?;
    if let Some(last) = &last {
        new.follows(last)?;
    }
    let waits: Vec<String> = new.asks(last.as_ref()).into_iter().filter(|a| !approve.contains(a)).collect();
    if !waits.is_empty() {
        bail!("{name} {} asks for {}. If that is all right, say --approve {}", new.version, waits.join(", "), waits.join(","));
    }
    let (place, hash) = (repository(folder, &name), util::sha256(&bytes));
    let shelf = place.parent().context("no folder")?;
    std::fs::create_dir_all(shelf)?;
    let work = tempfile::Builder::new().prefix(".new-").tempdir_in(shelf)?;
    let made = work.path().join("new.git");
    with_release(&place, &made, &bundle, &new)?;
    util::write(&folder.0.join(format!("blood/reports/{hash}.json")), &bytes)?;
    if place.exists() {
        std::fs::rename(&place, work.path().join("old.git"))?;
    }
    std::fs::rename(&made, &place)?;
    let release = new.release(hash, util::now());
    index.versions.push(release.clone());
    util::write(&folder.0.join(index_path(&name)), &pretty(&index)?)?;
    Ok((name, release))
}

pub fn yank(folder: &Folder, name: &str, version: &Version, why: String) -> Result<()> {
    let mut index = index(folder, name)?.with_context(|| format!("the den has no Blood package `{name}`"))?;
    index.versions.iter_mut().find(|r| r.version == *version).with_context(|| format!("the den has no {name} {version}"))?.yanked = Some(why);
    util::write(&folder.0.join(index_path(name)), &pretty(&index)?)
}

/// The later index has every release of the older one, and none changed.
pub fn only_grew(old: &Index, new: &Index) -> Result<()> {
    for was in &old.versions {
        let Some(is) = new.versions.iter().find(|r| r.version == was.version) else {
            bail!("{} {} is gone from the den, and a den never forgets a release", old.name, was.version);
        };
        if *was != (Release { yanked: was.yanked.clone(), ..is.clone() }) {
            bail!("{} {} changed after it was published", old.name, was.version);
        }
    }
    Ok(())
}

/// The files that a repository may have. Everything in the den is public, and Git would act on some others.
fn served(path: &str) -> bool {
    let object = path.strip_prefix("objects/").and_then(|p| p.split_once('/'));
    // The den's first release for Blood came in a pack, and what is public stays.
    let pack = path.strip_prefix("objects/pack/pack-").and_then(|p| p.split_once('.'));
    ["HEAD", "config", "packed-refs", "info/refs", "objects/info/packs"].contains(&path)
        || object.is_some_and(|(first, rest)| first.len() == 2 && is_commit(&format!("{first}{rest}")))
        || pack.is_some_and(|(hash, end)| is_commit(hash) && ["pack", "idx", "rev"].contains(&end))
}

fn files_below(dir: &Path, at: &str, found: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{at}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() { files_below(&entry.path(), &(name + "/"), found)? } else { found.push(name) }
    }
    Ok(())
}

/// Check every release, and that the shelf only grew since `base`.
pub fn check(folder: &Folder, base: Option<&Folder>) -> Result<usize> {
    let (mut many, all) = (0, names(folder)?);
    for (n, name) in all.iter().enumerate() {
        if let Some(near) = all[n + 1..].iter().find(|other| lookalike(name, other)) {
            bail!("the Blood packages `{name}` and `{near}` look too much alike");
        }
        let index = index(folder, name)?.with_context(|| format!("`{name}` can't name a Blood package"))?;
        if index.name != *name || index.versions.is_empty() {
            bail!("{} isn't about `{name}`", index_path(name));
        }
        let repo = repository(folder, name);
        let mut files = vec![];
        files_below(&repo, "", &mut files)?;
        if let Some(odd) = files.iter().find(|f| !served(f)) {
            bail!("the repository of {name} has {odd}, which doesn't belong there");
        }
        std::fs::create_dir_all(repo.join("refs/heads"))?;
        git(&repo, &["fsck", "--full", "--strict", "--no-dangling"]).with_context(|| format!("the repository of {name} is broken"))?;
        let mut last: Option<Report> = None;
        for release in &index.versions {
            let at = format!("the Blood package {name} {}", release.version);
            let found = report(folder, release).with_context(|| format!("in {at}"))?;
            if found.name != *name
                || (Release { yanked: release.yanked.clone(), ..found.release(release.report.clone(), release.published) }) != *release
            {
                bail!("the index of {at} says other things than its report");
            }
            if git(&repo, &["rev-parse", &format!("refs/tags/{}", found.tag)])?.trim() != release.commit {
                bail!("the tag of {at} is on another commit");
            }
            check_files(&repo, &found)?;
            if let Some(last) = &last {
                found.follows(last)?;
            }
            last = Some(found);
            many += 1;
        }
        if util::read(&repo.join("info/refs"))? != refs(&index).as_bytes() {
            bail!("the repository of {name} lists other releases than its index");
        }
    }
    if let Some(base) = base {
        for name in names(base)? {
            let old = index(base, &name)?.context("no index")?;
            let new = index(folder, &name)?.with_context(|| format!("the Blood package `{name}` is gone, and a den never forgets a package"))?;
            only_grew(&old, &new)?;
        }
    }
    Ok(many)
}

/// The command that puts a release into a program.
pub fn command(name: &str, release: &Release) -> String {
    let mut grants = String::new();
    if !release.caps.is_empty() {
        grants += &format!(" --caps {}", release.caps.iter().cloned().collect::<Vec<_>>().join(","));
    }
    if release.ffi {
        grants += " --allow-ffi";
    }
    format!("blood pkg add {HOME}/{name}.git --name {name} --tag v{} --hash {}{grants}", release.version, release.hash)
}

fn about(release: &Release) -> &str {
    if release.description.is_empty() { "Its author didn’t say what it is for." } else { &release.description }
}

/// What a program has to grant it.
pub fn asks(release: &Release) -> String {
    let words: Vec<&str> = release.caps.iter().map(String::as_str).chain(release.ffi.then_some("C code")).collect();
    if words.is_empty() { "It asks for nothing.".into() } else { format!("Your program has to allow {}.", words.join(", ")) }
}

fn note(report: &Report) -> String {
    let safety = &report.safety;
    let safe = match safety.total {
        0 => String::new(),
        n => format!(
            "<span class=\"{}\">{} of {}</span> proved in advance · ",
            if safety.proved == n { "yes" } else { "no" },
            safety.proved,
            count(n, "safety check")
        ),
    };
    format!("{safe}{} passed", count(report.tests.native.picked, "test"))
}

fn package(index: &Index, reports: &[Report], proofs: &Proofs) -> String {
    let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
    let (top, about) = (&index.versions[at], &reports[at]);
    let source = e(&top.repository);
    let mut body = format!(
        "<h1>{}</h1>\n<p class=\"lead\">{}</p>\n<pre>{}</pre>\n<p>{}</p>\n<dl><dt>Source</dt><dd>The same files as commit <code>{}</code> of <a rel=\"nofollow\" href=\"{source}\">{source}</a>. Blood’s own hash of both is equal.</dd>",
        e(&index.name),
        e(self::about(top)),
        e(&command(&index.name, top)),
        e(&asks(top)),
        &top.source[..12],
    );
    for (what, said) in about.said() {
        body += &format!("<dt>{what}</dt><dd>{}</dd>", e(&said));
    }
    body += &format!(
        "<dt>Checked</dt><dd>With {}. <a href=\"/blood/reports/{}.json\">The full report</a></dd></dl>\n<h2>Releases</h2>\n<ul class=\"releases\">\n",
        e(about.compiler()),
        top.report
    );
    for (r, about) in index.versions.iter().zip(reports).rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |why| format!("<p class=\"no\">Yanked: {}</p>", e(why)));
        body += &format!(
            "<li><a href=\"/blood/reports/{}.json\"><strong>{}</strong></a> <small>{}</small><p>{}</p>{yanked}{}<p class=\"hash\">{}</p></li>\n",
            r.report,
            r.version,
            util::date(r.published),
            note(about),
            proving::lines(proofs.of(&format!("{PREFIX}{}", index.name), &r.version)),
            e(&r.hash)
        );
    }
    body + "</ul>"
}

/// The view for Blood, which den.blood.fast opens with.
pub fn pages(folder: &Folder, proofs: &Proofs) -> Result<usize> {
    let (mut list, mut many) = (String::new(), 0);
    let (mut proved, mut total) = (0, 0);
    for name in names(folder)? {
        let index = index(folder, &name)?.context("no index")?;
        let reports: Vec<Report> = index.versions.iter().map(|r| report(folder, r)).collect::<Result<_>>()?;
        let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
        let (top, about) = (&index.versions[at], &reports[at]);
        list +=
            &site::row(&format!("/blood/p/{name}.html"), &site::mark("blood", 44), &name, &top.version.to_string(), self::about(top), &note(about));
        proved += about.safety.proved;
        total += about.safety.total;
        let html = site::page(View::BLOOD, &format!("{name} · den.blood.fast"), &top.description, &package(&index, &reports, proofs));
        util::write(&folder.0.join(format!("blood/p/{name}.html")), html.as_bytes())?;
        many += 1;
    }
    if many == 0 {
        return Ok(0);
    }
    let body = format!(
        r#"<h1>The Blood den</h1>
<p class="lead">Packages for Blood. The den builds and tests every release itself, and says what Blood proved, what is checked while your program runs, and what was only tested. A release here can’t change.</p>
<section id="proving" class="proving"><h2>Continuous Proving</h2>
{motto}<p>Few real packages are proved from end to end. In Blood, a proof in part is the normal case: the compiler proves some overflow and bounds checks in advance and leaves the others to run time. So the den takes such packages, shows what is still open, and counts again with every release. We call this Continuous Proving.</p>
<p>Today {proved} of {all} are proved in advance, in {packages}.</p></section>
<section id="packages"><h2>{mark}Packages</h2>
<p>You install them with the ordinary <code>blood</code> command, and each page has the line to paste.</p>
<ul class="list">
{list}</ul></section>
<section id="rattle"><h2>{rattle}Rattle packages</h2>
<p>This den keeps another language too. <a href="https://den.rattle.fast/">Show the Rattle packages and Rust crates</a>. One signed list covers both, and a change in either has to pass the checks of the whole den.</p></section>"#,
        motto = proving::MOTTO,
        all = count(total, "safety check"),
        packages = count(many, "package"),
        mark = site::mark("blood", 44),
        rattle = site::mark("rattle", 44),
    );
    let html = site::page(View::BLOOD, "den.blood.fast", "Packages for Blood, with what was proved and what was checked", &body);
    util::write(&folder.0.join("blood/index.html"), html.as_bytes())?;
    Ok(many + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(change: impl FnOnce(&mut serde_json::Value)) -> Result<Report> {
        let run = serde_json::json!({"picked": 2, "passed": 2});
        let mut value = serde_json::json!({
            "name": "ferry", "version": "0.1.0", "tag": "v0.1.0", "commit": "a".repeat(40), "hash": format!("blake3:{}", "b".repeat(64)),
            "author_url": "https://example.com/ferry.git", "author_commit": "c".repeat(40), "caps": [], "ffi": false,
            "compiler": "blood 0.0.24 (x)", "api": ["fn a()"], "tests": {"native": run, "vm": run},
            "safety": {"proved": 1, "total": 2, "at_run_time": ["a.blood:1"]}, "contracts": [{"name": "a", "requires": 1, "ensures": 2}]
        });
        change(&mut value);
        Report::read(&serde_json::to_vec(&value)?)
    }

    #[test]
    fn a_report_has_to_make_sense() {
        assert!(report(|_| ()).is_ok());
        let wrong: [(&str, serde_json::Value, &str); 9] = [
            ("/name", "Ferry".into(), "can't name"),
            ("/name", "../ferry".into(), "can't name"),
            ("/name", "csv.fast".into(), "comes with Blood"),
            ("/tag", "v0.2.0".into(), "the tag"),
            ("/commit", "main".into(), "no commit"),
            ("/author_url", "https://me@example.com/x".into(), "isn't one"),
            ("/tests/native/passed", 1.into(), "don't pass"),
            ("/tests/vm/passed", 1.into(), "interpreter"),
            ("/safety/proved", 2.into(), "counts"),
        ];
        for (at, value, why) in wrong {
            let said = report(|r| *r.pointer_mut(at).unwrap() = value.clone()).map(|_| ()).unwrap_err().to_string();
            assert!(said.contains(why), "{at} {value}: {said}");
        }
        assert!(report(|r| r["tests"]["vm"] = serde_json::json!({"stopped_after_seconds": 60})).is_ok());
    }

    #[test]
    fn skipped_functions_are_never_called_proved() {
        let said = |proved: usize, left: &[&str], skipped: usize| {
            let safety = serde_json::json!({"proved": proved, "total": proved + left.len(), "at_run_time": left, "skipped_functions": skipped});
            report(|r| r["safety"] = safety).unwrap().said()[1].1.clone()
        };
        assert_eq!(said(5, &[], 0), "Blood proved all 5 overflow and bounds checks in advance.");
        for text in [said(5, &[], 2), said(0, &[], 2), said(1, &["a.blood:1"], 2)] {
            assert!(text.contains("skipped 2 functions") && !text.contains("all") && !text.contains("needs no"), "{text}");
        }
    }

    #[test]
    fn a_release_follows_the_one_before_it() {
        let old = report(|_| ()).unwrap();
        let next = |version: &str, api: &[&str]| {
            report(|r| {
                (r["version"], r["tag"], r["api"]) = (version.into(), format!("v{version}").into(), api.into());
            })
            .unwrap()
        };
        assert!(next("0.1.1", &["fn a()", "fn b()"]).follows(&old).is_ok());
        assert!(next("0.1.1", &["fn b()"]).follows(&old).unwrap_err().to_string().contains("breaks something"));
        assert!(next("0.2.0", &["fn b()"]).follows(&old).is_ok());
        assert!(next("0.1.0", &["fn a()"]).follows(&old).unwrap_err().to_string().contains("isn't newer"));
        let more = report(|r| (r["caps"], r["ffi"]) = (serde_json::json!(["Net"]), true.into())).unwrap();
        assert_eq!(more.asks(Some(&old)).into_iter().collect::<Vec<_>>(), ["Net", "ffi"]);
        assert!(more.asks(Some(&more)).is_empty() && old.asks(None).is_empty());
    }
}
