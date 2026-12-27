//! A project: its manifest, the packages that it uses, and the lock file that pins them.
use crate::den::Client;
use crate::iface;
use crate::manifest::{self, Cap, DenAt, Dep, DepTable, Manifest, Package, Policy, ROX};
use crate::pack::{self, Files};
use crate::resolve::{self, Fixed, Inputs};
use crate::said::found;
use crate::util;
use anyhow::{Context, Result, bail};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const LOCK: &str = "rat.lock";
/// How a message names what only a package's tests need. No package can have such a name.
const TESTS: &str = "'s tests";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub format: u32,
    /// The Rattle commit that this rat drives.
    pub rattle: String,
    /// A hash of every requirement that led to these versions.
    pub inputs: String,
    /// The den's list that these versions came from: the start of its key, the number and the hash. The den has to stand
    /// by it for everybody who has this file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub den: Option<String>,
    /// What rat.toml itself lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    /// What only its tests use.
    #[serde(default, rename = "dev-dependencies", skip_serializing_if = "Vec::is_empty")]
    pub dev_dependencies: Vec<String>,
    /// The packages of a workspace, which are all in the list below.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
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
    /// Each as `KEY=value`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unproved: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    /// Only a member of the workspace has these.
    #[serde(default, rename = "dev-dependencies", skip_serializing_if = "Vec::is_empty")]
    pub dev_dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub caps: BTreeSet<Cap>,
}

/// Who asks, for what, and for which versions of it.
pub type Ask = (String, String, VersionReq);

/// The version of each package.
pub type Versions = BTreeMap<String, Version>;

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
    /// What `env!` finds.
    pub environment: BTreeMap<String, String>,
    /// Whether to keep its tests, which then count as part of it.
    pub tests: bool,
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
        Ok(Unit {
            name: manifest.package.name.clone(),
            environment: manifest.package.env.clone(),
            root,
            manifest,
            files,
            uses,
            edition: None,
            features: vec![],
            tests: false,
        })
    }

    /// The crate with its tests, and with what they use.
    pub fn with_tests(mut self) -> Unit {
        self.uses.extend(keys(&self.manifest.dev_dependencies));
        self.tests = true;
        self
    }

    pub fn is_program(&self) -> bool {
        manifest::is_program(&self.root)
    }

    pub fn api(&self) -> Result<iface::Api> {
        iface::read(&self.manifest, &self.root, &self.files).with_context(|| format!("in `{}`", self.name))
    }
}

fn keys(dependencies: &BTreeMap<String, Dep>) -> Vec<String> {
    dependencies.iter().map(|(n, d)| d.key(n)).collect()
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
        env: package.env.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        unproved: package.unproved.clone(),
        dependencies: unit.uses.clone(),
        dev_dependencies: vec![],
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

/// A package that is worked on here.
pub struct Member {
    pub dir: PathBuf,
    /// The same folder as the workspace names it. Empty for a package on its own, or at the top of a workspace.
    pub inside: String,
    pub manifest: Manifest,
}

impl Member {
    pub fn name(&self) -> &str {
        &self.manifest.package.name
    }

    pub fn own(&self) -> Result<Unit> {
        Unit::new(self.manifest.clone(), pack::collect(&self.dir)?)
    }
}

/// One package, or the packages of a workspace. Either way there is one lock file, and one set of grants.
pub struct Project {
    /// Where rat.lock is, and the rat.toml with the grants.
    pub home: PathBuf,
    pub is_workspace: bool,
    pub members: Vec<Member>,
    /// Those that a command is about.
    chosen: Vec<usize>,
    /// The package at the top of a workspace, if a command runs there and names no other.
    here: Option<usize>,
    pub grants: BTreeMap<String, BTreeSet<Cap>>,
    pub policy: Policy,
    pub den: Option<DenAt>,
    pub offline: bool,
}

/// The folders that a workspace lists.
fn listed(home: &Path, shared: &manifest::Shared) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    if shared.is_package {
        found.insert(String::new());
    }
    for member in &shared.workspace.members {
        let Some(folder) = member.strip_suffix("/*") else {
            if !home.join(member).join(manifest::FILE).is_file() {
                bail!("the workspace lists {member}, which has no rat.toml");
            }
            found.insert(member.clone());
            continue;
        };
        for entry in std::fs::read_dir(home.join(folder)).with_context(|| format!("the workspace lists {member}, and there is no {folder}"))? {
            let inside = format!("{folder}/{}", entry?.file_name().to_string_lossy());
            if home.join(&inside).join(manifest::FILE).is_file() {
                if !pack::is_safe(&inside) {
                    bail!("{inside} has a character that a package's folder can't have");
                }
                found.insert(inside);
            }
        }
    }
    Ok(found)
}

