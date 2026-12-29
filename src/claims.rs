//! `rat claims`: have the claims of a project in several languages checked, and keep the evidence.
//!
//! A project says in `rox.toml` which functions it has and what is claimed about them. An engine for each language answers the
//! claims. rat makes the snapshot that they read, starts them, takes every digest itself and writes `evidence.json`.
//!
//! Every claim gets a run of its own, and the folder that its engine wrote is kept whole. So a claim can be kept or repeated by
//! itself. A replay makes the record again from nothing, and it holds only if that gives the same record.
mod engine;
mod rule;
mod snapshot;

use crate::util;
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use engine::{Engines, Turn};
use rule::{Claim, Evidence, MANIFEST, Part, Project};
use serde::Serialize;
use snapshot::Snapshot;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const RECORD: &str = "evidence.json";

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    /// Answer the claims, and keep the answers whose files and tools are the same as before
    Check,
    /// Answer all of them anew
    Prove,
    /// Make saved evidence again, and say whether it still holds
    Replay,
}

pub struct Asked<'a> {
    pub operation: Operation,
    pub project: &'a Path,
    pub claims: &'a [String],
    pub overlay: Option<&'a Path>,
    pub out: &'a Path,
    pub json: bool,
}

/// Why there is no answer, or none that still holds.
#[derive(Debug, Serialize)]
struct Problem {
    what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    claims: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Serialize)]
struct Step {
    name: String,
    run: &'static str,
}

#[derive(Serialize)]
struct Pointer {
    path: &'static str,
    sha256: String,
}

#[derive(Serialize)]
struct Report {
    format: &'static str,
    operation: Operation,
    selection: Vec<String>,
    evidence: Option<Pointer>,
    exit: u8,
    claims: Vec<Step>,
    problems: Vec<Problem>,
}

