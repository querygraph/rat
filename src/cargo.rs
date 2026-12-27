//! `rat cargo`: use the den's crates in an ordinary Cargo project.
//!
//! It writes one file, .cargo/config.toml, and no manifest. Cargo knows nothing of the den's signature. So rat reads the
//! signed list, and then holds the checksums in Cargo.lock against it.
use crate::count;
use crate::den::Client;
use crate::manifest::ROX;
use crate::rox::{self, Again, Copy};
use crate::said::{found, say};
use crate::util;
use anyhow::{Context, Result, bail};
use semver::Version;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use toml_edit::{DocumentMut, InlineTable, Item, Table};

const REGISTRY: &str = "den";
const CRATES_IO: &[&str] = &["registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];

pub struct Asked<'a> {
    pub check: bool,
    pub remove: bool,
    /// Say what would change, and change nothing.
    pub dry_run: bool,
    /// Do the den's proofs again here, with this many seconds for a step.
    pub prove: Option<u32>,
    pub except: &'a [String],
    pub offline: bool,
    pub json: bool,
}

/// A crate that the project builds.
struct Used {
    name: String,
    version: Version,
    /// Which of the den's registries it is from, if any.
    ours: Option<u32>,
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

/// The registry that has these revisions.
fn registry(index: &str, revision: u32) -> String {
    format!("{index}{}", rox::shelf_of(revision))
}

/// The revision that a source has, if it is one of the den's registries.
fn revision(source: &str, index: &str) -> Option<u32> {
    let rest = source.strip_prefix(index)?;
    if rest.is_empty() { Some(1) } else { rest.strip_prefix('r')?.strip_suffix('/')?.parse().ok().filter(|n| *n > 1) }
}

/// What .cargo/config.toml calls that registry.
fn called(revision: u32) -> String {
    if revision == 1 { REGISTRY.into() } else { format!("{REGISTRY}-r{revision}") }
}

fn is_ours(called: &str) -> bool {
    called == REGISTRY || called.strip_prefix(REGISTRY).and_then(|r| r.strip_prefix("-r")).is_some_and(|n| n.parse::<u32>().is_ok())
}

fn used(read: &Value, index: &str) -> Result<Vec<Used>> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let words = |v: &Value| list(v).iter().filter_map(|f| f.as_str()).map(str::to_string).collect::<BTreeSet<_>>();
    let features: BTreeMap<String, BTreeSet<String>> =
        list(&read["resolve"]["nodes"]).iter().map(|n| (n["id"].to_string(), words(&n["features"]))).collect();
    let mut found = vec![];
    for package in list(&read["packages"]) {
        let source = package["source"].as_str().unwrap_or_default();
        let ours = revision(source, index);
        if ours.is_some() || CRATES_IO.contains(&source) {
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

/// The checksum that Cargo.lock has for a crate, and which of the den's registries it is from, if any.
fn locked(lock: &str, used: &Used, index: &str) -> Option<(String, Option<u32>)> {
    let lock: toml::Table = lock.parse().ok()?;
    lock.get("package")?.as_array()?.iter().find_map(|p| {
        let word = |key: &str| p.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        let ours = revision(word("source"), index);
        let same =
            word("name") == used.name && word("version") == used.version.to_string() && (ours.is_some() || CRATES_IO.contains(&word("source")));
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
    let known: Vec<String> = registries.iter().map(|(k, _)| k.to_string()).filter(|k| is_ours(k)).collect();
    for name in known {
        if let Some(is) = registries.get(&name).and_then(|d| d.get("index")).and_then(|i| i.as_str())
            && revision(is, index).is_none_or(|r| called(r) != name)
        {
            bail!(".cargo/config.toml has another registry with the name `{name}`: {is}");
        }
        registries.remove(&name);
    }
    for revision in copies.iter().map(|c| c.revision).collect::<BTreeSet<_>>() {
        let mut den = Table::new();
        den.insert("index", toml_edit::value(registry(index, revision)));
        registries.insert(&called(revision), Item::Table(den));
    }
    if registries.is_empty() {
        doc.remove("registries");
    }
    let patch = table(&mut doc, "patch")?;
    let theirs = table(patch, "crates-io")?;
    let from_us = |item: &Item| item.get("registry").and_then(|r| r.as_str()).is_some_and(is_ours);
    let old: Vec<String> = theirs.iter().filter(|(_, item)| from_us(item)).map(|(key, _)| key.to_string()).collect();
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
        line.insert("registry", called(copy.revision).into());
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

/// Whether the project's release build does what Rattle assumes. Cargo's own settings go over the manifest's, the nearest
/// folder's over the others, and the environment over all.
fn like_rattle(root: &Path) -> Result<bool> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".cargo")));
    let mut places: Vec<PathBuf> = home.into_iter().collect();
    let above: Vec<&Path> = root.ancestors().collect();
    places.extend(above.iter().rev().map(|dir| dir.join(".cargo")));
    let mut texts = vec![std::fs::read_to_string(root.join("Cargo.toml")).context("can't read Cargo.toml")?];
    texts.extend(
        places.iter().filter_map(|p| std::fs::read_to_string(p.join("config")).or_else(|_| std::fs::read_to_string(p.join("config.toml"))).ok()),
    );
    let given = |key: &str| std::env::var(format!("CARGO_PROFILE_RELEASE_{}", key.replace('-', "_").to_uppercase())).ok();
    assumes(&texts, given)
}

fn assumes(texts: &[String], given: impl Fn(&str) -> Option<String>) -> Result<bool> {
    let mut release = toml::Table::new();
    for text in texts {
        let table: toml::Table = toml::from_str(text).context("Cargo.toml or .cargo/config.toml has a mistake")?;
        if let Some(theirs) = table.get("profile").and_then(|p| p.get("release")).and_then(|r| r.as_table()) {
            // A setting for one package can turn a check off again, so that one stays.
            release.extend(theirs.clone());
        }
    }
    let is = |key: &str, want: &str| {
        let set = release.get(key).map(|v| v.as_str().map_or(v.to_string(), str::to_string));
        given(key).or(set).as_deref() == Some(want)
    };
    Ok(is("overflow-checks", "true") && is("debug-assertions", "true") && is("panic", "abort") && !release.contains_key("package"))
}

/// Whether the proof is about the features that this project has.
fn fits(copy: &Copy, used: &Used) -> bool {
    copy.proof_with(&used.features).is_some_and(|p| p.covers_code != Some(false))
}

/// Whether Rattle saw it with the features that this project has.
fn about(copy: &Copy, used: &Used) -> bool {
    copy.proof_with(&used.features).is_some()
}

/// What a proof took for granted about the crates below, and this project doesn't have.
fn others(copy: &Copy, used: &Used, chosen: &[(&Used, &Copy)]) -> Vec<String> {
    let Some(proof) = copy.proof_with(&used.features).or(copy.best_proof()) else { return vec![] };
    let missing = proof.with.iter().filter(|(key, version)| {
        let revision = proof.revisions.get(*key).copied().unwrap_or(1);
        let same = |u: &Used, c: &Copy| {
            key.strip_prefix(ROX) == Some(c.name.as_str())
                && c.version == **version
                && c.revision == revision
                && c.origin.features.iter().collect::<BTreeSet<_>>() == u.features.iter().collect()
        };
        !chosen.iter().any(|(u, c)| same(u, c))
    });
    missing.map(|(key, version)| format!("{} {version}", key.trim_start_matches(ROX))).collect()
}

/// Whether the den's proof is about what this project compiles.
fn holds(copy: &Copy, used: &Used, chosen: &[(&Used, &Copy)]) -> bool {
    fits(copy, used) && others(copy, used, chosen).is_empty()
}

/// Do the den's proofs again on this machine, a few at a time.
fn prove_again(client: &mut Client, chosen: &[(&Used, &Copy)], seconds: u32) -> Result<()> {
    let todo: Vec<_> = chosen.iter().filter(|(u, c)| holds(c, u, chosen)).collect();
    if todo.is_empty() {
        println!("The den has no proof that fits this project, so there is nothing to do again.");
        return Ok(());
    }
    println!("Doing {} again on this machine:", count(todo.len(), "proof"));
    crate::prover::start()?;
    let next = std::sync::Mutex::new((todo.iter(), client));
    let (bad, unclear) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|all| -> Result<()> {
        let work = || -> Result<()> {
            loop {
                // One reads from the den at a time, and the proofs themselves run side by side.
                let (made, copy, features) = {
                    let mut held = next.lock().map_err(|_| anyhow::anyhow!("another proof stopped rat"))?;
                    let Some((used, copy)) = held.0.next() else { return Ok(()) };
                    let features: Vec<String> = used.features.iter().cloned().collect();
                    (rox::units_again(held.1, copy, &features)?, copy, features)
                };
                match rox::prove_again(copy, &features, &made, seconds)? {
                    Again::Holds => println!("  ✓ {} {}", copy.name, copy.shown()),
                    Again::Wrong(why) => {
                        bad.fetch_add(1, Relaxed);
                        println!("  ✗ {} {}\n{why}", copy.name, copy.shown());
                    }
                    Again::Unclear(why) => {
                        unclear.fetch_add(1, Relaxed);
                        println!("  ? {} {}\n{why}", copy.name, copy.shown());
                    }
                }
            }
        };
        let workers: Vec<_> = (0..4).map(|_| all.spawn(work)).collect();
        for worker in workers {
            worker.join().map_err(|_| anyhow::anyhow!("a proof stopped rat"))??;
        }
        Ok(())
    })?;
    match (bad.into_inner(), unclear.into_inner()) {
        (0, 0) => Ok(()),
        (0, n) => bail!("{} couldn't be done here, which says nothing against the den", count(n, "proof")),
        (n, _) => found!(
            "{} that the den calls proved {} not proved here. Please tell whoever keeps the den.",
            count(n, "crate"),
            if n == 1 { "is" } else { "are" }
        ),
    }
}

/// What somebody should know about a crate beyond its name.
fn remarks(copy: &Copy, used: &Used, chosen: &[(&Used, &Copy)]) -> Vec<String> {
    let mut all = vec![];
    if !copy.as_published() {
        all.push(format!("the den's copy, {}", count(copy.origin.changes.len(), "change")));
    }
    if copy.removed() > 0 {
        all.push(format!("{} of its API removed", count(copy.removed(), "item")));
    }
    if copy.status() == "proved" && !about(copy, used) {
        let sets: Vec<String> = copy.proved_with().map(|s| format!("[{}]", s.join(", "))).collect();
        let theirs: Vec<&str> = used.features.iter().map(String::as_str).collect();
        all.push(format!("proved with the features {}, and not with this project's [{}]", sets.join(" or "), theirs.join(", ")));
    }
    let below = others(copy, used, chosen);
    if fits(copy, used) && !below.is_empty() {
        all.push(format!("proved on top of {}, which this project doesn't have as it was then", below.join(" and ")));
    }
    if !copy.is_macro && copy.status() != "proved" && !about(copy, used) {
        // The newest report says the most, and an old one is about the features that the copy has.
        let read = copy.standing().last().map(|r| r.features.as_ref().unwrap_or(&copy.origin.features));
        let read = read.or(copy.proved_with().next()).unwrap_or(&copy.origin.features);
        let more: Vec<&str> = used.features.iter().filter(|f| !read.contains(f)).map(String::as_str).collect();
        let less: Vec<&str> = read.iter().filter(|f| !used.features.contains(*f)).map(String::as_str).collect();
        if !more.is_empty() {
            all.push(format!("nobody checked what [{}] adds", more.join(", ")));
        }
        if !less.is_empty() {
            all.push(format!("read with [{}] too, which this project doesn't have", less.join(", ")));
        }
        let rests = copy.standing().last().map_or(&[][..], |r| &r.rests_on);
        let there = |b: &&rox::Below| chosen.iter().any(|(_, c)| (&c.name, &c.version, c.revision) == (&b.name, &b.version, b.revision));
        let missing: Vec<String> = rests.iter().filter(|b| !there(b)).map(rox::Below::shown).collect();
        if !missing.is_empty() {
            all.push(format!(
                "read on top of the changed {}, which this project doesn't have, so its answers can be wrong here",
                missing.join(" and ")
            ));
        }
    }
    if copy.has_build_script {
        all.push("has a build script, which nobody checked".into());
    }
    all
}

/// The same for programs. "proved" is only for what this project compiles.
fn told(copy: &Copy, used: &Used, chosen: &[(&Used, &Copy)], like: bool) -> Value {
    let status = if holds(copy, used, chosen) {
        "proved"
    } else if about(copy, used) && !fits(copy, used) {
        "nothing to prove"
    } else if copy.status() == "proved" {
        "proved otherwise"
    } else if copy.is_macro {
        copy.status()
    } else {
        "not proved"
    };
    let read = copy.standing().last().map(
        |r| json!({"functions": r.functions, "safe": r.safe, "safe_if": r.safe_if, "for_callers": r.for_callers, "never_panics": r.never_panics}),
    );
    json!({
        "name": copy.name,
        "version": copy.version,
        "revision": copy.revision,
        "sha256": copy.sha256,
        "as_published": copy.as_published(),
        "status": status,
        "unsafe_code": copy.unsafe_code,
        // Rattle's word on unsafe code is about a program in which overflow and panics end it.
        "counts_for_release": copy.unsafe_code == Some(false) || like,
        "features": used.features,
        "report": read,
        "notes": remarks(copy, used, chosen),
    })
}

/// The crates by what is known about them, a line for each that has something to say.
fn show(chosen: &[(&Used, &Copy)]) {
    let named = |c: &Copy| format!("{} {}", c.name, c.shown());
    let wide = chosen.iter().map(|(_, c)| named(c).len()).max().unwrap_or(0);
    let list = |title: &str, these: Vec<(&Used, &Copy)>| {
        if !these.is_empty() {
            println!("{title}\n  {}\n", these.iter().map(|(_, c)| named(c)).collect::<Vec<_>>().join(", "));
        }
    };
    let (macros, others): (Vec<_>, Vec<_>) = chosen.iter().partition(|(_, c)| c.is_macro);
    let (empty, rest): (Vec<_>, Vec<_>) = others.into_iter().partition(|(u, c)| about(c, u) && !fits(c, u));
    let (proved, unproved): (Vec<_>, Vec<_>) = rest.into_iter().partition(|(_, c)| c.status() == "proved");
    let (plain, special): (Vec<_>, Vec<_>) = proved.into_iter().partition(|(u, c)| remarks(c, u, chosen).is_empty());
    list("Proved as published, with this project's features:", plain);
    if !special.is_empty() {
        println!("Proved, with something to know:");
        for (used, copy) in special {
            println!("  {:wide$}  {}", named(copy), remarks(copy, used, chosen).join("; "));
        }
        println!();
    }
    list("With nothing to prove on Linux:", empty);
    if !macros.is_empty() {
        println!("Procedural macros that were changed. They run while Cargo builds, and nothing is proved about them:");
        for (used, copy) in macros {
            println!("  {:wide$}  {}", named(copy), remarks(copy, used, chosen).join("; "));
        }
        println!();
    }
    if !unproved.is_empty() {
        println!("Not proved. Rox found this many of their functions safe (* if the parts that it set aside are, which nobody checked):");
        for (used, copy) in unproved {
            let mut all = remarks(copy, used, chosen);
            let asks: usize = copy.standing().map(|r| r.for_callers).max().unwrap_or(0);
            if asks > 0 {
                all.insert(0, format!("{asks} more if callers do what they ask"));
            }
            // The newest report says the most.
            let read = copy
                .standing()
                .last()
                .map_or("nobody read it".into(), |r| format!("{:>4} of {}{}", r.safe + r.safe_if, r.functions, if r.safe_if > 0 { "*" } else { "" }));
            println!("{}", format!("  {:wide$}  {read:<14}  {}", named(copy), all.join("; ")).trim_end());
        }
        println!();
    }
}

pub fn run(mut client: Client, asked: &Asked) -> Result<()> {
    let index = format!("sparse+{}/rox/", client.url());
    if !client.url().starts_with("http") {
        bail!("Cargo needs a den with an address, and this one is a folder");
    }
    let here = std::env::current_dir()?;
    let read = cargo(&here, asked, asked.check || asked.dry_run)?;
    let root = PathBuf::from(read["workspace_root"].as_str().context("cargo names no workspace")?);
    let (place, lock_place) = (root.join(".cargo/config.toml"), root.join("Cargo.lock"));
    if root.join(".cargo/config").exists() {
        bail!(".cargo/config is Cargo's old name for .cargo/config.toml. Rename it first.");
    }
    let was = std::fs::read(&place).ok();
    let old = String::from_utf8(was.clone().unwrap_or_default()).context(".cargo/config.toml isn't UTF-8")?;
    let lock = std::fs::read_to_string(&lock_place).context("there is no Cargo.lock")?;

    let (mut chosen, mut others) = (vec![], vec![]);
    // Crates left alone for a reason, and copies that have a better one.
    let (mut newer, mut better) = (vec![], vec![]);
    let all = used(&read, &index)?;
    client.fetch(&all.iter().map(|u| u.name.as_str()).collect())?;
    for used in all {
        let listed = client.root()?.rox.keys().filter_map(|p| rox::record_path(p).filter(|(_, name, _)| *name == used.name));
        let versions: Vec<Version> = listed.map(|(.., version)| version).collect();
        if !versions.contains(&used.version) {
            let fits = semver::VersionReq::parse(&format!("^{}", used.version))?;
            match versions.into_iter().filter(|v| fits.matches(v)).max() {
                Some(version) => {
                    newer.push(format!("{} {}: the den has {version}. cargo update {0}@{1} --precise {version}", used.name, used.version))
                }
                None => others.push(format!("{} {}", used.name, used.version)),
            }
            continue;
        }
        let copies: Vec<Copy> = client.revisions(&used.name)?.into_iter().filter(|c| c.version == used.version).collect();
        // The newest is the best, and one that Rattle can't compile is as good for Cargo.
        let live = || copies.iter().filter(|c| c.yanked.is_none());
        let best = live().max_by_key(|c| c.revision).or(copies.last()).context("the den lists no copy")?;
        let (sum, ours) = locked(&lock, &used, &index).with_context(|| format!("Cargo.lock has no {} {}", used.name, used.version))?;
        let now = ours.and_then(|r| copies.iter().find(|c| c.revision == r));
        if let Some(r) = ours.filter(|_| now.is_none()) {
            found!("the den has no revision {r} of {} {}", used.name, used.version);
        }
        // A new revision doesn't make a project wrong that has an older one, unless that was yanked.
        let settled = if ours.is_some() { now.filter(|c| c.yanked.is_none()) } else { live().find(|c| c.as_published()) };
        let copy = settled.filter(|_| asked.check).unwrap_or(best).clone();
        if copy.revision < best.revision {
            better.push(format!("{} {}: the den has revision {}. `rat cargo` takes it.", used.name, used.version, best.revision));
        }
        let want = now.map_or(&copy.origin.original.checksum, |c| &c.sha256);
        if sum != *want {
            found!("{} {} in Cargo.lock isn't the one that the den signed for: {sum}, not {want}", used.name, used.version);
        }
        if asked.except.contains(&used.name) {
            others.push(format!("{} {}", used.name, used.version));
        } else if let Some(why) = copy.yanked.as_ref().filter(|_| used.ours.is_none()) {
            newer.push(format!("{} {}: left alone, since its copy was yanked: {why}", used.name, used.version));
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
    let mut sums = vec![];
    if asked.check {
        if !same || chosen.iter().any(|(u, c)| u.ours != Some(c.revision) && !c.as_published()) {
            found!("this project isn't up to date with the den. Run `rat cargo`.");
        }
    } else if asked.dry_run {
        // Cargo.lock is Cargo's to write. rat knows what will stand there for each copy that comes or goes.
        for (used, copy) in &chosen {
            let goes = asked.remove || copy.as_published();
            if if goes { used.ours.is_none() } else { used.ours == Some(copy.revision) } {
                continue;
            }
            let to = if goes { &copy.origin.original.checksum } else { &copy.sha256 };
            let from = locked(&lock, used, &index).map(|(sum, _)| sum);
            let revision = (!goes).then_some(copy.revision);
            sums.push(json!({"name": used.name, "version": used.version, "revision": revision, "from": from, "to": to}));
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
            let taken = now.iter().find(|u| u.ours == Some(copy.revision) && u.name == copy.name && u.version == copy.version);
            let Some((sum, Some(_))) = taken.and_then(|u| locked(&lock, u, &index)) else {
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
    let settled = |text: &str| (!text.trim().is_empty()).then(|| text.to_string());
    if asked.dry_run && !asked.json {
        if same && sums.is_empty() {
            println!("Nothing would change");
            return Ok(());
        }
        match settled(&new) {
            _ if same => {}
            Some(text) => println!(".cargo/config.toml would be:\n\n{}\n", text.trim()),
            None => println!(".cargo/config.toml would go\n"),
        }
        for sum in &sums {
            let word = |key: &str| sum[key].as_str().unwrap_or("nothing").to_string();
            println!("Cargo.lock, {} {}: {} instead of {}", word("name"), word("version"), word("to"), word("from"));
        }
        println!("\nNothing was changed");
        return Ok(());
    }
    if asked.remove && !asked.json {
        println!("{}", if same { "This project has nothing from the den" } else { "Took the den's copies out. Cargo uses the originals again." });
        return Ok(());
    }
    let chosen: Vec<(&Used, &Copy)> = chosen.iter().map(|(used, copy)| (used, copy)).collect();
    if asked.json {
        let like = like_rattle(&root)?;
        let remarks = [newer, better].concat();
        // Without the den's copies there is nothing to say about them.
        let left = chosen.iter().filter(|_| !asked.remove);
        let crates: Vec<Value> = left.map(|(used, copy)| told(copy, used, &chosen, like)).collect();
        let mut said = json!({"den": client.url(), "crates": crates, "others": others, "remarks": remarks});
        if asked.dry_run {
            said["would_write"] = json!({"config": {"changes": !same, "from": settled(&old), "to": settled(&new)}, "lock": sums});
        }
        return say("cargo-1", said);
    }
    show(&chosen);
    for line in newer.iter().chain(&better) {
        println!("{line}");
    }
    if !newer.is_empty() || !better.is_empty() {
        println!();
    }
    let proved = chosen.iter().filter(|(used, copy)| holds(copy, used, &chosen)).count();
    let others_proved = chosen.iter().filter(|(u, c)| c.status() == "proved" && !holds(c, u, &chosen) && (fits(c, u) || !about(c, u))).count();
    println!(
        "{} from the den: {} as published and {}. {proved} proved. {} not in it, or left alone.",
        count(chosen.len(), "crate"),
        chosen.len() - changed.len(),
        if changed.len() == 1 { "1 changed copy".into() } else { format!("{} changed copies", changed.len()) },
        count(others.len() + newer.len(), "crate"),
    );
    if others_proved > 0 {
        println!("{others_proved} more proved with other features or crates below than this project has.");
    }
    let exposed: Vec<&str> = chosen.iter().filter(|(_, c)| c.unsafe_code != Some(false)).map(|(_, c)| c.name.as_str()).collect();
    if !exposed.is_empty() && !like_rattle(&root)? {
        println!(
            "\n{} of these have unsafe code, and then no proof or report counts for a usual build. In Rattle an overflow panics,\n`debug_assert!` runs, and a panic ends the program. Unsafe code can rely on that. This in Cargo.toml makes it so:\n\n[profile.release]\n{}\n\nThey are {}.\n",
            exposed.len(),
            rox::LIKE_RATTLE,
            exposed.join(", ")
        );
    }
    if proved + others_proved > 0 && !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        println!("The proofs are for x86-64 Linux, and this machine is another.");
    }
    if !changed.is_empty() {
        println!("Cargo.lock has the checksums that the den signed. Build with cargo, as always.");
    }
    match asked.prove {
        Some(seconds) => prove_again(&mut client, &chosen, seconds),
        None => Ok(()),
    }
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
    fn a_proof_needs_the_same_crates_below() {
        let used = |c: &Copy, features: &[&str]| Used {
            name: c.name.clone(),
            version: c.version.clone(),
            ours: None,
            features: features.iter().map(|f| f.to_string()).collect(),
        };
        let (mut top, old, new) = (copy("top", "1.0.0"), copy("low", "1.0.0"), copy("low", "1.0.1"));
        let proof =
            |revision: u32| serde_json::json!({"by": "publisher", "rattle": "", "with": {"rox:low": "1.0.0"}, "revisions": {"rox:low": revision}});
        top.proof = serde_json::from_value(proof(1)).unwrap();
        let own = used(&top, &[]);
        let ok = |low: &Copy, features: &[&str], top: &Copy| holds(top, &own, &[(&own, top), (&used(low, features), low)]);
        assert!(ok(&old, &[], &top));
        assert!(!ok(&new, &[], &top) && !ok(&old, &["std"], &top) && !holds(&top, &own, &[(&own, &top)]));
        assert!(remarks(&top, &own, &[(&own, &top)])[1].contains("on top of low 1.0.0"));
        top.proof = serde_json::from_value(proof(2)).unwrap();
        assert!(!ok(&old, &[], &top));
    }

    #[test]
    fn the_last_word_on_a_release() {
        let like = "[profile.release]\noverflow-checks = true\ndebug-assertions = true\npanic = \"abort\"\n".to_string();
        let no = |_: &str| None;
        let set = |key: &'static str, to: &'static str| move |k: &str| (k == key).then(|| to.to_string());
        assert!(assumes(std::slice::from_ref(&like), no).unwrap() && !assumes(&[String::new()], no).unwrap());
        assert!(assumes(&["[package]\nname = \"a\"\n".into(), like.clone()], no).unwrap());
        assert!(!assumes(&[like.clone(), "[profile.release]\noverflow-checks = false\n".into()], no).unwrap());
        assert!(!assumes(&[like.clone(), "[profile.release.package.a]\ndebug-assertions = false\n".into()], no).unwrap());
        assert!(!assumes(std::slice::from_ref(&like), set("panic", "unwind")).unwrap());
        assert!(assumes(&[like.clone(), "[profile.release]\npanic = \"unwind\"\n".into()], set("panic", "abort")).unwrap());
    }

    #[test]
    fn features_that_nobody_read() {
        let used = |features: &[&str]| Used {
            name: "x".into(),
            version: Version::new(1, 0, 0),
            ours: None,
            features: features.iter().map(|f| f.to_string()).collect(),
        };
        // Nothing to prove with no features says nothing about code behind one.
        let mut x = copy("x", "1.0.0");
        x.origin.format = "as-published-1".into();
        x.proof = serde_json::from_value(serde_json::json!({"by": "publisher", "rattle": "", "with": {}, "covers_code": false})).unwrap();
        assert!(about(&x, &used(&[])) && !about(&x, &used(&["std"])) && !fits(&x, &used(&[])));
        assert_eq!(remarks(&x, &used(&["std"]), &[]), ["nobody checked what [std] adds"]);
        let status = |x: &Copy, u: &Used| told(x, u, &[(u, x)], false)["status"].as_str().unwrap().to_string();
        assert_eq!((status(&x, &used(&[])).as_str(), status(&x, &used(&["std"])).as_str()), ("nothing to prove", "not proved"));
        x.proof.as_mut().unwrap().covers_code = Some(true);
        assert_eq!((status(&x, &used(&[])).as_str(), status(&x, &used(&["std"])).as_str()), ("proved", "proved otherwise"));
        // With unsafe code, or nobody knows, the profile decides whether that counts.
        x.unsafe_code = None;
        let (u, counts) = (used(&[]), |v: Value| v["counts_for_release"].as_bool().unwrap());
        assert!(!counts(told(&x, &u, &[(&u, &x)], false)) && counts(told(&x, &u, &[(&u, &x)], true)));
        x.unsafe_code = Some(false);
        assert!(counts(told(&x, &u, &[(&u, &x)], false)));
        // A report is about the features that Rox had on.
        x.proof = None;
        x.origin.features = vec!["std".into()];
        let record = |features: Option<&[&str]>| {
            serde_json::from_value(
                serde_json::json!({"report": "", "functions": 1, "safe": 1, "safe_if": 0, "never_panics": 0, "features": features}),
            )
            .unwrap()
        };
        x.records = vec![record(None)];
        assert!(remarks(&x, &used(&["std"]), &[]).is_empty());
        x.records.push(record(Some(&[])));
        assert_eq!(remarks(&x, &used(&["std"]), &[]), ["nobody checked what [std] adds"]);
        assert!(x.kept_by(&x.clone()).is_ok());
        let mut other = x.clone();
        other.records[0].features = Some(vec!["std".into()]);
        assert!(x.kept_by(&other).is_ok() && other.kept_by(&x).is_err());
        // Answers that rest on a changed copy say so where that one is missing.
        let mut top = copy("top", "1.0.0");
        top.records = vec![record(Some(&[]))];
        top.records[0].rests_on = vec![rox::Below { name: "low".into(), version: Version::new(1, 0, 0), revision: 2 }];
        let (first, second) = (copy("low", "1.0.0"), Copy { revision: 2, ..copy("low", "1.0.0") });
        let about_low = |low: &Copy| remarks(&top, &used(&[]), &[(&used(&[]), low)]).iter().any(|r| r.contains("low 1.0.0 (revision 2)"));
        assert!(about_low(&first) && !about_low(&second));
        // A report that was withdrawn counts for nothing, and doesn't come back.
        let mut gone = x.clone();
        gone.records[1].withdrawn = Some("wrong".into());
        assert!(x.kept_by(&gone).is_ok() && gone.kept_by(&x).is_err());
        assert!(remarks(&gone, &used(&["std"]), &[]).is_empty());
        gone.records[1].safe = 0;
        assert!(x.kept_by(&gone).is_err());
        other.origin.features.clear();
        assert!(x.kept_by(&other).is_err());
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
        // Another revision is on another registry, and an update leaves none behind.
        let better = Copy { revision: 2, ..copy("slab", "0.4.12") };
        let both = settings(&settings(mine, at, &[&a]).unwrap(), at, &[&better, &b]).unwrap();
        let read: toml::Table = both.parse().unwrap();
        assert_eq!(read["registries"]["den-r2"]["index"].as_str(), Some("sparse+https://a/rox/r2/"));
        assert_eq!(read["patch"]["crates-io"]["slab"]["registry"].as_str(), Some("den-r2"));
        assert_eq!(read["patch"]["crates-io"]["rand_core"]["registry"].as_str(), Some("den"));
        assert_eq!(settings(&both, at, &[]).unwrap(), mine);
        assert_eq!((revision(at, at), revision("sparse+https://a/rox/r1/", at), revision("sparse+https://a/rox/r2/", at)), (Some(1), None, Some(2)));
        assert!(settings("[registries.den]\nindex = \"sparse+https://b/\"\n", at, &[&a]).is_err());
        assert!(settings("[patch.crates-io]\nslab = { path = \"s\" }\n", at, &[&a]).is_err());
    }
}
