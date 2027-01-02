//! A den: static files that a signature covers. Any web server or folder can hold one.
//!
//! den.signed is a signature, a line end, and the bytes of den.json, which lists every index by its hash. An index lists
//! every archive by its hash. So one signature covers it all, and a mirror can withhold news but can't change anything.
//!
//! What rat reads after den.signed is under by-hash/ or never changes. So a cache that holds files of different ages
//! can only make a den look older, and never broken. index/ and den.json have the same content for people and tools.
use crate::manifest::{Cap, DenAt, ROX};
use crate::pack::{self, Files};
use crate::proofs::{self, Proofs};
use crate::rox::{self, Copy};
use crate::script;
use crate::shelf::{self, Listed};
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
    /// The hash of the record of what was proved again since it was published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proofs: Option<String>,
    /// Digest of the complete unit catalog for this list, when pages are built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    /// The packages for Blood, which have their own names. A den without any looks as it did before there were two languages.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blood: Listed,
    /// The packages for OCaml, on the same terms.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vox: Listed,
    /// Soundness library modules, with evidence for each version.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub soundness: Listed,
    /// Single files of Rust source, which are neither crates nor packages.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scripts: script::Listed,
    /// The hash of the log: a line with the number and the hash of each list before this one. So one list stands for
    /// all of them, and a den that shows two histories has to keep them apart for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
}

/// The lists before one, as its log has them.
pub fn read_log(text: &[u8]) -> Result<Vec<(u64, String)>> {
    let text = std::str::from_utf8(text).context("the den's log isn't text")?;
    let mut lists: Vec<(u64, String)> = vec![];
    for line in text.lines() {
        let (serial, hash) = line.split_once(' ').filter(|(_, h)| util::is_sha256(h)).context("the den's log has a line that isn't one")?;
        let serial = serial.parse().context("the den's log has a line that isn't one")?;
        if lists.last().is_some_and(|(last, _)| *last >= serial) {
            bail!("the den's log isn't in order");
        }
        lists.push((serial, hash.to_string()));
    }
    Ok(lists)
}

/// A list that somebody saw, as rat.lock keeps it. Whoever has the lock file can hold the den to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    /// The start of the den's public key.
    pub key: String,
    pub serial: u64,
    pub sha256: String,
}

impl std::fmt::Display for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {} {}", self.key, self.serial, self.sha256)
    }
}

impl std::str::FromStr for Seen {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> Result<Seen> {
        let [key, serial, sha256] = text.split(' ').collect::<Vec<_>>()[..] else { bail!("`{text}` doesn't name a den's list") };
        if !util::is_sha256(sha256) {
            bail!("`{text}` doesn't name a den's list");
        }
        Ok(Seen { key: key.into(), serial: serial.parse()?, sha256: sha256.into() })
    }
}

impl Root {
    /// This list names the log of exactly these lists before it.
    pub fn after(&self, before: &[(u64, String)]) -> Result<()> {
        let text: String = before.iter().map(|(serial, hash)| format!("{serial} {hash}\n")).collect();
        if self.log != (!before.is_empty()).then(|| util::sha256(text.as_bytes())) {
            bail!("the den has two histories: its list {} names another log than the one that the den has now", self.serial);
        }
        Ok(())
    }

    /// Readers require release continuity. The display catalog is optional.
    pub fn kept_by(&self, later: &Root) -> Result<()> {
        if let Some(gone) = self.packages.keys().find(|name| !later.packages.contains_key(*name)) {
            bail!("the den no longer has `{gone}`, and a den never forgets a package");
        }
        if let Some(gone) = self.rox.keys().find(|path| rox::record_path(path).is_some() && !later.rox.contains_key(*path)) {
            bail!("the den no longer has rox/{gone}, and a den never forgets a crate");
        }
        for shelf in shelf::ALL {
            let later = shelf.listed(later);
            if let Some(gone) = shelf.listed(self).keys().find(|name| !later.contains_key(*name)) {
                bail!("the den no longer has the {} `{gone}`, and a den never forgets a package", shelf.kind());
            }
        }
        if let Some(gone) = self.scripts.keys().find(|name| !later.scripts.contains_key(*name)) {
            bail!("the den no longer has the script `{gone}`, and a den never forgets a script");
        }
        if self.log.is_some() && later.log.is_none() {
            bail!("the den no longer has its log");
        }
        if self.proofs.is_some() && later.proofs.is_none() {
            bail!("the den no longer has its record of proofs");
        }
        Ok(())
    }

