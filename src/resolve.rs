//! One version of each package, found with PubGrub. A Rattle build holds each crate name once, so there is no other way,
//! and there is never a second copy to wonder about.
use crate::den::{Client, Folder, Index, Release};
use crate::manifest::{Policy, ROX};
use crate::util;
use anyhow::{Result, anyhow};
use pubgrub::{DefaultStringReporter, Dependencies, DependencyProvider, PackageResolutionStatistics, PubGrubError, Ranges, Reporter};
use semver::{Comparator, Op, Prerelease, Version, VersionReq};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

pub type Set = Ranges<Version>;

/// A release before any other with these numbers, even its own betas.
fn floor(major: u64, minor: u64, patch: u64) -> Version {
    Version { pre: Prerelease::new("0").unwrap_or(Prerelease::EMPTY), ..Version::new(major, minor, patch) }
}

fn part(c: &Comparator) -> Set {
    let (major, minor, patch) = (c.major, c.minor.unwrap_or(0), c.patch.unwrap_or(0));
    let from = Version { pre: c.pre.clone(), ..Version::new(major, minor, patch) };
    // The first version after all those that the written numbers cover.
    let after = match (c.minor, c.patch) {
        (None, _) => floor(major + 1, 0, 0),
        (Some(minor), None) => floor(major, minor + 1, 0),
        (Some(minor), Some(patch)) => floor(major, minor, patch + 1),
    };
    let whole = c.patch.is_some();
    match c.op {
        Op::Exact if whole => Set::singleton(from),
        Op::Exact | Op::Wildcard => Set::between(from, after),
        Op::Greater if whole => Set::strictly_higher_than(from),
        Op::Greater => Set::higher_than(after),
        Op::GreaterEq => Set::higher_than(from),
        Op::Less if c.pre.is_empty() => Set::strictly_lower_than(floor(major, minor, patch)),
        Op::Less => Set::strictly_lower_than(from),
        Op::LessEq if whole => Set::lower_than(from),
        Op::LessEq => Set::strictly_lower_than(after),
        Op::Tilde => Set::between(from, if c.minor.is_some() { floor(major, minor + 1, 0) } else { after }),
        _ => {
            let end = if major > 0 || c.minor.is_none() {
                floor(major + 1, 0, 0)
            } else if minor > 0 || c.patch.is_none() {
                floor(0, minor + 1, 0)
            } else {
                floor(0, 0, patch + 1)
            };
            Set::between(from, end)
        }
    }
}

pub fn set(req: &VersionReq) -> Set {
    req.comparators.iter().fold(Set::full(), |all, c| all.intersection(&part(c)))
}

/// Why no set of versions fits. Every other error is about getting to know them.
#[derive(Debug)]
pub struct NoFit(String);

impl std::fmt::Display for NoFit {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NoFit {}

/// A package that isn't from the den: this machine's folder, or a commit.
#[derive(Clone, Debug)]
pub struct Fixed {
    pub version: Version,
    pub dependencies: BTreeMap<String, VersionReq>,
}

pub struct Inputs<'a> {
    /// What to call the project in a message, and what it needs.
    pub name: String,
    pub root: Fixed,
    pub fixed: BTreeMap<String, Fixed>,
    /// Versions to keep if they still fit.
    pub locked: BTreeMap<String, Version>,
    /// What this project's own manifests say. A beta or a young release needs one of them to ask for it.
    pub asked: BTreeMap<String, Vec<VersionReq>>,
    pub policy: &'a Policy,
}

/// Where the releases come from: a den as its clients see it, or the folder that one is served from.
pub trait Source {
    fn index(&mut self, name: &str) -> Result<Option<Index>>;
    /// The roxified copies that Rattle can compile.
    fn fit_copies(&mut self, name: &str) -> Result<Option<Index>>;
}

impl Source for Client {
    fn index(&mut self, name: &str) -> Result<Option<Index>> {
        Client::index(self, name)
    }
    fn fit_copies(&mut self, name: &str) -> Result<Option<Index>> {
        Client::fit_copies(self, name)
    }
}

