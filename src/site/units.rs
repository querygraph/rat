//! Complete front-page inventory. A catalog includes the serial, never its own digest.
use super::{crate_row, proof, soundness};
use crate::blood::{self, Blood};
use crate::den::{self, Folder};
use crate::proofs::{Proofs, RATTLE};
use crate::shelf::{self, Language, Release};
use crate::soundness::Soundness;
use crate::{proving, rox, script, util};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;

pub const PLACE: &str = "assets/units.json";

#[derive(Serialize)]
struct Unit {
    kind: &'static str,
    name: String,
    version: String,
    description: String,
    state: &'static str,
    note: String,
    page: String,
    published: u64,
    checked: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dialect: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<u32>,
}

impl Unit {
    fn status(mut self, yanked: bool, failure: Option<&str>) -> Self {
        if yanked || failure.is_some() {
            self.state = "part";
            self.note = match (yanked, failure) {
                (true, Some(why)) => format!("All releases yanked · Latest check failed · {why}"),
                (_, Some(why)) => format!("Latest check failed · {why}"),
                _ => "All releases yanked".into(),
            };
        }
        self
    }
}

// Only the markup emitted by proof(), standing() and blood::note(). Remove
// our tags before unescaping the text, so a literal user string stays text.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

fn language<L: Language>(
    units: &mut Vec<Unit>,
    folder: &Folder,
    proofs: &Proofs,
    kind: &'static str,
    describe: impl Fn(&L::Release, &L::Report) -> (String, &'static str, String),
) -> Result<()> {
    for name in shelf::names::<L>(folder)? {
        let index = shelf::index::<L>(folder, &name)?.context("missing language index")?;
        let top = shelf::best(&index).or(index.versions.last()).context("empty language index")?;
        let version = top.version().to_string();
        let id = L::in_counts(&name);
        let last = proofs.counted(&id, &version).next_back();
        let (description, state, note) = describe(top, &shelf::newest::<L>(folder, proofs, &name, top)?.0);
        let page = format!("/{}/p/{name}.html", L::FOLDER);
        let unit = Unit {
            kind,
            name,
            version,
            description,
            state,
            note,
            page,
            published: top.published(),
            checked: last.map(|c| c.last),
            revision: None,
            dialect: None,
        };
        units.push(unit.status(top.yanked().is_some(), last.filter(|c| c.report.is_none()).map(|c| c.why.as_str())));
    }
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Catalog {
    format: &'static str,
    list: u64,
    units: Vec<Unit>,
}

impl Catalog {
    pub(crate) fn collect(folder: &Folder) -> Result<Self> {
        let proofs = Proofs::read(folder)?;
        let mut units = Vec::new();
        for name in folder.names()? {
            let index = folder.index(&name)?.context("missing scute index")?;
            let Some(top) = den::best(&index).or(index.versions.last()) else { continue };
            let last = proofs.last(&name, &top.version, RATTLE);
            let unit = Unit {
                kind: "scute",
                version: top.version.to_string(),
                description: top.description.clone(),
                state: if proving::holds(&name, top, &proofs) { "proved" } else { "part" },
                note: plain(&proving::standing(&name, top, &proofs, proof(&top.proof))),
                page: format!("/p/{name}.html"),
                published: top.published,
                checked: last.map(|c| c.last),
                revision: None,
                dialect: None,
                name,
            };
            units.push(unit.status(top.yanked.is_some(), None));
        }
        // Only one row per crate name, even when its origin changes between revisions.
        let mut latest = BTreeMap::new();
        let rank = |c: &rox::Copy| (c.yanked.is_none(), c.version.clone(), c.revision);
        for copy in rox::copies(&folder.0)? {
            if latest.get(&copy.name).is_none_or(|old| rank(&copy) > rank(old)) {
                latest.insert(copy.name.clone(), copy);
            }
        }
        for (name, top) in latest {
            let (section, note) = crate_row(&top);
            let unit = Unit {
                kind: if top.as_published() { "crate" } else { "roxie" },
                version: top.version.to_string(),
                description: top.description.clone(),
                state: ["proved", "part", "nothing", "macro"][section],
                note,
                page: format!("/c/{name}.html"),
                published: top.published,
                checked: None,
                revision: (top.revision > 1).then_some(top.revision),
                dialect: None,
                name,
            };
            units.push(unit.status(top.yanked.is_some(), None));
        }
        language::<Blood>(&mut units, folder, &proofs, "drop", |top, r| {
            (blood::about(top).into(), if blood::all_checked(r) { "checks" } else { "part" }, plain(&blood::note(r)))
        })?;
        language::<Soundness>(&mut units, folder, &proofs, "moxie", |top, r| {
            (top.description.clone(), if r.claims.is_empty() { "part" } else { "model" }, soundness::summary(r))
        })?;
        for name in script::names(folder)? {
            let index = script::index(folder, &name)?.context("missing script index")?;
            let top = index.best().or(index.versions.last()).context("empty script index")?;
            let unit = Unit {
                kind: "script",
                version: top.version.to_string(),
                description: top.description.clone(),
                state: "none",
                note: format!("rat script {name}@{} --dialect {}", top.version, top.dialect),
                page: format!("/{}", script::index_path(&name)),
                published: top.published,
                checked: None,
                revision: None,
                dialect: Some(top.dialect.clone()),
                name,
            };
            units.push(unit.status(top.yanked.is_some(), None));
        }
        units.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
        Ok(Self { format: "den-units-1", list: 0, units })
    }

    pub(crate) fn write(&mut self, folder: &Folder, list: u64) -> Result<String> {
        self.list = list;
        let bytes = den::pretty(self)?;
        util::write(&folder.0.join(PLACE), &bytes)?;
        Ok(util::sha256(&bytes))
    }
}

/// Check the served copy, not only the immutable object in by-hash.
pub(crate) fn check(folder: &Folder, root: &den::Root) -> Result<()> {
    if let Some(hash) = &root.units {
        // Before signing, the served catalog may still describe the last list
        // or already reflect pending edits from "den site". Neither is final.
        let mut current = folder.summary(root.serial, root.time)?;
        current.units.clone_from(&root.units);
        current.log.clone_from(&root.log);
        if &current != root {
            eprintln!("Unsigned changes in the den. Skipping the unit catalog check until signing.");
            return Ok(());
        }
        let bytes = util::read(&folder.0.join(PLACE))?;
        anyhow::ensure!(util::sha256(&bytes) == *hash, "assets/units.json differs from its signed digest");
        let mut catalog = Catalog::collect(folder)?;
        catalog.list = root.serial;
        anyhow::ensure!(den::pretty(&catalog)? == bytes, "catalog does not describe the signed list");
    }
    Ok(())
}
