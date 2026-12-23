//! A den: static files that a signature covers. Any web server or folder can hold one.
//!
//! den.signed is a signature, a line end, and the bytes of den.json, which lists every index by its hash. An index lists
//! every archive by its hash. So one signature covers it all, and a mirror can withhold news but can't change anything.
//!
//! What rat reads after den.signed is under by-hash/ or never changes. So a cache that holds files of different ages
//! can only make a den look older, and never broken. index/ and den.json have the same content for people and tools.
use crate::manifest::{Cap, DenAt, ROX};
use crate::pack::{self, Files};
use crate::rox::{self, Copy};
use crate::util;
use anyhow::{Context, Result, bail};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const HOME: &str = "https://den.rattle.fast";
/// The key of the den at HOME. It is empty until that den opens.
const HOME_KEY: &str = include_str!("../assets/den.pub");
const FORMAT: u32 = 1;
const MOST_BYTES: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Root {
    pub format: u32,
    /// It only grows, so an old copy can't pass for a new one.
    pub serial: u64,
    pub time: u64,
    pub packages: BTreeMap<String, Summary>,
    /// Roxified crates: each file of the /rox shelf that isn't an archive, by its hash.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rox: BTreeMap<String, String>,
}

impl Root {
    /// The files that can change, and that rat reads, each with its hash.
    pub fn files(&self) -> Vec<(String, &str)> {
        let indexes = self.packages.iter().map(|(name, p)| (format!("index/{name}.json"), p.index.as_str()));
        let copies = self.rox.iter().filter(|(p, _)| rox::record_path(p).is_some()).map(|(p, h)| (format!("rox/{p}"), h.as_str()));
        indexes.chain(copies).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub index: String,
    pub latest: Option<Version>,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub versions: Vec<Release>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    pub sha256: String,
    pub published: u64,
    pub description: String,
    pub license: String,
    #[serde(default)]
    pub repository: String,
    pub dependencies: BTreeMap<String, VersionReq>,
    pub caps: BTreeSet<Cap>,
    pub proof: Option<Proof>,
    /// Why not to pick it.
    pub yanked: Option<String>,
}

/// Who says that its proofs check, with what, and against which versions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub by: Prover,
    pub rattle: String,
    pub with: BTreeMap<String, Version>,
    /// Which copies of the roxified ones, where that isn't the first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revisions: BTreeMap<String, u32>,
    /// Other sets of features that a crate was proved with too. A proof covers its own set and no other: code can be
    /// there because a feature is off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Prover {
    Publisher,
    Den,
}

pub fn archive_path(name: &str, version: &Version) -> String {
    format!("pkg/{name}/{version}.tar.gz")
}

pub const SIGNED: &str = "den.signed";

pub fn by_hash(sha256: &str) -> String {
    format!("by-hash/{sha256}")
}

/// The signature, and what it signs.
pub fn halves(signed: &[u8]) -> Result<(Signature, &[u8])> {
    let end = signed.iter().position(|b| *b == b'\n').with_context(|| format!("{SIGNED} is broken"))?;
    Ok((Signature::from_slice(&util::unhex(std::str::from_utf8(&signed[..end])?)?)?, &signed[end + 1..]))
}

fn parse_key(text: &str) -> Result<VerifyingKey> {
    let bytes: [u8; 32] = util::unhex(text)?.try_into().ok().context("a den's key has 64 hexadecimal digits")?;
    Ok(VerifyingKey::from_bytes(&bytes)?)
}

pub struct Client {
    url: String,
    key: VerifyingKey,
    state: PathBuf,
    offline: bool,
    root: Option<Root>,
    pub taste: Taste,
}

/// Which copy to take if the den has more than one of the same version.
#[derive(Default)]
pub struct Taste {
    /// The hashes of those that a project has already.
    pub keep: BTreeSet<String>,
    /// How old one has to be, unless there is nothing older, and the crates for which that doesn't count.
    pub seconds: u64,
    pub at_once: BTreeSet<String>,
}

impl Taste {
    /// `copies` are of one version. A yanked one, or one that Rattle can't compile, is only taken if there is no other.
    fn pick<'a>(&self, copies: &'a [Copy]) -> Option<&'a Copy> {
        let good: Vec<&Copy> = copies.iter().filter(|c| c.yanked.is_none() && c.unfit.is_none()).collect();
        let good = if good.is_empty() { copies.iter().filter(|c| c.yanked.is_none()).collect() } else { good };
        let good = if good.is_empty() { copies.iter().collect() } else { good };
        let waits = |c: &Copy| !self.at_once.contains(&format!("{ROX}{}", c.name));
        let old = |c: &&&Copy| !waits(c) || util::now().saturating_sub(c.published) >= self.seconds;
        let newest = || good.iter().max_by_key(|c| c.revision);
        let kept = copies.iter().find(|c| self.keep.contains(&c.sha256));
        kept.or_else(|| good.iter().filter(old).max_by_key(|c| c.revision).or_else(newest).copied())
    }
}