impl Source for &Folder {
    fn index(&mut self, name: &str) -> Result<Option<Index>> {
        Folder::index(self, name)
    }
    fn fit_copies(&mut self, name: &str) -> Result<Option<Index>> {
        Folder::fit_copies(self, name)
    }
}

struct Provider<'a> {
    inputs: &'a Inputs<'a>,
    client: RefCell<&'a mut dyn Source>,
    indexes: RefCell<BTreeMap<String, Option<Index>>>,
    held: RefCell<BTreeSet<String>>,
}

#[derive(Debug)]
struct Fault(String);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Fault {}

impl Provider<'_> {
    fn releases(&self, name: &str) -> Result<Vec<Release>, Fault> {
        if !self.indexes.borrow().contains_key(name) {
            let index = match name.strip_prefix(ROX) {
                Some(copy) => self.client.borrow_mut().fit_copies(copy),
                None => self.client.borrow_mut().index(name),
            };
            let index = index.map_err(|e| Fault(format!("{e:#}")))?;
            self.indexes.borrow_mut().insert(name.to_string(), index);
        }
        Ok(self.indexes.borrow().get(name).cloned().flatten().map_or(vec![], |i| i.versions))
    }

    fn candidates(&self, name: &str, range: &Set) -> Result<Vec<Version>, Fault> {
        if name == self.inputs.name {
            return Ok(vec![self.inputs.root.version.clone()]);
        }
        if let Some(fixed) = self.inputs.fixed.get(name) {
            return Ok(range.contains(&fixed.version).then(|| fixed.version.clone()).into_iter().collect());
        }
        let releases = self.releases(name)?;
        let asked = self.inputs.asked.get(name).map_or(&[][..], |a| a);
        let betas = asked.iter().any(|r| r.comparators.iter().any(|c| !c.pre.is_empty()));
        let exact = asked.iter().any(|r| matches!(&r.comparators[..], [c] if c.op == Op::Exact && c.patch.is_some()));
        let locked = self.inputs.locked.get(name);
        let policy = self.inputs.policy;
        let limit = if policy.no_cooldown.contains(name) || exact { 0 } else { policy.cooldown_hours * 3600 };
        let young = |r: &Release| util::now().saturating_sub(r.published) < limit;
        // The cooldown guards against a bad update. A package with nothing older has no update to guard against.
        let is_new = releases.iter().all(young);
        let mut found = vec![];
        for release in releases.iter().filter(|r| range.contains(&r.version)) {
            let keep = locked == Some(&release.version);
            if !keep && (release.yanked.is_some() || (!release.version.pre.is_empty() && !betas)) {
                continue;
            }
            if !keep && !is_new && young(release) {
                let old = util::age(util::now().saturating_sub(release.published));
                self.held.borrow_mut().insert(format!("{name} {} is {old} old, and this project waits {} h", release.version, policy.cooldown_hours));
                continue;
            }
            found.push(release.version.clone());
        }
        found.sort();
        if let Some(at) = locked.and_then(|l| found.iter().position(|v| v == l)) {
            let kept = found.remove(at);
            found.push(kept);
        }
        Ok(found)
    }
}

