//! A shelf: the packages of one language besides Rattle, under the same signature as the rest of the den.
//!
//!   FOLDER/index/NAME.json        a package's releases
//!   FOLDER/reports/SHA256.json    what the den found when it checked one, word for word
//!
//! Beside these a shelf has the files that the language's own package manager reads. Which those are is up to the language.
//!
//! The checks need the language's tools, and they run the package's own code. So they run somewhere else, in a container with
//! no network and no key, and leave a folder with report.json and the files. rat takes that in and keeps the den's rules, which
//! need no compiler and are the same for each language:
//!
//! - A release never changes and never goes. Its author can only take it back, and then it says so.
//! - A package stays with where it came from, and a new name that looks like another is refused.
//! - Its number says whether it breaks something. What it newly may do, and what it doesn't check any more, waits for a person.
//! - The same checks with a newer compiler are one more report in the record of proofs. The first report stays as it was.
use crate::den::{Client, Folder, Root, Summary, pretty};
use crate::pack::Files;
use crate::proofs::{Count, Proofs, short};
use crate::release::lookalike;
use crate::util;
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::marker::PhantomData;
use std::path::Path;

/// A report is text, and rat reads the whole of it.
const MOST_BYTES: u64 = 16 << 20;

/// What den.json lists of a shelf. A version is text here, since not every language orders its versions as Rattle does.
pub type Listed = BTreeMap<String, Summary<String>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Index<R> {
    pub name: String,
    pub versions: Vec<R>,
}

/// What a language has to say about itself.
pub trait Language: Sized + 'static {
    /// How rat and the record of proofs name a package, as in `blood:ferry`.
    const PREFIX: &'static str;
    const FOLDER: &'static str;
    /// What to call one: `Blood package`.
    const KIND: &'static str;
    type Release: Release;
    type Report: Report<Release = Self::Release>;

    fn is_name(name: &str) -> bool;
    /// The compiler's name and version, of what it says about itself.
    fn compiler(said: &str) -> &str;
    /// Its part of den.json.
    fn listed(root: &Root) -> &Listed;
    fn listed_mut(root: &mut Root) -> &mut Listed;
    /// The name of a package among the counts in the record of proofs.
    fn in_counts(name: &str) -> String {
        format!("{}{name}", Self::PREFIX)
    }
    /// Put the files of a new release where the language's tools read them. Either all of it happens or nothing.
    fn store(folder: &Folder, from: &Path, report: &Self::Report) -> Result<()>;
    /// The files of a package are the ones that its reports are about, one report for each release, and nothing else is there.
    fn check_files(folder: &Folder, index: &Index<Self::Release>, reports: &[Self::Report]) -> Result<()>;
    /// Folders in which every file follows from the rest of the shelf, such as a list of all packages for the language's own tool.
    const DERIVED: &'static [&'static str] = &[];
    /// Their files. rat writes them after each change, and makes them again to check them.
    fn derived(_: &Folder) -> Result<Files> {
        Ok(Files::new())
    }
    /// The compiler that builds a package, by what it was built with, if that isn't the tool that checks it. Then a count has to
    /// name both.
    fn built_by(_with: &BTreeMap<String, String>) -> Result<String> {
        Ok(String::new())
    }
    /// No file lies on the shelf that belongs to no release.
    fn check_rest(_: &Folder) -> Result<()> {
        Ok(())
    }
}

pub trait Release: Clone + PartialEq + Serialize + DeserializeOwned {
    type Version: Ord + Display + DeserializeOwned;
    /// Which files it is, by their hashes.
    type Files: PartialEq + DeserializeOwned;
    fn version(&self) -> &Self::Version;
    fn files(&self) -> Self::Files;
    fn published(&self) -> u64;
    fn description(&self) -> &str;
    /// The hash of the report that it came in with.
    fn report(&self) -> &str;
    fn yanked(&self) -> &Option<String>;
    fn yanked_mut(&mut self) -> &mut Option<String>;
    /// Whether the package has its name from somewhere else, where others look after which names are too much alike.
    fn is_named_elsewhere(&self) -> bool {
        false
    }
}

