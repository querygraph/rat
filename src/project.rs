//! A project: its manifest, the packages that it uses, and the lock file that pins them.
use crate::den::Client;
use crate::iface;
use crate::manifest::{self, Cap, Dep, DepTable, Manifest, Package, ROX};
use crate::pack::{self, Files};
use crate::resolve::{self, Fixed, Inputs};
use crate::util;
use anyhow::{Context, Result, bail};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const LOCK: &str = "rat.lock";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub format: u32,
    /// The Rattle commit that this rat drives.
    pub rattle: String,
    /// A hash of every requirement that led to these versions.
    pub inputs: String,
    /// What rat.toml itself lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(default, rename = "package", skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<Locked>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locked {
    pub name: String,
    pub version: Version,
    /// `den`, `rox`, `path:FOLDER` or `git:URL#COMMIT`.
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// The file that the compiler starts from. This and the lists below are for Bazel, which reads nothing but the lock.
    pub root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axioms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unproved: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub caps: BTreeSet<Cap>,
}

/// One crate, ready for the compiler.
#[derive(Clone, Debug)]
pub struct Unit {
    /// The name in the lock file, so `rox:slab` for a roxified slab.
    pub name: String,
    pub manifest: Manifest,
    pub files: Files,
    pub root: String,
    pub uses: Vec<String>,
    pub edition: Option<String>,
    pub features: Vec<String>,
}

/// What source code calls it.
pub fn krate(name: &str) -> String {
    name.strip_prefix(ROX).unwrap_or(name).replace('-', "_")
}

impl Unit {
    pub fn krate(&self) -> String {
        krate(&self.name)
    }

    pub fn new(manifest: Manifest, files: Files) -> Result<Unit> {
        let uses = manifest.dependencies.iter().map(|(n, d)| d.key(n)).collect();
        let root = manifest::root(&manifest, &files)?;
        Ok(Unit { name: manifest.package.name.clone(), root, manifest, files, uses, edition: None, features: vec![] })
    }

    pub fn is_program(&self) -> bool {
        manifest::is_program(&self.root)
    }

    pub fn api(&self) -> Result<iface::Api> {
        iface::read(&self.manifest, &self.root, &self.files).with_context(|| format!("in `{}`", self.name))
    }
}

fn lock_unit(unit: &Unit, source: String, sha256: String, caps: BTreeSet<Cap>) -> Locked {
    let package = &unit.manifest.package;
    Locked {
        name: unit.name.clone(),
        version: package.version.clone(),
        source,
        sha256,
        root: unit.root.clone(),
        edition: unit.edition.clone(),
        features: unit.features.clone(),
        axioms: package.axioms.clone(),
        unproved: package.unproved.clone(),
        dependencies: unit.uses.clone(),
        caps,
    }
}

/// All that a unit uses, itself or through others, dependencies first.
pub fn below<'a>(units: &[&'a Unit], unit: &Unit) -> Vec<&'a Unit> {
    let mut wanted: BTreeSet<&str> = unit.uses.iter().map(String::as_str).collect();
    let mut found = vec![];
    for u in units.iter().rev().filter(|u| u.name != unit.name) {
        if wanted.contains(u.name.as_str()) {
            wanted.extend(u.uses.iter().map(String::as_str));
            found.push(*u);
        }
    }
    found.reverse();
    found
}

/// Dependencies first.
pub fn sort(units: &[Unit]) -> Result<Vec<&Unit>> {
    let mut sorted: Vec<&Unit> = vec![];
    while sorted.len() < units.len() {
        let before = sorted.len();
        for u in units {
            if !sorted.iter().any(|s| s.name == u.name) && u.uses.iter().all(|n| sorted.iter().any(|s| s.name == *n)) {
                sorted.push(u);
            }
        }
        if sorted.len() == before {
            let left: Vec<&str> = units.iter().filter(|u| !sorted.iter().any(|s| s.name == u.name)).map(|u| u.name.as_str()).collect();
            bail!("these use each other, or something that isn't here: {}", left.join(", "));
        }
    }
    Ok(sorted)
}

