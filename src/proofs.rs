//! Continuous proving: a den proves its releases again after they were published, and keeps a dated record of what it found.
//!
//! assets/proofs.json has the record, and den.signed has its hash. A run that finds what the last one found only counts up, so
//! the record grows when the prover, a version below or the result changes. Nothing in it ever goes, a failure least of all.
use crate::count;
use crate::den::{self, Folder, Index, Release};
use crate::manifest::{Policy, ROX};
use crate::project::Unit;
use crate::resolve::{Fixed, Inputs, NoFit, resolve};
use crate::rox;
use crate::shelf;
use crate::{prover, release, util};
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const PLACE: &str = "assets/proofs.json";
/// The prover that rat runs itself. The results of others come in with `rat den record`.
pub const RATTLE: &str = "Rattle";
/// How much of a prover's complaint the record keeps.
const LONGEST: usize = 240;

/// Every check of every release, the oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Proofs {
    #[serde(default)]
    pub packages: BTreeMap<String, Vec<Check>>,
    /// Packages in other languages that were checked again. A Blood package is here by its bare name, and others with a prefix.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<String, Vec<Count>>,
}

/// Runs, one after another, in which one version of a compiler or a prover found the same about a release. Blood proves some
/// checks of a package and leaves the others to run time, so this has a report and not a yes or no.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Count {
    /// As its language writes it.
    pub version: String,
    pub compiler: String,
    /// The compiler that the package was built with, if the tool in `compiler` only checks it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// The hash of the report. None if this compiler doesn't accept the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Why it doesn't.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    pub first: u64,
    pub last: u64,
    pub runs: u32,
}

impl Count {
    fn same(&self, other: &Count) -> bool {
        let what = |c: &Count| (c.version.clone(), c.compiler.clone(), c.on.clone(), c.report.clone(), c.why.clone());
        what(self) == what(other)
    }

    pub fn when(&self) -> String {
        when(self.first, self.last, self.runs)
    }
}

fn when(first: u64, last: u64, runs: u32) -> String {
    let (first, last) = (util::date(first), util::date(last));
    let runs = if runs == 1 { String::new() } else { format!(", {runs} runs") };
    if first == last { format!("{last}{runs}") } else { format!("{first} to {last}{runs}") }
}

/// Runs, one after another, that found the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub version: Version,
    pub prover: Tool,
    /// The versions below it. A run takes the newest that fit, as somebody would who adds the package today.
    #[serde(default)]
    pub with: BTreeMap<String, Version>,
    /// Which copies of the roxified ones, where that isn't the first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revisions: BTreeMap<String, u32>,
    pub result: Outcome,
    /// What stopped it, in the prover's words. Empty for a proof.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    pub first: u64,
    pub last: u64,
    pub runs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Proved,
    /// The prover doesn't accept it. That says that there is no proof now, and not that the code is wrong.
    Failed,
    /// No answer: it ran out of time, or no versions fit.
    Unfinished,
}

/// The result of one run by another program.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    name: String,
    version: Version,
    prover: Tool,
    #[serde(default)]
    with: BTreeMap<String, Version>,
    #[serde(default)]
    revisions: BTreeMap<String, u32>,
    result: Outcome,
    #[serde(default)]
    why: String,
    at: u64,
}

impl std::fmt::Display for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // A commit is known by its start.
        let is_commit = self.version.len() == 40 && self.version.bytes().all(|b| b.is_ascii_hexdigit());
        write!(f, "{} {}", self.name, if is_commit { &self.version[..9] } else { &self.version })
    }
}

impl Check {
    fn same(&self, other: &Check) -> bool {
        self.of_kind(other)
            && (&self.prover, &self.with, &self.revisions, self.result) == (&other.prover, &other.with, &other.revisions, other.result)
    }

    /// Whether both are about the same release and by the same prover, whatever its version.
    fn of_kind(&self, other: &Check) -> bool {
        self.version == other.version && self.prover.name == other.prover.name
    }

