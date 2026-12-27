//! OCaml packages in a den, for OxCaml. shelf.rs has the rules that they share with other languages.
//!
//!   vox/parts/SHA256/FILE     what opam builds from: the archive, and for what the den serves the `opam` file too
//!   opam/new/                 a repository for opam with what was first published in this den
//!   opam/vox/                 one with the changed copies, at versions that say `+vox`
//!
//! A package that opam's own repository has stays there, and the den keeps only what was found out about it. opam corrects its
//! files after a release, and a second copy here would hide that.
//!
//! The two repositories follow from the index and the parts. rat writes them, and makes them again to check them.
use crate::count;
use crate::den::{Client, Folder, HOME, Root};
use crate::opam::{self, Version};
use crate::pack::{self, Files};
use crate::proofs::{Count, Proofs};
use crate::shelf::{self, Language, Listed, Release as _, Report as _, index, names, newest};
use crate::site::{self, View, e};
use crate::util;
use anyhow::{Context, Result, anyhow, bail};
use grotto_verdicts::{Function, Verdict, Verdicts};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const FORMAT: &str = "voxie-1";
pub const NEW: &str = "opam/new";
pub const CHANGED: &str = "opam/vox";
/// What opam wants to find in a repository.
const REPO: &[u8] = b"opam-version: \"2.0\"\n";
const MOST_BYTES: usize = 32 << 20;

pub struct Vox;
pub type Index = shelf::Index<Release>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// It is in opam's or OxCaml's repository, and the den serves nothing.
    AsPublished,
    /// This den had it first.
    New,
    /// A copy with changes, so that more of it can be proved.
    Changed,
}

/// One file that opam builds from. opam's files name them by either hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    pub sha256: String,
    pub sha512: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub file: String,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub kind: Kind,
    /// The archive, and after it each patch and other file that opam adds, in order.
    pub parts: Vec<Part>,
    /// The hash of the `opam` file as it was published, if the den serves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opam: Option<String>,
    /// The version that a changed copy was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Version>,
    pub published: u64,
    pub description: String,
    pub license: String,
    pub repository: String,
    /// The only compiler that the report is about.
    pub compiler: String,
    pub report: String,
    pub yanked: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Built {
    parts: Vec<Part>,
    #[serde(default)]
    opam: Option<String>,
}

impl shelf::Release for Release {
    type Version = Version;
    type Files = Built;

    fn version(&self) -> &Version {
        &self.version
    }

    fn files(&self) -> Built {
        Built { parts: self.parts.clone(), opam: self.opam.clone() }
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

/// What the checks found. The verdicts are the prover's own, unchanged.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    format: String,
    name: String,
    version: Version,
    kind: Kind,
    description: String,
    license: String,
    repository: String,
    parts: Vec<Part>,
    #[serde(default)]
    opam: Option<String>,
    #[serde(default)]
    original: Option<Version>,
    #[serde(default)]
    changes: Vec<Change>,
    /// The hash of all files as opam had them after the patches.
    tree: String,
    /// The versions of the packages that it was built with.
    with: BTreeMap<String, String>,
    /// Whether its tests passed. None if it has none.
    #[serde(default)]
    tests: Option<bool>,
    /// Whether opam runs other commands than dune's usual ones to install it.
    #[serde(default)]
    commands: bool,
    /// Where it leaves OCaml or its types: C code, `external`, `Obj`.
    #[serde(default)]
    foreign: Vec<String>,
    checked: Checked,
    /// The digest of each rule that a person has to read.
    #[serde(default)]
    rules: Vec<Rule>,
    verdicts: serde_json::Value,
    #[serde(skip)]
    said: Vec<Function>,
    #[serde(skip)]
    by: String,
}

/// What the prover ran with.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked {
    tool: String,
    version: String,
    /// The kernels that accepted the proofs, by their names.
    kernels: Vec<String>,
    /// Each program that took part, with its hash. One can have more than one kernel in it.
    programs: BTreeMap<String, String>,
    /// The hash of the library that the proofs rest on.
    #[serde(default)]
    library: Option<String>,
    compiler: String,
    /// The size of an `int` in bits.
    int: u32,
    #[serde(default)]
    options: Vec<String>,
    /// Each file that was read, with its hash.
    files: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    file: String,
    function: String,
    digest: String,
}