impl DependencyProvider for Provider<'_> {
    type P = String;
    type V = Version;
    type VS = Set;
    type M = String;
    type Err = Fault;
    type Priority = (u32, Reverse<usize>);

    fn prioritize(&self, name: &String, range: &Set, stats: &PackageResolutionStatistics) -> Self::Priority {
        (stats.conflict_count(), Reverse(self.candidates(name, range).map_or(0, |c| c.len())))
    }

    fn choose_version(&self, name: &String, range: &Set) -> Result<Option<Version>, Fault> {
        Ok(self.candidates(name, range)?.pop())
    }

    fn get_dependencies(&self, name: &String, version: &Version) -> Result<Dependencies<String, Set, String>, Fault> {
        let wanted: BTreeMap<String, VersionReq> = if *name == self.inputs.name {
            self.inputs.root.dependencies.clone()
        } else if let Some(fixed) = self.inputs.fixed.get(name) {
            fixed.dependencies.clone()
        } else {
            match self.releases(name)?.into_iter().find(|r| r.version == *version) {
                Some(release) => release.dependencies,
                None => return Ok(Dependencies::Unavailable("the den doesn't have it".into())),
            }
        };
        if wanted.contains_key(&self.inputs.name) {
            return Ok(Dependencies::Unavailable(format!("it depends on `{}`, which is this project", self.inputs.name)));
        }
        Ok(Dependencies::Available(wanted.iter().map(|(n, r)| (n.clone(), set(r))).collect()))
    }
}

#[derive(Debug)]
pub struct Picked {
    pub versions: BTreeMap<String, Version>,
    /// Releases that the cooldown held back.
    pub held: BTreeSet<String>,
}

pub fn resolve(inputs: &Inputs, client: &mut dyn Source) -> Result<Picked> {
    let provider = Provider { inputs, client: RefCell::new(client), indexes: Default::default(), held: Default::default() };
    match pubgrub::resolve(&provider, inputs.name.clone(), inputs.root.version.clone()) {
        Ok(found) => {
            let versions = found.into_iter().filter(|(name, _)| *name != inputs.name).collect();
            Ok(Picked { versions, held: provider.held.take() })
        }
        Err(PubGrubError::NoSolution(mut tree)) => {
            tree.collapse_no_versions();
            // `<2.0.0-0` is how a range says that it leaves out 2.0.0's betas.
            let mut said = DefaultStringReporter::report(&tree).replace("-0,", ",").replace("-0 ", " ").replace("-0\n", "\n");
            if let Some(cut) = said.strip_suffix("-0") {
                said = cut.to_string();
            }
            let mut unknown = String::new();
            for name in provider.indexes.borrow().iter().filter(|(_, i)| i.is_none()).map(|(n, _)| n) {
                unknown += &match name.strip_prefix(ROX) {
                    Some(copy) => format!(
                        "\nThe den has no roxified copy of `{copy}`. `rox roxify {copy}` can make one, or `rox check` can show that it needs none."
                    ),
                    None => format!("\nThe den has no package `{name}`."),
                };
            }
            for held in provider.held.borrow().iter() {
                unknown += &format!("\n{held}. To take it now, add its name to `no-cooldown` under [policy].");
            }
            Err(NoFit(format!("no set of versions fits.\n{said}{unknown}")).into())
        }
        Err(PubGrubError::ErrorRetrievingDependencies { source, .. }) => Err(anyhow!(source.0)),
        Err(PubGrubError::ErrorChoosingVersion { source, .. }) => Err(anyhow!(source.0)),
        Err(other) => Err(anyhow!("{other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our sets have to agree with the semver crate on every finished version.
    #[test]
    fn sets_mean_what_semver_means() {
        let reqs =
            "1 1.2 1.2.3 0 0.2 0.0.3 0.2.3 ^1.2 ~1 ~1.2 ~1.2.3 =1 =1.2 =1.2.3 >1 >1.2 >1.2.3 >=1.2 <1 <1.2 <1.2.3 <=1 <=1.2 <=1.2.3 * 1.* 1.2.*";
        let mut count = 0;
        for text in reqs.split(' ').map(str::to_string).chain([">=1.1, <1.4".into(), ">0.1, <=1".into()]) {
            let req = VersionReq::parse(&text).unwrap();
            let ours = set(&req);
            for n in 0..216 {
                let version = Version::new(n / 36, n / 6 % 6, n % 6);
                assert_eq!(ours.contains(&version), req.matches(&version), "{text} {version}");
                count += 1;
            }
        }
        assert!(count > 6000);
        assert!(!set(&VersionReq::parse("^1.2").unwrap()).contains(&Version::parse("2.0.0-beta.1").unwrap()));
    }
}