/// The same trouble with one file can touch several claims.
#[derive(Default)]
struct Problems(BTreeMap<(&'static str, String), Vec<String>>);

impl Problems {
    fn add(&mut self, claim: &str, found: Vec<(&'static str, String)>) {
        for each in found {
            self.0.entry(each).or_default().push(claim.into());
        }
    }

    /// The likely causes first: a file or a tool that changed also changes what comes out.
    fn list(self) -> Vec<Problem> {
        let mut all: Vec<_> = self.0.into_iter().collect();
        all.sort_by_key(|((what, _), _)| ["stale", "tool", "missing", "damaged", "differs"].iter().position(|w| w == what));
        all.into_iter().map(|((what, path), claims)| Problem { what: what.into(), path: Some(path), claims, message: None }).collect()
    }
}

/// A folder with the evidence, and where its files are now.
struct Saved {
    dir: PathBuf,
    sha256: String,
    text: Vec<u8>,
    parts: Vec<Part>,
}

impl Saved {
    fn read(dir: &Path) -> Result<Saved> {
        let text = snapshot::regular(dir, RECORD)?.with_context(|| format!("there is no {RECORD} in {}", dir.display()))?;
        let parts = Evidence::read(&text)?.parts()?;
        Ok(Saved { dir: dir.into(), sha256: util::sha256(&text), text, parts })
    }

    fn part(&self, claim: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.row.name == claim)
    }

    /// What of a claim's evidence isn't as it was: the files of the project, and those kept beside the record.
    fn stale(&self, part: &Part, snapshot: &Snapshot) -> Vec<(&'static str, String)> {
        let mut found = vec![];
        for (path, input) in part.inputs.iter().filter(|(path, _)| !path.contains(':')) {
            if snapshot.identify(input).as_ref().ok() != Some(input) {
                found.push(("stale", path.clone()));
            }
        }
        for (path, sha256) in &part.artifacts {
            match snapshot::regular(&self.dir, path) {
                Ok(Some(bytes)) if util::sha256(&bytes) == *sha256 => (),
                Ok(None) => found.push(("missing", path.clone())),
                _ => found.push(("damaged", path.clone())),
            }
        }
        found
    }
}

/// An absolute path, also of a folder that isn't there yet.
fn place(path: &Path) -> Result<PathBuf> {
    if let Ok(real) = path.canonicalize() {
        return Ok(real);
    }
    let name = path.file_name().with_context(|| format!("{} doesn't name a folder", path.display()))?;
    let above = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    Ok(above.canonicalize().with_context(|| format!("there is no folder {}", above.display()))?.join(name))
}

/// Everything in a folder has to come from rat before rat replaces it.
fn replaceable(out: &Path) -> Result<()> {
    if !out.exists() || out.read_dir().with_context(|| format!("{} isn't a folder", out.display()))?.next().is_none() {
        return Ok(());
    }
    let hint = || format!("rat won't write over {}. Choose a new folder", out.display());
    let record = Evidence::read(&snapshot::regular(out, RECORD).with_context(hint)?.with_context(hint)?).with_context(hint)?;
    let known: BTreeSet<_> = record.artifacts.iter().map(|a| a.path.as_str()).chain([RECORD]).collect();
    if let Some(other) = snapshot::files(out)?.keys().find(|name| !known.contains(name.as_str())) {
        bail!("{}, since rat didn't write its {other}", hint());
    }
    Ok(())
}

struct Job<'a> {
    asked: &'a Asked<'a>,
    project: Project,
    snapshot: Snapshot,
    engines: Engines,
    turn: Turn,
    out: PathBuf,
}

/// The answers, how each came about, and where the files are that belong to them.
#[derive(Default)]
struct Answers {
    parts: Vec<Part>,
    steps: Vec<Step>,
    files: BTreeMap<String, PathBuf>,
    problems: Problems,
}

impl Job<'_> {
    fn answers(&mut self, chosen: &[Claim], saved: Option<&Saved>) -> Result<Answers> {
        let mut all = Answers::default();
        let replay = self.asked.operation == Operation::Replay;
        // What is stale already is said at once, before any engine starts. Then nothing is known about the other claims.
        if let Some(saved) = saved.filter(|_| replay) {
            let found: Vec<_> = saved.parts.iter().map(|part| (&part.row.name, saved.stale(part, &self.snapshot))).collect();
            if found.iter().any(|(_, stale)| !stale.is_empty()) {
                for (name, stale) in found {
                    all.steps.push(Step { name: name.clone(), run: if stale.is_empty() { "not_run" } else { "stale" } });
                    all.problems.add(name, stale);
                }
                return Ok(all);
            }
        }
        for claim in chosen {
            let old = saved.and_then(|s| Some((s, s.part(&claim.name)?)));
            let mut run = if replay { "replayed" } else { "fresh" };
            if let Some((saved, part)) = old.filter(|_| self.asked.operation == Operation::Check)
                && saved.stale(part, &self.snapshot).is_empty()
                && rule::accept(&self.project, claim, part.row.clone()).is_ok()
                && self.engines.same(&self.project, claim, part, &self.out)
            {
                all.files.extend(part.artifacts.keys().map(|path| (path.clone(), saved.dir.join(path))));
                all.parts.push(part.clone());
                all.steps.push(Step { name: claim.name.clone(), run: "reused" });
                continue;
            }
            let from = replay.then_some(self.out.as_path());
            let (part, files) = self
                .engines
                .answer(&self.project, claim, &self.snapshot, &self.turn, from)
                .with_context(|| format!("no answer to `{}`", claim.name))?;
            if let (true, Some((_, old))) = (replay, old) {
                let found = rule::differences(old, &part);
                if !found.is_empty() {
                    all.problems.add(&claim.name, found);
                    run = "stale";
                }
            }
            all.files.extend(files);
            all.parts.push(part);
            all.steps.push(Step { name: claim.name.clone(), run });
        }
        Ok(all)
    }

    /// The new evidence takes the place of the old in one step. A reader finds the one or the other.
    fn write(&self, record: &str, files: &BTreeMap<String, PathBuf>) -> Result<()> {
        let above = self.out.parent().context("the evidence can't be the root folder")?;
        let made = tempfile::Builder::new().prefix(".rat-claims-").tempdir_in(above)?;
        let (new, old) = (made.path().join("new"), made.path().join("old"));
        std::fs::create_dir(&new)?;
        for (name, from) in files {
            util::write(&new.join(name), &util::read(from)?)?;
        }
        util::write(&new.join(RECORD), record.as_bytes())?;
        self.turn.still()?;
        replaceable(&self.out)?;
        if self.out.exists() {
            std::fs::rename(&self.out, &old)?;
        }
        if let Err(error) = std::fs::rename(&new, &self.out) {
            if old.exists() {
                std::fs::rename(&old, &self.out)?;
            }
            return Err(error).with_context(|| format!("can't write {}", self.out.display()));
        }
        Ok(())
    }
}

