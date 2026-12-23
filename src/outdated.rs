//! `rat outdated`: what newer releases there are, and who or what holds each back.
use crate::den::Release;
use crate::manifest::ROX;
use crate::project::{Mode, Project};
use crate::{count, util};
use anyhow::{Context, Result};
use semver::{Version, VersionReq};
use serde_json::json;
use std::collections::BTreeMap;

struct Row {
    name: String,
    has: Version,
    yanked: bool,
    /// The newest that every requirement allows and that is old enough.
    fits: Option<Version>,
    newest: Option<Version>,
    /// Why the newest isn't the one that fits.
    held: Vec<String>,
    /// A better copy of the same version, for a crate that Rox changed.
    revision: Option<u32>,
}

pub fn run(project: &Project, as_json: bool) -> Result<()> {
    let lock = project.settle(Mode::Locked, &[])?;
    let mut client = project.client()?;
    // Who wants what.
    let mut wanted: BTreeMap<String, Vec<(String, VersionReq)>> = BTreeMap::new();
    let members: Vec<_> = project.members.iter().collect();
    for unit in project.units(&lock, &members, true)? {
        let own = project.members.iter().any(|m| m.name() == unit.name);
        let theirs = unit.manifest.dependencies.iter().chain(unit.manifest.dev_dependencies.iter().filter(|_| own));
        for (name, dep) in theirs {
            wanted.entry(dep.key(name)).or_default().push((unit.name.clone(), dep.req()));
        }
    }
    let mut rows = vec![];
    for package in lock.packages.iter().filter(|p| ["den", "rox"].contains(&p.source.as_str())) {
        let (name, has) = (&package.name, &package.version);
        let (mut releases, mut revision): (Vec<Release>, _) = (vec![], None);
        if let Some(copy) = name.strip_prefix(ROX) {
            let all = client.revisions(copy)?;
            let ours = all.iter().find(|c| c.sha256 == package.sha256).with_context(|| format!("the den doesn't list {name} {has}"))?;
            for (used, req) in &ours.dependencies {
                wanted.entry(format!("{ROX}{used}")).or_default().push((name.clone(), req.clone()));
            }
            let better = all.iter().filter(|c| c.version == *has && c.yanked.is_none() && c.unfit.is_none() && c.revision > ours.revision);
            revision = better.map(|c| c.revision).max();
            // What Rattle can't compile is no news for a Rattle project.
            releases.extend(all.iter().filter(|c| c.unfit.is_none() || c.sha256 == package.sha256).map(|c| c.release()));
        } else {
            releases = client.index(name)?.with_context(|| format!("the den has no package `{name}`"))?.versions;
        }
        let yanked = releases.iter().any(|r| r.sha256 == package.sha256 && r.yanked.is_some());
        rows.push((name, has, yanked, releases, revision));
    }
    let policy = &project.policy;
    let mut found = vec![];
    for (name, has, yanked, mut releases, revision) in rows {
        releases.retain(|r| r.version > *has && r.yanked.is_none() && (r.version.pre.is_empty() || !has.pre.is_empty()));
        releases.sort_by(|a, b| (&a.version, a.published).cmp(&(&b.version, b.published)));
        let limit = if policy.no_cooldown.contains(name) { 0 } else { policy.cooldown_hours * 3600 };
        let asks = wanted.get(name).map_or(&[][..], |w| w);
        let against = |r: &Release| -> Vec<String> {
            let mut why: Vec<String> =
                asks.iter().filter(|(_, req)| !req.matches(&r.version)).map(|(who, req)| format!("{who} wants {req}")).collect();
            let age = util::now().saturating_sub(r.published);
            if age < limit {
                why.push(format!("it is {} old, and this project waits {} h", util::age(age), policy.cooldown_hours));
            }
            why
        };
        let fits = releases.iter().rev().find(|r| against(r).is_empty()).map(|r| r.version.clone());
        let newest = releases.last();
        if newest.is_some() || yanked || revision.is_some() {
            found.push(Row {
                name: name.clone(),
                has: has.clone(),
                yanked,
                fits,
                held: newest.map_or(vec![], against),
                newest: newest.map(|r| r.version.clone()),
                revision,
            });
        }
    }
    if as_json {
        let list: Vec<_> = found
            .iter()
            .map(|r| json!({"name": r.name, "version": r.has, "yanked": r.yanked, "fits": r.fits, "newest": r.newest, "held": r.held, "revision": r.revision}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    for r in &found {
        println!("{} {}{}", r.name, r.has, if r.yanked { ", which was yanked" } else { "" });
        if let Some(fits) = &r.fits {
            println!("  {fits} fits");
        }
        if let Some(newest) = r.newest.as_ref().filter(|_| !r.held.is_empty()) {
            println!("  {newest} is out, but {}", r.held.join(", and "));
        }
        if let Some(n) = r.revision {
            println!("  revision {n} is a better copy of the same version");
        }
    }
    let ready = found.iter().filter(|r| r.fits.is_some() || r.revision.is_some()).count();
    match (found.len(), ready) {
        (0, _) => println!(
            "All {} from the den are the newest",
            count(lock.packages.iter().filter(|p| ["den", "rox"].contains(&p.source.as_str())).count(), "package")
        ),
        (_, 0) => {}
        _ => println!("\n`rat update` moves to what fits. `rat diff NAME OLD NEW` shows what changed in the contracts."),
    }
    Ok(())
}
