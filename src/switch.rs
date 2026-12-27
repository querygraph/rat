//! `rat opam`: the den's OCaml packages in an opam switch. opam checks an archive against its own file and nobody's signature, so
//! rat holds what is installed against the list that the den signed.
use crate::den::{Client, HOME};
use crate::opam::{File, Source, is_name};
use crate::said::{found, say};
use crate::shelf;
use crate::vox::{self, CHANGED, Kind, NEW, Release, Vox};
use crate::{count, util};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

/// How opam calls the den's two repositories.
const NAMES: [(&str, &str); 2] = [("den", NEW), ("den-vox", CHANGED)];

pub struct Asked {
    pub check: bool,
    pub remove: bool,
    /// Also the changed copies.
    pub copies: bool,
    pub json: bool,
}

/// What a switch, or a lock for one, has of a package that the den knows.
struct Found {
    name: String,
    version: String,
    state: State,
    /// `12 of 20 functions proved`
    note: String,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    /// It was built from the very files that the den's report is about.
    Same,
    /// opam built it from other files or with other commands, or it only has the name of a package that this den had first.
    Other,
    /// opam's file names the archive only by MD5, or not at all.
    Unsure,
    /// The den knows the package, and not this version of it.
    Unknown,
    /// It is in the project's lock and not installed, so nothing says which files it will be.
    Absent,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            State::Same => "same",
            State::Other => "other",
            State::Unsure => "unsure",
            State::Unknown => "unknown",
            State::Absent => "absent",
        }
    }
}