    /// The files that can change, and that rat reads, each with its hash.
    pub fn files(&self) -> Vec<(String, &str)> {
        let indexes = self.packages.iter().map(|(name, p)| (format!("index/{name}.json"), p.index.as_str()));
        let copies = self.rox.iter().filter(|(p, _)| rox::record_path(p).is_some()).map(|(p, h)| (format!("rox/{p}"), h.as_str()));
        let proofs = self.proofs.iter().map(|h| (proofs::PLACE.to_string(), h.as_str()));
        let units = self.units.iter().map(|h| (crate::site::units::PLACE.to_string(), h.as_str()));
        let shelves = shelf::ALL
            .into_iter()
            .flat_map(|shelf| shelf.listed(self).iter().map(move |(name, p)| (format!("{}/index/{name}.json", shelf.folder()), p.index.as_str())));
        let scripts = self.scripts.iter().map(|(name, s)| (script::index_path(name), s.index.as_str()));
        indexes.chain(copies).chain(proofs).chain(units).chain(shelves).chain(scripts).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary<V = Version> {
    pub index: String,
    pub latest: Option<V>,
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
    /// Whether the crate has any code of its own there, with each of these sets. One that is only for another system, or only macros, has none, and
    /// then its proof says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers_code: Option<bool>,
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
    /// The hash of the list that `root` is.
    list: String,
    /// The list that a rat.lock has, for the den to stand by.
    witness: Option<Seen>,
    pub taste: Taste,
}

/// Which copy to take if the den has more than one of the same version.
#[derive(Default)]
pub struct Taste {
    /// The hashes of those that a project has already.
    pub keep: BTreeSet<String>,
    /// The hashes of those that a project has now, even if it may leave them. It never goes back to an older copy.
    pub had: BTreeSet<String>,
    /// How old one has to be, unless there is nothing older, and the crates for which that doesn't count.
    pub seconds: u64,
    pub at_once: BTreeSet<String>,
}

impl Taste {
    /// One copy of each version. `copies` are in order.
    fn one_each<'a>(&'a self, copies: &'a [Copy]) -> impl Iterator<Item = &'a Copy> {
        copies.chunk_by(|a, b| a.version == b.version).filter_map(|same| self.pick(same))
    }

    /// `copies` are of one version. A yanked one, or one that Rattle can't compile, is only taken if there is no other.
    fn pick<'a>(&self, copies: &'a [Copy]) -> Option<&'a Copy> {
        let good: Vec<&Copy> = copies.iter().filter(|c| c.yanked.is_none() && c.unfit.is_none()).collect();
        let good = if good.is_empty() { copies.iter().filter(|c| c.yanked.is_none()).collect() } else { good };
        let good = if good.is_empty() { copies.iter().collect() } else { good };
        let waits = |c: &Copy| !self.at_once.contains(&format!("{ROX}{}", c.name));
        let old = |c: &&&Copy| !waits(c) || util::now().saturating_sub(c.published) >= self.seconds;
        let newest = || good.iter().max_by_key(|c| c.revision);
        let kept = copies.iter().find(|c| self.keep.contains(&c.sha256));
        let had = |c: &&&Copy| self.had.contains(&c.sha256);
        kept.or_else(|| good.iter().filter(|c| old(c) || had(c)).max_by_key(|c| c.revision).or_else(newest).copied())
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
        Ok(Client {
            url: url.trim_end_matches('/').to_string(),
            key,
            state,
            offline,
            root: None,
            list: String::new(),
            witness: None,
            taste: Taste::default(),
        })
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

    fn list_at(&self, hash: &str) -> Result<Root> {
        match &self.root {
            Some(now) if self.list == hash => Ok(now.clone()),
            _ => Ok(serde_json::from_slice(&self.blob(&by_hash(hash), hash)?)?),
        }
    }

    /// No release that the older list has went or changed. Only files with another hash have to be read.
    fn grew(&self, old: &Root, new: &Root) -> Result<()> {
        let read = |hash: &str| self.blob(&by_hash(hash), hash);
        for (name, was) in &old.packages {
            let is = &new.packages[name];
            if was.index != is.index {
                only_grew(&serde_json::from_slice(&read(&was.index)?)?, &serde_json::from_slice(&read(&is.index)?)?)?;
            }
        }
        for (path, was) in old.rox.iter().filter(|(p, _)| rox::record_path(p).is_some()) {
            let is = &new.rox[path];
            if was != is {
                serde_json::from_slice::<Copy>(&read(was)?)?.kept_by(&serde_json::from_slice(&read(is)?)?)?;
            }
        }
        if let (Some(was), Some(is)) = (&old.proofs, &new.proofs)
            && was != is
        {
            serde_json::from_slice::<Proofs>(&read(was)?)?.kept_by(&serde_json::from_slice(&read(is)?)?)?;
        }
        for shelf in shelf::ALL {
            shelf.grew(old, new, &read)?;
        }
        script::grew(old, new, &read)
    }

    /// The last list that this machine saw, and its hash.
    fn known(&self) -> Option<(Root, String)> {
        let bytes = std::fs::read(self.state.join("den.json")).ok()?;
        Some((serde_json::from_slice(&bytes).ok()?, util::sha256(&bytes)))
    }

    fn key_start(&self) -> String {
        util::hex(self.key.as_bytes())[..16].to_string()
    }

    /// The list that the den shows now.
    pub fn seen(&mut self) -> Result<Seen> {
        let serial = self.root()?.serial;
        Ok(Seen { key: self.key_start(), serial, sha256: self.list.clone() })
    }

    /// Hold the den to a list that rat.lock has. It counts from the first time that this client reads the den's list.
    pub fn hold_to(&mut self, seen: Seen) {
        if seen.key == self.key_start() {
            self.witness = Some(seen);
        }
    }

    /// Whether the list that this machine has follows the one in rat.lock, as far as it can tell. Offline nobody asked yet.
    pub fn follows_lock(&mut self) -> bool {
        let Ok(root) = self.root().cloned() else { return false };
        self.witness.as_ref().is_none_or(|seen| self.fits(&root, &self.list, seen, "rat.lock", false).is_ok())
    }

    /// Whether a list is the one that somebody saw, or comes after it. `who` saw it. Only this machine can know that the
    /// list which it saw is from before there were logs.
    fn fits(&self, root: &Root, list: &str, seen: &Seen, who: &str, before_logs: bool) -> Result<()> {
        if root.serial < seen.serial {
            bail!(
                "the den went back in time: {who} has its list {}, and it now shows {}. A mirror is stale, or someone is hiding a release.",
                seen.serial,
                root.serial
            );
        }
        if root.serial == seen.serial {
            if list != seen.sha256 {
                bail!("the den signed two different lists as number {}: {who} has another one", seen.serial);
            }
            return Ok(());
        }
        let log = match &root.log {
            Some(log) => read_log(&self.blob(&by_hash(log), log)?)?,
            None => vec![],
        };
        if log.last().is_some_and(|(last, _)| *last >= root.serial) {
            bail!("the den's log has lists that come after its newest");
        }
        let Some(at) = log.iter().position(|(serial, _)| *serial == seen.serial) else {
            if before_logs && log.first().is_none_or(|(first, _)| *first > seen.serial) {
                return Ok(());
            }
            bail!(
                "{who} has the den's list {}, and the den's log doesn't. Someone may have been shown another den, or its keeper signs with an old rat that knows no log.",
                seen.serial
            );
        };
        if log[at].1 != seen.sha256 {
            bail!(
                "the den has two histories: {who} has its list {} with the hash {}, and its log says otherwise. Someone was shown another den. Keep both, and tell people.",
                seen.serial,
                seen.sha256
            );
        }
        // That list named the log before it, so the lines from then can't have changed either.
        let then: Root =
            serde_json::from_slice(&self.blob(&by_hash(&seen.sha256), &seen.sha256).context("the den no longer has a list in its log")?)?;
        then.after(&log[..at])
    }

    /// The den's log, with the list that it shows now as the last line. Every list is read again: its hash has to be
    /// right, and nothing may ever have gone.
    pub fn history(&mut self) -> Result<Vec<(u64, String, Root)>> {
        let now = self.root()?.clone();
        let mut lists = match &now.log {
            Some(log) => read_log(&self.blob(&by_hash(log), log)?)?,
            None => vec![],
        };
        lists.push((now.serial, self.list.clone()));
        let mut all: Vec<(u64, String, Root)> = vec![];
        for (n, (serial, hash)) in lists.iter().enumerate() {
            let (serial, root) = (*serial, self.list_at(hash).with_context(|| format!("can't get list {serial}"))?);
            if root.serial != serial {
                bail!("the den's log calls a list {serial} that says it is {}", root.serial);
            }
            root.after(&lists[..n])?;
            if let Some((before, _, old)) = all.last() {
                old.kept_by(&root).and_then(|()| self.grew(old, &root)).with_context(|| format!("between the lists {before} and {serial}"))?;
            }
            all.push((serial, hash.clone(), root));
        }
        Ok(all)
    }

    pub fn root(&mut self) -> Result<&Root> {
        if self.root.is_none() {
            let known = self.known();
            let (root, list) = if self.offline {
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
                let list = util::sha256(bytes);
                if let Some((known, hash)) = known {
                    let seen = Seen { key: self.key_start(), serial: known.serial, sha256: hash };
                    self.fits(&root, &list, &seen, "this machine", known.log.is_none())?;
                    known.kept_by(&root)?;
                }
                // Before it is saved, or a false den would stand in the way of the true one.
                if let Some(seen) = &self.witness {
                    self.fits(&root, &list, seen, "rat.lock", false)?;
                }
                util::write(&self.state.join("den.json"), bytes)?;
                (root, list)
            };
            (self.root, self.list) = (Some(root), list);
        }
        self.root.as_ref().context("no den")
    }

    /// A file whose name has its hash, such as a report.
    pub fn report(&self, path: &str, sha256: &str) -> Result<Vec<u8>> {
        self.blob(path, sha256)
    }

    /// Every scute in the den.
    pub fn names(&mut self) -> Result<Vec<String>> {
        Ok(self.root()?.packages.keys().cloned().collect())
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

    /// An index on another language's shelf, as the den signed it, and the one that this machine saw last.
    pub fn index_file(&self, path: &str, sha256: &str) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        Ok((self.blob(&by_hash(sha256), sha256)?, std::fs::read(self.state.join(path)).ok()))
    }

    pub fn keep_index(&self, path: &str, bytes: &[u8]) -> Result<()> {
        util::write(&self.state.join(path), bytes)
    }

    /// What the den found when it proved its releases again. Empty if it hasn't.
    pub fn proofs(&mut self) -> Result<Proofs> {
        let Some(hash) = self.root()?.proofs.clone() else { return Ok(Proofs::default()) };
        let bytes = self.blob(&by_hash(&hash), &hash).context("can't get the den's record of proofs")?;
        serde_json::from_slice(&bytes).context("can't read the den's record of proofs, which may need a newer rat")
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
        let versions: Vec<Release> = self.taste.one_each(&all).map(Copy::release).collect();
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

    /// The archive of a release, as its author made it.
    pub fn archive(&self, name: &str, release: &Release) -> Result<Vec<u8>> {
        self.blob(&archive_path(name, &release.version), &release.sha256)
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

    /// The roxified copies of a crate, by version and then by revision.
    fn revisions(&self, name: &str) -> Result<Vec<Copy>> {
        let mut found = rox::copies(&self.0)?;
        found.retain(|c| c.name == name);
        found.sort_by(|a, b| (&a.version, a.revision).cmp(&(&b.version, b.revision)));
        Ok(found)
    }

    /// The copies that Rattle can compile, one for each version, as if each were a release.
    pub fn fit_copies(&self, name: &str) -> Result<Option<Index>> {
        let (all, taste) = (self.revisions(name)?, Taste::default());
        let versions: Vec<Release> = taste.one_each(&all).filter(|c| c.unfit.is_none()).map(Copy::release).collect();
        Ok((!versions.is_empty()).then(|| Index { name: name.to_string(), versions }))
    }

    /// The copy of this version that a new project gets.
    pub fn copy(&self, name: &str, version: &Version) -> Result<Copy> {
        let mut all = self.revisions(name)?;
        all.retain(|c| c.version == *version);
        Taste::default().pick(&all).cloned().with_context(|| format!("the den has no roxified {name} {version}"))
    }

    pub fn save(&self, index: &Index) -> Result<()> {
        util::write(&self.0.join("index").join(format!("{}.json", index.name)), &pretty(index)?)
    }

    pub fn archive(&self, name: &str, release: &Release) -> Result<Vec<u8>> {
        util::read(&self.0.join(archive_path(name, &release.version)))
    }

    /// Only the public den's front pages should load the public catalog.
    pub(crate) fn serves_home_catalog(&self) -> Result<bool> {
        let path = self.0.join(SIGNED);
        if HOME_KEY.trim().is_empty() || !path.try_exists()? || !self.root()?.is_some_and(|root| root.units.is_some()) {
            return Ok(false);
        }
        let signed = util::read(&path)?;
        let (signature, bytes) = halves(&signed)?;
        Ok(parse_key(HOME_KEY.trim())?.verify_strict(bytes, &signature).is_ok() && bytes == util::read(&self.0.join("den.json"))?)
    }

    pub fn root(&self) -> Result<Option<Root>> {
        let path = self.0.join("den.json");
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&util::read(&path)?)?))
    }

