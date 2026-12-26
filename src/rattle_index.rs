//! A copy of the den for `cargo rattle`, the package command of the Rattle Foundation, in the format of its
//! rfcs/0000-package-index.md: a file of JSON lines for each package, and an archive for each release.
//!
//! It says nothing that the den doesn't: `check` makes every line and archive again from the den's own files. So the archives
//! aren't compressed, or another version of a library would make other bytes. `cargo rattle` knows nothing of a den's
//! signature or of grants, so what is here has neither.
use crate::den::{self, Folder, Index, Release};
use crate::manifest::{self, Cap, ROX};
use crate::pack::{self, Files};
use crate::release;
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const AT: &str = "rattle-index";
/// The account that adds records to the index of the den at HOME. The format wants one from GitHub, by its number.
pub const OWNER: &str = "276401898=querygraph";
/// Names that belong to Rattle.
const RESERVED: [&str; 10] = ["access", "alloc", "antt", "cargo", "core", "global", "heap", "os", "rattle", "std"];
const CONFIG: &str = "{\"schema\":1}\n";

/// One release, with its keys in the order of the format.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Listed {
    t: String,
    vers: Version,
    url: String,
    sha256: String,
    size: usize,
    crates: Vec<String>,
    requires: BTreeMap<String, Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rattle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
}

#[derive(Serialize)]
struct Yank<'a> {
    t: &'a str,
    vers: &'a Version,
    reason: &'a str,
}

/// What the file of one package says. Lines are only ever added.
struct Package {
    name: String,
    text: String,
    listed: Vec<Listed>,
    yanked: BTreeSet<Version>,
}

impl Package {
    fn parse(name: &str, text: String) -> Result<Package> {
        let mut package = Package { name: name.into(), text: String::new(), listed: vec![], yanked: BTreeSet::new() };
        for (n, line) in text.split_inclusive('\n').enumerate() {
            let value: Value = serde_json::from_str(line)?;
            match (n, value["t"].as_str()) {
                (0, Some("owners")) => {}
                (1.., Some("version")) => package.listed.push(serde_json::from_value(value)?),
                (1.., Some("yank")) => {
                    package.yanked.insert(serde_json::from_value(value["vers"].clone())?);
                }
                _ => bail!("line {} is none that rat writes", n + 1),
            }
        }
        package.text = text;
        Ok(package)
    }

    fn get(&self, version: &Version) -> Option<&Listed> {
        self.listed.iter().find(|l| l.vers == *version)
    }

    fn live(&self) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(|l| !self.yanked.contains(&l.vers))
    }

    fn save(&self, folder: &Folder) -> Result<()> {
        util::write(&folder.0.join(place(&self.name)), self.text.as_bytes())
    }
}

fn line(record: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(record)? + "\n")
}

fn place(name: &str) -> String {
    format!("{AT}/packages/{}/{name}.json", name.get(..2).unwrap_or(name))
}

fn archive(name: &str, version: &Version) -> String {
    format!("archives/{name}/{name}-{version}.zip")
}

fn read(folder: &Folder) -> Result<BTreeMap<String, Package>> {
    let mut all = BTreeMap::new();
    for name in folder.names()? {
        let path = folder.0.join(place(&name));
        if path.exists() {
            let text = String::from_utf8(util::read(&path)?)?;
            all.insert(name.clone(), Package::parse(&name, text).with_context(|| format!("in {}", place(&name)))?);
        }
    }
    Ok(all)
}

/// How to get a package with `cargo rattle`, and which version that is, if the index has it. `add` leaves out what the
/// package needs, and `update` adds that.
pub fn serves(folder: &Folder, name: &str) -> Result<Option<(String, Version)>> {
    let path = folder.0.join(place(name));
    if !path.exists() {
        return Ok(None);
    }
    let package = Package::parse(name, String::from_utf8(util::read(&path)?)?)?;
    let top = package.live().max_by_key(|l| &l.vers);
    Ok(top.and_then(|l| {
        let at = l.url.split_once("archives/")?.0;
        let more = if l.requires.is_empty() { String::new() } else { format!("\ncargo rattle update --index {at}") };
        Some((format!("cargo rattle add {name} --index {at}{more}"), l.vers.clone()))
    }))
}