/// What the checks found.
pub trait Report: Sized {
    type Release: Release;
    /// Read it, and refuse one that makes no sense or in which a test fails.
    fn read(bytes: &[u8]) -> Result<Self>;
    fn name(&self) -> &str;
    fn compiler(&self) -> &str;
    /// The compiler that built it, if that is another one.
    fn on(&self) -> String {
        String::new()
    }
    /// What the index says of a release that has this report.
    fn release(&self, report: String, published: u64) -> Self::Release;
    /// The rules between a release and the one before it.
    fn follows(&self, last: &Self) -> Result<()>;
    /// What it may do that the one before might not, and `contracts` if it doesn't check all that the one before did.
    fn asks(&self, last: Option<&Self>) -> BTreeSet<String>;
    /// What the one before checked and this one doesn't.
    fn lost(&self, last: &Self) -> Vec<String>;
}

/// What comes out when a newer compiler doesn't accept a release any more.
#[derive(Deserialize)]
#[serde(bound = "")]
struct Failed<R: Release> {
    name: String,
    version: R::Version,
    #[serde(flatten)]
    files: R::Files,
    compiler: String,
    #[serde(default)]
    with: BTreeMap<String, String>,
    failed: String,
}

pub fn index_path<L: Language>(name: &str) -> String {
    format!("{}/index/{name}.json", L::FOLDER)
}

pub fn report_path<L: Language>(hash: &str) -> String {
    format!("{}/reports/{hash}.json", L::FOLDER)
}

pub fn index<L: Language>(folder: &Folder, name: &str) -> Result<Option<Index<L::Release>>> {
    let path = folder.0.join(index_path::<L>(name));
    if !L::is_name(name) || !path.exists() {
        return Ok(None);
    }
    let index: Index<L::Release> = serde_json::from_slice(&util::read(&path)?).with_context(|| format!("can't read {}", path.display()))?;
    if index.name != name || index.versions.is_empty() {
        bail!("{} isn't about `{name}`", path.display());
    }
    Ok(Some(index))
}

pub fn names<L: Language>(folder: &Folder) -> Result<Vec<String>> {
    let dir = folder.0.join(L::FOLDER).join("index");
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
pub fn best<R: Release>(index: &Index<R>) -> Option<&R> {
    index.versions.iter().rfind(|r| r.yanked().is_none())
}

fn find<'a, R: Release>(index: &'a Index<R>, version: &str) -> Option<&'a R> {
    index.versions.iter().find(|r| r.version().to_string() == version)
}

pub fn read_report<L: Language>(folder: &Folder, hash: &str) -> Result<L::Report> {
    let bytes = util::read(&folder.0.join(report_path::<L>(hash)))?;
    if util::sha256(&bytes) != hash {
        bail!("the report {hash} was changed");
    }
    L::Report::read(&bytes)
}

/// The report of the last count that worked, and its hash. Without one, that is the report that the release came in with.
pub fn newest<'a, L: Language>(folder: &Folder, proofs: &'a Proofs, name: &str, release: &'a L::Release) -> Result<(L::Report, &'a str)> {
    let (name, version) = (L::in_counts(name), release.version().to_string());
    let hash = proofs.counted(&name, &version).filter_map(|c| c.report.as_deref()).next_back().unwrap_or(release.report());
    Ok((read_report::<L>(folder, hash)?, hash))
}

/// The last count of a release with each compiler that builds it, where that one wasn't good.
pub fn refused<'a, L: Language>(proofs: &'a Proofs, name: &str, version: &str) -> Vec<&'a Count> {
    let last: BTreeMap<&str, &Count> = proofs.counted(&L::in_counts(name), version).map(|c| (c.on.as_str(), c)).collect();
    last.into_values().filter(|c| c.report.is_none()).collect()
}