pub struct Project {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub offline: bool,
}

/// A folder or commit that some manifest names in place of a version.
struct Near {
    source: String,
    sha256: String,
    unit: Unit,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Use the lock file if it still fits, and bring it up to date if not.
    Usual,
    /// Fail if it doesn't fit.
    Locked,
}

impl Project {
    pub fn open(offline: bool) -> Result<Project> {
        let dir = manifest::find()?;
        Ok(Project { manifest: manifest::load(&dir)?, dir, offline })
    }

    pub fn client(&self) -> Result<Client> {
        Client::new(self.manifest.den.as_ref(), self.offline)
    }

    pub fn own(&self) -> Result<Unit> {
        Unit::new(self.manifest.clone(), pack::collect(&self.dir)?)
    }

    pub fn lock(&self) -> Result<Option<Lock>> {
        let path = self.dir.join(LOCK);
        if !path.exists() {
            return Ok(None);
        }
        let lock: Lock = toml::from_str(std::str::from_utf8(&util::read(&path)?)?).context("rat.lock has a mistake")?;
        if lock.format != 1 {
            bail!("rat.lock has format {}, which this rat can't read", lock.format);
        }
        Ok(Some(lock))
    }

    /// Follow every path and commit, from this project down.
    fn near(&self) -> Result<BTreeMap<String, Near>> {
        let mut found: BTreeMap<String, Near> = BTreeMap::new();
        let mut open: Vec<(PathBuf, String, BTreeMap<String, Dep>)> = vec![(self.dir.clone(), String::new(), self.manifest.dependencies.clone())];
        while let Some((dir, inside, dependencies)) = open.pop() {
            for (name, dep) in dependencies {
                let Dep::Table(DepTable { version, path, git, rev, .. }) = &dep else { continue };
                let (files, source, place, inner) = match (path, git, rev) {
                    (Some(path), _, _) => {
                        if dir.as_os_str().is_empty() {
                            bail!("`{name}` is a path in a package that isn't on this machine");
                        }
                        let place = dir.join(path);
                        let inner = if inside.is_empty() { path.clone() } else { format!("{inside}/{path}") };
                        (pack::collect(&place)?, format!("path:{}", tidy(&inner)), place, inner)
                    }
                    (_, Some(url), Some(rev)) => (self.commit(url, rev)?, format!("git:{url}#{rev}"), PathBuf::new(), String::new()),
                    _ => continue,
                };
                let text = std::str::from_utf8(&files[manifest::FILE])?;
                let theirs = manifest::parse(text).with_context(|| format!("in `{name}`"))?;
                if theirs.package.name != name {
                    bail!("`{name}` leads to a package that is called `{}`", theirs.package.name);
                }
                if let Some(req) = version.as_ref().filter(|r| !r.matches(&theirs.package.version)) {
                    bail!("`{name}` should be {req}, but that folder or commit has {}", theirs.package.version);
                }
                if let Some(known) = found.get(&name) {
                    let same = known.source == source || known.sha256 == pack::digest(&files);
                    if !same {
                        bail!("`{name}` comes from both {} and {source}, and a build can hold only one", known.source);
                    }
                    continue;
                }
                open.push((place, inner, theirs.dependencies.clone()));
                let sha256 = if source.starts_with("git:") { pack::digest(&files) } else { String::new() };
                found.insert(name, Near { source, sha256, unit: Unit::new(theirs, files)? });
            }
        }
        Ok(found)
    }