    /// The lists before this one.
    pub fn log(&self, root: &Root) -> Result<Vec<(u64, String)>> {
        let Some(hash) = &root.log else { return Ok(vec![]) };
        let bytes = util::read(&self.0.join(by_hash(hash)))?;
        if util::sha256(&bytes) != *hash {
            bail!("the den's log isn't the one that was signed");
        }
        read_log(&bytes)
    }

    /// What den.json has to say now, at this serial.
    pub fn summary(&self, serial: u64, time: u64) -> Result<Root> {
        let mut packages = BTreeMap::new();
        let proofs = self.0.join(proofs::PLACE);
        let proofs = proofs.exists().then(|| util::read(&proofs)).transpose()?.map(|bytes| util::sha256(&bytes));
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
        let rox = crate::rox::shelf(&self.0)?;
        let scripts = script::summaries(self)?;
        let mut root = Root {
            format: FORMAT,
            serial,
            time,
            packages,
            rox,
            proofs,
            units: None,
            blood: Listed::new(),
            vox: Listed::new(),
            soundness: Listed::new(),
            scripts,
            log: None,
        };
        for shelf in shelf::ALL {
            *shelf.listed_mut(&mut root) = shelf.summaries(self)?;
        }
        Ok(root)
    }

    pub fn sign(&self, key: &SigningKey) -> Result<Option<Root>> {
        let old = self.root()?;
        let (serial, time) = old.as_ref().map_or((0, 0), |r| (r.serial, r.time));
        let mut root = self.summary(serial, time)?;
        root.log = old.as_ref().and_then(|r| r.log.clone());
        // Compare at the existing serial first. Incrementing it unconditionally
        // would change the catalog digest on every otherwise empty signing run.
        let catalog = self.0.join(crate::site::units::PLACE).try_exists()? || old.as_ref().is_some_and(|r| r.units.is_some());
        let mut data = catalog.then(|| crate::site::units::Catalog::collect(self)).transpose()?;
        if let Some(data) = &mut data {
            root.units = Some(data.write(self, serial)?);
        }
        if old.as_ref() == Some(&root) {
            return Ok(None);
        }
        root.serial = serial + 1;
        if let Some(data) = &mut data {
            root.units = Some(data.write(self, root.serial)?);
        }
        root.time = util::now();
        for (path, sha256) in root.files() {
            let place = self.0.join(by_hash(sha256));
            if !place.exists() {
                util::write(&place, &util::read(&self.0.join(path))?)?;
            }
        }
        // The list before this one stays, and the log gets a line for it.
        if old.is_some() {
            let before = util::read(&self.0.join("den.json"))?;
            let mut log = root.log.as_ref().map_or(Ok(vec![]), |hash| util::read(&self.0.join(by_hash(hash))))?;
            log.extend(format!("{serial} {}\n", util::sha256(&before)).bytes());
            read_log(&log)?;
            for bytes in [&before, &log] {
                util::write(&self.0.join(by_hash(&util::sha256(bytes))), bytes)?;
            }
            root.log = Some(util::sha256(&log));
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
