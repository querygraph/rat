//! `rat outdated`: what newer releases there are, and who or what holds each back. The resolver says what fits, so
//! that `rat update` can't say otherwise.
use crate::den::Release;
use crate::manifest::ROX;
use crate::project::{Locked, Mode, Project};
use crate::said::say;
use crate::{count, util};
use anyhow::{Context, Result, bail};
use semver::Version;
use serde_json::json;

struct Row {
    name: String,
    has: Version,
    yanked: bool,
    /// What `rat update` would take, if it is newer.
    fits: Option<Version>,
    /// The newest of all, if it is newer than that.
    newest: Option<Version>,
    held: Vec<String>,
    /// A better copy of the same version, for a crate that Rox changed.
    revision: Option<u32>,
}

fn from_den(package: &&Locked) -> bool {
    ["den", "rox"].contains(&package.source.as_str())
}

pub fn run(project: &Project, as_json: bool) -> Result<()> {
    let lock = project.settle(Mode::Locked, &[])?;
    let packages: Vec<&Locked> = lock.packages.iter().filter(from_den).collect();
    let (mut found, mut trouble) = (vec![], None);
    if !packages.is_empty() {
        let mut client = project.client()?;
        client.taste.had = packages.iter().map(|p| p.sha256.clone()).collect();
        let (picked, mut asks) = project.newest(&mut client)?;
        let picked = picked.unwrap_or_else(|error| {
            trouble = Some(error.to_string());
            Default::default()
        });
        let mut all: Vec<Vec<Release>> = vec![];
        for package in &packages {
            let name = &package.name;
            let releases = match name.strip_prefix(ROX) {
                // What Rattle can't compile is no news for a Rattle project.
                Some(copy) => {
                    client.revisions(copy)?.iter().filter(|c| c.unfit.is_none() || c.sha256 == package.sha256).map(|c| c.release()).collect()
                }
                None => client.index(name)?.with_context(|| format!("the den has no package `{name}`"))?.versions,
            };
            let ours = releases.iter().find(|r| r.sha256 == package.sha256);
            let ours = ours.with_context(|| format!("the den doesn't list {name} {}", package.version))?;
            asks.extend(ours.dependencies.iter().map(|(used, req)| (name.clone(), used.clone(), req.clone())));
            all.push(releases);
        }
        let policy = &project.policy;
        for (package, releases) in packages.iter().zip(&all) {
            let (name, has) = (&package.name, &package.version);
            let yanked = releases.iter().any(|r| r.sha256 == package.sha256 && r.yanked.is_some());
            let fits = picked.get(name).filter(|v| *v > has).cloned();
            let best = fits.as_ref().unwrap_or(has);
            let later = releases.iter().filter(|r| r.version > *best && r.yanked.is_none() && (r.version.pre.is_empty() || !best.pre.is_empty()));
            let newest = later.max_by_key(|r| &r.version);
            let mut held = vec![];
            if let Some(r) = newest {
                let against = asks.iter().filter(|(_, what, req)| what == name && !req.matches(&r.version));
                held.extend(against.map(|(who, _, req)| format!("{who} wants {req}")));
                let age = util::now().saturating_sub(r.published);
                if age < policy.cooldown_hours * 3600 && !policy.no_cooldown.contains(name) {
                    held.push(format!("it is {} old, and this project waits {} h", util::age(age), policy.cooldown_hours));
                }
                if held.is_empty() {
                    held.push(
                        if trouble.is_some() { "no set of versions fits together now" } else { "something that it uses doesn't fit here" }.into(),
                    );
                }
            }
            // The client has no copies to keep, so it takes the one that `rat update` would.
            let revision = match name.strip_prefix(ROX).filter(|_| fits.is_none()) {
                Some(copy) => Some(client.copy(copy, has)?).filter(|c| c.sha256 != package.sha256).map(|c| c.revision),
                None => None,
            };
            if fits.is_some() || newest.is_some() || yanked || revision.is_some() {
                found.push(Row { name: name.clone(), has: has.clone(), yanked, fits, newest: newest.map(|r| r.version.clone()), held, revision });
            }
        }
    }
    if as_json {
        let list: Vec<_> = found
            .iter()
            .map(|r| json!({"name": r.name, "version": r.has, "yanked": r.yanked, "fits": r.fits, "newest": r.newest, "held": r.held, "revision": r.revision}))
            .collect();
        say("outdated-1", json!({"packages": list, "trouble": trouble}))?;
        return trouble.map_or(Ok(()), |why| bail!("`rat update` can't move: {why}"));
    }
    for r in &found {
        println!("{} {}{}", r.name, r.has, if r.yanked { ", which was yanked" } else { "" });
        if let Some(fits) = &r.fits {
            println!("  {fits} fits");
        }
        if let Some(newest) = &r.newest {
            println!("  {newest} is out, but {}", r.held.join(", and "));
        }
        if let Some(n) = r.revision {
            println!("  revision {n} of the same version fits");
        }
    }
    if let Some(why) = &trouble {
        bail!("`rat update` can't move: {why}");
    }
    let ready = found.iter().filter(|r| r.fits.is_some() || r.revision.is_some()).count();
    match (found.len(), ready) {
        (0, _) if packages.len() == 1 => println!("The 1 package from the den is the newest"),
        (0, _) => println!("All {} from the den are the newest", count(packages.len(), "package")),
        (_, 0) => {}
        _ => println!("\n`rat update` moves to what fits. `rat diff NAME OLD NEW` shows what changed in the contracts."),
    }
    Ok(())
}