    fn commit(&self, url: &str, rev: &str) -> Result<Files> {
        let store = util::cache()?.join("git").join(&util::sha256(url.as_bytes())[..16]);
        let git = |args: &[&str]| -> Result<bool> {
            let mut command = Command::new("git");
            command.env("GIT_ALLOW_PROTOCOL", "https:ssh:file").env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
            let done = command.arg("--git-dir").arg(&store).args(args).output().context("rat needs `git`")?;
            Ok(done.status.success())
        };
        std::fs::create_dir_all(&store)?;
        if !store.join("HEAD").exists() && !git(&["init", "--quiet", "--bare"])? {
            bail!("git can't make {}", store.display());
        }
        let has = format!("{rev}^{{commit}}");
        if !git(&["cat-file", "-e", &has])? {
            if self.offline {
                bail!("{url} at {rev} isn't in the cache, and rat is offline");
            }
            if !git(&["fetch", "--quiet", "--depth", "1", "--", url, rev])?
                && !git(&["fetch", "--quiet", "--", url, "+refs/heads/*:refs/remotes/o/*"])?
            {
                bail!("git can't get {rev} from {url}");
            }
        }
        let work = tempfile::tempdir()?;
        let tree = format!("--work-tree={}", work.path().display());
        let index = work.path().with_extension("index");
        let done = Command::new("git")
            .env("GIT_INDEX_FILE", &index)
            .arg("--git-dir")
            .arg(&store)
            .arg(&tree)
            .args(["checkout", "--quiet", "--force", rev, "--", "."])
            .output()?;
        let _ = std::fs::remove_file(&index);
        if !done.status.success() {
            bail!("{url} has no commit {rev}");
        }
        pack::collect(work.path()).with_context(|| format!("in {url} at {rev}"))
    }

    fn inputs(&self, near: &BTreeMap<String, Near>) -> String {
        let mut said = format!("{:?}\n{:?}\n", self.manifest.dependencies, self.manifest.policy);
        for (name, n) in near {
            said += &format!("{name} {} {} {} {:?}\n", n.source, n.sha256, n.unit.manifest.package.version, n.unit.manifest.dependencies);
        }
        util::sha256(said.as_bytes())[..32].to_string()
    }