/// Characters that hide in a line or change how it reads, which the format refuses.
fn hides(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c as u32,
            0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f
            | 0x2800 | 0x3164 | 0xe000..=0xf8ff | 0xfdd0..=0xfdef | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff9..=0xfffb | 0xe0000..)
        || c as u32 & 0xfffe == 0xfffe
}

/// Text as the format takes it: one line of at most 280 characters.
fn plain(text: &str) -> Option<String> {
    let text: String = text.chars().map(|c| if hides(c) { ' ' } else { c }).collect();
    let text = text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let short: String = text.chars().take(280).collect();
    Some(short.trim_end().to_string()).filter(|t| !t.is_empty())
}

/// An address as the format takes it. Another is left out, since nobody needs it to use the package.
fn plain_url(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").map(|rest| rest.split_once('/').unwrap_or((rest, ""))) else { return false };
    let label = |l: &str| {
        !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let parts: Vec<&str> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
    let good = |p: &&str| !["", ".", ".."].contains(p) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b));
    url.len() <= 1024
        && host.contains('.')
        && host.split('.').all(label)
        && host.rsplit('.').next().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        && (path.is_empty() || parts.iter().all(good))
}

/// A zip with these files as they are, in this order.
fn zip(files: &[(String, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (vec![], vec![]);
    for (path, bytes) in files {
        let mut crc = flate2::Crc::new();
        crc.update(bytes);
        let at = out.len() as u32;
        // Version 1.0, no flags, not compressed, at midnight on 1 January 1980.
        let mut both = vec![];
        for half in [10u16, 0, 0, 0, 0x21] {
            both.extend(half.to_le_bytes());
        }
        for word in [crc.sum(), bytes.len() as u32, bytes.len() as u32] {
            both.extend(word.to_le_bytes());
        }
        both.extend((path.len() as u16).to_le_bytes());
        both.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&both);
        out.extend(path.as_bytes());
        out.extend(*bytes);
        // Made on Unix. Then no comment, disk 0, nothing about its kind, and a plain file that all may read.
        list.extend(b"PK\x01\x02\x14\x03");
        list.extend(&both);
        list.extend([0; 6]);
        list.extend((0o100644u32 << 16).to_le_bytes());
        list.extend(at.to_le_bytes());
        list.extend(path.as_bytes());
    }
    let at = out.len() as u32;
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0; 2]);
    out
}

/// Why the format can't have a file of this name.
fn odd_name(path: &str) -> Option<&'static str> {
    let parts: Vec<&str> = path.split('/').collect();
    let bazel = |p: &str| {
        ["build", "build.bazel", "module.bazel", "module.bazel.lock", "repo.bazel", "workspace", "workspace.bazel"].contains(&p)
            || p.ends_with(".bzl")
    };
    let device = |p: &str| {
        let stem = p.split('.').next().unwrap_or(p);
        let numbered = |of: &str| stem.strip_prefix(of).is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()));
        ["con", "prn", "aux", "nul"].contains(&stem) || numbered("com") || numbered("lpt")
    };
    if path.len() > 104 || parts.len() > 16 || parts.iter().any(|p| p.len() > 64) {
        Some("it is too long")
    } else if parts.iter().any(|p| bazel(&p.to_lowercase())) {
        Some("Bazel would read it")
    } else if parts.iter().any(|p| device(&p.to_lowercase()) || p.ends_with('.')) {
        Some("Windows can't have it")
    } else {
        None
    }
}