/// Take in a release that was checked: `from` has report.json and the files. `approve` has what a person said yes to.
pub fn take<L: Language>(folder: &Folder, from: &Path, approve: &[String]) -> Result<(String, L::Release)> {
    let bytes = util::read_most(&from.join("report.json"), MOST_BYTES)?;
    let new = L::Report::read(&bytes)?;
    let (name, hash) = (new.name().to_string(), util::sha256(&bytes));
    let release = new.release(hash.clone(), util::now());
    let had = index::<L>(folder, &name)?;
    if had.is_none()
        && !release.is_named_elsewhere()
        && let Some(near) = names::<L>(folder)?.iter().find(|other| **other != name && lookalike(&name, other))
    {
        bail!("`{name}` looks too much like `{near}`, which the den has");
    }
    let mut index = had.unwrap_or_else(|| Index { name: name.clone(), versions: vec![] });
    let proofs = Proofs::read(folder)?;
    let last = index.versions.last().map(|r| newest::<L>(folder, &proofs, &name, r)).transpose()?.map(|(report, _)| report);
    if let Some(last) = &last {
        new.follows(last)?;
    }
    let waits: Vec<String> = new.asks(last.as_ref()).into_iter().filter(|a| !approve.contains(a)).collect();
    if waits.iter().any(|w| w == "contracts") {
        let lost = last.as_ref().map(|l| new.lost(l)).unwrap_or_default();
        bail!(
            "{name} {} drops or changes what it checked before:\n  {}\nIf that is all right, say --approve {}",
            release.version(),
            lost.join("\n  "),
            waits.join(",")
        );
    }
    if !waits.is_empty() {
        bail!("{name} {} asks for {}. If that is all right, say --approve {}", release.version(), waits.join(", "), waits.join(","));
    }
    L::store(folder, from, &new)?;
    util::write(&folder.0.join(report_path::<L>(&hash)), &bytes)?;
    index.versions.push(release.clone());
    save::<L>(folder, &index)?;
    Ok((name, release))
}

fn save<L: Language>(folder: &Folder, index: &Index<L::Release>) -> Result<()> {
    util::write(&folder.0.join(index_path::<L>(&index.name)), &pretty(index)?)?;
    derive::<L>(folder)
}

fn derive<L: Language>(folder: &Folder) -> Result<()> {
    for (path, bytes) in L::derived(folder)? {
        util::write(&folder.0.join(path), &bytes)?;
    }
    Ok(())
}

/// The derived files are there as they should be, and no others beside them.
fn check_derived<L: Language>(folder: &Folder) -> Result<()> {
    let want = L::derived(folder)?;
    for (path, bytes) in &want {
        if util::read(&folder.0.join(path)).ok().as_ref() != Some(bytes) {
            bail!("{path} doesn't follow from the den's own list. `rat den site` writes it again.");
        }
    }
    let mut left: Vec<String> = L::DERIVED.iter().map(|d| d.to_string()).collect();
    while let Some(at) = left.pop() {
        let place = folder.0.join(&at);
        if place.is_dir() {
            for entry in std::fs::read_dir(&place)? {
                left.push(format!("{at}/{}", entry?.file_name().to_string_lossy()));
            }
        } else if place.exists() && !want.contains_key(&at) {
            bail!("{at} doesn't belong there");
        }
    }
    Ok(())
}

/// Put down what the same checks find with another compiler: `from` has their report.json, about a release that the den has.
pub fn recount<L: Language>(folder: &Folder, from: &Path) -> Result<(String, Count)> {
    let bytes = util::read_most(&from.join("report.json"), MOST_BYTES)?;
    let at = util::now();
    let count = |version: String, compiler: &str, on, report, why| {
        let compiler = compiler.into();
        Count { version, compiler, on, report, why, first: at, last: at, runs: 1 }
    };
    let (name, files, count) = match serde_json::from_slice::<Failed<L::Release>>(&bytes) {
        Ok(no) => (no.name, no.files, count(no.version.to_string(), L::compiler(&no.compiler), L::built_by(&no.with)?, None, short(&no.failed))),
        Err(_) => {
            let (new, hash) = (L::Report::read(&bytes)?, util::sha256(&bytes));
            let release = new.release(hash.clone(), at);
            (new.name().to_string(), release.files(), count(release.version().to_string(), new.compiler(), new.on(), Some(hash), String::new()))
        }
    };
    let index = index::<L>(folder, &name)?.with_context(|| format!("the den has no {} `{name}`", L::KIND))?;
    let release = find(&index, &count.version).with_context(|| format!("the den has no {name} {}", count.version))?;
    if release.files() != files {
        bail!("this is about other files than the den's {name} {}", count.version);
    }
    let mut proofs = Proofs::read(folder)?;
    proofs.count(&L::in_counts(&name), count.clone())?;
    if let Some(hash) = &count.report {
        util::write(&folder.0.join(report_path::<L>(hash)), &bytes)?;
    }
    proofs.check(folder)?;
    proofs.save(folder)?;
    Ok((name, count))
}