    /// Settle every version, bring the lock file up to date, and check the project's grants.
    /// `update` names packages whose locked versions don't count, and an empty name means all of them.
    pub fn settle(&self, mode: Mode, update: &[String]) -> Result<Lock> {
        let near = self.near()?;
        let (old, inputs) = (self.lock()?, self.inputs(&near));
        if let Some(lock) = old.as_ref().filter(|l| l.inputs == inputs && update.is_empty()) {
            self.check_grants(lock)?;
            return Ok(lock.clone());
        }
        if mode == Mode::Locked {
            bail!("rat.lock doesn't fit rat.toml. Run `rat lock`, and commit what it writes.");
        }
        let fixed = near
            .iter()
            .map(|(name, n)| {
                let dependencies = n.unit.manifest.dependencies.iter().map(|(k, d)| (d.key(k), d.req())).collect();
                (name.clone(), Fixed { version: n.unit.manifest.package.version.clone(), dependencies })
            })
            .collect();
        let all = update.iter().any(String::is_empty);
        let locked: BTreeMap<String, Version> =
            old.iter().flat_map(|l| &l.packages).filter(|p| !all && !update.contains(&p.name)).map(|p| (p.name.clone(), p.version.clone())).collect();
        for name in update.iter().filter(|n| !n.is_empty()) {
            if !old.iter().flat_map(|l| &l.packages).any(|p| p.name == *name) {
                bail!("this project doesn't use `{name}`");
            }
        }
        let mut packages = vec![];
        // A project that needs nothing from a den never asks one.
        let closed = self.manifest.dependencies.iter().all(|(n, d)| near.contains_key(&d.key(n)))
            && near.values().all(|n| n.unit.uses.iter().all(|k| near.contains_key(k)));
        let mut versions: BTreeMap<String, Version> = near.iter().map(|(n, x)| (n.clone(), x.unit.manifest.package.version.clone())).collect();
        let mut client = if closed { None } else { Some(self.client()?) };
        if let Some(client) = &mut client {
            let picked = resolve::resolve(&Inputs { root: &self.manifest, fixed, locked, policy: &self.manifest.policy }, client)?;
            for held in &picked.held {
                eprintln!("note: {held}, so rat took an older release");
            }
            versions = picked.versions;
        }
        let mut crates: BTreeMap<String, &String> = BTreeMap::new();
        for name in versions.keys() {
            if let Some(other) = crates.insert(krate(name), name) {
                bail!("`{other}` and `{name}` are both called `{}` in source code, and a build can hold only one", krate(name));
            }
        }
        for (name, version) in &versions {
            packages.push(if let Some(n) = near.get(name) {
                let mut caps = n.unit.api()?.caps;
                if n.source.starts_with("git:") {
                    caps.insert(Cap::Unproved);
                }
                lock_unit(&n.unit, n.source.clone(), n.sha256.clone(), caps)
            } else {
                let client = client.as_mut().context("no den")?;
                let is_rox = name.starts_with(ROX);
                let index = if is_rox { client.copies(&name[ROX.len()..])? } else { client.index(name)? };
                let release = index
                    .and_then(|i| i.versions.into_iter().find(|r| r.version == *version))
                    .with_context(|| format!("the den lost {name} {version}"))?;
                if let Some(why) = &release.yanked {
                    eprintln!("warning: {name} {version} was yanked: {why}");
                }
                // The den's word on capabilities is only a hint. The files decide.
                let mut caps = release.caps.clone();
                let unit = if is_rox {
                    let copy = client.copy(&name[ROX.len()..], version)?;
                    rox_unit(&copy, client.copy_files(&copy)?)
                } else {
                    let files = client.files(name, version, &release.sha256)?;
                    let manifest = manifest::parse(std::str::from_utf8(&files[manifest::FILE])?).with_context(|| format!("in {name} {version}"))?;
                    let theirs: BTreeMap<String, VersionReq> = manifest.dependencies.iter().map(|(n, d)| (d.key(n), d.req())).collect();
                    if manifest.package.name != *name || manifest.package.version != *version || theirs != release.dependencies {
                        bail!("the den's index says other things about {name} {version} than its own rat.toml");
                    }
                    let unit = Unit::new(manifest, files)?;
                    caps.extend(unit.api()?.caps);
                    unit
                };
                if release.proof.is_none() {
                    caps.insert(Cap::Unproved);
                }
                lock_unit(&unit, if is_rox { "rox" } else { "den" }.to_string(), release.sha256, caps)
            });
        }
        let dependencies = self.manifest.dependencies.iter().map(|(n, d)| d.key(n)).collect();
        let lock = Lock { format: 1, rattle: crate::prover::rattle().to_string(), inputs, dependencies, packages };
        self.check_grants(&lock)?;
        if old.as_ref() != Some(&lock) {
            let text = format!("# rat writes this file. Commit it, and don't edit it.\n{}", toml::to_string(&lock)?);
            util::write(&self.dir.join(LOCK), text.as_bytes())?;
        }
        Ok(lock)
    }