    /// The prover, and the versions below.
    pub fn using(&self) -> String {
        let below = self.with.iter().map(|(name, version)| {
            let revision = self.revisions.get(name).map_or(String::new(), |r| format!(" (revision {r})"));
            format!("{name} {version}{revision}")
        });
        [self.prover.to_string()].into_iter().chain(below).collect::<Vec<_>>().join(", ")
    }

    pub fn when(&self) -> String {
        when(self.first, self.last, self.runs)
    }
}

impl Proofs {
    pub fn read(folder: &Folder) -> Result<Proofs> {
        let path = folder.0.join(PLACE);
        if !path.exists() {
            return Ok(Proofs::default());
        }
        serde_json::from_slice(&util::read(&path)?).with_context(|| format!("can't read {}", path.display()))
    }

    pub fn save(&self, folder: &Folder) -> Result<()> {
        util::write(&folder.0.join(PLACE), &den::pretty(self)?)
    }

    pub fn of(&self, name: &str, version: &Version) -> impl DoubleEndedIterator<Item = &Check> {
        self.packages.get(name).into_iter().flatten().filter(move |c| c.version == *version)
    }

    /// What the last run of a prover said about a release.
    pub fn last(&self, name: &str, version: &Version, prover: &str) -> Option<&Check> {
        self.of(name, version).rfind(|c| c.prover.name == prover)
    }

    pub fn add(&mut self, name: &str, check: Check) -> Result<()> {
        let checks = self.packages.entry(name.to_string()).or_default();
        if let Some(last) = checks.iter_mut().rfind(|c| c.of_kind(&check)) {
            if check.first < last.last {
                bail!("the record has a later check of {name} {} by {} already", check.version, check.prover.name);
            }
            if last.same(&check) {
                last.last = check.last;
                last.runs += check.runs;
                return Ok(());
            }
        }
        checks.push(check);
        Ok(())
    }

    /// The counts of one release on another language's shelf.
    pub fn counted(&self, name: &str, version: &str) -> impl DoubleEndedIterator<Item = &Count> {
        self.counts.get(name).into_iter().flatten().filter(move |c| c.version == *version)
    }

    pub fn count(&mut self, name: &str, count: Count) -> Result<()> {
        let counts = self.counts.entry(name.to_string()).or_default();
        if let Some(last) = counts.iter_mut().rfind(|c| c.version == count.version) {
            if count.first < last.last {
                bail!("the record has a later count of {name} {} already", count.version);
            }
            if last.same(&count) {
                last.last = count.last;
                last.runs += count.runs;
                return Ok(());
            }
        }
        counts.push(count);
        Ok(())
    }

    /// A later record still has all that this one has, in its place. Only the newest check of a kind can have got more runs.
    pub fn kept_by(&self, later: &Proofs) -> Result<()> {
        for (name, old) in &self.packages {
            let new = later.packages.get(name).map_or(&[][..], |c| c);
            for (n, was) in old.iter().enumerate() {
                let Some(is) = new.get(n) else { bail!("a check of {name} {} is gone, and a den never forgets one", was.version) };
                let newest = !old[n + 1..].iter().any(|c| c.of_kind(was));
                let counted = Check { last: was.last, runs: was.runs, ..is.clone() } == *was && is.last >= was.last && is.runs > was.runs;
                if is != was && !(newest && counted) {
                    bail!("a check of {name} {} was changed", was.version);
                }
            }
        }
        for (name, old) in &self.counts {
            let new = later.counts.get(name).map_or(&[][..], |c| c);
            for (n, was) in old.iter().enumerate() {
                let Some(is) = new.get(n) else { bail!("a count of {name} {} is gone, and a den never forgets one", was.version) };
                let newest = !old[n + 1..].iter().any(|c| c.version == was.version);
                let counted = is.same(was) && is.first == was.first && is.last >= was.last && is.runs > was.runs;
                if is != was && !(newest && counted) {
                    bail!("a count of {name} {} was changed", was.version);
                }
            }
        }
        Ok(())
    }