/// The later index has every release of the older one, and none changed.
pub fn only_grew<R: Release>(old: &Index<R>, new: &Index<R>) -> Result<()> {
    for was in &old.versions {
        // To the letter: opam takes `1.0` and `1.00` for the same, and they have other addresses.
        let Some(is) = find(new, &was.version().to_string()) else {
            bail!("{} {} is gone from the den, and a den never forgets a release", old.name, was.version());
        };
        if !same(was, is) {
            bail!("{} {} changed after it was published", old.name, was.version());
        }
    }
    Ok(())
}

/// The same release to the letter, whether it was taken back or not.
fn same<R: Release>(one: &R, other: &R) -> bool {
    let mut other = other.clone();
    *other.yanked_mut() = one.yanked().clone();
    matches!((serde_json::to_value(one), serde_json::to_value(other)), (Ok(one), Ok(other)) if one == other)
}

/// A shelf, whatever its language.
pub trait Shelf: Sync {
    fn prefix(&self) -> &'static str;
    fn folder(&self) -> &'static str;
    fn kind(&self) -> &'static str;
    /// The same with its article.
    fn one(&self) -> String {
        let kind = self.kind();
        format!("{} {kind}", if kind.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" })
    }
    fn listed<'a>(&self, root: &'a Root) -> &'a Listed;
    fn listed_mut<'a>(&self, root: &'a mut Root) -> &'a mut Listed;
    /// What den.json has to say about each package.
    fn summaries(&self, folder: &Folder) -> Result<Listed>;
    /// The versions of a package, or None if the den doesn't have it.
    fn versions(&self, folder: &Folder, name: &str) -> Result<Option<Vec<String>>>;
    /// Check every release, and that the shelf only grew since `base`. It gives the number of releases.
    fn check(&self, folder: &Folder, base: Option<&Folder>) -> Result<usize>;
    /// What a person has to look at in the releases that `base` doesn't have. Taking one in asks for it, and a shelf that was
    /// changed in some other way doesn't show whether anybody did.
    fn news(&self, folder: &Folder, base: &Folder) -> Result<Vec<String>>;
    /// A count in the record is about a release that the den has, and its report about the same files.
    fn check_count(&self, folder: &Folder, name: &str, count: &Count) -> Result<()>;
    fn yank(&self, folder: &Folder, name: &str, version: &str, why: String) -> Result<()>;
    /// Write the files again that follow from the rest of the shelf.
    fn derive(&self, folder: &Folder) -> Result<()>;
    /// The releases that a later list of a den has are those of an older one and more. `read` gets a file by its hash.
    fn grew(&self, old: &Root, new: &Root, read: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<()>;
}

pub struct Of<L>(PhantomData<fn() -> L>);

