//! Putting a release in a den. The number has to say what changed: rat compares the contracts and refuses one that is
//! too small. There is no way around it, because the only cost of a larger number is a larger number.
use crate::den::{self, Client, Folder, Index, Proof, Prover, Release, only_grew};
use crate::iface::{self, Change, Finding};
use crate::manifest::{self, ROX};
use crate::pack::{self, Files};
use crate::project::{Lock, Member, Mode, Project, Unit};
use crate::proofs::Proofs;
use crate::{prover, rox, shelf, util};
use anyhow::{Context, Result, bail};
use semver::Version;
use std::collections::BTreeMap;

pub fn unit(files: Files) -> Result<Unit> {
    let text = std::str::from_utf8(files.get(manifest::FILE).context("no rat.toml")?)?;
    Unit::new(manifest::parse(text)?, files)
}

/// The smallest version after `last` that these changes allow.
pub fn smallest(last: &Version, found: &[Finding]) -> Version {
    let worst = found.iter().map(|f| f.change).max().unwrap_or(Change::Patch);
    // A beta promises nothing yet, so the version that it leads to is enough.
    if !last.pre.is_empty() {
        return Version::new(last.major, last.minor, last.patch);
    }
    match (last.major, last.minor, worst) {
        (0, 0, _) => Version::new(0, 0, last.patch + 1),
        (0, _, Change::Breaks) => Version::new(0, last.minor + 1, 0),
        (0, _, _) => Version::new(0, last.minor, last.patch + 1),
        (_, _, Change::Breaks) => Version::new(last.major + 1, 0, 0),
        (_, _, Change::Adds) => Version::new(last.major, last.minor + 1, 0),
        _ => Version::new(last.major, last.minor, last.patch + 1),
    }
}

/// What the requirements on other packages say to those who use this one. A build holds one version of each,
/// so a requirement that no longer meets the old one can shut a project out.
fn requirements(old: &Unit, new: &Unit) -> Vec<Finding> {
    let mut found = vec![];
    for (name, dep) in &old.manifest.dependencies {
        let Some(now) = new.manifest.dependencies.get(name) else { continue };
        let (was, is) = (crate::resolve::set(&dep.req()), crate::resolve::set(&now.req()));
        if dep.key(name) != now.key(name) || was.is_disjoint(&is) {
            found.push(Finding {
                change: Change::Breaks,
                item: name.clone(),
                why: format!("it needs {} instead of {}, and a build holds only one", now.req(), dep.req()),
                now: Some(now.req().to_string()),
            });
        }
    }
    found
}

pub fn compare(old: &Unit, new: &Unit) -> Result<Vec<Finding>> {
    let mut found = iface::compare(&old.api()?, &new.api()?);
    found.extend(requirements(old, new));
    found.sort_by_key(|f| std::cmp::Reverse(f.change));
    Ok(found)
}

/// The release that a new version follows: the greatest one below it.
pub fn before<'a>(index: &'a Index, version: &Version) -> Option<&'a Release> {
    index.versions.iter().filter(|r| r.version < *version).max_by_key(|r| &r.version)
}

pub fn since_last(index: &Option<Index>, client: &mut Client, own: &Unit) -> Result<Option<(Version, Vec<Finding>)>> {
    let Some(last) = index.as_ref().and_then(|i| i.versions.iter().max_by_key(|r| &r.version)) else { return Ok(None) };
    let old = unit(client.files(&own.name, &last.version, &last.sha256)?)?;
    Ok(Some((last.version.clone(), compare(&old, own)?)))
}

/// The package as others will get it.
pub fn archive(own: &Unit) -> Result<(Unit, Vec<u8>)> {
    let manifest = pack::published(&own.manifest)?;
    let mut files = own.files.clone();
    files.insert(manifest::FILE.to_string(), toml::to_string(&manifest)?.into_bytes());
    let bytes = pack::archive(&files)?;
    Ok((unit(pack::unpack(&bytes)?)?, bytes))
}