    /// Whether it is about what the den has.
    pub fn check(&self, folder: &Folder) -> Result<()> {
        let copies =
            if self.packages.values().flatten().any(|c| c.with.keys().any(|n| n.starts_with(ROX))) { rox::copies(&folder.0)? } else { vec![] };
        for (name, checks) in &self.packages {
            let known: Option<Vec<String>> = match shelf::of(name) {
                Some((shelf, bare)) => shelf.versions(folder, bare)?,
                None => folder.index(name)?.map(|i| i.versions.iter().map(|r| r.version.to_string()).collect()),
            };
            let known = known.with_context(|| format!("there are checks of `{name}`, which the den doesn't have"))?;
            for (n, check) in checks.iter().enumerate() {
                let at = format!("a check of {name} {}", check.version);
                if !known.contains(&check.version.to_string()) {
                    bail!("{at} is about a release that the den doesn't have");
                }
                if check.first > check.last || check.runs == 0 || checks[..n].iter().rfind(|c| c.of_kind(check)).is_some_and(|c| c.last > check.first)
                {
                    bail!("{at} isn't in order");
                }
                let plain = |text: &str, most: usize| text.len() <= most && !text.chars().any(char::is_control);
                let words = [&check.prover.name, &check.prover.version];
                if words.iter().any(|w| w.trim().is_empty() || !plain(w, 80)) || !plain(&check.why, LONGEST) {
                    bail!("{at} has words that don't belong there");
                }
                if check.why.is_empty() != (check.result == Outcome::Proved) {
                    bail!("{at} has to say why it isn't proved, and only then");
                }
                for (used, version) in &check.with {
                    let has = match used.strip_prefix(ROX) {
                        Some(copy) => {
                            let revision = check.revisions.get(used).copied().unwrap_or(1);
                            copies.iter().any(|c| c.name == copy && c.version == *version && c.revision == revision)
                        }
                        None => folder.index(used)?.is_some_and(|i| i.versions.iter().any(|r| r.version == *version)),
                    };
                    if !has {
                        bail!("{at} was made with {used} {version}, which the den doesn't have");
                    }
                }
                if let Some(odd) = check.revisions.keys().find(|n| !n.starts_with(ROX) || !check.with.contains_key(*n)) {
                    bail!("{at} names a copy of `{odd}`, which it wasn't made with");
                }
            }
        }
        for (key, counts) in &self.counts {
            let (shelf, name) = shelf::of_count(key);
            for (n, count) in counts.iter().enumerate() {
                let at = format!("a count of the {} {name} {}", shelf.kind(), count.version);
                let before = counts[..n].iter().rfind(|c| c.version == count.version);
                if count.first > count.last || count.runs == 0 || before.is_some_and(|c| c.last > count.first) {
                    bail!("{at} isn't in order");
                }
                let plain = |text: &str, most: usize| text.len() <= most && !text.chars().any(char::is_control);
                if count.compiler.is_empty() || !plain(&count.compiler, 80) || !plain(&count.why, LONGEST) {
                    bail!("{at} has words that don't belong there");
                }
                if count.why.is_empty() != count.report.is_some() || count.report.as_ref().is_some_and(|r| !util::is_sha256(r)) {
                    bail!("{at} has to have a report, or say why there is none");
                }
                shelf.check_count(folder, name, count)?;
            }
        }
        Ok(())
    }
}

/// The first complaint in a prover's log, on one line.
fn complaint(log: &str) -> String {
    let lines = || log.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines().find(|l| l.starts_with("error")).or(lines().next_back()).unwrap_or("it said nothing");
    short(line)
}

pub fn short(text: &str) -> String {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut end = clean.len().min(LONGEST);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].trim().to_string()
}

/// A release, and the versions that it is proved with.
struct Job {
    name: String,
    version: Version,
    with: BTreeMap<String, Version>,
    revisions: BTreeMap<String, u32>,
}

impl Job {
    /// It and all below it, with the revision if that isn't the first.
    fn parts(&self) -> impl Iterator<Item = (&String, (&Version, u32))> {
        let below = self.with.iter().map(|(n, v)| (n, (v, self.revisions.get(n).copied().unwrap_or(1))));
        below.chain([(&self.name, (&self.version, 1))])
    }
}