fn opam(args: &[&str]) -> Result<String> {
    let done = Command::new("opam").args(args).output().context("rat needs `opam` for this")?;
    if !done.status.success() {
        bail!("opam {}: {}", args.join(" "), String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(String::from_utf8(done.stdout)?.trim().to_string())
}

/// The packages in this switch, with the folders that say what each was built from.
fn installed() -> Result<BTreeMap<String, (String, PathBuf)>> {
    let folder = PathBuf::from(opam(&["var", "prefix"])?).join(".opam-switch/packages");
    let mut all = BTreeMap::new();
    for entry in std::fs::read_dir(&folder).with_context(|| format!("can't read {}", folder.display()))? {
        let entry = entry?;
        let title = entry.file_name().to_string_lossy().into_owned();
        // A name has no dot, and a version may have some.
        if let Some((name, version)) = title.split_once('.').filter(|(n, _)| is_name(n)) {
            all.insert(name.to_string(), (version.to_string(), entry.path()));
        }
    }
    Ok(all)
}

/// The versions in the project's lock files, which `opam lock` writes and a project commits.
fn locked() -> Result<BTreeMap<String, String>> {
    let mut all = BTreeMap::new();
    for entry in std::fs::read_dir(".")?.flatten() {
        if !entry.file_name().to_string_lossy().ends_with(".opam.locked") {
            continue;
        }
        let text = String::from_utf8(util::read(&entry.path())?).with_context(|| format!("{} isn't text", entry.path().display()))?;
        let file = File::parse(&text).with_context(|| format!("in {}", entry.path().display()))?;
        all.extend(file.exact_dependencies());
    }
    Ok(all)
}

/// Whether opam built it from the parts that a report is about. Each file has to have a hash that tells, in the same order.
fn compare(release: &Release, sources: &[Source]) -> State {
    let hash = |source: &Source, kind: &str| source.checksums.iter().find_map(|c| c.strip_prefix(kind).map(str::to_lowercase));
    if release.parts.len() != sources.len() {
        return State::Other;
    }
    let mut state = State::Same;
    for (part, source) in release.parts.iter().zip(sources) {
        let known = [(hash(source, "sha256="), &part.sha256), (hash(source, "sha512="), &part.sha512)];
        let known: Vec<bool> = known.iter().filter_map(|(has, want)| has.as_ref().map(|h| h == *want)).collect();
        if known.contains(&false) {
            return State::Other;
        }
        if known.is_empty() {
            state = State::Unsure;
        }
    }
    state
}

fn look(client: &mut Client) -> Result<Vec<Found>> {
    let (switch, mut wanted) = (installed()?, locked()?);
    let known: Vec<String> = client.root()?.vox.keys().cloned().collect();
    // The lock is what the project asks for. Without one, it is all that the switch has.
    if wanted.is_empty() {
        wanted = switch.iter().map(|(name, (version, _))| (name.clone(), version.clone())).collect();
    }
    let mut found = vec![];
    for name in known {
        let Some(version) = wanted.get(&name) else { continue };
        let index = shelf::fetch::<Vox>(client, &name)?.context("no index")?;
        let release = index.versions.iter().find(|r| r.version.to_string() == *version);
        let place = switch.get(&name).filter(|(has, _)| has == version);
        let state = match (release, place) {
            // Somebody else has the name too, or a copy says that it is from this den and isn't.
            (None, _) if index.versions.iter().any(|r| r.kind == Kind::New) || vox::is_copy(version) => State::Other,
            (None, _) => State::Unknown,
            (Some(_), None) => State::Absent,
            (Some(release), Some((_, folder))) => {
                let text = String::from_utf8(util::read(&folder.join("opam"))?).with_context(|| format!("the opam file of {name} isn't text"))?;
                let has = File::parse(&text).with_context(|| format!("in the opam file of {name}"))?;
                // The den has the opam file only of what it serves itself. opam's own repository can change those of all others.
                let signed = vox::opam_file(client, release)?;
                match signed.map(|text| File::parse(&text)).transpose()? {
                    Some(signed) if signed.runs() != has.runs() => State::Other,
                    _ => compare(release, &has.sources().with_context(|| format!("in the opam file of {name}"))?),
                }
            }
        };
        let note = release.map(|r| vox::latest(client, &name, r).map(|report| report.note())).transpose()?.unwrap_or_default();
        found.push(Found { name, version: version.clone(), state, note });
    }
    Ok(found)
}

pub fn run(mut client: Client, asked: &Asked) -> Result<()> {
    if asked.remove {
        for (name, _) in NAMES {
            if selected()?.iter().any(|n| n == name) {
                opam(&["repository", "remove", name, "--this-switch"])?;
                println!("Took the repository `{name}` out of this switch. What is installed stays.");
            }
        }
        return Ok(());
    }
    if !asked.check {
        let mut served = [false; 2];
        for name in client.root()?.vox.keys().cloned().collect::<Vec<_>>() {
            for release in shelf::fetch::<Vox>(&mut client, &name)?.context("no index")?.versions {
                served[0] |= release.kind == Kind::New;
                served[1] |= release.kind == Kind::Changed;
            }
        }
        let has = selected()?;
        for ((name, place), served) in NAMES.into_iter().zip(served) {
            if served && (place == NEW || asked.copies) && !has.iter().any(|n| n == name) {
                // Behind all others, so that nothing here stands in front of a package of the same version.
                opam(&["repository", "add", name, &format!("{HOME}/{place}"), "--this-switch", "--rank=-1"])?;
                if !asked.json {
                    println!("Added {HOME}/{place} to this switch, as `{name}`");
                }
            }
        }
    }
    let found = look(&mut client)?;
    let wrong = found.iter().filter(|f| matches!(f.state, State::Other | State::Unsure)).count();
    if asked.json {
        let list: Vec<_> = found.iter().map(|f| json!({"name": f.name, "version": f.version, "state": f.state.word(), "note": f.note})).collect();
        say("opam-1", json!({"packages": list}))?;
    } else {
        for f in &found {
            let what = match f.state {
                State::Same => f.note.clone(),
                State::Other => "this isn't what the den signed, so the den's report isn't about it".into(),
                State::Unsure => format!("{}, if it is the same package: opam's file has no sha256 or sha512 of it", f.note),
                State::Unknown => "the den has reports only about other versions".into(),
                State::Absent => format!("{}. It isn't installed", f.note),
            };
            println!("{} {}: {what}", f.name, f.version);
        }
        if found.is_empty() {
            println!("The den knows none of the packages here");
        }
    }
    if asked.check && wrong > 0 {
        found!("nothing says that {} here {} what the den signed", count(wrong, "package"), if wrong == 1 { "is" } else { "are" });
    }
    Ok(())
}

/// The names of the repositories that this switch uses.
fn selected() -> Result<Vec<String>> {
    Ok(opam(&["repository", "list", "--short", "--this-switch"])?.split_whitespace().map(str::to_string).collect())
}