/// A member's folder, for a message.
pub fn shown(inside: &str) -> &str {
    if inside.is_empty() { "the folder at the top" } else { inside }
}

/// The workspace that this folder is in, or could be in.
pub fn workspace_above(dir: &Path) -> Result<Option<(PathBuf, BTreeSet<String>, manifest::Shared)>> {
    for home in dir.ancestors().filter(|d| d.join(manifest::FILE).is_file()) {
        if let Some(shared) = manifest::load_shared(home)? {
            return Ok(Some((home.to_path_buf(), listed(home, &shared)?, shared)));
        }
    }
    Ok(None)
}

/// A folder or commit that some manifest names in place of a version.
struct Near {
    source: String,
    /// Its folder, however a manifest spells the way there.
    place: Option<PathBuf>,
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
    /// `only` names members of a workspace. With none, a command is about the package here, or about all from the top.
    pub fn open(offline: bool, only: &[String]) -> Result<Project> {
        let dir = manifest::find()?;
        let mut project = match workspace_above(&dir)? {
            Some((home, folders, shared)) if home == dir || folders.iter().any(|f| home.join(f) == dir) => {
                let mut members: Vec<Member> = vec![];
                for inside in folders {
                    let dir = if inside.is_empty() { home.clone() } else { home.join(&inside) };
                    let manifest = manifest::load(&dir)?;
                    let is_top = inside.is_empty();
                    if is_top {
                        // The same file has them for all.
                    } else if !manifest.grants.is_empty() || manifest.policy != Policy::default() || manifest.den.is_some() {
                        bail!("[grants], [policy] and [den] are for the whole workspace, so move them from {inside}/rat.toml to the one at the top");
                    }
                    if let Some(other) = members.iter().find(|m| m.name() == manifest.package.name) {
                        bail!("{} and {} both have a package called `{}`", shown(&other.inside), shown(&inside), manifest.package.name);
                    }
                    members.push(Member { dir, inside, manifest });
                }
                let chosen = (0..members.len()).filter(|&i| home == dir || members[i].dir == dir).collect();
                let here = members.iter().position(|m| m.inside.is_empty()).filter(|_| home == dir);
                Project { home, is_workspace: true, members, chosen, here, grants: shared.grants, policy: shared.policy, den: shared.den, offline }
            }
            other => {
                if let Some((home, ..)) = other {
                    eprintln!("note: the workspace in {} doesn't list this package, so it stands alone", home.display());
                }
                let manifest = manifest::load(&dir)?;
                Project {
                    home: dir.clone(),
                    is_workspace: false,
                    grants: manifest.grants.clone(),
                    policy: manifest.policy.clone(),
                    den: manifest.den.clone(),
                    members: vec![Member { dir, inside: String::new(), manifest }],
                    chosen: vec![0],
                    here: None,
                    offline,
                }
            }
        };
        if !only.is_empty() {
            project.chosen.clear();
            project.here = None;
            for name in only {
                let at = project.members.iter().position(|m| m.name() == name).with_context(|| format!("no package here is called `{name}`"))?;
                project.chosen.push(at);
            }
            project.chosen.sort();
            project.chosen.dedup();
        }
        Ok(project)
    }