impl Client {
    /// RAT_DEN and RAT_DEN_KEY come first, then the project's own den, then den.rattle.fast.
    pub fn new(project: Option<&DenAt>, offline: bool) -> Result<Client> {
        let given = std::env::var("RAT_DEN").ok().filter(|v| !v.is_empty());
        let (url, key) = match (given, project) {
            (Some(url), _) => (url, std::env::var("RAT_DEN_KEY").context("RAT_DEN needs RAT_DEN_KEY, the public key of that den")?),
            (None, Some(den)) => (den.url.clone(), den.key.clone()),
            (None, None) if HOME_KEY.trim().is_empty() => {
                bail!("{HOME} isn't open yet. Set RAT_DEN and RAT_DEN_KEY, or [den] in rat.toml, to use another den.")
            }
            (None, None) => (HOME.to_string(), HOME_KEY.trim().to_string()),
        };
        let local = url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost");
        if url.starts_with("http://") && !local {
            bail!("{url} isn't https");
        }
        let key = parse_key(&key)?;
        let state = util::cache()?.join("dens").join(&util::sha256(key.as_bytes())[..16]);
        Ok(Client { url: url.trim_end_matches('/').to_string(), key, state, offline, root: None, taste: Taste::default() })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        if self.offline {
            bail!("{path} isn't in the cache, and rat is offline");
        }
        if !self.url.starts_with("http") {
            return util::read(&Path::new(self.url.trim_start_matches("file://")).join(path));
        }
        util::download(&format!("{}/{path}", self.url), MOST_BYTES)
    }

    fn known(&self) -> Option<Root> {
        serde_json::from_slice(&std::fs::read(self.state.join("den.json")).ok()?).ok()
    }

    pub fn root(&mut self) -> Result<&Root> {
        if self.root.is_none() {
            let known = self.known();
            let root = if self.offline {
                known.context("rat is offline, and has never seen this den")?
            } else {
                let signed = self.get(SIGNED)?;
                let (signature, bytes) = halves(&signed)?;
                if self.key.verify_strict(bytes, &signature).is_err() {
                    bail!("{SIGNED} isn't signed with this den's key, so rat won't use it");
                }
                let root: Root = serde_json::from_slice(bytes).with_context(|| format!("can't read {SIGNED}"))?;
                if root.format != FORMAT {
                    bail!("this den has format {}, which this rat can't read", root.format);
                }
                if let Some(known) = &known {
                    if root.serial < known.serial {
                        bail!(
                            "the den went back in time, from {} to {}: a mirror is stale, or someone is hiding a release",
                            known.serial,
                            root.serial
                        );
                    }
                    if root.serial == known.serial && root != *known {
                        bail!("the den signed two different lists as number {}", root.serial);
                    }
                    if let Some(gone) = known.packages.keys().find(|name| !root.packages.contains_key(*name)) {
                        bail!("the den no longer has `{gone}`, and a den never forgets a package");
                    }
                }
                util::write(&self.state.join("den.json"), bytes)?;
                root
            };
            self.root = Some(root);
        }
        self.root.as_ref().context("no den")
    }

    /// A package's index, or None if the den doesn't have it.
    pub fn index(&mut self, name: &str) -> Result<Option<Index>> {
        let Some(want) = self.root()?.packages.get(name).map(|p| p.index.clone()) else { return Ok(None) };
        let place = self.state.join("index").join(format!("{name}.json"));
        let kept = std::fs::read(&place).ok();
        if let Some(kept) = kept.as_ref().filter(|k| util::sha256(k) == want) {
            return Ok(Some(serde_json::from_slice(kept)?));
        }
        let bytes = self.get(&by_hash(&want))?;
        if util::sha256(&bytes) != want {
            bail!("the index of `{name}` isn't the one that the den signed");
        }
        let index: Index = serde_json::from_slice(&bytes).with_context(|| format!("can't read the index of `{name}`"))?;
        if index.name != name {
            bail!("the index of `{name}` is for `{}`", index.name);
        }
        if let Some(old) = kept.and_then(|k| serde_json::from_slice::<Index>(&k).ok()) {
            only_grew(&old, &index)?;
        }
        util::write(&place, &bytes)?;
        Ok(Some(index))
    }