    /// A package from elsewhere does only what this project lets it.
    fn check_grants(&self, lock: &Lock) -> Result<()> {
        let mut missing = String::new();
        for package in lock.packages.iter().filter(|p| !p.source.starts_with("path:")) {
            let granted = self.manifest.grants.get(&package.name).cloned().unwrap_or_default();
            let wants: Vec<String> = package.caps.difference(&granted).map(|c| c.to_string()).collect();
            if !wants.is_empty() {
                let users: Vec<&str> = lock.packages.iter().filter(|p| p.dependencies.contains(&package.name)).map(|p| p.name.as_str()).collect();
                let via = if users.is_empty() { String::new() } else { format!(", which {} uses,", users.join(" and ")) };
                missing += &format!(
                    "\n  {} {}{via} wants {}: rat grant {} {}",
                    package.name,
                    package.version,
                    wants.join(", "),
                    package.name,
                    wants.join(" ")
                );
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        bail!(
            "some packages want more than this project grants.{missing}\n\n  io: it may do any IO. foreign: it calls code that no proof covers. axioms: its proofs assume something.\n  unproved: nobody has shown that its proofs check."
        )
    }

    /// This project and all that it uses, dependencies first.
    pub fn units(&self, lock: &Lock) -> Result<Vec<Unit>> {
        let near = self.near()?;
        let mut client = None;
        let mut units: BTreeMap<String, Unit> = BTreeMap::new();
        for package in &lock.packages {
            let unit = if let Some(n) = near.get(&package.name) {
                if n.sha256 != package.sha256 {
                    bail!("{} isn't what was locked", package.name);
                }
                n.unit.clone()
            } else {
                if client.is_none() {
                    client = Some(self.client()?);
                }
                let client = client.as_mut().context("no den")?;
                if let Some(name) = package.name.strip_prefix(ROX) {
                    let copy = client.copy(name, &package.version)?;
                    if copy.sha256 != package.sha256 {
                        bail!("roxified {name} isn't what was locked");
                    }
                    rox_unit(&copy, client.copy_files(&copy)?)
                } else {
                    let files = client.files(&package.name, &package.version, &package.sha256)?;
                    Unit::new(manifest::parse(std::str::from_utf8(&files[manifest::FILE])?)?, files)?
                }
            };
            units.insert(package.name.clone(), unit);
        }
        let own = self.own()?;
        let mut order = vec![];
        fn visit(name: &str, units: &BTreeMap<String, Unit>, order: &mut Vec<String>, path: &mut Vec<String>) -> Result<()> {
            if order.iter().any(|n| n == name) {
                return Ok(());
            }
            if path.iter().any(|n| n == name) {
                bail!("these packages depend on each other: {} → {name}", path.join(" → "));
            }
            path.push(name.to_string());
            for used in &units.get(name).with_context(|| format!("rat.lock has no `{name}`. Run `rat lock`."))?.uses {
                visit(used, units, order, path)?;
            }
            path.pop();
            order.push(name.to_string());
            Ok(())
        }
        for used in &own.uses {
            visit(used, &units, &mut order, &mut vec![])?;
        }
        let mut sorted: Vec<Unit> = order.iter().filter_map(|n| units.remove(n)).collect();
        sorted.push(own);
        Ok(sorted)
    }
}

/// A roxified crate, as the compiler sees it.
pub fn rox_unit(copy: &crate::rox::Copy, files: Files) -> Unit {
    let mut files: Files = files.into_iter().filter(|(p, _)| p.starts_with("src/") || *p == copy.root).collect();
    // Rox proves each crate with this tactic.
    files.insert("proofs/Lib.antt".into(), TACTIC.as_bytes().to_vec());
    let package = Package {
        name: krate(&copy.name),
        version: copy.version.clone(),
        description: copy.description.clone(),
        license: copy.license.clone(),
        repository: String::new(),
        root: None,
        axioms: vec![],
        unproved: vec![],
    };
    Unit {
        name: format!("{ROX}{}", copy.name),
        manifest: Manifest { package, dependencies: BTreeMap::new(), grants: BTreeMap::new(), policy: Default::default(), den: None },
        files,
        root: copy.root.clone(),
        uses: copy.dependencies.keys().map(|n| format!("{ROX}{n}")).collect(),
        edition: Some(copy.edition.clone()),
        features: copy.origin.features.clone(),
    }
}

pub const TACTIC: &str = "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n";

/// `a/../b` is `b`.
fn tidy(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." && parts.last().is_some_and(|p| *p != "..") {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    let joined = parts.join("/");
    if Path::new(path).is_absolute() { format!("/{joined}") } else { joined }
}