    pub fn chosen(&self) -> Vec<&Member> {
        self.chosen.iter().map(|&i| &self.members[i]).collect()
    }

    /// Those that a command is about, for a command that would do nothing without any.
    pub fn some(&self) -> Result<Vec<&Member>> {
        if self.chosen.is_empty() {
            self.one()?;
        }
        Ok(self.chosen())
    }

    /// The one package that a command is about.
    pub fn one(&self) -> Result<&Member> {
        match self.chosen[..] {
            [i] => Ok(&self.members[i]),
            _ if self.here.is_some() => Ok(&self.members[self.here.unwrap_or_default()]),
            [] => bail!("this workspace has no packages. `rat new NAME` makes one here."),
            _ => bail!("which package? Say `-p NAME`, with one of {}", self.members.iter().map(Member::name).collect::<Vec<_>>().join(", ")),
        }
    }

    pub fn client(&self) -> Result<Client> {
        let mut client = self.client_alone()?;
        if let Some(seen) = self.lock()?.and_then(|l| l.den) {
            client.hold_to(seen.parse().context("in rat.lock")?);
        }
        Ok(client)
    }

    /// A client that doesn't look at rat.lock.
    pub fn client_alone(&self) -> Result<Client> {
        let mut client = Client::new(self.den.as_ref(), self.offline)?;
        client.taste.seconds = self.policy.cooldown_hours * 3600;
        client.taste.at_once = self.policy.no_cooldown.clone();
        Ok(client)
    }

