//! `rat cargo`: use the den's crates in an ordinary Cargo project.
//!
//! It writes one file, .cargo/config.toml, and no manifest. Cargo knows nothing of the den's signature. So rat reads the
//! signed list, and then holds the checksums in Cargo.lock against it.
use crate::count;
use crate::den::Client;
use crate::rox::Copy;
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use toml_edit::{DocumentMut, InlineTable, Item, Table};

const REGISTRY: &str = "den";
const CRATES_IO: &[&str] = &["registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];

pub struct Asked<'a> {
    pub check: bool,
    pub remove: bool,
    pub except: &'a [String],
    pub offline: bool,
}

/// A crate that the project builds.
struct Used {
    name: String,
    version: Version,
    ours: bool,
    features: BTreeSet<String>,
}

fn cargo(dir: &Path, asked: &Asked, locked: bool) -> Result<Value> {
    let mut command = Command::new("cargo");
    command.args(["metadata", "--format-version", "1"]).current_dir(dir);
    command.args(asked.offline.then_some("--offline")).args(locked.then_some("--locked"));
    let done = command.output().context("`rat cargo` needs cargo")?;
    if !done.status.success() {
        bail!("cargo metadata: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(serde_json::from_slice(&done.stdout)?)
}

fn used(read: &Value, index: &str) -> Result<Vec<Used>> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let words = |v: &Value| list(v).iter().filter_map(|f| f.as_str()).map(str::to_string).collect::<BTreeSet<_>>();
    let features: BTreeMap<String, BTreeSet<String>> =
        list(&read["resolve"]["nodes"]).iter().map(|n| (n["id"].to_string(), words(&n["features"]))).collect();
    let mut found = vec![];
    for package in list(&read["packages"]) {
        let source = package["source"].as_str().unwrap_or_default();
        let ours = source == index;
        if ours || CRATES_IO.contains(&source) {
            found.push(Used {
                name: package["name"].as_str().unwrap_or_default().into(),
                version: package["version"].as_str().unwrap_or_default().parse()?,
                ours,
                features: features.get(&package["id"].to_string()).cloned().unwrap_or_default(),
            });
        }
    }
    found.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(found)
}

/// The checksum that Cargo.lock has for a crate, and whether it is from the den.
fn locked(lock: &str, used: &Used, index: &str) -> Option<(String, bool)> {
    let lock: toml::Table = lock.parse().ok()?;
    lock.get("package")?.as_array()?.iter().find_map(|p| {
        let word = |key: &str| p.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        let ours = word("source") == index;
        let same = word("name") == used.name && word("version") == used.version.to_string() && (ours || CRATES_IO.contains(&word("source")));
        same.then(|| (word("checksum").to_string(), ours))
    })
}

fn table<'a>(doc: &'a mut Table, name: &str) -> Result<&'a mut Table> {
    let mut hidden = Table::new();
    hidden.set_implicit(true);
    doc.entry(name).or_insert(Item::Table(hidden)).as_table_mut().with_context(|| format!("`{name}` in .cargo/config.toml isn't a [table]"))
}

/// The settings with these copies in place of the originals. What the project has of its own stays.
fn settings(old: &str, index: &str, copies: &[&Copy]) -> Result<String> {
    let mut doc: DocumentMut = old.parse().context(".cargo/config.toml has a mistake")?;
    let registries = table(&mut doc, "registries")?;
    if let Some(is) = registries.get(REGISTRY).and_then(|d| d.get("index")).and_then(|i| i.as_str())
        && is != index
    {
        bail!(".cargo/config.toml has another registry with the name `{REGISTRY}`: {is}");
    }
    registries.remove(REGISTRY);
    if !copies.is_empty() {
        let mut den = Table::new();
        den.insert("index", toml_edit::value(index));
        registries.insert(REGISTRY, Item::Table(den));
    }
    if registries.is_empty() {
        doc.remove("registries");
    }
    let patch = table(&mut doc, "patch")?;
    let theirs = table(patch, "crates-io")?;
    let is_ours = |item: &Item| item.get("registry").and_then(|r| r.as_str()) == Some(REGISTRY);
    let old: Vec<String> = theirs.iter().filter(|(_, item)| is_ours(item)).map(|(key, _)| key.to_string()).collect();
    for key in old {
        theirs.remove(&key);
    }
    for copy in copies {
        let alone = copies.iter().filter(|c| c.name == copy.name).count() == 1;
        let key = if alone { copy.name.clone() } else { format!("{}-{}", copy.name, copy.version.to_string().replace(['.', '+'], "-")) };
        if theirs.contains_key(&key) {
            bail!(".cargo/config.toml already patches `{key}`. Take that out, or use --except {}.", copy.name);
        }
        let mut line = InlineTable::new();
        line.insert("registry", REGISTRY.into());
        line.insert("version", format!("={}", copy.version).into());
        if !alone {
            line.insert("package", copy.name.as_str().into());
        }
        theirs.insert(&key, toml_edit::value(line));
    }
    if theirs.is_empty() {
        patch.remove("crates-io");
    }
    if patch.is_empty() {
        doc.remove("patch");
    }
    Ok(doc.to_string())
}