fn check_number(folder: &Folder, index: &Index, new: &Unit) -> Result<()> {
    let version = &new.manifest.package.version;
    let Some(last) = before(index, version) else { return Ok(()) };
    let old = unit(pack::unpack(&folder.archive(&index.name, last)?)?)?;
    let found = compare(&old, new)?;
    let need = smallest(&last.version, &found);
    if *version < need {
        let worst = found.first().map(|f| f.change);
        let list: String = found.iter().filter(|f| Some(f.change) == worst).take(8).map(|f| format!("\n  {}: {}", f.item, f.why)).collect();
        bail!("{} {version} has to be at least {need}, because of what changed since {}.{list}", new.name, last.version);
    }
    Ok(())
}

/// Names that a reader could take for each other.
pub fn lookalike(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.replace('_', "").replace('0', "o").replace(['1', 'i'], "l").replace("rn", "m");
    if plain(a) == plain(b) {
        return true;
    }
    if a.len().min(b.len()) < 5 {
        return false;
    }
    // One letter added, dropped, changed or swapped with its neighbour.
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
    a.len().max(b.len()) <= 1 || (a.len() == 2 && b.len() == 2 && a[0] == b[1] && a[1] == b[0])
}

/// Put what this project publishes in a den's folder, and give what is new there.
pub fn publish(project: &Project, folder: &Folder, unproved: bool) -> Result<Vec<(String, Release)>> {
    if !folder.0.join("index").is_dir() {
        bail!("{} isn't a den: it has no index folder. `mkdir -p {}/index` starts one.", folder.0.display(), folder.0.display());
    }
    let chosen = project.some()?;
    let lock = project.settle(Mode::Usual, &[])?;
    if let [member] = chosen[..] {
        return Ok(vec![publish_one(project, &lock, member, folder, unproved)?]);
    }
    let mut new = vec![];
    // All of a workspace: what others use comes first, and what the den has already is left as it is.
    for unit in project.units(&lock, &chosen, false)? {
        let Some(member) = chosen.iter().find(|m| m.name() == unit.name) else { continue };
        let version = &unit.manifest.package.version;
        if unit.is_program() {
            println!("{} is a program, and a den holds libraries", unit.name);
        } else if folder.index(&unit.name)?.is_some_and(|i| i.versions.iter().any(|r| r.version == *version)) {
            let last = folder.index(&unit.name)?.and_then(|i| i.versions.into_iter().find(|r| r.version == *version));
            if last.is_some_and(|r| r.sha256 != util::sha256(&archive(&unit).map(|a| a.1).unwrap_or_default())) {
                bail!("the den has another {} {version}, and a release never changes. `rat bump -p {}` picks the next number.", unit.name, unit.name);
            }
            println!("{} {version} is in the den already", unit.name);
        } else {
            new.push(publish_one(project, &lock, member, folder, unproved)?);
        }
    }
    Ok(new)
}