fn answer(asked: &Asked, selection: &mut Vec<String>) -> Result<(Report, Vec<Part>)> {
    let root =
        asked.project.canonicalize().ok().filter(|p| p.is_dir()).with_context(|| format!("there is no project in {}", asked.project.display()))?;
    let overlay = asked
        .overlay
        .map(|dir| dir.canonicalize().ok().filter(|p| p.is_dir()).with_context(|| format!("there is no folder {}", dir.display())))
        .transpose()?;
    let out = place(asked.out)?;
    for other in std::iter::once(&root).chain(&overlay) {
        ensure!(!out.starts_with(other) && !other.starts_with(&out), "the evidence has to lie outside the project and what lies over it");
    }
    let turn = Turn::take(&root, overlay.as_deref())?;
    let snapshot = Snapshot::take(&root, overlay.as_deref())?;
    let manifest = snapshot::regular(&snapshot.clean, MANIFEST)?.with_context(|| format!("the project has no {MANIFEST}"))?;
    let project = Project::read(std::str::from_utf8(&manifest).with_context(|| format!("{MANIFEST} isn't UTF-8"))?)?;
    let chosen: Vec<Claim> = project.select(asked.claims)?.into_iter().cloned().collect();
    *selection = chosen.iter().map(|c| c.name.clone()).collect();

    let replay = asked.operation == Operation::Replay;
    let saved = match asked.operation {
        Operation::Replay => {
            let saved = Saved::read(&out)?;
            ensure!(saved.parts.iter().map(|p| &p.row.name).eq(selection.iter()), "the saved evidence is about another selection of claims");
            Some(saved)
        }
        // Evidence that can't be read answers nothing, so the claims are answered anew.
        Operation::Check => Saved::read(&out).ok(),
        Operation::Prove => None,
    };
    if !replay {
        replaceable(&out)?;
    }
    let mut job = Job { asked, project, snapshot, engines: Engines::read()?, turn, out };
    let mut all = job.answers(&chosen, saved.as_ref())?;
    job.turn.still()?;
    let verdicts: Vec<_> = all.parts.iter().map(|p| p.row.verdict).collect();
    let whole = all.parts.len() == chosen.len();
    let sha256 = match &saved {
        Some(saved) if replay => {
            if whole && all.problems.0.is_empty() && Evidence::of(&all.parts)?.text()?.as_bytes() != saved.text {
                all.problems.add("", vec![("differs", RECORD.into())]);
            }
            saved.sha256.clone()
        }
        _ => {
            let record = Evidence::of(&all.parts)?.text()?;
            job.write(&record, &all.files)?;
            job.engines.remember(&job.out)?;
            util::sha256(record.as_bytes())
        }
    };
    let mut problems = all.problems.list();
    for problem in &mut problems {
        if problem.claims == [""] {
            problem.claims.clone_from(selection);
        }
    }
    let exit = if problems.is_empty() { rule::exit(verdicts) } else { 2 };
    let evidence = Some(Pointer { path: RECORD, sha256 });
    let report =
        Report { format: "rat-claims-1", operation: asked.operation, selection: selection.clone(), evidence, exit, claims: all.steps, problems };
    Ok((report, all.parts))
}

fn tell(report: &Report, parts: &[Part]) {
    for step in &report.claims {
        // A verdict that doesn't hold any more isn't repeated.
        let part = parts.iter().find(|p| p.row.name == step.name).filter(|_| step.run != "stale");
        let Some(row) = part.map(|p| &p.row) else {
            println!("{}  {}", step.run.replace('_', " "), step.name);
            continue;
        };
        let line = row.source.line.map(|n| format!(":{n}")).unwrap_or_default();
        println!("{}  {}  ({})  {}{line}\n  {}", row.verdict.word(), row.name, step.run, row.source.file, row.statement);
        for why in row.why.iter().filter_map(|w| w["message"].as_str()) {
            println!("  {why}");
        }
    }
    for problem in &report.problems {
        println!("{}: {}  ({})", problem.what, problem.path.as_deref().unwrap_or_default(), problem.claims.join(", "));
    }
}

/// Returns the exit status: 0 if all is proved, 1 if something was answered and isn't, 2 if an answer is missing or doesn't hold.
pub fn run(asked: &Asked) -> u8 {
    let mut selection = vec![];
    let (report, parts) = answer(asked, &mut selection).unwrap_or_else(|error| {
        let what = if error.is::<engine::Superseded>() || error.chain().any(|e| e.is::<engine::Superseded>()) { "superseded" } else { "no answer" };
        let problem = Problem { what: what.into(), path: None, claims: selection.clone(), message: Some(format!("{error:#}")) };
        if !asked.json {
            eprintln!("error: {error:#}");
        }
        let report = Report {
            format: "rat-claims-1",
            operation: asked.operation,
            selection,
            evidence: None,
            exit: 2,
            claims: vec![],
            problems: vec![problem],
        };
        (report, vec![])
    });
    if asked.json {
        println!("{}", serde_json::to_string_pretty(&report).expect("a report can always be written"));
    } else if report.evidence.is_some() {
        tell(&report, &parts);
    }
    report.exit
}
