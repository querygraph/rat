//! Blood packages in a den: a second language, on a shelf of its own under the same signature.
//!
//!   blood/index/NAME.json        its releases
//!   blood/reports/SHA256.json    what the den found when it checked one, word for word
//!   blood/git/NAME.git/          a plain Git repository, which the ordinary `blood pkg add` reads
//!
//! The checks need Blood, and they run the package's own tests. So they run somewhere else, in a container with no network and
//! no key, and leave report.json and source.bundle. rat takes those in and keeps the den's rules, which need no compiler.
//!
//! When a newer Blood comes out, the same checks are done again. What they find is one more report, and `Count` in the record of
//! proofs says when. The report that a release came in with stays as it was.
//!
//! A repository has one commit for each release, with no parent. So a new release adds objects and never replaces one.
use crate::count;
use crate::den::{Client, Folder, Summary, pretty};
use crate::proofs::{Count, Proofs, short};
use crate::proving;
use crate::release::lookalike;
use crate::site::{self, View, e};
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    /// Each function of its own. Reports of the den's first checker have none.
    #[serde(default)]
    functions: Vec<Function>,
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
    name: String,
    #[serde(default)]
    namespace: String,
    requires: usize,
    ensures: usize,
    /// Each, word for word: `requires a <= b`. The den's first checker only counted them.
    #[serde(default)]
    said: Vec<String>,
}

impl Contract {
    fn full(&self) -> String {
        if self.namespace.is_empty() { self.name.clone() } else { format!("{}.{}", self.namespace, self.name) }
    }

    /// Whether it is about this function, by its full name.
    fn of(&self, function: &str) -> bool {
        if self.namespace.is_empty() {
            function.strip_suffix(self.name.as_str()).is_some_and(|before| before.is_empty() || before.ends_with('.'))
        } else {
            function == self.full()
        }
    }
}

/// What Blood's prover says about the overflow and bounds checks of one function.
#[derive(Debug, Deserialize)]
struct Function {
    name: String,
    #[serde(default)]
    public: bool,
    proved: usize,
    /// Where each check is that can stop the program, and its kind.
    open: Vec<String>,
    /// Why the prover left it out: `generic`, or something else.
    #[serde(default)]
    skipped: Option<String>,
}

/// What comes out when a newer Blood doesn't accept a release any more.
#[derive(Debug, Deserialize)]
struct Failed {
    name: String,
    version: Version,
    commit: String,
    hash: String,
    compiler: String,
    failed: String,
}

/// A signature without its `ensures`. A function that promises more is still the same one. Blood 0.0.24 leaves only the word there,
/// and a later one may give the whole clause, so both have to come out as the same.
fn plain_signature(signature: &str) -> String {
    let (mut plain, mut rest) = (String::new(), signature);
    while let Some(at) = rest.find(" ensures").filter(|at| rest[at + 8..].is_empty() || rest[at + 8..].starts_with(' ')) {
        plain += &rest[..at];
        rest = &rest[at + 8..];
        if rest.trim_start().starts_with('{') {
            let Some(end) = end_of_braces(rest) else { break };
            rest = &rest[end..];
        }
    }
    plain + rest
}