/// A release in the index's words, and its archive.
fn listing(name: &str, release: &Release, files: Files, requires: BTreeMap<String, Version>, url: &str) -> Result<(Listed, Vec<u8>)> {
    let unit = release::unit(files)?;
    let (package, version) = (&unit.manifest.package, &release.version);
    if !version.pre.is_empty() || !version.build.is_empty() {
        bail!("`cargo rattle` only takes versions of three numbers");
    }
    if !(3..=64).contains(&name.len()) || RESERVED.contains(&name) {
        bail!("`cargo rattle` takes names of 3 to 64 characters that aren't Rattle's own");
    }
    if let Some(cap) = release.caps.iter().find(|c| **c != Cap::Io) {
        bail!("`cargo rattle prove` takes no package with `{cap}`");
    }
    if package.root.is_some() || !package.env.is_empty() {
        bail!("`cargo rattle` has nothing for the `root` and `env` of a rat.toml");
    }
    let mains = ["src/main.rt", "src/main.rs"].iter().filter(|p| unit.files.contains_key(**p)).count();
    if mains > 0 && (unit.files.contains_key("src/lib.rt") || unit.files.contains_key("src/lib.rs")) {
        bail!("`cargo rattle` reads a program beside a library in another way than rat");
    }
    let license = release.license.trim();
    if license.is_empty() || license.len() > 128 || !license.bytes().all(|b| b.is_ascii_alphanumeric() || b" .:+-()".contains(&b)) {
        bail!("its license, `{license}`, isn't an SPDX expression such as `MIT OR Apache-2.0`");
    }
    let rattle = release.proof.as_ref().context("nobody has proved it")?.rattle.clone();
    let rattle = Some(rattle).filter(|r| r.len() == 40 && r.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    let deps: Vec<&str> = ["std"].into_iter().chain(requires.keys().map(String::as_str)).collect();
    let mut about = json!({
        "name": name, "version": version, "requires": requires, "crates": {name: {"path": ".", "deps": deps}},
    });
    if requires.is_empty() {
        about.as_object_mut().context("no object")?.remove("requires");
    }
    if let Some(rattle) = &rattle {
        about["rattle"] = rattle.as_str().into();
    }
    let about = den::pretty(&about)?;
    let top = format!("{name}-{version}");
    let mut inside = vec![(format!("{top}/Rattle.json"), about.as_slice())];
    for (path, bytes) in unit.files.iter().filter(|(p, _)| *p != manifest::FILE) {
        if let Some(why) = odd_name(path) {
            bail!("`cargo rattle` takes no file named {path}: {why}");
        }
        inside.push((format!("{top}/{path}"), bytes));
    }
    inside.sort();
    let bytes = zip(&inside);
    if bytes.len() > 32 << 20 || inside.len() > 10_000 || requires.len() > 32 {
        bail!("`cargo rattle` takes at most 32 MB, 10,000 files and 32 dependencies");
    }
    let listed = Listed {
        t: "version".into(),
        vers: version.clone(),
        url: format!("{url}/{AT}/{}", archive(name, version)),
        sha256: util::sha256(&bytes),
        size: bytes.len(),
        crates: vec![name.into()],
        requires,
        rattle,
        description: plain(&release.description),
        license: license.into(),
        repository: Some(release.repository.clone()).filter(|r| plain_url(r)),
    };
    Ok((listed, bytes))
}

fn find<'a>(index: &'a Index, version: &Version) -> Result<&'a Release> {
    index.versions.iter().find(|r| r.version == *version).with_context(|| format!("the den has no {} {version}", index.name))
}