/// The newest versions that fit below a release.
fn newest(folder: &Folder, name: &str, release: &Release) -> Result<(BTreeMap<String, Version>, BTreeMap<String, u32>)> {
    let policy = Policy { cooldown_hours: 0, ..Policy::default() };
    let inputs = Inputs {
        name: name.to_string(),
        root: Fixed { version: release.version.clone(), dependencies: release.dependencies.clone() },
        fixed: BTreeMap::new(),
        locked: BTreeMap::new(),
        asked: release.dependencies.iter().map(|(n, r)| (n.clone(), vec![r.clone()])).collect(),
        policy: &policy,
    };
    let mut source = folder;
    let with = resolve(&inputs, &mut source)?.versions;
    let mut revisions = BTreeMap::new();
    for (used, version) in &with {
        if let Some(copy) = used.strip_prefix(ROX) {
            let picked = folder.copy(copy, version)?.revision;
            if picked > 1 {
                revisions.insert(used.clone(), picked);
            }
        }
    }
    Ok((with, revisions))
}

/// Prove releases again, from nothing and with the newest versions below them, and put down what comes out. Without names,
/// all that say that they are proved. What stops the prover itself stops this, and puts nothing down about the releases.
pub fn again(folder: &Folder, only: &[String], seconds: u32) -> Result<Vec<(String, Check)>> {
    let mut wanted: Vec<(String, Release)> = vec![];
    let all = folder.names()?;
    for each in if only.is_empty() { &all } else { only } {
        let (name, version) = each.split_once('@').map_or((each.as_str(), None), |(n, v)| (n, Some(v)));
        let version: Option<Version> = version.map(str::parse).transpose()?;
        let Index { versions, .. } = folder.index(name)?.with_context(|| format!("the den has no `{name}`"))?;
        if let Some(gone) = version.as_ref().filter(|v| !versions.iter().any(|r| r.version == **v)) {
            bail!("the den has no {name} {gone}");
        }
        let ours = versions.into_iter().filter(|r| version.as_ref().map_or(r.yanked.is_none() && r.proof.is_some(), |v| r.version == *v));
        wanted.extend(ours.map(|r| (name.to_string(), r)));
    }
    let mut proofs = Proofs::read(folder)?;
    let mut found = vec![];
    let mut say = |proofs: &mut Proofs, job: Job, result, why: String| -> Result<()> {
        let at = util::now();
        let prover = Tool { name: RATTLE.into(), version: prover::rattle().into() };
        let check = Check { version: job.version, prover, with: job.with, revisions: job.revisions, result, why, first: at, last: at, runs: 1 };
        proofs.add(&job.name, check.clone())?;
        found.push((job.name, check));
        Ok(())
    };
    // A proof has one version of each package. So one run of the prover takes as many releases as agree on those.
    let mut turns: Vec<Vec<Job>> = vec![];
    for (name, release) in wanted {
        let version = release.version.clone();
        match newest(folder, &name, &release) {
            Ok((with, revisions)) => {
                let job = Job { name, version, with, revisions };
                let agrees = |turn: &&mut Vec<Job>| {
                    let mut parts = turn.iter().flat_map(Job::parts);
                    parts.all(|(name, at)| job.parts().all(|(n, other)| n != name || other == at))
                };
                match turns.iter_mut().find(agrees) {
                    Some(turn) => turn.push(job),
                    None => turns.push(vec![job]),
                }
            }
            Err(error) if error.is::<NoFit>() => {
                let job = Job { name, version, with: BTreeMap::new(), revisions: BTreeMap::new() };
                say(&mut proofs, job, Outcome::Unfinished, "no set of versions that the den has now fits it".into())?;
            }
            Err(error) => return Err(error.context(format!("can't find the versions for {name} {version}"))),
        }
    }
    if !turns.is_empty() {
        prover::start()?;
    }
    // In a place of its own, so that nothing done before counts, and nobody else's proof goes away meanwhile.
    let run = format!("again {} {}", util::now(), std::process::id());
    for turn in turns {
        eprintln!("Proving {} from nothing", count(turn.len(), "release"));
        let mut units: BTreeMap<String, Unit> = BTreeMap::new();
        for job in &turn {
            for unit in release::units(folder, &job.name, &job.version, &job.with, &job.revisions)? {
                units.entry(unit.name.clone()).or_insert(unit);
            }
        }
        let units: Vec<Unit> = units.into_values().collect();
        let sorted = crate::project::sort(&units)?;
        let verdicts = prover::prove_anew(&sorted, seconds, &run)?;
        for job in turn {
            let unit = sorted.iter().find(|u| u.name == job.name).context("a release went missing")?;
            let below = crate::project::below(&sorted, unit);
            // The first that isn't proved, from the bottom. What is above it can't be proved either.
            let own = |v: &&prover::Verdict| !v.proved && (v.name == job.name || below.iter().any(|b| b.name == v.name));
            let left = &unit.manifest.package.unproved;
            let (result, why) = match verdicts.iter().find(own) {
                Some(bad) => {
                    let who = if bad.name == job.name { String::new() } else { format!("{} {}: ", bad.name, job.with[&bad.name]) };
                    let result = if bad.log.contains(prover::STOPPED) { Outcome::Unfinished } else { Outcome::Failed };
                    (result, short(&format!("{who}{}", complaint(&bad.log))))
                }
                None if !left.is_empty() => (Outcome::Failed, short(&format!("it leaves modules unproved: {}", left.join(", ")))),
                None => (Outcome::Proved, String::new()),
            };
            say(&mut proofs, job, result, why)?;
        }
        proofs.save(folder)?;
    }
    if !found.is_empty() {
        proofs.save(folder)?;
    }
    Ok(found)
}