    /// Get the records of many crates at once, so that asking for each is quick. One that fails here fails again, with
    /// its reason, when somebody asks for it.
    pub fn fetch(&mut self, names: &BTreeSet<&str>) -> Result<()> {
        if self.offline {
            return Ok(());
        }
        let ours = |path: &str| rox::record_path(path).is_some_and(|(_, n, _)| names.contains(n));
        let hashes: Vec<String> = self.root()?.rox.iter().filter(|(p, _)| ours(p)).map(|(_, h)| h.clone()).collect();
        let (client, next) = (&*self, std::sync::atomic::AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..hashes.len().min(8) {
                scope.spawn(|| {
                    while let Some(hash) = hashes.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        if client.blob(&by_hash(hash), hash).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Ok(())
    }

    /// Every roxified copy of a crate, by version and then by revision.
    pub fn revisions(&mut self, name: &str) -> Result<Vec<Copy>> {
        let ours = |path: &String| rox::record_path(path).is_some_and(|(_, n, _)| n == name);
        let listed: Vec<(String, String)> = self.root()?.rox.iter().filter(|(p, _)| ours(p)).map(|(p, h)| (p.clone(), h.clone())).collect();
        let mut found = vec![];
        for (path, sha256) in listed {
            found.push(self.copy_at(&path, &sha256)?);
        }
        found.sort_by(|a, b| (&a.version, a.revision).cmp(&(&b.version, b.revision)));
        Ok(found)
    }

    /// The roxified copies of a crate, one for each version, as if each were a release.
    pub fn copies(&mut self, name: &str) -> Result<Option<Index>> {
        let all = self.revisions(name)?;
        let versions: Vec<Release> =
            all.chunk_by(|a, b| a.version == b.version).filter_map(|same| self.taste.pick(same)).map(Copy::release).collect();
        Ok((!versions.is_empty()).then(|| Index { name: name.to_string(), versions }))
    }

    /// The copies that Rattle can compile. Some are only good for Cargo.
    pub fn fit_copies(&mut self, name: &str) -> Result<Option<Index>> {
        let Some(mut index) = self.copies(name)? else { return Ok(None) };
        let mut why = String::new();
        let mut versions = vec![];
        for release in index.versions {
            match self.copy(name, &release.version)?.unfit {
                Some(said) => why = format!("Rattle can't compile {ROX}{name} {} yet, so it is for Cargo only: {said}", release.version),
                None => versions.push(release),
            }
        }
        if versions.is_empty() {
            bail!("{why}");
        }
        index.versions = versions;
        Ok(Some(index))
    }

    pub fn copy(&mut self, name: &str, version: &Version) -> Result<Copy> {
        let mut all = self.revisions(name)?;
        all.retain(|c| c.version == *version);
        self.taste.pick(&all).cloned().with_context(|| format!("the den has no roxified {name} {version}"))
    }

    /// The very copy that a lock file has.
    pub fn locked_copy(&mut self, name: &str, version: &Version, sha256: &str) -> Result<Copy> {
        let found = self.revisions(name)?.into_iter().find(|c| c.version == *version && c.sha256 == sha256);
        found.with_context(|| format!("roxified {name} {version} isn't what was locked"))
    }

    fn copy_at(&self, path: &str, sha256: &str) -> Result<Copy> {
        let copy: Copy = serde_json::from_slice(&self.blob(&by_hash(sha256), sha256).with_context(|| format!("can't get rox/{path}"))?)?;
        if copy.path() != path {
            bail!("rox/{path} is about {} {}", copy.name, copy.shown());
        }
        Ok(copy)
    }

    /// The files of a roxified copy, without the folder that Cargo puts them in.
    pub fn copy_files(&self, copy: &Copy) -> Result<Files> {
        rox::unpack(
            &self.blob(&format!("rox/{}", rox::archive_path(&copy.name, &copy.version, &copy.sha256)), &copy.sha256)?,
            &copy.name,
            &copy.version,
        )
    }

    /// The files of a release, checked against the hash that the caller already trusts.
    pub fn files(&self, name: &str, version: &Version, sha256: &str) -> Result<Files> {
        let bytes = self.blob(&archive_path(name, version), sha256)?;
        pack::unpack(&bytes).with_context(|| format!("in {name} {version}"))
    }

    /// A file that the caller already knows the hash of.
    fn blob(&self, path: &str, sha256: &str) -> Result<Vec<u8>> {
        if !util::is_sha256(sha256) {
            bail!("{path} has no proper hash");
        }
        let place = util::cache()?.join("blobs").join(sha256);
        if let Some(bytes) = std::fs::read(&place).ok().filter(|b| util::sha256(b) == sha256) {
            return Ok(bytes);
        }
        let bytes = self.get(path)?;
        let is = util::sha256(&bytes);
        if is != sha256 {
            bail!("{path} isn't what was signed or locked: its hash is {is}, not {sha256}");
        }
        util::write(&place, &bytes)?;
        Ok(bytes)
    }
}

/// A release can be yanked or proved again, and nothing else about it can change.
pub fn only_grew(old: &Index, new: &Index) -> Result<()> {
    for was in &old.versions {
        let Some(is) = new.versions.iter().find(|r| r.version == was.version) else {
            bail!("{} {} is gone from the den, and a den never forgets a release", old.name, was.version);
        };
        let same = Release { yanked: was.yanked.clone(), proof: was.proof.clone(), ..is.clone() };
        if same != *was {
            bail!("{} {} changed after it was published", old.name, was.version);
        }
    }
    Ok(())
}

/// The folder that a den is served from.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn index(&self, name: &str) -> Result<Option<Index>> {
        let path = self.0.join("index").join(format!("{name}.json"));
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&util::read(&path)?).with_context(|| format!("can't read {}", path.display()))?))
    }

    pub fn names(&self) -> Result<Vec<String>> {
        let dir = self.0.join("index");
        if !dir.exists() {
            return Ok(vec![]);
        }
        let mut names = vec![];
        for entry in std::fs::read_dir(dir)? {
            if let Some(name) = entry?.file_name().to_str().and_then(|n| n.strip_suffix(".json")) {
                names.push(name.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn save(&self, index: &Index) -> Result<()> {
        util::write(&self.0.join("index").join(format!("{}.json", index.name)), &pretty(index)?)
    }

    pub fn archive(&self, name: &str, release: &Release) -> Result<Vec<u8>> {
        util::read(&self.0.join(archive_path(name, &release.version)))
    }

    pub fn root(&self) -> Result<Option<Root>> {
        let path = self.0.join("den.json");
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&util::read(&path)?)?))
    }

    /// What den.json has to say now, at this serial.
    pub fn summary(&self, serial: u64, time: u64) -> Result<Root> {
        let mut packages = BTreeMap::new();
        for name in self.names()? {
            let index = self.index(&name)?.context("no index")?;
            let best = best(&index);
            let bytes = util::read(&self.0.join("index").join(format!("{name}.json")))?;
            packages.insert(
                name,
                Summary {
                    index: util::sha256(&bytes),
                    latest: best.map(|r| r.version.clone()),
                    description: best.or(index.versions.last()).map_or(String::new(), |r| r.description.clone()),
                },
            );
        }
        Ok(Root { format: FORMAT, serial, time, packages, rox: crate::rox::shelf(&self.0)? })
    }

    pub fn sign(&self, key: &SigningKey) -> Result<Option<Root>> {
        let old = self.root()?;
        let (serial, time) = old.as_ref().map_or((0, 0), |r| (r.serial, r.time));
        let mut root = self.summary(serial, time)?;
        if old.as_ref() == Some(&root) {
            return Ok(None);
        }
        root.serial = serial + 1;
        root.time = util::now();
        for (path, sha256) in root.files() {
            let place = self.0.join(by_hash(sha256));
            if !place.exists() {
                util::write(&place, &util::read(&self.0.join(path))?)?;
            }
        }
        let bytes = pretty(&root)?;
        let signed = [format!("{}\n", util::hex(&key.sign(&bytes).to_bytes())).as_bytes(), &bytes].concat();
        util::write(&self.0.join(SIGNED), &signed)?;
        util::write(&self.0.join("den.json"), &bytes)?;
        Ok(Some(root))
    }
}

/// The newest release to show: a finished one if there is any.
pub fn best(index: &Index) -> Option<&Release> {
    let live = || index.versions.iter().filter(|r| r.yanked.is_none());
    live().filter(|r| r.version.pre.is_empty()).max_by_key(|r| &r.version).or_else(|| live().max_by_key(|r| &r.version))
}

pub fn pretty<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub fn new_key(path: &Path) -> Result<String> {
    if path.exists() {
        bail!("{} exists, and rat won't replace a key", path.display());
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, format!("{}\n", util::hex(&seed)).as_bytes())?;
    Ok(util::hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()))
}

pub fn read_key(path: &Path) -> Result<SigningKey> {
    let text = String::from_utf8(util::read(path)?)?;
    let seed: [u8; 32] = util::unhex(&text)?.try_into().ok().context("that isn't a den's key")?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn public(key: &SigningKey) -> String {
    util::hex(key.verifying_key().as_bytes())
}