/// List releases, each NAME or NAME@VERSION, and the ones that they need first. The caller has seen that
/// `cargo rattle prove` accepts them, since it asks for more than rat does: it proves a package's own tests too.
pub fn add(folder: &Folder, names: &[String], url: &str, owner: &str) -> Result<Vec<String>> {
    let url = url.trim_end_matches('/');
    if !plain_url(url) {
        bail!("{url} isn't an address that `cargo rattle` takes, such as {}", den::HOME);
    }
    let Some((id, login)) = owner.split_once('=').and_then(|(id, login)| Some((id.parse::<u64>().ok()?, login))) else {
        bail!("--owner is a GitHub account, such as {OWNER}");
    };
    let mut wanted: BTreeMap<String, Version> = BTreeMap::new();
    for each in names {
        let (name, version) = each.split_once('@').map_or((each.as_str(), None), |(n, v)| (n, Some(v)));
        let index = folder.index(name)?.with_context(|| format!("the den has no `{name}`"))?;
        let version = match version {
            Some(version) => version.parse()?,
            None => den::best(&index).with_context(|| format!("every release of `{name}` is yanked"))?.version.clone(),
        };
        if find(&index, &version)?.yanked.is_some() {
            bail!("{name} {version} is yanked");
        }
        wanted.insert(name.into(), version);
    }
    let mut all = read(folder)?;
    let (mut made, mut archives, mut changed) = (vec![], vec![], BTreeSet::new());
    while !wanted.is_empty() {
        let mut lacks = String::new();
        let mut turn = None;
        for (name, version) in &wanted {
            let index = folder.index(name)?.context("no index")?;
            let release = find(&index, version)?.clone();
            let mut requires = BTreeMap::new();
            for (used, req) in &release.dependencies {
                if used.starts_with(ROX) {
                    bail!("{name} {version} uses `{used}`, and `cargo rattle` can't get that");
                }
                // `cargo rattle` takes the least version that every package accepts, so this is the one that the proof was with.
                let proved = release.proof.as_ref().and_then(|p| p.with.get(used));
                let fits = |p: &Package| {
                    let fits: Vec<&Version> = p.live().map(|l| &l.vers).filter(|v| req.matches(v)).collect();
                    proved.filter(|v| fits.contains(v)).or(fits.into_iter().min()).cloned()
                };
                match all.get(used).and_then(fits) {
                    Some(version) if !wanted.contains_key(used) => {
                        requires.insert(used.clone(), version);
                    }
                    _ => lacks = format!("{name} {version} needs {used} {req}, which isn't in the index. Give its name too, once it is proved"),
                }
            }
            if requires.len() == release.dependencies.len() {
                turn = Some((name.clone(), release, requires));
                break;
            }
        }
        let Some((name, release, requires)) = turn else { bail!("{lacks}") };
        wanted.remove(&name);
        let at = format!("{name} {}", release.version);
        let package = match all.entry(name.clone()) {
            std::collections::btree_map::Entry::Occupied(there) => there.into_mut(),
            std::collections::btree_map::Entry::Vacant(free) => {
                let first = format!("{{\"t\":\"owners\",\"github\":[{{\"id\":{id},\"login\":{}}}]}}\n", json!(login));
                free.insert(Package::parse(&name, first)?)
            }
        };
        if package.get(&release.version).is_some() {
            continue;
        }
        let files = pack::unpack(&folder.archive(&name, &release)?)?;
        let (listed, bytes) = listing(&name, &release, files, requires, url).with_context(|| format!("can't list {at}"))?;
        archives.push((archive(&name, &release.version), bytes));
        package.text += &line(&listed)?;
        package.listed.push(listed);
        changed.insert(name);
        made.push(at);
    }
    // Nothing is written unless all of it can be.
    for (path, bytes) in archives {
        util::write(&folder.0.join(AT).join(path), &bytes)?;
    }
    for name in changed {
        all[&name].save(folder)?;
    }
    refresh(folder)?;
    Ok(made)
}

/// What `cargo rattle search` reads, and what tools that check an index want beside it.
fn around(all: &BTreeMap<String, Package>) -> Result<Vec<(&'static str, String)>> {
    let mut search = vec![];
    let mut hosts = BTreeSet::new();
    for package in all.values() {
        let live = package.live().max_by_key(|l| &l.vers);
        if let Some(top) = live.or(package.listed.iter().max_by_key(|l| &l.vers)) {
            let about = top.description.as_deref().unwrap_or_default();
            search.push(json!({"name": package.name, "version": top.vers, "yanked": live.is_none(), "description": about}));
            hosts.extend(top.url.split('/').nth(2).map(|h| format!("{h}\n")));
        }
    }
    let reserved: String = RESERVED.iter().map(|w| format!("{w}\n")).collect();
    let hosts = hosts.into_iter().collect();
    Ok(vec![("config.json", CONFIG.into()), ("hosts.txt", hosts), ("reserved.txt", reserved), ("search.json", line(&search)?)])
}

/// Say there what the den yanked since, and write the list to search in. Without an index there is nothing to do.
pub fn refresh(folder: &Folder) -> Result<()> {
    let mut all = read(folder)?;
    if all.is_empty() {
        return Ok(());
    }
    for package in all.values_mut() {
        let index = folder.index(&package.name)?.context("no index")?;
        let mut more = vec![];
        for listed in package.live() {
            if let Some(why) = &find(&index, &listed.vers)?.yanked {
                let reason = plain(why).unwrap_or_else(|| "yanked".into());
                more.push((listed.vers.clone(), line(&Yank { t: "yank", vers: &listed.vers, reason: &reason })?));
            }
        }
        if more.is_empty() {
            continue;
        }
        for (version, text) in more {
            package.text += &text;
            package.yanked.insert(version);
        }
        package.save(folder)?;
    }
    for (path, text) in around(&all)? {
        util::write(&folder.0.join(AT).join(path), text.as_bytes())?;
    }
    Ok(())
}