impl<L: Language> Shelf for Of<L> {
    fn prefix(&self) -> &'static str {
        L::PREFIX
    }

    fn folder(&self) -> &'static str {
        L::FOLDER
    }

    fn kind(&self) -> &'static str {
        L::KIND
    }

    fn listed<'a>(&self, root: &'a Root) -> &'a Listed {
        L::listed(root)
    }

    fn listed_mut<'a>(&self, root: &'a mut Root) -> &'a mut Listed {
        L::listed_mut(root)
    }

    fn summaries(&self, folder: &Folder) -> Result<Listed> {
        let mut all = Listed::new();
        for name in names::<L>(folder)? {
            let bytes = util::read(&folder.0.join(index_path::<L>(&name)))?;
            let index: Index<L::Release> = serde_json::from_slice(&bytes)?;
            let top = best(&index);
            let description = top.or(index.versions.last()).map_or(String::new(), |r| r.description().to_string());
            all.insert(name, Summary { index: util::sha256(&bytes), latest: top.map(|r| r.version().to_string()), description });
        }
        Ok(all)
    }

    fn versions(&self, folder: &Folder, name: &str) -> Result<Option<Vec<String>>> {
        Ok(index::<L>(folder, name)?.map(|i| i.versions.iter().map(|r| r.version().to_string()).collect()))
    }

    fn check(&self, folder: &Folder, base: Option<&Folder>) -> Result<usize> {
        let (mut many, all, kind) = (0, names::<L>(folder)?, L::KIND);
        let mut first = vec![];
        for name in &all {
            let index = index::<L>(folder, name)?.with_context(|| format!("`{name}` is no name for one of the {kind}s"))?;
            first.push((name, index.versions[0].is_named_elsewhere(), index.versions[0].published()));
            let mut reports: Vec<L::Report> = vec![];
            for release in &index.versions {
                let at = format!("the {kind} {name} {}", release.version());
                let found = read_report::<L>(folder, release.report()).with_context(|| format!("in {at}"))?;
                if found.name() != name || !same(release, &found.release(release.report().to_string(), release.published())) {
                    bail!("the index of {at} says other things than its report");
                }
                if let Some(last) = reports.last() {
                    found.follows(last)?;
                }
                reports.push(found);
            }
            L::check_files(folder, &index, &reports)?;
            many += reports.len();
        }
        // A name from this den may look like no other that was there before it.
        for (name, elsewhere, since) in &first {
            let near = first.iter().find(|(other, _, before)| other != name && before <= since && lookalike(name, other));
            if let Some((near, ..)) = near.filter(|_| !elsewhere) {
                bail!("the {kind}s `{name}` and `{near}` look too much alike");
            }
        }
        L::check_rest(folder)?;
        check_derived::<L>(folder)?;
        if let Some(base) = base {
            for name in names::<L>(base)? {
                let old = index::<L>(base, &name)?.context("no index")?;
                let new = index::<L>(folder, &name)?.with_context(|| format!("the {kind} `{name}` is gone, and a den never forgets a package"))?;
                only_grew(&old, &new)?;
            }
        }
        Ok(many)
    }

    fn news(&self, folder: &Folder, base: &Folder) -> Result<Vec<String>> {
        let (proofs, before, mut news) = (Proofs::read(folder)?, Proofs::read(base)?, vec![]);
        for name in names::<L>(folder)? {
            let (index, old) = (index::<L>(folder, &name)?.context("no index")?, index::<L>(base, &name)?);
            for (n, release) in index.versions.iter().enumerate() {
                let version = release.version().to_string();
                if old.as_ref().is_none_or(|old| find(old, &version).is_none()) {
                    let new = read_report::<L>(folder, release.report())?;
                    // As it was when this one came in: later counts of the one before can say more or less. A count of the same second
                    // may have been there or not, so it is asked too.
                    let mut then = vec![];
                    if let Some(last) = n.checked_sub(1).map(|n| &index.versions[n]) {
                        let (key, version, at) = (L::in_counts(&name), last.version().to_string(), release.published());
                        let counts = || proofs.counted(&key, &version).filter(|c| c.report.is_some());
                        let known = counts().rfind(|c| c.first < at).and_then(|c| c.report.as_deref());
                        then.push(read_report::<L>(folder, known.unwrap_or(last.report()))?);
                        for count in counts().filter(|c| c.first == at) {
                            then.push(read_report::<L>(folder, count.report.as_deref().context("no report")?)?);
                        }
                    }
                    let mut asks = if then.is_empty() { new.asks(None) } else { BTreeSet::new() };
                    then.iter().for_each(|last| asks.extend(new.asks(Some(last))));
                    let lost: BTreeSet<String> = then.iter().flat_map(|last| new.lost(last)).collect();
                    if !asks.is_empty() {
                        let what = if lost.is_empty() { String::new() } else { format!(": {}", Vec::from_iter(lost).join("; ")) };
                        news.push(format!("{}{name} {version} asks for {}{what}", L::PREFIX, Vec::from_iter(asks).join(", ")));
                    }
                }
                // Whoever checks a release again doesn't ask, and the next release is held against what came out.
                let key = L::in_counts(&name);
                // The base has the first of them. Somebody can put down an old report once more.
                let known = before.counted(&key, &version).count();
                let mut last = read_report::<L>(folder, release.report())?;
                for (n, count) in proofs.counted(&key, &version).enumerate() {
                    let Some(hash) = &count.report else { continue };
                    let new = read_report::<L>(folder, hash)?;
                    let lost = if n < known { vec![] } else { new.lost(&last) };
                    if !lost.is_empty() {
                        news.push(format!("{}{name} {version}, checked again with {}, says less: {}", L::PREFIX, new.compiler(), lost.join("; ")));
                    }
                    last = new;
                }
            }
        }
        Ok(news)
    }

    fn check_count(&self, folder: &Folder, name: &str, count: &Count) -> Result<()> {
        let at = format!("a count of the {} {name} {}", L::KIND, count.version);
        let index = index::<L>(folder, name)?.with_context(|| format!("{at}: the den doesn't have it"))?;
        let release = find(&index, &count.version).with_context(|| format!("{at}: the den has no such release"))?;
        if count.on.is_empty() && !matches!(L::built_by(&BTreeMap::new()).as_deref(), Ok("")) {
            bail!("{at} doesn't say which compiler built it");
        }
        let Some(hash) = &count.report else { return Ok(()) };
        let found = read_report::<L>(folder, hash).with_context(|| format!("in {at}"))?;
        let about = found.release(hash.clone(), count.first);
        if found.name() != name || about.version() != release.version() || about.files() != release.files() {
            bail!("{at} has a report about something else");
        }
        if (found.compiler(), found.on()) != (count.compiler.as_str(), count.on.clone()) {
            bail!("{at} names another compiler than its report");
        }
        Ok(())
    }

    fn yank(&self, folder: &Folder, name: &str, version: &str, why: String) -> Result<()> {
        let mut index = index::<L>(folder, name)?.with_context(|| format!("the den has no {} `{name}`", L::KIND))?;
        let found = index.versions.iter_mut().find(|r| r.version().to_string() == version);
        *found.with_context(|| format!("the den has no {name} {version}"))?.yanked_mut() = Some(why);
        save::<L>(folder, &index)
    }

    fn derive(&self, folder: &Folder) -> Result<()> {
        derive::<L>(folder)
    }

    fn grew(&self, old: &Root, new: &Root, read: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<()> {
        for (name, was) in L::listed(old) {
            let is = L::listed(new).get(name).with_context(|| format!("the {} `{name}` is gone", L::KIND))?;
            if was.index != is.index {
                let index = |hash: &str| -> Result<Index<L::Release>> { Ok(serde_json::from_slice(&read(hash)?)?) };
                only_grew(&index(&was.index)?, &index(&is.index)?)?;
            }
        }
        Ok(())
    }
}

