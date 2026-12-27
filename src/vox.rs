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
use crate::release::lookalike;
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
/// How opam calls the two.
pub const NAMES: [(&str, &str); 2] = [("den", NEW), ("den-vox", CHANGED)];
/// What opam wants to find in a repository. It can also send opam to other addresses, and ours doesn't.
pub const REPO: &[u8] = b"opam-version: \"2.0\"\n";
const MOST_BYTES: u64 = 32 << 20;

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
    /// Which of these opam applies as patches, as its file says it. Empty if it applies none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patches: String,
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
    patches: String,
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
        Built { parts: self.parts.clone(), patches: self.patches.clone(), opam: self.opam.clone() }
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

    fn is_named_elsewhere(&self) -> bool {
        self.kind != Kind::New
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
    patches: String,
    /// The variables of opam that decide which patches it applies, as they were where the package was checked.
    #[serde(default)]
    system: BTreeMap<String, String>,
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

/// The package that says which kind of OCaml a switch has, and the one that builds it. The first goes with any version of the second.
pub const COMPILER: &str = "ocaml-variants";
pub const CORE: &str = "oxcaml-compiler";

/// `5.4.0+ox (oxcaml-compiler 5.4.0-ox9)`, by the packages of a switch.
pub fn built_by(with: &BTreeMap<String, String>) -> Result<String> {
    let version = |name: &str| with.get(name).with_context(|| format!("it doesn't say in `with` which {name} it is about"));
    Ok(format!("{} ({CORE} {})", version(COMPILER)?, version(CORE)?))
}

/// Each part beside the file of opam that it is about: the archive first, and the others by name, since opam sorts some of them.
/// None if they aren't the same files.
pub fn pairs<'a>(parts: &'a [Part], sources: &'a [opam::Source]) -> Option<Vec<(&'a Part, &'a opam::Source)>> {
    let mut left: Vec<&Part> = parts.iter().collect();
    let find = |source: &'a opam::Source| {
        let at = left.iter().position(|part| source.name.as_ref().is_none_or(|name| *name == part.name))?;
        Some((left.remove(at), source))
    };
    let all = sources.iter().map(find).collect::<Option<Vec<_>>>()?;
    (parts.len() == sources.len()).then_some(all)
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

/// Where opam finds a package in its repository.
fn opam_path(name: &str, version: &Version) -> String {
    format!("packages/{name}/{name}.{version}/opam")
}

/// Which of the two repositories a release is in.
fn place(kind: Kind) -> &'static str {
    if kind == Kind::Changed { CHANGED } else { NEW }
}

/// A sign that a terminal acts on, or that would break a line in two, anywhere in what somebody else wrote.
fn has_odd_signs(value: &serde_json::Value) -> bool {
    let odd = |text: &str| text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t'));
    match value {
        serde_json::Value::String(text) => odd(text),
        serde_json::Value::Array(all) => all.iter().any(has_odd_signs),
        serde_json::Value::Object(all) => all.iter().any(|(key, one)| odd(key) || has_odd_signs(one)),
        _ => false,
    }
}

impl shelf::Report for Report {
    type Release = Release;