/// Where the first block in braces ends. Braces in a string don't count.
fn end_of_braces(text: &str) -> Option<usize> {
    let (mut deep, mut string, mut escaped) = (0usize, false, false);
    for (at, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if string => escaped = true,
            '"' => string = !string,
            '{' if !string => deep += 1,
            '}' if !string => {
                deep = deep.checked_sub(1)?;
                if deep == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_name(name: &str) -> bool {
    let word =
        |w: &str| w.starts_with(|c: char| c.is_ascii_lowercase()) && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    name.len() <= 64 && name.split('.').all(word)
}

/// `blood 0.0.24` of what Blood says about itself.
fn compiler(said: &str) -> &str {
    said.split(" (").next().unwrap_or_default().trim()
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
        let (proved, open) = self.functions.iter().fold((0, 0), |(p, o), f| (p + f.proved, o + f.open.len()));
        if !self.functions.is_empty() && (proved, open) != (self.safety.proved, self.safety.at_run_time.len()) {
            bail!("the functions in the report about {at} don't add up to its safety checks");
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
        let now: BTreeSet<String> = self.api.iter().map(|a| plain_signature(a)).collect();
        if let Some(gone) = last.api.iter().find(|a| !now.contains(&plain_signature(a))).filter(|_| !breaking(&last.version, &self.version)) {
            bail!("{} {} changes or removes `{gone}`, so its number has to say that it breaks something", self.name, self.version);
        }
        Ok(())
    }

    /// The contracts that the release before it had and this one doesn't, for the functions that it still has. Blood checks them
    /// while the program runs. So whoever takes one out takes out a check, and nothing else would say so.
    fn lost(&self, last: &Report) -> Vec<String> {
        let mut lost = vec![];
        for old in &last.contracts {
            if !self.functions.is_empty() && !self.functions.iter().any(|f| old.of(&f.name)) {
                continue;
            }
            let same = |c: &&Contract| if c.namespace.is_empty() || old.namespace.is_empty() { c.name == old.name } else { c.full() == old.full() };
            let now: Vec<&Contract> = self.contracts.iter().filter(same).collect();
            if old.said.is_empty() || now.iter().any(|c| c.said.is_empty()) {
                let (requires, ensures) = now.iter().fold((0, 0), |(r, e), c| (r + c.requires, e + c.ensures));
                let fewer = old.requires.saturating_sub(requires) + old.ensures.saturating_sub(ensures);
                if fewer > 0 {
                    lost.push(format!("{} of {}", count(fewer, "contract"), old.name));
                }
            } else {
                let gone = old.said.iter().filter(|said| !now.iter().any(|c| c.said.contains(said)));
                lost.extend(gone.map(|said| format!("{}: {said}", old.name)));
            }
        }
        lost
    }

    /// What it may do that the release before it might not, and what it doesn't check any more. A person says yes to each.
    fn asks(&self, last: Option<&Report>) -> BTreeSet<String> {
        let had = |cap: &String| last.is_some_and(|l| l.caps.contains(cap));
        let mut asks: BTreeSet<String> = self.caps.iter().filter(|c| !had(c)).cloned().collect();
        if self.ffi && !last.is_some_and(|l| l.ffi) {
            asks.insert("ffi".into());
        }
        if !self.native_or_unsafe.is_empty() && !last.is_some_and(|l| !l.native_or_unsafe.is_empty()) {
            asks.insert("unsafe".into());
        }
        if last.is_some_and(|l| !self.lost(l).is_empty()) {
            asks.insert("contracts".into());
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
        compiler(&self.compiler)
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

pub fn report_path(hash: &str) -> String {
    format!("blood/reports/{hash}.json")
}

fn read_report(folder: &Folder, hash: &str) -> Result<Report> {
    let bytes = util::read(&folder.0.join(report_path(hash)))?;
    if util::sha256(&bytes) != hash {
        bail!("the report {hash} was changed");
    }
    Report::read(&bytes)
}

/// The report that a release came in with.
fn report(folder: &Folder, release: &Release) -> Result<Report> {
    read_report(folder, &release.report)
}

/// The report of the last count that worked, and its hash. Without one, that is the report that the release came in with.
fn newest<'a>(folder: &Folder, proofs: &'a Proofs, name: &str, release: &'a Release) -> Result<(Report, &'a str)> {
    let hash = proofs.counted(name, &release.version).filter_map(|c| c.report.as_deref()).next_back().unwrap_or(&release.report);
    Ok((read_report(folder, hash)?, hash))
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
    let proofs = Proofs::read(folder)?;
    let last = index.versions.last().map(|r| newest(folder, &proofs, &name, r)).transpose()?.map(|(report, _)| report);
    if let Some(last) = &last {
        new.follows(last)?;
    }
    let waits: Vec<String> = new.asks(last.as_ref()).into_iter().filter(|a| !approve.contains(a)).collect();
    if waits.iter().any(|w| w == "contracts") {
        let lost = last.as_ref().map(|l| new.lost(l)).unwrap_or_default();
        bail!(
            "{name} {} drops or changes what it checked before:\n  {}\nIf that is all right, say --approve {}",
            new.version,
            lost.join("\n  "),
            waits.join(",")
        );
    }
    if !waits.is_empty() {
        bail!("{name} {} asks for {}. If that is all right, say --approve {}", new.version, waits.join(", "), waits.join(","));
    }
    let (place, hash) = (repository(folder, &name), util::sha256(&bytes));
    let shelf = place.parent().context("no folder")?;
    std::fs::create_dir_all(shelf)?;
    let work = tempfile::Builder::new().prefix(".new-").tempdir_in(shelf)?;
    let made = work.path().join("new.git");
    with_release(&place, &made, &bundle, &new)?;
    util::write(&folder.0.join(report_path(&hash)), &bytes)?;
    if place.exists() {
        std::fs::rename(&place, work.path().join("old.git"))?;
    }
    std::fs::rename(&made, &place)?;
    let release = new.release(hash, util::now());
    index.versions.push(release.clone());
    util::write(&folder.0.join(index_path(&name)), &pretty(&index)?)?;
    Ok((name, release))
}

/// Put down what the same checks find with another Blood: `from` has their report.json, about a release that the den has.
pub fn recount(folder: &Folder, from: &Path) -> Result<(String, Count)> {
    let bytes = util::read(&from.join("report.json"))?;
    let at = util::now();
    let (name, commit, hash, count) = match serde_json::from_slice::<Failed>(&bytes) {
        Ok(no) => {
            let count = Count {
                version: no.version,
                compiler: compiler(&no.compiler).into(),
                report: None,
                why: short(&no.failed),
                first: at,
                last: at,
                runs: 1,
            };
            (no.name, no.commit, no.hash, count)
        }
        Err(_) => {
            let new = Report::read(&bytes)?;
            let compiler = new.compiler().into();
            let count =
                Count { version: new.version, compiler, report: Some(util::sha256(&bytes)), why: String::new(), first: at, last: at, runs: 1 };
            (new.name, new.commit, new.hash, count)
        }
    };
    let index = index(folder, &name)?.with_context(|| format!("the den has no Blood package `{name}`"))?;
    let release = index.versions.iter().find(|r| r.version == count.version).with_context(|| format!("the den has no {name} {}", count.version))?;
    if release.commit != commit || release.hash != hash {
        bail!("this is about other files than the den's {name} {}", count.version);
    }
    let mut proofs = Proofs::read(folder)?;
    proofs.count(&name, count.clone())?;
    if let Some(hash) = &count.report {
        util::write(&folder.0.join(report_path(hash)), &bytes)?;
    }
    proofs.check(folder)?;
    proofs.save(folder)?;
    Ok((name, count))
}

/// Whether a count in the record is about a release that the den has, and its report about the same files.
pub fn check_count(folder: &Folder, name: &str, count: &Count) -> Result<()> {
    let at = format!("a count of the Blood package {name} {}", count.version);
    let index = index(folder, name)?.with_context(|| format!("{at}: the den doesn't have it"))?;
    let release = index.versions.iter().find(|r| r.version == count.version).with_context(|| format!("{at}: the den has no such release"))?;
    let Some(hash) = &count.report else { return Ok(()) };
    let found = read_report(folder, hash).with_context(|| format!("in {at}"))?;
    if (&found.name, &found.version, &found.commit, &found.hash) != (&index.name, &release.version, &release.commit, &release.hash) {
        bail!("{at} has a report about something else");
    }
    if found.compiler() != count.compiler {
        bail!("{at} names another compiler than its report");
    }
    Ok(())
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

/// Each count of a release for programs, the one that it came in with first. `why` is there if that Blood doesn't accept it.
pub fn counted(client: &Client, proofs: &Proofs, name: &str, release: &Release) -> Result<Vec<Value>> {
    let first = numbers(client, &release.report, release.published, release.published)?;
    let later = proofs.counted(name, &release.version).map(|c| match &c.report {
        Some(hash) => numbers(client, hash, c.first, c.last),
        None => Ok(json!({"compiler": c.compiler, "first": c.first, "last": c.last, "why": c.why})),
    });
    std::iter::once(Ok(first)).chain(later).collect()
}

/// The numbers in a report. `proved` counts overflow and bounds checks, and nothing else in a Blood package is proved.
fn numbers(client: &Client, hash: &str, first: u64, last: u64) -> Result<Value> {
    let r = Report::read(&client.blood_report(hash)?)?;
    let (requires, ensures) = r.contracts();
    let known = r.safety.unavailable.is_none();
    Ok(json!({
        "compiler": r.compiler(), "report": hash, "first": first, "last": last,
        "checks": known.then_some(r.safety.total), "proved": known.then_some(r.safety.proved), "open": r.safety.at_run_time,
        "skipped_functions": known.then_some(r.safety.skipped_functions),
        "requires": requires, "ensures": ensures, "tests": r.tests.native.passed,
    }))
}

/// The last count of a release, for a person.
pub fn last_count(client: &Client, proofs: &Proofs, name: &str, release: &Release) -> Result<String> {
    let last = proofs.counted(name, &release.version).next_back();
    let (hash, at) = match last {
        Some(Count { report: None, compiler, why, last, .. }) => {
            return Ok(format!("on {}, and {compiler} doesn't accept it any more: {why}", util::date(*last)));
        }
        Some(Count { report: Some(hash), last, .. }) => (hash, *last),
        None => (&release.report, release.published),
    };
    let report = Report::read(&client.blood_report(hash)?)?;
    let lines: String = report.said().iter().map(|(what, said)| format!("\n  {what}: {}", said.replace('’', "'"))).collect();
    Ok(format!("on {}, with {}:{lines}", util::date(at), report.compiler()))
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

/// Blood's word for a kind of check, for people.
fn kind(what: &str) -> &str {
    match what {
        "int_add" => "an addition",
        "int_sub" => "a subtraction",
        "int_mul" => "a multiplication",
        "index" => "an index",
        other => other,
    }
}

/// Each function with what Blood's prover said about it, those that can stop the program first.
fn functions(report: &Report) -> String {
    if report.functions.is_empty() {
        return String::new();
    }
    let short = |name: &str| name.strip_prefix(report.name.as_str()).and_then(|n| n.strip_prefix('.')).unwrap_or(name).to_string();
    let item = |f: &Function| {
        let own = if f.public { "" } else { " <small>private</small>" };
        let open: String = f
            .open
            .iter()
            .map(|at| at.split_once(' ').unwrap_or((at, "")))
            .fold(String::new(), |all, (place, what)| all + &format!("<br><small>{}, <code>{}</code></small>", e(kind(what)), e(place)));
        let many = f.proved + f.open.len();
        let some = if !f.open.is_empty() && f.proved > 0 { format!(" <small>{} of {} proved</small>", f.proved, many) } else { String::new() };
        let checks = if f.open.is_empty() && f.proved > 0 { format!(" <small>{}</small>", count(f.proved, "check")) } else { String::new() };
        let why = match f.skipped.as_deref() {
            Some("generic") => " <small>generic</small>",
            _ => "",
        };
        let said: Vec<&String> = report.contracts.iter().filter(|c| c.of(&f.name)).flat_map(|c| &c.said).collect();
        let said: String = said.iter().map(|c| format!("<code class=\"clause\">{}</code>", e(c))).collect();
        let wide = if said.is_empty() { "" } else { " class=\"stated\"" };
        format!("<li{wide}><code>{}</code>{own}{some}{checks}{why}{open}{said}</li>\n", e(&short(&f.name)))
    };
    let all = report.functions.iter();
    let groups: [(&str, &str, &str, Vec<&Function>); 4] = [
        ("open", "Open", "A check in these can stop the program.", all.clone().filter(|f| !f.open.is_empty()).collect()),
        (
            "skipped",
            "Skipped",
            "Blood’s prover didn’t read these, so nothing is known about their checks. It leaves out every generic function.",
            all.clone().filter(|f| f.skipped.is_some()).collect(),
        ),
        (
            "proved",
            "Proved in advance",
            "No overflow or bounds check in these can fail.",
            all.clone().filter(|f| f.open.is_empty() && f.proved > 0).collect(),
        ),
        (
            "plain",
            "Nothing to prove",
            "These have no overflow or bounds check of their own.",
            all.filter(|f| f.open.is_empty() && f.proved == 0 && f.skipped.is_none()).collect(),
        ),
    ];
    let named = groups[1].3.len();
    let mut body = String::from("<section class=\"functions\" id=\"functions\"><h2>Function by function</h2>\n");
    for (id, title, text, list) in groups.iter().filter(|g| !g.3.is_empty()) {
        let rows: String = list.iter().map(|f| item(f)).collect();
        // What is open stays in sight. A long list of what is fine doesn't have to.
        let open = if ["open", "skipped"].contains(id) || list.len() <= 12 { " open" } else { "" };
        body += &format!(
            "<details class=\"{id}\"{open}><summary><strong>{title}</strong> <small>{}</small></summary>\n<p>{text}</p>\n<ul>\n{rows}</ul></details>\n",
            list.len()
        );
    }
    if let Some(rest) = report.safety.skipped_functions.checked_sub(named).filter(|n| *n > 0) {
        body += &format!("<p>Blood’s prover skipped {} more, and doesn’t say which.</p>\n", count(rest, "function"));
    }
    if report.contracts.iter().any(|c| !c.said.is_empty()) {
        body += "<p>Each <code>requires</code> and <code>ensures</code> is checked while the program runs. Nobody has proved them.</p>\n";
    }
    body + "</section>\n"
}

/// The counts of a release after it came in, the newest first.
fn counts(proofs: &Proofs, folder: &Folder, name: &str, release: &Release) -> Result<String> {
    let mut lines = String::new();
    for c in proofs.counted(name, &release.version).rev() {
        let found = match &c.report {
            Some(hash) => {
                let safety = read_report(folder, hash)?.safety;
                let skipped =
                    if safety.skipped_functions > 0 { format!(", {} skipped", count(safety.skipped_functions, "function")) } else { String::new() };
                format!(
                    "<a href=\"/{}\">{} of {} proved in advance</a>{skipped}",
                    report_path(hash),
                    safety.proved,
                    count(safety.total, "safety check")
                )
            }
            None => format!("<span class=\"no\">Not accepted any more</span>. It said: <code>{}</code>", e(&c.why)),
        };
        lines += &format!("<li>Counted again {}, with {}: {found}</li>\n", e(&c.when()), e(&c.compiler));
    }
    Ok(if lines.is_empty() { lines } else { format!("<ul class=\"checks\">\n{lines}</ul>\n") })
}

fn note(report: &Report) -> String {
    let safety = &report.safety;
    let safe = match safety.total {
        0 => String::new(),
        n => format!(
            "<span class=\"{}\">{} of {}</span> proved in advance · ",
            if safety.proved == n && safety.skipped_functions == 0 { "yes" } else { "no" },
            safety.proved,
            count(n, "safety check")
        ),
    };
    let skipped = if safety.skipped_functions > 0 { format!("{} skipped · ", count(safety.skipped_functions, "function")) } else { String::new() };
    format!("{safe}{skipped}{} passed", count(report.tests.native.picked, "test"))
}

/// What is known about each release, the oldest first, and the hash of the report that says it.
type Known<'a> = [(Report, &'a str)];

fn package(folder: &Folder, index: &Index, known: &Known, proofs: &Proofs) -> Result<String> {
    let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
    let (top, (about, hash)) = (&index.versions[at], &known[at]);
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
    let refused = match proofs.counted(&index.name, &top.version).next_back() {
        Some(c) if c.report.is_none() => format!(" <span class=\"no\">{} doesn’t accept it.</span>", e(&c.compiler)),
        _ => String::new(),
    };
    body += &format!(
        "<dt>Checked</dt><dd>With {}. <a href=\"/{}\">The full report</a>{refused}</dd></dl>\n{}<h2>Releases</h2>\n<ul class=\"releases\">\n",
        e(about.compiler()),
        report_path(hash),
        functions(about)
    );
    for (n, r) in index.versions.iter().enumerate().rev() {
        let about = &known[n].0;
        let yanked = r.yanked.as_ref().map_or(String::new(), |why| format!("<p class=\"no\">Yanked: {}</p>", e(why)));
        let lost: String = n
            .checked_sub(1)
            .map(|before| about.lost(&known[before].0))
            .unwrap_or_default()
            .iter()
            .map(|l| format!("<li><code>{}</code></li>\n", e(l)))
            .collect();
        let lost = if lost.is_empty() {
            lost
        } else {
            format!("<p class=\"no\">Dropped or changed since the release before:</p>\n<ul class=\"checks\">\n{lost}</ul>\n")
        };
        body += &format!(
            "<li><a href=\"/{}\"><strong>{}</strong></a> <small>{}</small><p>{}</p>{yanked}{lost}{}{}<p class=\"hash\">{}</p></li>\n",
            report_path(&r.report),
            r.version,
            util::date(r.published),
            note(about),
            counts(proofs, folder, &index.name, r)?,
            proving::lines(proofs.of(&format!("{PREFIX}{}", index.name), &r.version)),
            e(&r.hash)
        );
    }
    Ok(body + "</ul>")
}

/// The view for Blood, which den.blood.fast opens with.
pub fn pages(folder: &Folder, proofs: &Proofs) -> Result<usize> {
    let (mut list, mut many) = (String::new(), 0);
    let (mut proved, mut total, mut skipped) = (0, 0, 0);
    for name in names(folder)? {
        let index = index(folder, &name)?.context("no index")?;
        let known: Vec<(Report, &str)> = index.versions.iter().map(|r| newest(folder, proofs, &name, r)).collect::<Result<_>>()?;
        let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
        let (top, about) = (&index.versions[at], &known[at].0);
        list +=
            &site::row(&format!("/blood/p/{name}.html"), &site::mark("blood", 44), &name, &top.version.to_string(), self::about(top), &note(about));
        proved += about.safety.proved;
        total += about.safety.total;
        skipped += about.safety.skipped_functions;
        let html = site::page(View::BLOOD, &format!("{name} · den.blood.fast"), &top.description, &package(folder, &index, &known, proofs)?);
        util::write(&folder.0.join(format!("blood/p/{name}.html")), html.as_bytes())?;
        many += 1;
    }
    if many == 0 {
        return Ok(0);
    }
    let body = format!(
        r#"<h1>The Blood den</h1>
<p class="lead">Packages for Blood. We call one that this den has checked a <strong>drop</strong>. The den builds and tests every release itself, and says what Blood proved, what is checked while your program runs, and what was only tested. A release here can’t change.</p>
<section id="proving" class="proving"><h2>Continuous Proving</h2>
{motto}<p>Few real packages are proved from end to end. In Blood, a proof in part is the normal case: the compiler proves some overflow and bounds checks in advance and leaves the others to run time. So the den takes such packages, shows function by function what is still open, and counts again with every release and when a new Blood comes out. A release that drops a contract waits for a person. We call this Continuous Proving.</p>
{languages}<p>Today {proved} of {all} are proved in advance, in {packages}{skipped}.</p></section>
<section id="packages"><h2>{mark}Drops</h2>
<p>You install them with the ordinary <code>blood</code> command, and each page has the line to paste. That a package is a drop doesn’t say that all of it is proved. Its page says what isn’t.</p>
<ul class="list">
{list}</ul></section>
<section id="rattle"><h2>{rattle}Rattle packages</h2>
<p>This den keeps another language too. <a href="https://den.rattle.fast/">Show the Rattle packages and Rust crates</a>. One signed list covers both, and a change in either has to pass the checks of the whole den.</p></section>"#,
        motto = proving::MOTTO,
        languages = proving::languages(true),
        all = count(total, "safety check"),
        packages = count(many, "drop"),
        skipped = if skipped == 0 { String::new() } else { format!(". Blood’s prover skipped {}", count(skipped, "function")) },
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
    fn a_promise_may_be_added_but_not_dropped_in_silence() {
        let with = |api: &[&str], said: &[&str]| {
            let many = |word: &str| said.iter().filter(|s| s.starts_with(word)).count();
            let contract =
                serde_json::json!({"name": "a", "namespace": "ferry", "requires": many("requires"), "ensures": many("ensures"), "said": said});
            report(|r| {
                (r["version"], r["tag"], r["api"]) = ("0.1.1".into(), "v0.1.1".into(), api.into());
                r["contracts"] = if said.is_empty() { serde_json::json!([]) } else { serde_json::json!([contract]) };
            })
            .unwrap()
        };
        let old = |api: &[&str], said: &[&str]| Report { version: Version::new(0, 1, 0), ..with(api, said) };
        let was = old(&["fn a() ensures"], &["ensures { n => n > 0 }"]);

        // More of them is fine, and not another interface.
        let more = with(&["fn a() ensures ensures"], &["ensures { n => n > 0 }", "ensures { n => n < 9 }"]);
        assert!(more.follows(&was).is_ok() && more.asks(Some(&was)).is_empty());
        assert!(with(&["fn a() ensures"], &["ensures { n => n > 0 }"]).follows(&old(&["fn a()"], &[])).is_ok());
        // One that is weaker or gone waits for a person.
        let weaker = with(&["fn a() ensures"], &["ensures { n => true }"]);
        assert_eq!(weaker.lost(&was), ["a: ensures { n => n > 0 }"]);
        assert!(weaker.follows(&was).is_ok() && weaker.asks(Some(&was)).contains("contracts"));
        assert!(with(&["fn a()"], &[]).asks(Some(&was)).contains("contracts"));
        // A function asks its callers for more: that breaks them.
        assert!(with(&["fn a() requires x > 0"], &["requires x > 0"]).follows(&old(&["fn a()"], &[])).is_err());
        // The den's first checker only counted.
        let counted = report(|_| ()).unwrap();
        assert_eq!(weaker.lost(&counted), ["2 contracts of a"]);
        // A function that is gone has no contracts to miss.
        let mut without = with(&["fn b()"], &[]);
        without.functions = vec![Function { name: "ferry.b".into(), public: true, proved: 0, open: vec![], skipped: None }];
        assert!(without.lost(&was).is_empty());
    }

    #[test]
    fn a_signature_is_the_same_with_and_without_its_promises() {
        for (signature, plain) in [
            ("fn a(x: u64) -> u64", "fn a(x: u64) -> u64"),
            ("fn a(x: u64) -> u64 ensures ensures", "fn a(x: u64) -> u64"),
            ("fn a(x: u64) -> u64 ensures { n => n > 0 } ensures { n => { n < 9 } }", "fn a(x: u64) -> u64"),
            ("fn a() requires x > 0 ensures { s => s != \"}\" } fails Bad", "fn a() requires x > 0 fails Bad"),
            // What it doesn't understand stays, so that a change there isn't missed.
            ("fn a() ensures { n => n", "fn a() { n => n"),
            ("fn a(ensures_all: bool)", "fn a(ensures_all: bool)"),
        ] {
            assert_eq!(plain_signature(signature), plain);
        }
    }

    #[test]
    fn a_contract_belongs_to_one_function() {
        let of = |namespace: &str, function: &str| {
            Contract { name: "at".into(), namespace: namespace.into(), requires: 1, ensures: 0, said: vec![] }.of(function)
        };
        assert!(of("", "at") && of("", "ferry.at") && of("ferry", "ferry.at"));
        assert!(!of("", "ferry.seat") && !of("ferry", "boat.at"));
    }

    #[test]
    fn functions_add_up_to_the_checks_of_the_package() {
        let functions = |proved: usize| serde_json::json!([{"name": "ferry.a", "proved": proved, "open": ["a.blood:1:2 int_add"]}]);
        assert!(report(|r| r["functions"] = functions(1)).is_ok());
        assert!(report(|r| r["functions"] = functions(2)).unwrap_err().to_string().contains("add up"));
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