    pub fn lock(&self) -> Result<Option<Lock>> {
        let path = self.home.join(LOCK);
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
        let mut open: Vec<(PathBuf, String, BTreeMap<String, Dep>)> = vec![];
        for member in &self.members {
            let mut all = member.manifest.dependencies.clone();
            all.extend(member.manifest.dev_dependencies.clone());
            open.push((member.dir.clone(), member.inside.clone(), all));
            if self.is_workspace {
                let (source, place) = (format!("path:{}", member.inside), member.dir.canonicalize().ok());
                let near = Near { source, place, sha256: String::new(), unit: member.own()? };
                found.insert(member.name().to_string(), near);
            }
        }
        while let Some((dir, inside, dependencies)) = open.pop() {
            for (name, dep) in dependencies {
                let Dep::Table(DepTable { version, path, git, rev, .. }) = &dep else { continue };
                let (files, source, place, inner) = match (path, git, rev) {
                    (Some(path), _, _) => {
                        if dir.as_os_str().is_empty() {
                            bail!("`{name}` is a path in a package that isn't on this machine");
                        }
                        let place = dir.join(path);
                        let whole = inside.is_empty() || Path::new(path).is_absolute();
                        let inner = if whole { path.clone() } else { format!("{inside}/{path}") };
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
                let at = place.canonicalize().ok().filter(|_| !place.as_os_str().is_empty());
                if let Some(known) = found.get(&name) {
                    let same = known.source == source || (at.is_some() && known.place == at) || known.sha256 == pack::digest(&files);
                    if !same {
                        bail!("`{name}` comes from both {} and {source}, and a build can hold only one", known.source);
                    }
                    continue;
                }
                open.push((place, inner, theirs.dependencies.clone()));
                let sha256 = if source.starts_with("git:") { pack::digest(&files) } else { String::new() };
                found.insert(name, Near { source, place: at, sha256, unit: Unit::new(theirs, files)? });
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
        let mut said = String::new();
        for m in self.members.iter().filter(|_| !self.is_workspace) {
            said += &format!("{:?}\n", m.manifest.dependencies);
        }
        said += &format!("{:?}\n", self.policy);
        // A lock file from before there were tests or workspaces still fits.
        for m in self.members.iter().filter(|m| self.is_workspace || !m.manifest.dev_dependencies.is_empty()) {
            said += &format!("{} {:?}\n", m.name(), m.manifest.dev_dependencies);
        }
        for (name, n) in near {
            said += &format!("{name} {} {} {} {:?}\n", n.source, n.sha256, n.unit.manifest.package.version, n.unit.manifest.dependencies);
        }
        util::sha256(said.as_bytes())[..32].to_string()
    }

    /// What the manifests here ask for, tests included.
    fn direct(&self) -> impl Iterator<Item = (&String, &Dep)> {
        self.members.iter().flat_map(|m| m.manifest.dependencies.iter().chain(&m.manifest.dev_dependencies))
    }

    /// Choose a version of everything. `locked` ones stay if they fit.
    fn pick(&self, near: &BTreeMap<String, Near>, locked: BTreeMap<String, Version>, client: &mut Client) -> Result<resolve::Picked> {
        let mut fixed: BTreeMap<String, Fixed> = near
            .iter()
            .map(|(name, n)| {
                let dependencies = n.unit.manifest.dependencies.iter().map(|(k, d)| (d.key(k), d.req())).collect();
                (name.clone(), Fixed { version: n.unit.manifest.package.version.clone(), dependencies })
            })
            .collect();
        let (mut asked, mut root) =
            (BTreeMap::<String, Vec<VersionReq>>::new(), Fixed { version: Version::new(0, 0, 0), dependencies: BTreeMap::new() });
        for (name, dep) in self.direct() {
            asked.entry(dep.key(name)).or_default().push(dep.req());
        }
        let mut name = "this workspace".to_string();
        for member in &self.members {
            if self.is_workspace {
                root.dependencies.insert(member.name().to_string(), VersionReq::STAR);
            } else {
                name = member.name().to_string();
                root.version = member.manifest.package.version.clone();
                root.dependencies.extend(member.manifest.dependencies.iter().map(|(n, d)| (d.key(n), d.req())));
            }
            // The tests stand as a package of their own, so a message can say who needs what.
            if !member.manifest.dev_dependencies.is_empty() {
                let (tests, theirs) = (format!("{}{TESTS}", member.name()), member.manifest.dev_dependencies.iter());
                root.dependencies.insert(tests.clone(), VersionReq::STAR);
                fixed.insert(tests, Fixed { version: Version::new(0, 0, 0), dependencies: theirs.map(|(n, d)| (d.key(n), d.req())).collect() });
            }
        }
        resolve::resolve(&Inputs { name, root, fixed, locked, asked, policy: &self.policy }, client)
    }

    /// What `rat update` would choose now, or why nothing fits, and who asks for what. It writes nothing.
    pub fn newest(&self, client: &mut Client) -> Result<(Result<Versions, resolve::NoFit>, Vec<Ask>)> {
        let near = self.near()?;
        let mut asks = vec![];
        for member in &self.members {
            let all = member.manifest.dependencies.iter().chain(&member.manifest.dev_dependencies);
            asks.extend(all.map(|(name, dep)| (member.name().to_string(), dep.key(name), dep.req())));
        }
        for (who, n) in near.iter().filter(|(who, _)| !self.members.iter().any(|m| m.name() == *who)) {
            asks.extend(n.unit.manifest.dependencies.iter().map(|(name, dep)| (who.clone(), dep.key(name), dep.req())));
        }
        let picked = match self.pick(&near, BTreeMap::new(), client) {
            Ok(picked) => Ok(picked.versions),
            Err(error) => Err(error.downcast::<resolve::NoFit>()?),
        };
        Ok((picked, asks))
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
            found!("rat.lock doesn't fit rat.toml. Run `rat lock`, and commit what it writes.");
        }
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
        let closed =
            self.direct().all(|(n, d)| near.contains_key(&d.key(n))) && near.values().all(|n| n.unit.uses.iter().all(|k| near.contains_key(k)));
        let mut versions: BTreeMap<String, Version> = near.iter().map(|(n, x)| (n.clone(), x.unit.manifest.package.version.clone())).collect();
        let mut client = if closed { None } else { Some(self.client()?) };
        if let Some(client) = &mut client {
            let kept = old.iter().flat_map(|l| &l.packages).filter(|p| locked.contains_key(&p.name) && p.name.starts_with(ROX));
            client.taste.keep = kept.map(|p| p.sha256.clone()).collect();
            client.taste.had = old.iter().flat_map(|l| &l.packages).map(|p| p.sha256.clone()).collect();
            let picked = self.pick(&near, locked, client)?;
            for held in &picked.held {
                eprintln!("note: {held}, so rat took an older release");
            }
            versions = picked.versions;
            versions.retain(|name, _| !name.ends_with(TESTS));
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
                let mut locked = lock_unit(&n.unit, n.source.clone(), n.sha256.clone(), caps);
                if self.is_workspace && self.members.iter().any(|m| m.name() == name) {
                    locked.dev_dependencies = keys(&n.unit.manifest.dev_dependencies);
                }
                locked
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
        let mut lock = Lock { format: 1, rattle: crate::prover::rattle().to_string(), inputs, packages, ..Lock::default() };
        for member in &self.members {
            if self.is_workspace {
                lock.members.push(member.name().to_string());
            } else {
                lock.dependencies = keys(&member.manifest.dependencies);
                lock.dev_dependencies = keys(&member.manifest.dev_dependencies);
            }
        }
        self.check_circles(&lock)?;
        self.check_grants(&lock)?;
        if lock.packages.iter().any(|p| ["den", "rox"].contains(&p.source.as_str())) {
            lock.den = old.as_ref().and_then(|l| l.den.clone());
            // A newer list alone is no reason to change the file.
            if (lock.den.is_none() || old.as_ref() != Some(&lock))
                && let Some(client) = &mut client
            {
                let now = client.seen()?;
                // Offline, rat only has the list that this machine saw last. It can be older, or not follow this one at all,
                // and then the lock file is what shows that.
                let then: Option<crate::den::Seen> = lock.den.as_deref().map(str::parse).transpose()?;
                let same_den = then.is_some_and(|t| t.key == now.key);
                if !(self.offline && same_den && !client.follows_lock()) {
                    lock.den = Some(now.to_string());
                }
            }
        }
        if old.as_ref() != Some(&lock) {
            let text = format!("# rat writes this file. Commit it, and don't edit it.\n{}", toml::to_string(&lock)?);
            util::write(&self.home.join(LOCK), text.as_bytes())?;
        }
        Ok(lock)
    }

    /// Nothing that a member or its tests use may use that member.
    fn check_circles(&self, lock: &Lock) -> Result<()> {
        for member in &self.members {
            let name = member.name().to_string();
            for (tests, first) in [(false, keys(&member.manifest.dependencies)), (true, keys(&member.manifest.dev_dependencies))] {
                // Each package that is reached, with the way to it.
                let mut ways: Vec<Vec<String>> = first.into_iter().map(|n| vec![n]).collect();
                let mut next = 0;
                while let Some(way) = ways.get(next).cloned() {
                    next += 1;
                    let at = &way[way.len() - 1];
                    if *at == name {
                        let whose = if tests { format!("{name}{TESTS}") } else { name };
                        let more = if tests { " Move those tests into a package of their own." } else { "" };
                        bail!("these packages depend on each other: {whose} → {}.{more}", way.join(" → "));
                    }
                    for used in lock.packages.iter().filter(|p| p.name == *at).flat_map(|p| &p.dependencies) {
                        if !ways.iter().any(|w| w.last() == Some(used)) {
                            ways.push([&way[..], std::slice::from_ref(used)].concat());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// A package from elsewhere does only what this project lets it.
    fn check_grants(&self, lock: &Lock) -> Result<()> {
        let mut missing = String::new();
        for package in lock.packages.iter().filter(|p| !p.source.starts_with("path:")) {
            let granted = self.grants.get(&package.name).cloned().unwrap_or_default();
            let wants: Vec<String> = package.caps.difference(&granted).map(|c| c.to_string()).collect();
            if !wants.is_empty() {
                let uses = |p: &&Locked| p.dependencies.contains(&package.name) || p.dev_dependencies.contains(&package.name);
                let users: Vec<&str> = lock.packages.iter().filter(uses).map(|p| p.name.as_str()).collect();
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

    /// These members and all that they use, dependencies first. The last one is a member that no other of them uses.
    /// `tests` is for a single member: it comes with its tests, and with what they use.
    pub fn units(&self, lock: &Lock, wanted: &[&Member], tests: bool) -> Result<Vec<Unit>> {
        let near = self.near()?;
        let mut client = None;
        let mut units: BTreeMap<String, Unit> = BTreeMap::new();
        let mut reached = BTreeSet::new();
        for member in wanted {
            let own = member.own()?;
            let own = if tests { own.with_tests() } else { own };
            reached.extend(own.uses.iter().cloned());
            units.insert(own.name.clone(), own);
        }
        loop {
            let more: Vec<String> = lock
                .packages
                .iter()
                .filter(|p| reached.contains(&p.name))
                .flat_map(|p| &p.dependencies)
                .filter(|n| !reached.contains(*n))
                .cloned()
                .collect();
            if more.is_empty() {
                break;
            }
            reached.extend(more);
        }
        for package in lock.packages.iter().filter(|p| reached.contains(&p.name)) {
            if units.contains_key(&package.name) {
                continue;
            }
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
                    let copy = client.locked_copy(name, &package.version, &package.sha256)?;
                    rox_unit(&copy, client.copy_files(&copy)?)
                } else {
                    let files = client.files(&package.name, &package.version, &package.sha256)?;
                    Unit::new(manifest::parse(std::str::from_utf8(&files[manifest::FILE])?)?, files)?
                }
            };
            units.insert(package.name.clone(), unit);
        }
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
        for member in wanted {
            visit(member.name(), &units, &mut order, &mut vec![])?;
        }
        Ok(order.iter().filter_map(|n| units.remove(n)).collect())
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
        env: BTreeMap::new(),
        unproved: vec![],
        profile: None,
    };
    // Cargo sets these for rustc. Few crates read them, and the others keep the proofs that they have.
    let asks = files.iter().any(|(p, b)| p.ends_with(".rs") && b.windows(6).any(|w| w == b"CARGO_"));
    let v = &copy.version;
    let environment = [
        ("CARGO_CRATE_NAME", krate(&copy.name)),
        ("CARGO_PKG_NAME", copy.name.clone()),
        ("CARGO_PKG_VERSION", v.to_string()),
        ("CARGO_PKG_VERSION_MAJOR", v.major.to_string()),
        ("CARGO_PKG_VERSION_MINOR", v.minor.to_string()),
        ("CARGO_PKG_VERSION_PATCH", v.patch.to_string()),
        ("CARGO_PKG_VERSION_PRE", v.pre.to_string()),
    ];
    Unit {
        environment: environment.into_iter().filter(|_| asks).map(|(k, v)| (k.to_string(), v)).collect(),
        name: format!("{ROX}{}", copy.name),
        manifest: Manifest {
            package,
            dependencies: BTreeMap::new(),
            dev_dependencies: BTreeMap::new(),
            grants: BTreeMap::new(),
            policy: Default::default(),
            den: None,
            workspace: None,
        },
        files,
        root: copy.root.clone(),
        uses: copy.dependencies.keys().map(|n| format!("{ROX}{n}")).collect(),
        edition: Some(copy.edition.clone()),
        features: copy.origin.features.clone(),
        tests: false,
    }
}

pub const TACTIC: &str = "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n";

/// `a/../b` is `b`.
pub fn tidy(path: &str) -> String {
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