/// Every line and archive is what the den's own files give, nothing else is there, and it only grew.
pub fn check(folder: &Folder, base: Option<&Folder>) -> Result<()> {
    let all = read(folder)?;
    let mut there = BTreeSet::new();
    let top = folder.0.join(AT);
    if top.exists() {
        let mut dirs = vec![top.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    there.insert(path.strip_prefix(&top)?.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut expected = BTreeSet::new();
    for (name, package) in &all {
        expected.insert(place(name)[AT.len() + 1..].to_string());
        let index = folder.index(name)?.context("no index")?;
        for listed in &package.listed {
            let at = format!("{name} {} in {AT}", listed.vers);
            let release = find(&index, &listed.vers)?;
            let fits = |(used, version): (&String, &Version)| {
                release.dependencies.get(used).is_some_and(|r| r.matches(version)) && all.get(used).is_some_and(|p| p.get(version).is_some())
            };
            if listed.requires.len() != release.dependencies.len() || !listed.requires.iter().all(fits) {
                bail!("{at} asks for other packages than the den's release");
            }
            let url = listed.url.split_once(&format!("/{AT}/")).with_context(|| format!("{at} has an odd address"))?.0;
            let files = pack::unpack(&folder.archive(name, release)?)?;
            let (right, bytes) = listing(name, release, files, listed.requires.clone(), url).with_context(|| format!("in {at}"))?;
            let path = archive(name, &listed.vers);
            if right != *listed || !package.text.contains(&line(&right)?) || util::read(&top.join(&path))? != bytes {
                bail!("{at} isn't what the den's release gives");
            }
            if release.yanked.is_some() != package.yanked.contains(&listed.vers) {
                bail!("{at} doesn't say rightly whether it is yanked. `rat den sign` brings it up to date");
            }
            expected.insert(path);
        }
    }
    if !all.is_empty() {
        for (path, text) in around(&all)? {
            if util::read(&top.join(path))? != text.as_bytes() {
                bail!("{AT}/{path} isn't up to date. `rat den sign` writes it");
            }
            expected.insert(path.into());
        }
    }
    if let Some(odd) = there.symmetric_difference(&expected).next() {
        bail!("{AT}/{odd} {}", if there.contains(odd) { "doesn't belong there" } else { "is missing" });
    }
    for (name, old) in base.map(read).transpose()?.into_iter().flatten() {
        if !all.get(&name).is_some_and(|new| new.text.starts_with(&old.text)) {
            bail!("{} changed what it said, and it may only grow", place(&name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_addresses() {
        assert_eq!(plain("  a\tb\u{202e}c\u{a0} d\n").as_deref(), Some("a b c d"));
        assert_eq!(plain(" \u{200b} "), None);
        assert_eq!(plain(&"é".repeat(300)).unwrap().chars().count(), 280);
        for good in ["https://github.com/a/b", "https://a.io", "https://a.io/", "https://x.a-b.io/~c/d.git/"] {
            assert!(plain_url(good), "{good}");
        }
        for bad in ["http://a.io", "https://a.io/x?y", "https://A.io", "https://a.io//b", "https://1.2.3.4/", "https://a.io/../b", "https://a", ""] {
            assert!(!plain_url(bad), "{bad}");
        }
    }

    #[test]
    fn names_of_files() {
        for good in ["src/lib.rt", "proofs/Lib.antt", "LICENSE", "src/console.rt", "src/common.rt"] {
            assert_eq!(odd_name(good), None, "{good}");
        }
        for bad in ["src/BUILD.bazel", "src/a.bzl", "src/con.rt", "src/COM1.rt", "src/a.", &format!("src/{}.rt", "a".repeat(65))] {
            assert!(odd_name(bad).is_some(), "{bad}");
        }
    }
}