/// Put down what another prover found, from a list in a file.
pub fn record(folder: &Folder, file: &Path) -> Result<usize> {
    let given: Vec<Given> = serde_json::from_slice(&util::read(file)?).with_context(|| format!("can't read {}", file.display()))?;
    let mut proofs = Proofs::read(folder)?;
    let many = given.len();
    for g in given {
        if g.prover.name == RATTLE {
            bail!("{RATTLE}'s own results come from `rat den reprove`");
        }
        let (version, prover, why) = (g.version, g.prover, short(&g.why));
        let check = Check { version, prover, with: g.with, revisions: g.revisions, result: g.result, why, first: g.at, last: g.at, runs: 1 };
        proofs.add(&g.name, check)?;
    }
    proofs.check(folder)?;
    proofs.save(folder)?;
    Ok(many)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(prover: &str, below: &str, result: Outcome, at: u64) -> Check {
        let why = if result == Outcome::Proved { String::new() } else { "error: no".into() };
        let with = BTreeMap::from([("below".to_string(), below.parse().unwrap())]);
        let prover = Tool { name: RATTLE.into(), version: prover.into() };
        Check { version: Version::new(0, 1, 0), prover, with, revisions: BTreeMap::new(), result, why, first: at, last: at, runs: 1 }
    }

    #[test]
    fn counts_grow_and_never_change() {
        let count = |compiler: &str, report: Option<&str>, at: u64| {
            let why = if report.is_some() { "" } else { "no" };
            Count {
                version: "0.1.0".into(),
                compiler: compiler.into(),
                on: String::new(),
                report: report.map(Into::into),
                why: why.into(),
                first: at,
                last: at,
                runs: 1,
            }
        };
        let mut proofs = Proofs::default();
        for (c, many) in [(count("1", Some("a"), 10), 1), (count("1", Some("a"), 20), 1), (count("2", Some("b"), 30), 2), (count("3", None, 40), 3)] {
            let before = proofs.clone();
            proofs.count("ferry", c).unwrap();
            before.kept_by(&proofs).unwrap();
            assert_eq!(proofs.counts["ferry"].len(), many);
        }
        assert_eq!(proofs.counts["ferry"][0].runs, 2);
        assert!(proofs.count("ferry", count("3", None, 5)).is_err(), "the record goes forward");
        for wrong in [|c: &mut Vec<Count>| drop(c.pop()), |c: &mut Vec<Count>| c[0].runs = 9, |c: &mut Vec<Count>| c[2].why = "yes".into()] {
            let mut later = proofs.clone();
            wrong(later.counts.get_mut("ferry").unwrap());
            assert!(proofs.kept_by(&later).is_err());
        }
        // A den without any looks as it did before.
        assert_eq!(serde_json::to_string(&Proofs::default()).unwrap(), r#"{"packages":{}}"#);
    }

    #[test]
    fn the_record_grows_when_something_changes() {
        let mut proofs = Proofs::default();
        let mut add = |c: Check| {
            let before = proofs.clone();
            proofs.add("top", c).unwrap();
            before.kept_by(&proofs).unwrap();
            let all = &proofs.packages["top"];
            (all.len(), all.last().unwrap().runs)
        };
        assert_eq!(add(check("1", "0.1.0", Outcome::Proved, 10)), (1, 1));
        assert_eq!(add(check("1", "0.1.0", Outcome::Proved, 20)), (1, 2));
        // A version below, then the prover, then the result.
        assert_eq!(add(check("1", "0.1.1", Outcome::Proved, 30)), (2, 1));
        assert_eq!(add(check("2", "0.1.1", Outcome::Proved, 40)), (3, 1));
        assert_eq!(add(check("2", "0.1.1", Outcome::Failed, 50)), (4, 1));
        assert_eq!(add(check("2", "0.1.1", Outcome::Proved, 60)), (5, 1));
        let first = &proofs.packages["top"][0];
        assert_eq!((first.first, first.last), (10, 20));
        assert!(proofs.add("top", check("2", "0.1.1", Outcome::Proved, 5)).is_err());
        // Another prover has a line of its own.
        let mut other = check("9", "0.1.1", Outcome::Failed, 5);
        other.prover.name = "Other".into();
        proofs.add("top", other).unwrap();
        assert_eq!(proofs.packages["top"].len(), 6);
        assert_eq!(proofs.last("top", &Version::new(0, 1, 0), "Other").unwrap().result, Outcome::Failed);
        assert_eq!(proofs.last("top", &Version::new(0, 1, 0), RATTLE).unwrap().result, Outcome::Proved);
    }

    #[test]
    fn nothing_goes_from_the_record() {
        let mut old = Proofs::default();
        for (below, result, at) in [("0.1.0", Outcome::Failed, 10), ("0.1.1", Outcome::Proved, 20)] {
            old.add("top", check("1", below, result, at)).unwrap();
        }
        let bad = |change: &dyn Fn(&mut Vec<Check>)| {
            let mut new = old.clone();
            change(new.packages.get_mut("top").unwrap());
            old.kept_by(&new).is_err()
        };
        assert!(!bad(&|_| ()));
        assert!(!bad(&|c| (c[1].last, c[1].runs) = (30, 2)));
        assert!(bad(&|c| c.truncate(1)));
        assert!(bad(&|c| c.swap(0, 1)));
        assert!(bad(&|c| c[0].result = Outcome::Proved));
        assert!(bad(&|c| c[0].why = "error: other".into()));
        assert!(bad(&|c| (c[1].last, c[1].runs) = (30, 1)), "a later date needs another run");
        assert!(bad(&|c| c[1].runs = 0));
        assert!(bad(&|c| (c[0].last, c[0].runs) = (15, 2)), "one that was followed by another is closed");
        assert!(old.kept_by(&Proofs::default()).is_err());
    }

    #[test]
    fn a_complaint_is_one_short_line() {
        assert_eq!(complaint("  note: x\nerror: `f` isn't\u{7}proved\nerror: 2\n"), "error: `f` isn't proved");
        assert_eq!(complaint("one\ntwo\n\n"), "two");
        assert!(complaint(&format!("error: {}", "é".repeat(400))).len() <= LONGEST);
    }
}