/// `+vox`, or `+vox1` and so on for a better copy.
pub fn is_copy(version: &str) -> bool {
    version.rsplit_once("+vox").is_some_and(|(before, n)| !before.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_sha512(text: &str) -> bool {
    text.len() == 128 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A name that can be a file's in the den, and in an address.
fn is_file(name: &str) -> bool {
    !name.starts_with('.') && !name.is_empty() && name.len() < 120 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+.~".contains(&b))
}

fn part_path(sha256: &str, name: &str) -> String {
    format!("vox/parts/{sha256}/{name}")
}

impl shelf::Report for Report {
    type Release = Release;

    fn read(bytes: &[u8]) -> Result<Report> {
        let mut report: Report = serde_json::from_slice(bytes).context("can't read the report about an OCaml package")?;
        let verdicts = Verdicts::from_value(&report.verdicts).map_err(|why| anyhow!("the verdicts in the report: {why}"))?;
        if verdicts.tool != report.checked.tool {
            bail!("the verdicts are from {}, and the report is about {}", verdicts.tool, report.checked.tool);
        }
        report.said = verdicts.functions;
        report.by = format!("{} {}", report.checked.tool, report.checked.version);
        report.check()?;
        Ok(report)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn compiler(&self) -> &str {
        &self.by
    }

    fn release(&self, report: String, published: u64) -> Release {
        Release {
            version: self.version.clone(),
            kind: self.kind,
            parts: self.parts.clone(),
            opam: self.opam.clone(),
            original: self.original.clone(),
            published,
            description: self.description.clone(),
            license: self.license.clone(),
            repository: self.repository.clone(),
            compiler: self.checked.compiler.clone(),
            report,
            yanked: None,
        }
    }

    fn follows(&self, last: &Report) -> Result<()> {
        if self.version <= last.version {
            bail!("{} {} isn't newer than {}, in opam's order", self.name, self.version, last.version);
        }
        if self.repository != last.repository {
            bail!("{} comes from {}, and this release doesn't", self.name, last.repository);
        }
        // Whoever has a name in opam's repository keeps it, and so does whoever published here first.
        if (self.kind == Kind::New) != (last.kind == Kind::New) {
            bail!("{} was {} before, and this release is something else", self.name, last.kind.word());
        }
        Ok(())
    }

    fn asks(&self, last: Option<&Report>) -> BTreeSet<String> {
        let mut asks = BTreeSet::new();
        if self.commands && !last.is_some_and(|l| l.commands) {
            asks.insert("commands".to_string());
        }
        if !self.foreign.is_empty() && !last.is_some_and(|l| !l.foreign.is_empty()) {
            asks.insert("foreign".into());
        }
        if last.is_some_and(|l| !self.lost(l).is_empty()) {
            asks.insert("contracts".into());
        }
        asks
    }

    /// Nobody can say of a changed rule whether it asks for less. So each one that isn't there word for word, with the same
    /// digest, is here, and each function that was proved and isn't now.
    fn lost(&self, last: &Report) -> Vec<String> {
        let stated = |r: &Report| -> Vec<(String, String, String)> {
            let mut all = vec![];
            for f in &r.said {
                let clauses = f.given.iter().chain(f.asked.iter().map(|a| &a.text)).filter(|text| !is_own(text));
                all.extend(clauses.map(|text| (f.file.clone(), f.function.clone(), text.clone())));
            }
            all
        };
        let now = stated(self);
        let gone = stated(last).into_iter().filter(|s| !now.contains(s)).map(|(_, function, text)| format!("{function}: {text}"));
        let digests = last.rules.iter().filter(|r| self.rules.iter().any(|n| n.function == r.function && n.file == r.file && n.digest != r.digest));
        let changed = digests.map(|r| format!("{}: a rule means something else now", r.function));
        let proved = |r: &Report, f: &Function| r.said.iter().any(|x| x.function == f.function && x.file == f.file && x.verdict != Verdict::Proved);
        let weaker = last.said.iter().filter(|f| f.verdict == Verdict::Proved && proved(self, f)).map(|f| format!("{}: it was proved", f.function));
        gone.chain(changed).chain(weaker).collect()
    }
}

/// What a tool asks of every function by itself. That is no rule that somebody wrote.
fn is_own(text: &str) -> bool {
    matches!(text, "safe" | "never panics" | "ends")
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::AsPublished => "in opam's repository",
            Kind::New => "first published in the den",
            Kind::Changed => "a changed copy",
        }
    }
}

impl Report {
    fn check(&self) -> Result<()> {
        let at = format!("the report about {} {}", self.name, self.version);
        if self.format != FORMAT {
            bail!("{at} isn't in the form {FORMAT}");
        }
        if !opam::is_name(&self.name) {
            bail!("`{}` can't name an OCaml package in the den", self.name);
        }
        if self.description.trim().is_empty() || self.license.trim().is_empty() || !self.repository.starts_with("https://") {
            bail!("{at} has no description, license or repository");
        }
        // Whatever stands here is a file that opam reads.
        if self.parts.is_empty() || !self.parts.iter().all(|p| is_file(&p.name) && util::is_sha256(&p.sha256) && is_sha512(&p.sha512)) {
            bail!("{at} doesn't say what opam builds from");
        }
        if is_copy(&self.version.to_string()) != (self.kind == Kind::Changed) {
            bail!("a changed copy, and nothing else, has a version that ends with +vox");
        }
        match (self.kind, &self.original) {
            (Kind::Changed, Some(original)) => {
                let bare = self.version.to_string();
                if bare.rsplit_once("+vox").is_none_or(|(before, _)| before != original.to_string()) || self.changes.is_empty() {
                    bail!("{at} has to name the version that it changed, and each change");
                }
            }
            (Kind::Changed, None) => bail!("{at} doesn't say what it is a copy of"),
            (_, original) if original.is_some() || !self.changes.is_empty() => bail!("{at} has changes, and it is no copy"),
            _ => {}
        }
        match (&self.opam, self.kind) {
            (None, Kind::AsPublished) => {}
            (Some(hash), Kind::New | Kind::Changed) if util::is_sha256(hash) && self.parts.len() == 1 => {}
            _ => bail!("the den serves the opam file and one archive of a package that opam doesn't have elsewhere, and nothing for others"),
        }
        let checked = &self.checked;
        if !checked.compiler.contains("+ox") || checked.int != 63 {
            bail!("{at} isn't about OxCaml with an int of 63 bits, and this shelf has nothing else yet");
        }
        let hashes = || checked.programs.values().chain(&checked.library);
        if checked.kernels.is_empty() || checked.programs.is_empty() || !hashes().all(|h| util::is_sha256(h)) {
            bail!("{at} doesn't say which programs accepted the proofs");
        }
        if !util::is_sha256(&self.tree) || checked.files.is_empty() || !checked.files.values().all(|h| util::is_sha256(h)) {
            bail!("{at} doesn't say which files it is about");
        }
        if self.said.is_empty() {
            bail!("{at} has no function");
        }
        if let Some(odd) = self.said.iter().find(|f| !checked.files.contains_key(&f.file)) {
            bail!("{at} has a verdict on {} in {}, which wasn't read", odd.function, odd.file);
        }
        if self.tests == Some(false) {
            bail!("a test of {} {} fails", self.name, self.version);
        }
        Ok(())
    }

    fn many(&self, verdict: Verdict) -> usize {
        self.said.iter().filter(|f| f.verdict == verdict).count()
    }

    /// `12 of 20 functions proved`
    pub fn note(&self) -> String {
        format!("{} of {} proved", self.many(Verdict::Proved), count(self.said.len(), "function"))
    }
}

/// What opam takes from this package's file in the den: the archive under its address, by both hashes, and nothing else.
fn check_opam(text: &[u8], release: &Release, name: &str) -> Result<opam::File> {
    let at = format!("the opam file of {name} {}", release.version);
    let file = opam::File::parse(std::str::from_utf8(text).with_context(|| format!("{at} isn't text"))?).with_context(|| format!("in {at}"))?;
    let part = release.parts.first().context("no archive")?;
    let want = opam::Source {
        name: None,
        src: Some(format!("{HOME}/{}", part_path(&part.sha256, &part.name))),
        checksums: vec![format!("sha256={}", part.sha256), format!("sha512={}", part.sha512)],
    };
    if file.sources()? != [want] {
        bail!("{at} has to name the archive in the den by its sha256 and its sha512, and no other file");
    }
    if file.field("patches").is_some() {
        bail!("{at} has patches, and what the den serves has its changes in the archive");
    }
    let same = |field: &str, value: &str| file.field(field).is_none() || file.text(field) == Some(value);
    if !same("name", name) || !same("version", &release.version.to_string()) {
        bail!("{at} is about something else");
    }
    Ok(file)
}

/// The two repositories for opam, as they follow from the shelf.
fn repositories(folder: &Folder) -> Result<Files> {
    let mut all = Files::new();
    let mut made: BTreeMap<&str, Files> = BTreeMap::new();
    for name in names::<Vox>(folder)? {
        for release in &index::<Vox>(folder, &name)?.context("no index")?.versions {
            let Some(hash) = &release.opam else { continue };
            let text = util::read(&folder.0.join(part_path(hash, "opam")))?;
            let file = check_opam(&text, release, &name)?;
            let text = if release.yanked.is_some() { file.avoided().into_bytes() } else { text };
            let place = if release.kind == Kind::Changed { CHANGED } else { NEW };
            made.entry(place).or_default().insert(format!("packages/{name}/{name}.{}/opam", release.version), text);
        }
    }
    for (place, mut files) in made {
        files.insert("repo".into(), REPO.to_vec());
        all.insert(format!("{place}/index.tar.gz"), pack::archive(&files)?);
        all.extend(files.into_iter().map(|(path, bytes)| (format!("{place}/{path}"), bytes)));
    }
    Ok(all)
}

impl Language for Vox {
    const PREFIX: &'static str = "vox:";
    const FOLDER: &'static str = "vox";
    const KIND: &'static str = "OCaml package";
    type Release = Release;
    type Report = Report;
    const DERIVED: &'static [&'static str] = &[NEW, CHANGED];

    fn is_name(name: &str) -> bool {
        opam::is_name(name)
    }

    fn compiler(said: &str) -> &str {
        said
    }

    fn listed(root: &Root) -> &Listed {
        &root.vox
    }

    fn listed_mut(root: &mut Root) -> &mut Listed {
        &mut root.vox
    }

    fn store(folder: &Folder, from: &Path, report: &Report) -> Result<()> {
        let release = report.release(String::new(), 0);
        let mut found = vec![];
        for part in &report.parts {
            let path = from.join("parts").join(&part.name);
            if path.exists() {
                found.push((part_path(&part.sha256, &part.name), util::read(&path)?, part.sha256.as_str()));
            }
        }
        if let Some(hash) = &report.opam {
            let text = util::read(&from.join("opam"))?;
            if check_opam(&text, &release, &report.name)?.is_plain() == report.commands {
                bail!("the report and the opam file of {} don't agree on whether it runs other commands than dune's", report.name);
            }
            found.push((part_path(hash, "opam"), text, hash));
        }
        if let Some((path, ..)) = found.iter().find(|(_, bytes, hash)| util::sha256(bytes) != *hash || bytes.len() > MOST_BYTES) {
            bail!("{path} isn't what the report is about, or it is over {} MiB", MOST_BYTES >> 20);
        }
        if report.opam.is_some() && found.len() != 2 {
            bail!("the archive of {} isn't in parts/", report.name);
        }
        for (path, bytes, _) in &found {
            util::write(&folder.0.join(path), bytes)?;
        }
        Ok(())
    }

    fn check_files(folder: &Folder, index: &Index, reports: &[Report]) -> Result<()> {
        for (release, report) in index.versions.iter().zip(reports) {
            let at = format!("the OCaml package {} {}", index.name, release.version);
            for part in &release.parts {
                let path = folder.0.join(part_path(&part.sha256, &part.name));
                if !path.exists() && release.opam.is_none() {
                    continue;
                }
                let bytes = util::read(&path)?;
                if util::sha256(&bytes) != part.sha256 || util::sha512(&bytes) != part.sha512 {
                    bail!("{} of {at} was changed", part.name);
                }
            }
            if let Some(hash) = &release.opam {
                let text = util::read(&folder.0.join(part_path(hash, "opam")))?;
                if util::sha256(&text) != *hash {
                    bail!("the opam file of {at} was changed");
                }
                if check_opam(&text, release, &index.name)?.is_plain() == report.commands {
                    bail!("{at} runs other commands than its report says");
                }
            }
        }
        Ok(())
    }

    fn derived(folder: &Folder) -> Result<Files> {
        repositories(folder)
    }
}

/// Take in a package. `repositories` are copies of opam's and OxCaml's, which say whose name it is.
pub fn take(folder: &Folder, from: &Path, approve: &[String], repositories: &[PathBuf]) -> Result<(String, Release)> {
    let report: Report = shelf::Report::read(&util::read(&from.join("report.json"))?)?;
    check_name(&report.name, report.kind, repositories)?;
    if report.kind == Kind::Changed && guarded(&report.name, repositories)? {
        bail!("OxCaml's repository has its own changed {}, and a switch takes no other. So the den has no changed copy of it for now.", report.name);
    }
    shelf::take::<Vox>(folder, from, approve)
}

fn is_taken(name: &str, repositories: &[PathBuf]) -> Result<bool> {
    for repository in repositories {
        if !repository.join("packages").is_dir() {
            bail!("{} is no repository of opam's: it has no packages folder", repository.display());
        }
    }
    Ok(repositories.iter().any(|r| r.join("packages").join(name).exists()))
}

fn check_name(name: &str, kind: Kind, repositories: &[PathBuf]) -> Result<()> {
    if repositories.is_empty() {
        bail!("rat has to know which names are taken: give a copy of opam's repository, and of OxCaml's, with --repository");
    }
    match (is_taken(name, repositories)?, kind) {
        (true, Kind::New) => bail!("`{name}` is taken: opam's or OxCaml's repository has a package with that name"),
        (false, Kind::AsPublished | Kind::Changed) => bail!("neither opam's nor OxCaml's repository has `{name}`"),
        _ => Ok(()),
    }
}

/// OxCaml's repository changes some packages, and lets a switch have only its versions of them.
fn guarded(name: &str, repositories: &[PathBuf]) -> Result<bool> {
    for repository in repositories {
        let Ok(releases) = std::fs::read_dir(repository.join("packages").join(name)) else { continue };
        for release in releases {
            if release?.file_name().to_string_lossy().contains("+ox") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Names that were first published here and that opam's or OxCaml's repository has now, from whoever it may be. opam takes both
/// for one package, so people have to hear of it.
pub fn clashes(folder: &Folder, repositories: &[PathBuf]) -> Result<Vec<String>> {
    let mut found = vec![];
    for name in names::<Vox>(folder)? {
        let index = index::<Vox>(folder, &name)?.context("no index")?;
        if index.versions.iter().any(|r| r.kind == Kind::New) && is_taken(&name, repositories)? {
            found.push(name);
        }
    }
    Ok(found)
}

/// Whether a folder has a report about an OCaml package, or says why Vox no longer has one.
pub fn is_report(from: &Path) -> bool {
    let said = util::read(&from.join("report.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    said.is_some_and(|r| r["format"] == FORMAT)
}

fn find(client: &mut Client, name: &str) -> Result<Index> {
    shelf::fetch::<Vox>(client, name)?.with_context(|| format!("the den has no OCaml package `{name}`"))
}

/// The newest report about a release that a den has, with the counts since it came in.
pub fn latest(client: &mut Client, name: &str, release: &Release) -> Result<Report> {
    let (proofs, version) = (client.proofs()?, release.version.to_string());
    let key = Vox::in_counts(name);
    let hash = proofs.counted(&key, &version).filter_map(|c| c.report.as_deref()).next_back().unwrap_or(&release.report);
    shelf::fetch_report::<Vox>(client, hash)
}

/// The signed `opam` file of a release that the den serves itself.
pub fn opam_file(client: &Client, release: &Release) -> Result<Option<String>> {
    let Some(hash) = &release.opam else { return Ok(None) };
    let file = client.report(&part_path(hash, "opam"), hash)?;
    Ok(Some(String::from_utf8(file).context("the den's opam file isn't text")?))
}

/// What Vox said about each function of NAME or NAME@VERSION, and about what.
pub fn verdicts(client: &mut Client, wanted: &str) -> Result<(String, Verdicts)> {
    let (name, version) = wanted.split_once('@').map_or((wanted, None), |(n, v)| (n, Some(v)));
    let index = find(client, name)?;
    let release = match version {
        Some(v) => index.versions.iter().find(|r| r.version.to_string() == v).with_context(|| format!("the den has no {name} {v}"))?,
        None => shelf::best(&index).or(index.versions.last()).context("it has no release")?,
    };
    let report = latest(client, name, release)?;
    let said = Verdicts::from_value(&report.verdicts).map_err(|why| anyhow!("{why}"))?;
    Ok((format!("{name} {} with {}, for {}", release.version, report.by, report.checked.compiler), said))
}

pub fn info(client: &mut Client, name: &str, as_json: bool) -> Result<()> {
    let index = find(client, name)?;
    if as_json {
        let mut said = serde_json::json!(index);
        let proofs = client.proofs()?;
        for (release, shown) in index.versions.iter().zip(said["versions"].as_array_mut().context("no releases")?) {
            shown["counts"] = serde_json::json!(proofs.counted(&Vox::in_counts(name), &release.version.to_string()).collect::<Vec<_>>());
        }
        return crate::said::say("info-vox-1", said);
    }
    let top = shelf::best(&index).or(index.versions.last()).context("it has no release")?;
    let report = latest(client, name, top)?;
    println!("{name}, an OCaml package: {}\n  {}\n  {}\n\n{}\n", top.description, top.repository, top.kind.word(), command(name, top));
    for r in index.versions.iter().rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |y| format!("  yanked: {y}"));
        println!("  {}  {}  {}{yanked}", r.version, util::date(r.published), r.parts.first().map_or("", |p| &p.sha256));
    }
    println!("\n{} with {}, for {} only: {}", top.version, report.by, report.checked.compiler, report.note());
    println!("  Function by function: rat info vox:{name} --functions, or {HOME}/vox/p/{name}.html");
    Ok(())
}

/// How a project gets it.
pub fn command(name: &str, release: &Release) -> String {
    let add = |place: &str| format!("opam repository add den {HOME}/{place}\nopam install {name}.{}", release.version);
    match release.kind {
        Kind::AsPublished => format!("opam install {name}.{}", release.version),
        Kind::New => add(NEW),
        Kind::Changed => add(CHANGED),
    }
}

/// Each function under its verdict, with what stands in the way first.
fn functions(report: &Report) -> String {
    let groups = [
        (Verdict::Refuted, "An input that the function allows breaks what was asked of it."),
        (Verdict::Open, "Something that was asked isn’t proved. The code may still be right."),
        (Verdict::Partial, "Something is proved, and not all that a reader may expect."),
        (Verdict::Unknown, "There is no verdict, because the tool couldn’t read the code or didn’t finish."),
        (Verdict::Proved, "All that was asked is proved, for every input that the function allows."),
    ];
    let mut body = String::from("<section class=\"functions\" id=\"functions\"><h2>Function by function</h2>\n");
    for (verdict, text) in groups {
        let list: Vec<&Function> = report.said.iter().filter(|f| f.verdict == verdict).collect();
        if list.is_empty() {
            continue;
        }
        let rows: String = list.iter().map(|f| item(f)).collect();
        let open = if verdict != Verdict::Proved || list.len() <= 12 { " open" } else { "" };
        let class = if verdict == Verdict::Proved { "proved" } else { "open" };
        body += &format!(
            "<details class=\"{class}\"{open}><summary><strong>{}</strong> <small>{}</small></summary>\n<p>{text}</p>\n<ul>\n{rows}</ul></details>\n",
            verdict.word(),
            list.len()
        );
    }
    body + "</section>\n"
}

fn item(f: &Function) -> String {
    let clause = |text: &str, note: &str| format!("<code class=\"clause\">{}</code>{note}", e(text));
    let given: String = f.given.iter().map(|g| clause(g, " <small>taken for granted</small>")).collect();
    let asked = f.asked.iter().filter(|a| !is_own(&a.text) || a.verdict != f.verdict);
    let asked: String = asked.map(|a| clause(&a.text, &format!(" <small>{}</small>", a.verdict.word()))).collect();
    let why: String = f.why.iter().take(3).map(|w| format!("<br><small>{}, <code>{}:{}</code></small>", e(&w.message), e(&w.file), w.line)).collect();
    let wide = if given.is_empty() && asked.is_empty() { "" } else { " class=\"stated\"" };
    format!("<li{wide}><code>{}</code> <small>{}:{}</small>{why}{given}{asked}</li>\n", e(&f.function), e(&f.file), f.line)
}

fn package(folder: &Folder, index: &Index, known: &[(Report, &str)], proofs: &Proofs) -> Result<String> {
    let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
    let (top, (about, hash)) = (&index.versions[at], &known[at]);
    let checked = &about.checked;
    let kind = match top.kind {
        Kind::AsPublished => {
            "As its author published it. opam gets it from its own repository, and the den adds what was proved about these very files.".into()
        }
        Kind::New => "First published in this den.".into(),
        Kind::Changed => format!(
            "A copy of {} with changes, so that more of it can be proved. The version says so, and nobody gets it who didn’t add this den’s changed copies.",
            top.original.as_ref().map_or(String::new(), |v| e(&v.to_string()))
        ),
    };
    let changes: String = about.changes.iter().map(|c| format!("<li><code>{}</code> {}</li>\n", e(&c.file), e(&c.why))).collect();
    let changes = if changes.is_empty() { changes } else { format!("<h2>What was changed</h2>\n<ul class=\"checks\">\n{changes}</ul>\n") };
    let tested = if about.tests.is_some() { "Its own tests passed." } else { "It has no tests." };
    let foreign = match about.foreign.len() {
        0 => String::new(),
        _ => format!(
            "<dt>Outside the proof</dt><dd>It leaves OCaml or its types in {}. Nothing is proved there.</dd>",
            about.foreign.iter().map(|f| format!("<code>{}</code>", e(f))).collect::<Vec<_>>().join(", ")
        ),
    };
    let word = if checked.kernels.len() == 1 { "kernel" } else { "kernels" };
    let kernels = checked.kernels.iter().map(|k| format!("<code>{}</code>", e(k))).collect::<Vec<_>>().join(" and ");
    let with: Vec<String> = about.with.iter().map(|(name, version)| format!("{} {}", e(name), e(version))).collect();
    let with = if with.is_empty() { String::new() } else { format!(" It was built with {}.", with.join(", ")) };
    let options: Vec<String> = checked.options.iter().map(|o| format!("<code>{}</code>", e(o))).collect();
    let options = if options.is_empty() { String::new() } else { format!(" and {}", options.join(" ")) };
    let source = e(&top.repository);
    let mut body = format!(
        "<h1>{}</h1>\n<p class=\"lead\">{}</p>\n<pre>{}</pre>\n<p>{kind}</p>\n<dl><dt>Verdicts</dt><dd>{}. The verdicts hold for {} with an <code>int</code> of {} bits, and for no other compiler.</dd><dt>Tested</dt><dd>{tested}</dd>{foreign}<dt>Trusted</dt><dd>That {} reads the program as the compiler does, the compiler, and that there is enough memory.</dd><dt>Source</dt><dd><a rel=\"nofollow\" href=\"{source}\">{source}</a>, {}</dd><dt>Checked</dt><dd>With {}{options}. The {word} {kernels} accepted the proofs.{with} <a href=\"/{}\">The full report</a></dd></dl>\n{changes}{}<h2>Releases</h2>\n<ul class=\"releases\">\n",
        e(&index.name),
        e(&top.description),
        e(&command(&index.name, top)),
        about.note(),
        e(&checked.compiler),
        checked.int,
        e(&checked.tool),
        e(&top.license),
        e(&about.by),
        shelf::report_path::<Vox>(hash),
        functions(about)
    );
    for (n, r) in index.versions.iter().enumerate().rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |why| format!("<p class=\"no\">Yanked: {}</p>", e(why)));
        let lost = n.checked_sub(1).map(|before| shelf::Report::lost(&known[n].0, &known[before].0)).unwrap_or_default();
        let lost: String = lost.iter().map(|l| format!("<li><code>{}</code></li>\n", e(l))).collect();
        let lost = if lost.is_empty() {
            lost
        } else {
            format!("<p class=\"no\">Dropped or changed since the release before:</p>\n<ul class=\"checks\">\n{lost}</ul>\n")
        };
        let version = r.version.to_string();
        let counts: Vec<&Count> = proofs.counts.get(&Vox::in_counts(&index.name)).into_iter().flatten().filter(|c| c.version == version).collect();
        let mut again = String::new();
        for c in counts.iter().rev() {
            let what = match &c.report {
                Some(hash) => shelf::read_report::<Vox>(folder, hash)?.note(),
                None => format!("it isn’t accepted: {}", e(&c.why)),
            };
            again += &format!("<li>{}, with {}: {what}</li>\n", c.when(), e(&c.compiler));
        }
        let again = if again.is_empty() { again } else { format!("<ul class=\"checks\">\n{again}</ul>\n") };
        body += &format!(
            "<li><a href=\"/{}\"><strong>{}</strong></a> <small>{}</small><p>{}</p>{yanked}{lost}{again}<p class=\"hash\">{}</p></li>\n",
            shelf::report_path::<Vox>(r.report()),
            e(&version),
            util::date(r.published),
            known[n].0.note(),
            r.parts.first().map_or("", |p| &p.sha256)
        );
    }
    Ok(body + "</ul>")
}

pub fn pages(folder: &Folder, proofs: &Proofs, view: View) -> Result<usize> {
    let (mut list, mut many) = (String::new(), 0);
    for name in names::<Vox>(folder)? {
        let index = index::<Vox>(folder, &name)?.context("no index")?;
        let known: Vec<(Report, &str)> = index.versions.iter().map(|r| newest::<Vox>(folder, proofs, &name, r)).collect::<Result<_>>()?;
        let at = index.versions.iter().rposition(|r| r.yanked.is_none()).unwrap_or(index.versions.len() - 1);
        let top = &index.versions[at];
        let link = format!("/vox/p/{name}.html");
        list += &site::row(&link, &site::mark("vox", 44), &name, &top.version.to_string(), &top.description, &known[at].0.note());
        let html = site::page(view, &format!("{name}, a voxie · den.rattle.fast"), &top.description, &package(folder, &index, &known, proofs)?);
        util::write(&folder.0.join(&link[1..]), html.as_bytes())?;
        many += 1;
    }
    if many == 0 {
        return Ok(0);
    }
    let body = format!(
        r#"<h1>Voxies</h1>
<p class="lead">OCaml packages that Vox has verified, in part or in full. That a package is a voxie doesn’t say that all of it is proved. Its page says function by function what isn’t.</p>
<p>The verdicts are about OxCaml. A package from opam’s repository stays there, and the den only adds what was proved about it. What was first published here comes from <code>{home}/{NEW}</code>, and changed copies from <code>{home}/{CHANGED}</code>.</p>
<ul class="list">
{list}</ul>"#,
        home = HOME,
    );
    let html = site::page(view, "Voxies · den.rattle.fast", "OCaml packages with what Vox proved about them", &body);
    util::write(&folder.0.join("vox/index.html"), html.as_bytes())?;
    Ok(many + 1)
}