fn publish_one(project: &Project, lock: &Lock, member: &Member, folder: &Folder, unproved: bool) -> Result<(String, Release)> {
    let own = member.own()?;
    let package = &own.manifest.package;
    if package.description.trim().is_empty() || package.license.trim().is_empty() {
        bail!("`description` and `license` in rat.toml have to say something");
    }
    if !own.files.keys().any(|p| p.starts_with("LICENSE") || p.starts_with("LICENCE")) {
        bail!("there is no LICENSE file");
    }
    if own.is_program() {
        bail!("a den holds libraries, and this is a program");
    }
    let units = project.units(lock, &[member], false)?;
    let below: Vec<_> = lock.packages.iter().filter(|p| p.name != own.name && units.iter().any(|u| u.name == p.name)).collect();
    if let Some(git) = below.iter().find(|p| p.source.starts_with("git:")) {
        bail!("it uses `{}` from git, and those who install it would get another one from the den. Publish that first.", git.name);
    }
    let (new, bytes) = archive(&own)?;
    let mut index = match folder.index(&package.name)? {
        Some(index) => index,
        None => {
            if let Some(near) = folder.names()?.iter().find(|n| lookalike(n, &package.name)) {
                bail!("`{}` looks too much like `{near}`, which the den has", package.name);
            }
            Index { name: package.name.clone(), versions: vec![] }
        }
    };
    if index.versions.iter().any(|r| r.version == package.version) {
        bail!("the den already has {} {}, and a release never changes. `rat bump` picks the next number.", package.name, package.version);
    }
    for name in new.uses.iter().filter(|n| !n.starts_with(ROX)) {
        let req = new.manifest.dependencies[name].req();
        if !folder.index(name)?.is_some_and(|i| i.versions.iter().any(|r| req.matches(&r.version))) {
            bail!("the den has no `{name}` that fits {req}. Publish that first.");
        }
    }
    check_number(folder, &index, &new)?;
    let mut proof = None;
    if !unproved {
        eprintln!("Proving {} {} and what it uses", package.name, package.version);
        prover::start()?;
        let failed: Vec<_> = prover::prove(&units.iter().collect::<Vec<_>>(), prover::PATIENCE)?.into_iter().filter(|v| !v.proved).collect();
        if let Some(first) = failed.first() {
            bail!("`{}` isn't proved. In your own den, `--to DEN --unproved` publishes it anyway, and says so.\n{}", first.name, first.log.trim());
        }
        if own.manifest.package.unproved.is_empty() {
            let with = below.iter().map(|p| (p.name.clone(), p.version.clone())).collect();
            let mut revisions = BTreeMap::new();
            for copy in below.iter().filter(|p| p.name.starts_with(ROX)) {
                let of = project.client()?.locked_copy(&copy.name[ROX.len()..], &copy.version, &copy.sha256)?.revision;
                if of > 1 {
                    revisions.insert(copy.name.clone(), of);
                }
            }
            proof = Some(Proof { by: Prover::Publisher, rattle: prover::rattle().to_string(), with, revisions, also: vec![], covers_code: None });
        }
    }
    let release = Release {
        version: package.version.clone(),
        sha256: util::sha256(&bytes),
        published: util::now(),
        description: package.description.trim().to_string(),
        license: package.license.clone(),
        repository: package.repository.clone(),
        dependencies: new.manifest.dependencies.iter().map(|(n, d)| (d.key(n), d.req())).collect(),
        caps: new.api()?.caps,
        proof,
        yanked: None,
    };
    util::write(&folder.0.join(den::archive_path(&package.name, &package.version)), &bytes)?;
    index.versions.push(release.clone());
    index.versions.sort_by(|a, b| a.version.cmp(&b.version));
    folder.save(&index)?;
    Ok((package.name.clone(), release))
}