/// Every shelf that this rat knows. A new language is one more here, with its part of den.json.
pub const ALL: [&dyn Shelf; 3] =
    [&Of::<crate::blood::Blood>(PhantomData), &Of::<crate::vox::Vox>(PhantomData), &Of::<crate::soundness::Soundness>(PhantomData)];

/// The shelf of a package that is named with its prefix, and the name without it.
pub fn of(name: &str) -> Option<(&'static dyn Shelf, &str)> {
    ALL.into_iter().find_map(|shelf| Some((shelf, name.strip_prefix(shelf.prefix())?)))
}

/// The shelf of a package among the counts in the record of proofs. Blood was there first, and its names have no prefix there.
/// One with Blood's prefix is no name of a Blood package, so the den doesn't have it.
pub fn of_count(name: &str) -> (&'static dyn Shelf, &str) {
    of(name).filter(|(shelf, _)| shelf.prefix() != ALL[0].prefix()).unwrap_or((ALL[0], name))
}

/// A package's index from a den that rat reads, or None if the den doesn't have it.
pub fn fetch<L: Language>(client: &mut Client, name: &str) -> Result<Option<Index<L::Release>>> {
    let Some(want) = L::listed(client.root()?).get(name).map(|p| p.index.clone()) else { return Ok(None) };
    let path = index_path::<L>(name);
    let (bytes, kept) = client.index_file(&path, &want).with_context(|| format!("can't get the index of the {} `{name}`", L::KIND))?;
    let index: Index<L::Release> = serde_json::from_slice(&bytes).with_context(|| format!("can't read the index of the {} `{name}`", L::KIND))?;
    if index.versions.is_empty() {
        bail!("the index of the {} `{name}` has no release", L::KIND);
    }
    if index.name != name {
        bail!("the index of the {} `{name}` is for `{}`", L::KIND, index.name);
    }
    if let Some(old) = kept.and_then(|k| serde_json::from_slice(&k).ok()) {
        only_grew(&old, &index)?;
    }
    client.keep_index(&path, &bytes)?;
    Ok(Some(index))
}

/// A report from a den that rat reads.
pub fn fetch_report<L: Language>(client: &Client, sha256: &str) -> Result<L::Report> {
    let bytes = client.report(&report_path::<L>(sha256), sha256).with_context(|| format!("can't get the den's report on this {}", L::KIND))?;
    L::Report::read(&bytes)
}