/// Files that go back to what they were unless all goes well.
struct Undo(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Drop for Undo {
    fn drop(&mut self) {
        for (path, bytes) in &self.0 {
            let _ = match bytes {
                Some(bytes) => util::write(path, bytes),
                None => std::fs::remove_file(path).map_err(Into::into),
            };
        }
    }
}

fn describe(copy: &Copy, used: &Used) {
    let changes = if copy.as_published() { "as published".into() } else { format!("the den's copy, {}", count(copy.origin.changes.len(), "change")) };
    println!("{} {}: {changes}, {}", copy.name, copy.version, if copy.proof.is_some() { "proved safe" } else { "not proved" });
    for r in copy.records.iter().filter(|_| copy.proof.is_none()) {
        println!(
            "  Rox: {} of {} functions are safe, and {} more are if the parts that it set aside are.{}",
            r.safe,
            r.functions,
            r.safe_if,
            r.on_callers()
        );
    }
    if copy.removed() > 0 {
        println!("  its API is smaller than the original's: {} removed", count(copy.removed(), "item"));
    }
    let more: Vec<&str> = used.features.iter().filter(|f| !copy.origin.features.contains(f)).map(String::as_str).collect();
    if !more.is_empty() {
        println!("  this project also turns on [{}], and nobody checked what that adds", more.join(", "));
    }
    if copy.has_build_script {
        println!("  it has a build script, which no proof covers");
    }
}

pub fn run(mut client: Client, asked: &Asked) -> Result<()> {
    let index = format!("sparse+{}/rox/", client.url());
    if !client.url().starts_with("http") {
        bail!("Cargo needs a den with an address, and this one is a folder");
    }
    let here = std::env::current_dir()?;
    let read = cargo(&here, asked, asked.check)?;
    let root = PathBuf::from(read["workspace_root"].as_str().context("cargo names no workspace")?);
    let (place, lock_place) = (root.join(".cargo/config.toml"), root.join("Cargo.lock"));
    if root.join(".cargo/config").exists() {
        bail!(".cargo/config is Cargo's old name for .cargo/config.toml. Rename it first.");
    }
    let was = std::fs::read(&place).ok();
    let old = String::from_utf8(was.clone().unwrap_or_default()).context(".cargo/config.toml isn't UTF-8")?;
    let lock = std::fs::read_to_string(&lock_place).context("there is no Cargo.lock")?;

    let (mut chosen, mut others, mut newer) = (vec![], 0, vec![]);
    for used in used(&read, &index)? {
        let start = format!("copies/{}/", used.name);
        let listed = client.root()?.rox.keys().filter_map(|p| p.strip_prefix(&start)?.strip_suffix(".json")?.parse::<Version>().ok());
        let versions: Vec<Version> = listed.collect();
        if !versions.contains(&used.version) {
            let fits = semver::VersionReq::parse(&format!("^{}", used.version))?;
            match versions.into_iter().filter(|v| fits.matches(v)).max() {
                Some(version) => {
                    newer.push(format!("{} {}: the den has {version}. cargo update {0}@{1} --precise {version}", used.name, used.version))
                }
                None => others += 1,
            }
            continue;
        }
        let copy = client.copy(&used.name, &used.version)?;
        let (sum, ours) = locked(&lock, &used, &index).with_context(|| format!("Cargo.lock has no {} {}", used.name, used.version))?;
        let want = if ours { &copy.sha256 } else { &copy.origin.original.checksum };
        if sum != *want {
            bail!("{} {} in Cargo.lock isn't the one that the den signed for: {sum}, not {want}", used.name, used.version);
        }
        if asked.except.contains(&used.name) {
            others += 1;
        } else if let Some(why) = copy.yanked.as_ref().filter(|_| !used.ours) {
            println!("{} {}: left alone, since its copy was yanked: {why}", used.name, used.version);
        } else {
            chosen.push((used, copy));
        }
    }
    if let Some(name) = asked.except.iter().find(|n| !lock.contains(&format!("name = \"{n}\""))) {
        bail!("--except {name}: this project doesn't use it");
    }
    let changed: Vec<&Copy> = if asked.remove { vec![] } else { chosen.iter().map(|c| &c.1).filter(|c| !c.as_published()).collect() };
    let new = settings(&old, &index, &changed)?;
    let same = new == old;
    if asked.check {
        if !same || chosen.iter().any(|(u, c)| !u.ours && !c.as_published()) {
            bail!("this project isn't up to date with the den. Run `rat cargo`.");
        }
    } else if !same {
        let undo = Undo(vec![(place.clone(), was.clone()), (lock_place.clone(), Some(lock.into_bytes()))]);
        if new.trim().is_empty() {
            std::fs::remove_file(&place)?;
            // Only an empty folder goes.
            let _ = std::fs::remove_dir(root.join(".cargo"));
        } else {
            util::write(&place, new.as_bytes())?;
        }
        // Cargo puts the change in Cargo.lock.
        let now = used(&cargo(&here, asked, false)?, &index)?;
        let lock = std::fs::read_to_string(&lock_place)?;
        for copy in &changed {
            let taken = now.iter().find(|u| u.ours && u.name == copy.name && u.version == copy.version);
            let Some((sum, true)) = taken.and_then(|u| locked(&lock, u, &index)) else {
                bail!(
                    "Cargo doesn't take the den's {0} {1}. The project may patch it already. --except {0} leaves it alone.",
                    copy.name,
                    copy.version
                );
            };
            if sum != copy.sha256 {
                bail!("the den gave Cargo another {} {} than the one that it signed for: {sum}, not {}", copy.name, copy.version, copy.sha256);
            }
        }
        std::mem::forget(undo);
    }
    if asked.remove {
        println!("{}", if same { "This project has nothing from the den" } else { "Took the den's copies out. Cargo uses the originals again." });
        return Ok(());
    }
    for (used, copy) in &chosen {
        describe(copy, used);
    }
    for line in newer.iter() {
        println!("{line}");
    }
    let proved = chosen.iter().filter(|c| c.1.proof.is_some()).count();
    println!(
        "\n{} from the den: {} as published and {}. {proved} proved. {} not in it, or left alone.",
        count(chosen.len(), "crate"),
        chosen.len() - changed.len(),
        if changed.len() == 1 { "1 changed copy".into() } else { format!("{} changed copies", changed.len()) },
        count(others + newer.len(), "crate"),
    );
    if !changed.is_empty() {
        println!("Cargo.lock has the checksums that the den signed. Build with cargo, as always.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(name: &str, version: &str) -> Copy {
        serde_json::from_value(serde_json::json!({
            "name": name, "version": version, "sha256": "", "published": 0, "description": "", "license": "", "edition": "2021",
            "root": "src/lib.rs", "has_build_script": false, "dependencies": {}, "format": "roxified-1", "rox": "", "rattle": "",
            "prover": "", "features": [], "target": "", "changes": [], "proof": null, "records": [], "yanked": null,
            "original": {"name": name, "version": version, "source": "", "checksum": ""},
        }))
        .unwrap()
    }

    #[test]
    fn settings_come_and_go() {
        let at = "sparse+https://a/rox/";
        let (a, b, c) = (copy("slab", "0.4.12"), copy("rand_core", "0.9.1"), copy("rand_core", "0.10.1"));
        let made = settings("", at, &[&a, &b, &c]).unwrap();
        let read: toml::Table = made.parse().unwrap();
        assert_eq!(read["registries"]["den"]["index"].as_str(), Some(at));
        assert_eq!(read["patch"]["crates-io"]["slab"]["version"].as_str(), Some("=0.4.12"));
        assert_eq!(read["patch"]["crates-io"]["rand_core-0-9-1"]["package"].as_str(), Some("rand_core"));
        assert_eq!(settings(&made, at, &[&a, &b, &c]).unwrap(), made, "a second run changes nothing");
        assert_eq!(settings(&made, at, &[]).unwrap().trim(), "");

        let mine = "# mine\n[build]\njobs = 2\n\n[patch.crates-io]\nlog = { path = \"log\" } # my log\n";
        let made = settings(mine, at, &[&a]).unwrap();
        assert!(made.contains("# my log") && made.contains("slab"));
        assert_eq!(settings(&made, at, &[]).unwrap(), mine);
        assert!(settings("[registries.den]\nindex = \"sparse+https://b/\"\n", at, &[&a]).is_err());
        assert!(settings("[patch.crates-io]\nslab = { path = \"s\" }\n", at, &[&a]).is_err());
    }
}