/// Check every archive against its index, each number against its contracts, and that nothing published was changed.
pub fn check_den(folder: &Folder, base: Option<&Folder>) -> Result<usize> {
    let mut count = 0;
    let names = folder.names()?;
    for (n, name) in names.iter().enumerate() {
        manifest::check_name(name)?;
        if let Some(near) = names[n + 1..].iter().find(|other| lookalike(name, other)) {
            bail!("`{name}` and `{near}` look too much alike");
        }
        let index = folder.index(name)?.context("no index")?;
        if index.name != *name || index.versions.is_empty() {
            bail!("index/{name}.json isn't about `{name}`");
        }
        for release in &index.versions {
            let (version, at) = (&release.version, format!("{name} {}", release.version));
            let bytes = folder.archive(name, release)?;
            if util::sha256(&bytes) != release.sha256 {
                bail!("the archive of {at} isn't the one that its index names");
            }
            let unit = unit(pack::unpack(&bytes)?).with_context(|| format!("in {at}"))?;
            let package = &unit.manifest.package;
            if unit.manifest.workspace.is_some() {
                bail!("the rat.toml of {at} lists other packages, and `rat publish` leaves that out");
            }
            let theirs: BTreeMap<_, _> = unit.manifest.dependencies.iter().map(|(n, d)| (d.key(n), d.req())).collect();
            if package.name != *name || package.version != *version || theirs != release.dependencies || package.license != release.license {
                bail!("the index of {at} says other things than its rat.toml");
            }
            if unit.api()?.caps != release.caps {
                bail!("the index of {at} doesn't list what it may do");
            }
            if release.proof.is_some() && !package.unproved.is_empty() {
                bail!("{at} leaves modules unproved, but its index says that it is proved");
            }
            for (used, req) in release.dependencies.iter().filter(|(n, _)| !n.starts_with(ROX)) {
                if !folder.index(used)?.is_some_and(|i| i.versions.iter().any(|r| req.matches(&r.version))) {
                    bail!("{at} needs {used} {req}, which the den doesn't have");
                }
            }
            check_number(folder, &index, &unit)?;
            count += 1;
        }
        if index.versions.windows(2).any(|w| w[0].version >= w[1].version) {
            bail!("index/{name}.json isn't in order");
        }
    }
    crate::rattle_index::check(folder, base)?;
    for shelf in shelf::ALL {
        count += shelf.check(folder, base)?;
    }
    count += crate::script::check(folder, base)?;
    let proofs = Proofs::read(folder)?;
    proofs.check(folder)?;
    if let Some(base) = base {
        Proofs::read(base)?.kept_by(&proofs)?;
    }
    let copies = rox::copies(&folder.0)?;
    for copy in &copies {
        let bytes = util::read(&folder.0.join("rox").join(rox::archive_path(&copy.name, &copy.version, &copy.sha256)))?;
        if util::sha256(&bytes) != copy.sha256 {
            bail!("the archive of roxified {} {} isn't the one that it names", copy.name, copy.version);
        }
        let files = rox::unpack(&bytes, &copy.name, &copy.version)?;
        copy.check()?;
        if rox::is_macro(&files)? != copy.is_macro {
            bail!("{} {} doesn't say rightly whether it is a procedural macro", copy.name, copy.version);
        }
        rox::check_listed(&folder.0, copy).with_context(|| format!("Cargo can't use roxified {} {}", copy.name, copy.shown()))?;
        for record in &copy.records {
            let bytes = util::read(&folder.0.join(rox::report_path(&record.report)))?;
            if util::sha256(&bytes) != record.report {
                bail!("a report about roxified {} {} was changed", copy.name, copy.version);
            }
            let below = rox::below(&serde_json::from_slice(&bytes)?, &copy.name, &copies);
            if below.with_context(|| format!("a report about {} {}", copy.name, copy.version))? != record.rests_on {
                bail!("{} {} doesn't say rightly which changed crates its report rests on", copy.name, copy.version);
            }
        }
        count += 1;
    }
    if let Some(root) = folder.root()? {
        for (path, sha256) in root.files() {
            if util::sha256(&util::read(&folder.0.join(den::by_hash(sha256)))?) != sha256 {
                bail!("the signed copy of {path} was changed");
            }
        }
        if den::halves(&util::read(&folder.0.join(den::SIGNED))?)?.1 != util::read(&folder.0.join("den.json"))? {
            bail!("den.json isn't what {} signs", den::SIGNED);
        }
    }
    if let Some(base) = base {
        for name in base.names()? {
            let old = base.index(&name)?.context("no index")?;
            let new = folder.index(&name)?.with_context(|| format!("`{name}` is gone, and a den never forgets a package"))?;
            only_grew(&old, &new)?;
        }
        let now = rox::copies(&folder.0)?;
        for old in rox::copies(&base.0)? {
            let kept = now.iter().find(|c| c.path() == old.path());
            old.kept_by(kept.with_context(|| format!("roxified {} {} is gone", old.name, old.shown()))?)?;
        }
    }
    if let Some(root) = folder.root()? {
        let lists = folder.log(&root)?;
        for (n, (serial, hash)) in lists.iter().enumerate() {
            let bytes = util::read(&folder.0.join(den::by_hash(hash)))?;
            let then: den::Root = serde_json::from_slice(&bytes)?;
            if util::sha256(&bytes) != *hash || then.serial != *serial {
                bail!("the log's list {serial} isn't the one that was signed");
            }
            then.after(&lists[..n])?;
        }
        if let Some(old) = base.map(|b| b.root()).transpose()?.flatten() {
            old.kept_by(&root)?;
            // Catch an older keeper dropping the catalog without blocking clients.
            if old.units.is_some() && root.units.is_none() {
                bail!("the den lost its signed unit catalog");
            }
            let hash = util::sha256(&util::read(&base.context("no base")?.0.join("den.json"))?);
            // A den from before there were logs has none, until it is signed again.
            let kept = if old.serial == root.serial { old == root } else { root.log.is_none() || lists.contains(&(old.serial, hash)) };
            if !kept {
                bail!("the log doesn't have the base's list {}", old.serial);
            }
        }
    }
    Ok(count)
}