    fn read(bytes: &[u8]) -> Result<Report> {
        let all: serde_json::Value = serde_json::from_slice(bytes).context("can't read the report about an OCaml package")?;
        if has_odd_signs(&all) {
            bail!("the report about an OCaml package has control characters in it");
        }
        let mut report: Report = serde_json::from_value(all).context("can't read the report about an OCaml package")?;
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

    fn on(&self) -> String {
        self.compiled_by()
    }

    fn release(&self, report: String, published: u64) -> Release {
        Release {
            version: self.version.clone(),
            kind: self.kind,
            parts: self.parts.clone(),
            patches: self.patches.clone(),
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
        // Whoever has a name in opam's repository keeps it. One that was here first can go there later, and `asks` for it.
        if (self.kind == Kind::New) != (last.kind == Kind::New) && (last.kind, self.kind) != (Kind::New, Kind::AsPublished) {
            bail!("{} was {} before, and this release is something else", self.name, last.kind.word());
        }
        Ok(())
    }

    fn asks(&self, last: Option<&Report>) -> BTreeSet<String> {
        let mut asks = BTreeSet::new();
        // Only a person can tell whether opam's repository has the same package under that name.
        if self.kind != Kind::New && last.is_some_and(|l| l.kind == Kind::New) {
            asks.insert("name".to_string());
        }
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
    /// digest, is here, and all that was proved about a function and isn't now, also if the function went. So is what the proof
    /// of a function takes for granted and didn't before: with enough of that, anything can be proved.
    fn lost(&self, last: &Report) -> Vec<String> {
        // How often each is said, and whether it is taken for granted: a file can have two functions of one name.
        type Said = (String, String, String, bool);
        const RULE: &str = "a rule with the digest ";
        let stated = |r: &Report| {
            let mut all: BTreeMap<Said, usize> = BTreeMap::new();
            let mut say = |file: &str, function: &str, what: String, given| *all.entry((file.into(), function.into(), what, given)).or_default() += 1;
            for f in &r.said {
                f.given.iter().for_each(|text| say(&f.file, &f.function, text.clone(), true));
                f.asked.iter().filter(|a| !is_own(&a.text)).for_each(|a| say(&f.file, &f.function, a.text.clone(), false));
                for a in f.asked.iter().filter(|a| a.verdict == Verdict::Proved) {
                    say(&f.file, &f.function, format!("`{}` was proved", a.text), false);
                }
                if f.verdict == Verdict::Proved {
                    say(&f.file, &f.function, "it was proved".into(), false);
                }
            }
            r.rules.iter().for_each(|rule| say(&rule.file, &rule.function, format!("{RULE}{}", rule.digest), false));
            all
        };
        let (now, was) = (stated(self), stated(last));
        let fewer =
            |one: &BTreeMap<Said, usize>, other: &BTreeMap<Said, usize>, what: &Said| one.get(what).unwrap_or(&0) < other.get(what).unwrap_or(&0);
        // Of a clause that isn't there any more, nobody has to hear that it was proved too.
        let is_news = |what: &&Said| {
            let clause = what.2.strip_prefix('`').and_then(|t| t.strip_suffix("` was proved"));
            clause.is_none_or(|c| is_own(c) || !fewer(&now, &was, &(what.0.clone(), what.1.clone(), c.to_string(), false)))
        };
        // What was taken for granted and is proved now is no loss. Of a tool's own questions only the answer is in here.
        let has = |what: &Said, text: String| now.contains_key(&(what.0.clone(), what.1.clone(), text, false));
        let is_proved = |what: &&Said| what.3 && (is_own(&what.2) || has(what, what.2.clone())) && has(what, format!("`{}` was proved", what.2));
        let gone = was
            .keys()
            .filter(|what| fewer(&now, &was, what) && !is_proved(what))
            .filter(is_news)
            .map(|(_, function, what, _)| format!("{function}: {what}"));
        let known: BTreeSet<_> = last.said.iter().map(|f| (&f.file, &f.function)).collect();
        let more = now.keys().filter(|what| fewer(&was, &now, what) && known.contains(&(&what.0, &what.1)));
        let more = more.filter_map(|(_, function, what, given)| match given {
            true => Some(format!("{function}: now takes for granted: {what}")),
            false => what.starts_with(RULE).then(|| format!("{function}: now has {what}")),
        });
        gone.chain(more).collect()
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
        let checked = &self.checked;
        let short = [&self.description, &self.license, &self.repository, &checked.tool, &checked.version, &checked.compiler];
        if short.iter().any(|text| text.contains(char::is_control)) {
            bail!("{at} has more than one line where one belongs");
        }
        // Whatever stands here is a file that opam reads.
        if self.parts.is_empty() || !self.parts.iter().all(|p| is_file(&p.name) && util::is_sha256(&p.sha256) && is_sha512(&p.sha512)) {
            bail!("{at} doesn't say what opam builds from");
        }
        if self.patches.contains(char::is_control) || (!self.patches.is_empty() && self.kind != Kind::AsPublished) {
            bail!("{at} has patches where none belong");
        }
        let there = opam::applied(&self.patches, &|name| self.system.get(name).cloned()).with_context(|| format!("in the patches of {at}"))?;
        if let Some((patch, _)) = there.iter().find(|(_, is)| is.is_none()) {
            bail!("opam applies {patch} only under a condition, and {at} doesn't say in `system` what decides it");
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
        if !checked.compiler.contains("+ox") || checked.int != 63 {
            bail!("{at} isn't about OxCaml with an int of 63 bits, and this shelf has nothing else yet");
        }
        // `ocaml-variants` only names the kind of compiler. The one that builds is a package of its own, with a version of its own.
        if self.with.get(COMPILER) != Some(&checked.compiler) || !self.with.contains_key(CORE) {
            bail!("{at} has to say in `with` which {COMPILER} and which {CORE} it is about");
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

    /// `5.4.0+ox (oxcaml-compiler 5.4.0-ox9)`
    pub fn compiled_by(&self) -> String {
        built_by(&self.with).unwrap_or_default()
    }

    /// A patch that opam applies in a switch and didn't where this was checked, or the other way round, or of which rat can't tell.
    /// `here` gives one of opam's variables in the switch.
    pub fn other_patch(&self, here: impl Fn(&str) -> Option<String>) -> Result<Option<String>> {
        let (there, here) = (opam::applied(&self.patches, &|name| self.system.get(name).cloned())?, opam::applied(&self.patches, &here)?);
        Ok(there.into_iter().zip(here).find(|(there, here)| there != here || here.1.is_none()).map(|((patch, _), here)| match here.1 {
            Some(true) => format!("opam applies {patch} here, and didn't where the package was checked"),
            Some(false) => format!("opam doesn't apply {patch} here, and did where the package was checked"),
            None => format!("rat can't tell whether opam applies {patch} here"),
        }))
    }

    /// Whether a switch has the compiler that this is about. `version` gives that of a package in the switch.
    fn is_for<'a>(&self, version: impl Fn(&str) -> Option<&'a str>) -> bool {
        [COMPILER, CORE].iter().all(|name| version(name).is_some() && version(name) == self.with.get(*name).map(String::as_str))
    }

    /// The packages that the switch has in another version than this is about, besides the compiler.
    pub fn others<'a>(&self, version: impl Fn(&str) -> Option<&'a str>) -> Vec<(&str, &str)> {
        let differs =
            |(name, with): &(&String, &String)| ![COMPILER, CORE].contains(&name.as_str()) && version(name).is_some_and(|has| has != with.as_str());
        self.with.iter().filter(differs).map(|(name, with)| (name.as_str(), with.as_str())).collect()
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
        mirrors: vec![],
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
            made.entry(place(release.kind)).or_default().insert(opam_path(&name, &release.version), text);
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

    fn built_by(with: &BTreeMap<String, String>) -> Result<String> {
        built_by(with)
    }

    fn listed(root: &Root) -> &Listed {
        &root.vox
    }

    fn listed_mut(root: &mut Root) -> &mut Listed {
        &mut root.vox
    }

    fn store(folder: &Folder, from: &Path, report: &Report) -> Result<()> {
        // opam's own repository has the files of all others.
        let Some(hash) = &report.opam else { return Ok(()) };
        let release = report.release(String::new(), 0);
        let part = release.parts.first().context("no archive")?;
        let archive = util::read_most(&from.join("parts").join(&part.name), MOST_BYTES).context("the archive has to be in parts/")?;
        let text = util::read_most(&from.join("opam"), MOST_BYTES)?;
        if check_opam(&text, &release, &report.name)?.is_plain() == report.commands {
            bail!("the report and the opam file of {} don't agree on whether it runs other commands than dune's", report.name);
        }
        if util::sha256(&text) != *hash {
            bail!("the opam file isn't what the report is about");
        }
        if util::sha256(&archive) != part.sha256 || util::sha512(&archive) != part.sha512 {
            bail!("{} isn't what the report is about", part.name);
        }
        util::write(&folder.0.join(part_path(&part.sha256, &part.name)), &archive)?;
        util::write(&folder.0.join(part_path(hash, "opam")), &text)
    }

    fn check_files(folder: &Folder, index: &Index, reports: &[Report]) -> Result<()> {
        for (release, report) in index.versions.iter().zip(reports) {
            let Some(hash) = &release.opam else { continue };
            let at = format!("the OCaml package {} {}", index.name, release.version);
            for part in &release.parts {
                let bytes = util::read(&folder.0.join(part_path(&part.sha256, &part.name)))?;
                if util::sha256(&bytes) != part.sha256 || util::sha512(&bytes) != part.sha512 {
                    bail!("{} of {at} was changed", part.name);
                }
            }
            let text = util::read(&folder.0.join(part_path(hash, "opam")))?;
            if util::sha256(&text) != *hash {
                bail!("the opam file of {at} was changed");
            }
            if check_opam(&text, release, &index.name)?.is_plain() == report.commands {
                bail!("{at} runs other commands than its report says");
            }
        }
        Ok(())
    }

    fn check_rest(folder: &Folder) -> Result<()> {
        let mut known = BTreeSet::new();
        for name in names::<Vox>(folder)? {
            for release in &index::<Vox>(folder, &name)?.context("no index")?.versions {
                let Some(hash) = &release.opam else { continue };
                known.insert(part_path(hash, "opam"));
                known.extend(release.parts.iter().map(|p| part_path(&p.sha256, &p.name)));
            }
        }
        let folder = &folder.0;
        let inside = |at: &str| -> Result<Vec<String>> {
            let place = folder.join(at);
            if !place.is_dir() {
                return Ok(vec![]);
            }
            std::fs::read_dir(place)?.map(|entry| Ok(format!("{at}/{}", entry?.file_name().to_string_lossy()))).collect()
        };
        for at in inside("vox/parts")? {
            let files = inside(&at)?;
            if let Some(odd) = files.iter().find(|f| !known.contains(*f)).or((files.is_empty()).then_some(&at)) {
                bail!("{odd} doesn't belong there");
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
    let report: Report = shelf::Report::read(&util::read_most(&from.join("report.json"), MOST_BYTES)?)?;
    check_name(folder, &report.name, report.kind, repositories, approve)?;
    if report.kind == Kind::AsPublished {
        check_published(&report, repositories)?;
    }
    if report.kind == Kind::Changed && guarded(&report.name, repositories)? {
        bail!("OxCaml's repository has its own changed {}, and a switch takes no other. So the den has no changed copy of it for now.", report.name);
    }
    if let Some(original) = &report.original
        && !repositories.iter().any(|r| r.join(opam_path(&report.name, original)).is_file())
    {
        bail!("neither opam's nor OxCaml's repository has {} {original}, which this is a copy of", report.name);
    }
    shelf::take::<Vox>(folder, from, approve)
}

/// The report is about what opam builds from: its repository names the same archive, patches and other files, in the same order,
/// and says which commands it runs.
fn check_published(report: &Report, repositories: &[PathBuf]) -> Result<()> {
    let at = format!("{} {}", report.name, report.version);
    let file = |r: &PathBuf| r.join(opam_path(&report.name, &report.version));
    let Some(place) = repositories.iter().map(file).find(|f| f.is_file()).and_then(|f| f.parent().map(Path::to_path_buf)) else {
        bail!("neither opam's nor OxCaml's repository has {at}")
    };
    let text = String::from_utf8(util::read(&place.join("opam"))?).with_context(|| format!("the opam file of {at} isn't text"))?;
    let file = opam::File::parse(&text).with_context(|| format!("in the opam file of {at}"))?;
    let sources = file.sources().with_context(|| format!("in the opam file of {at}"))?;
    // opam also takes files that lie there and that the opam file doesn't mention.
    let mut beside = vec!["url".to_string()];
    if place.join("files").is_dir() {
        for entry in std::fs::read_dir(place.join("files"))? {
            beside.push(format!("files/{}", entry?.file_name().to_string_lossy()));
        }
    }
    let named = |path: &str| sources.iter().any(|s| s.src.is_none() && s.name.as_deref() == path.strip_prefix("files/"));
    if let Some(odd) = beside.iter().find(|path| place.join(path).exists() && !named(path)) {
        bail!("opam's repository has the file {odd} beside the opam file of {at}, which doesn't name it");
    }
    if sources.len() != report.parts.len() {
        bail!("opam builds {at} from {}, and the report is about {}", count(sources.len(), "file"), count(report.parts.len(), "file"));
    }
    if file.patches() != report.patches {
        bail!("opam applies other patches to {at} than the report says, or in another order: {}", file.patches());
    }
    let Some(pairs) = pairs(&report.parts, &sources) else {
        let names: Vec<&str> = sources.iter().filter_map(|s| s.name.as_deref()).collect();
        bail!("opam puts other files beside {at} than the report says: {}", names.join(", "));
    };
    for (part, source) in pairs {
        // A file that is in the repository itself can be read here, whatever it is named by.
        let own = source.name.as_ref().filter(|n| source.src.is_none() && is_file(n)).map(|n| util::read(&place.join("files").join(n)));
        let known: Vec<bool> = match own.transpose()? {
            Some(bytes) => vec![util::sha256(&bytes) == part.sha256],
            None => {
                let same = |kind: &str, want: &str| {
                    source.checksums.iter().filter_map(|c| c.strip_prefix(kind)).map(|h| h.eq_ignore_ascii_case(want)).collect::<Vec<_>>()
                };
                [same("sha256=", &part.sha256), same("sha512=", &part.sha512)].concat()
            }
        };
        if known.contains(&false) {
            bail!("{} of {at} isn't what opam builds from", part.name);
        }
        if known.is_empty() {
            bail!("opam's file names {} of {at} by no hash that tells, so nobody could see that the report is about it", part.name);
        }
    }
    if file.is_plain() == report.commands {
        bail!("the report and the opam file of {at} don't agree on whether it runs other commands than dune's");
    }
    Ok(())
}

fn is_taken(name: &str, repositories: &[PathBuf]) -> Result<bool> {
    for repository in repositories {
        if !repository.join("packages").is_dir() {
            bail!("{} is no repository of opam's: it has no packages folder", repository.display());
        }
    }
    Ok(repositories.iter().any(|r| r.join("packages").join(name).exists()))
}

fn check_name(folder: &Folder, name: &str, kind: Kind, repositories: &[PathBuf], approve: &[String]) -> Result<()> {
    // Each has names that the other doesn't, and each has a compiler that tells which one it is.
    let has = |package: &str, version: &str| {
        let releases = repositories.iter().filter_map(|r| std::fs::read_dir(r.join("packages").join(package)).ok());
        releases.flatten().flatten().any(|entry| entry.file_name().to_string_lossy().contains(version))
    };
    if !has("ocaml-base-compiler", "") || !has("ocaml-variants", "+ox") {
        bail!("rat has to know which names are taken: give a copy of opam's repository and one of OxCaml's, each with --repository");
    }
    let had = index::<Vox>(folder, name)?.is_some();
    // Nobody can allow this one. Say so before somebody is asked about others.
    if kind == Kind::New
        && !had
        && let Some(near) = names::<Vox>(folder)?.iter().find(|other| lookalike(name, other))
    {
        bail!("`{name}` looks too much like `{near}`, which the den has");
    }
    match (is_taken(name, repositories)?, kind) {
        (true, Kind::New) if had => bail!(
            "opam's or OxCaml's repository has a package `{name}` now, and a switch takes both for one. If it is this one, its releases come in as published there, with --approve name"
        ),
        (true, Kind::New) => bail!("`{name}` is taken: opam's or OxCaml's repository has a package with that name"),
        (false, Kind::New) if !had && !approve.iter().any(|a| a == "name") => {
            if let Some(near) = near(name, repositories)? {
                bail!("`{name}` looks much like `{near}`, which opam's or OxCaml's repository has. If that is all right, say --approve name");
            }
            Ok(())
        }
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

/// A name of opam's or OxCaml's that a reader could take for this one.
fn near(name: &str, repositories: &[PathBuf]) -> Result<Option<String>> {
    for repository in repositories {
        for other in std::fs::read_dir(repository.join("packages"))? {
            let other = other?.file_name().to_string_lossy().into_owned();
            if other != name && lookalike(name, &other) {
                return Ok(Some(other));
            }
        }
    }
    Ok(None)
}

/// Names that `base` doesn't have, that were first published here and that look like one of opam's or OxCaml's, with that one.
pub fn near_names(folder: &Folder, base: &Folder, repositories: &[PathBuf]) -> Result<Vec<(String, String)>> {
    let mut found = vec![];
    for name in names::<Vox>(folder)? {
        let is_new = index::<Vox>(base, &name)?.is_none() && index::<Vox>(folder, &name)?.is_some_and(|i| i.versions[0].kind == Kind::New);
        if is_new && let Some(near) = near(&name, repositories)? {
            found.push((name, near));
        }
    }
    Ok(found)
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

/// The newest report about a release that is about the compiler of a switch, and true. Without one, the newest of all and false.
pub fn latest_for<'a>(
    client: &mut Client,
    name: &str,
    release: &Release,
    version: impl Fn(&str) -> Option<&'a str> + Copy,
) -> Result<(Report, bool)> {
    let proofs = client.proofs()?;
    let key = Vox::in_counts(name);
    let mut hashes: Vec<&str> = proofs.counted(&key, &release.version.to_string()).filter_map(|c| c.report.as_deref()).collect();
    hashes.insert(0, &release.report);
    let mut newest = None;
    for hash in hashes.into_iter().rev() {
        let report = shelf::fetch_report::<Vox>(client, hash)?;
        if report.is_for(version) {
            return Ok((report, true));
        }
        newest.get_or_insert(report);
    }
    Ok((newest.context("no report")?, false))
}

/// The signed `opam` file of a release that the den serves itself.
pub fn opam_file(client: &Client, release: &Release) -> Result<Option<opam::File>> {
    let Some(hash) = &release.opam else { return Ok(None) };
    let file = String::from_utf8(client.report(&part_path(hash, "opam"), hash)?).context("the den's opam file isn't text")?;
    Ok(Some(opam::File::parse(&file)?))
}

/// All that opam should have of one of the den's repositories, by its path there: the file as it was published, and as it is once
/// the release was taken back, with whether it was.
pub fn served(client: &mut Client, from: &str) -> Result<BTreeMap<String, (String, String, bool)>> {
    let mut all = BTreeMap::new();
    for name in client.root()?.vox.keys().cloned().collect::<Vec<_>>() {
        for release in shelf::fetch::<Vox>(client, &name)?.context("no index")?.versions.iter().filter(|r| place(r.kind) == from) {
            if let Some(file) = opam_file(client, release)? {
                all.insert(opam_path(&name, &release.version), (file.to_string(), file.avoided(), release.yanked.is_some()));
            }
        }
    }
    Ok(all)
}

/// `Vox 0.9.0 doesn't accept it any more for this compiler`, for each one with which the last count went that way.
pub fn refusals(client: &mut Client, name: &str, version: &Version) -> Result<Vec<(String, String)>> {
    let proofs = client.proofs()?;
    Ok(shelf::refused::<Vox>(&proofs, name, &version.to_string()).into_iter().map(|c| (c.on.clone(), no_longer(c))).collect())
}

fn no_longer(count: &Count) -> String {
    format!("{} doesn't accept it any more for {}: {}", count.compiler, count.on, count.why)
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
    Ok((format!("{name} {} with {}, for {}", release.version, report.by, report.compiled_by()), said))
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
    println!("\n{} with {}, for {} only: {}", top.version, report.by, report.compiled_by(), report.note());
    for (_, no) in refusals(client, name, &top.version)? {
        println!("  {no}");
    }
    println!("  Function by function: rat info vox:{name} --functions, or {HOME}/vox/p/{name}.html");
    Ok(())
}

/// How a project gets it.
pub fn command(name: &str, release: &Release) -> String {
    let install = format!("opam install {name}.{}", release.version);
    match release.kind {
        Kind::AsPublished => install,
        // Behind all others, so that nothing here stands in front of a package of the same version.
        Kind::New => format!("opam repository add {} {HOME}/{NEW} --rank=-1\n{install}", NAMES[0].0),
        Kind::Changed => format!("opam repository add {} {HOME}/{CHANGED} --rank=-1\n{install}", NAMES[1].0),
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
    let refused = shelf::refused::<Vox>(proofs, &index.name, &top.version.to_string());
    let refused: String = refused.into_iter().map(|c| format!("<p class=\"no\">{}</p>\n", e(&no_longer(c)))).collect();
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
        "<h1>{}</h1>\n<p class=\"lead\">{}</p>\n<pre>{}</pre>\n<p>{kind}</p>\n{refused}<dl><dt>Verdicts</dt><dd>{}. The verdicts hold for {} with an <code>int</code> of {} bits, and for no other compiler.</dd><dt>Tested</dt><dd>{tested}</dd>{foreign}<dt>Trusted</dt><dd>That {} reads the program as the compiler does, the compiler, and that there is enough memory.</dd><dt>Source</dt><dd><a rel=\"nofollow\" href=\"{source}\">{source}</a>, {}</dd><dt>Checked</dt><dd>With {}{options}. The {word} {kernels} accepted the proofs.{with} <a href=\"/{}\">The full report</a></dd></dl>\n{changes}{}<h2>Releases</h2>\n<ul class=\"releases\">\n",
        e(&index.name),
        e(&top.description),
        e(&command(&index.name, top)),
        about.note(),
        e(&about.compiled_by()),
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
            again += &format!("<li>{}, with {} for {}: {what}</li>\n", c.when(), e(&c.compiler), e(&c.on));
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
        // By the newest count, whichever compiler it is about. The page has them all.
        let note = match proofs.counted(&Vox::in_counts(&name), &top.version.to_string()).next_back().filter(|c| c.report.is_none()) {
            Some(count) => format!("not accepted by {} for {}", e(&count.compiler), e(&count.on)),
            None => known[at].0.note(),
        };
        list += &site::row(&link, &site::mark("vox", 44), &name, &top.version.to_string(), &top.description, &note);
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