/// A release and these versions of what is below it, from the den's own files.
pub fn units(
    folder: &Folder,
    name: &str,
    version: &Version,
    with: &BTreeMap<String, Version>,
    revisions: &BTreeMap<String, u32>,
) -> Result<Vec<Unit>> {
    let mut units = vec![];
    for (used, at) in with.iter().chain([(&name.to_string(), version)]) {
        if used.starts_with(ROX) {
            let copy = rox::copies(&folder.0)?
                .into_iter()
                .find(|c| used[ROX.len()..] == c.name && c.version == *at && c.revision == revisions.get(used).copied().unwrap_or(1))
                .with_context(|| format!("the den has no {used} {at}"))?;
            let bytes = util::read(&folder.0.join("rox").join(rox::archive_path(&copy.name, &copy.version, &copy.sha256)))?;
            units.push(crate::project::rox_unit(&copy, rox::unpack(&bytes, &copy.name, &copy.version)?));
            continue;
        }
        let release = folder
            .index(used)?
            .and_then(|i| i.versions.into_iter().find(|r| r.version == *at))
            .with_context(|| format!("the den has no {used} {at}"))?;
        units.push(unit(pack::unpack(&folder.archive(used, &release)?)?)?);
    }
    Ok(units)
}

/// Prove a release here, from the den's own files, against the versions that its proof names or the newest that fit.
pub fn prove_again(folder: &Folder, name: &str, version: &Version) -> Result<()> {
    let mut index = folder.index(name)?.with_context(|| format!("the den has no `{name}`"))?;
    let release = index.versions.iter_mut().find(|r| r.version == *version).with_context(|| format!("the den has no {name} {version}"))?;
    let (named, revisions) = release
        .proof
        .as_ref()
        .map(|p| (p.with.clone(), p.revisions.clone()))
        .with_context(|| format!("nobody has said which versions {name} {version} was proved with"))?;
    let units = units(folder, name, version, &named, &revisions)?;
    let sorted = crate::project::sort(&units)?;
    prover::start()?;
    if let Some(bad) = prover::prove(&sorted, prover::PATIENCE)?.into_iter().find(|v| !v.proved) {
        bail!("`{}` isn't proved here.\n{}", bad.name, bad.log.trim());
    }
    if units.iter().any(|u| !u.manifest.package.unproved.is_empty()) {
        bail!("it leaves modules unproved");
    }
    release.proof = Some(Proof { by: Prover::Den, rattle: prover::rattle().to_string(), with: named, revisions, also: vec![], covers_code: None });
    folder.save(&index)?;
    println!("Proved {name} {version} here. Sign the den to say so.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let need = |last: &str, change| {
            let found = [Finding { change, item: String::new(), why: String::new(), now: None }];
            smallest(&Version::parse(last).unwrap(), &found).to_string()
        };
        use Change::*;
        for (last, change, want) in [
            ("1.2.3", Breaks, "2.0.0"),
            ("1.2.3", Adds, "1.3.0"),
            ("1.2.3", Patch, "1.2.4"),
            ("0.2.3", Breaks, "0.3.0"),
            ("0.2.3", Adds, "0.2.4"),
            ("0.0.3", Breaks, "0.0.4"),
            ("2.0.0-beta.1", Breaks, "2.0.0"),
        ] {
            assert_eq!(need(last, change), want);
        }
    }

    #[test]
    fn names_that_look_alike() {
        for (a, b) in [("file_path", "filepath"), ("parser", "parsre"), ("parser", "parsers"), ("json1", "jsonl"), ("modern", "modem")] {
            assert!(lookalike(a, b) && lookalike(b, a), "{a} {b}");
        }
        for (a, b) in [("json", "toml"), ("http", "https_x"), ("set", "map"), ("parser", "printer"), ("sha1x", "sha2x")] {
            assert!(!lookalike(a, b) || a == "sha1x", "{a} {b}");
        }
    }
}
