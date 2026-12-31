//! The engines: how rat finds one, asks it, and turns what it wrote into a part of the evidence.
use super::rule::{Call, Claim, Input, Part, Project, Row, Unit, accept, exit, relative};
use super::snapshot::{self, Snapshot};
use crate::util;
use anyhow::{Context, Result, bail, ensure};
use grotto_verdicts::Verdict;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOOLCHAIN: &str = "toolchain:";
/// What an engine gets of the user's environment. All else it needs stands in the configuration, where it can be seen.
/// The two of Docker only say which Docker to ask. Without them an engine doesn't find one that the user's own shell does.
const PASSED: [&str; 7] = ["PATH", "HOME", "TMPDIR", "USER", "LANG", "DOCKER_HOST", "DOCKER_CONTEXT"];

/// A newer request for the same project ended this one.
#[derive(Debug)]
pub struct Superseded;

impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a newer request for the same project took over")
    }
}

impl std::error::Error for Superseded {}

/// Whose request is the newest for a project and what lies over it.
pub struct Turn {
    file: PathBuf,
    token: String,
}

impl Turn {
    pub fn take(root: &Path, overlay: Option<&Path>) -> Result<Turn> {
        let key = util::sha256(format!("{}\0{}", root.display(), overlay.map(|o| o.display().to_string()).unwrap_or_default()).as_bytes());
        let mut token = [0; 16];
        getrandom::fill(&mut token).ok().context("no random numbers")?;
        let turn = Turn { file: util::cache()?.join("claims/turns").join(key), token: util::hex(&token) };
        util::write(&turn.file, turn.token.as_bytes())?;
        Ok(turn)
    }

    fn mine(&self) -> bool {
        std::fs::read(&self.file).is_ok_and(|now| now == self.token.as_bytes())
    }

    pub fn still(&self) -> Result<()> {
        if self.mine() { Ok(()) } else { Err(Superseded.into()) }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.mine() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// What `engines.toml` says about one engine.
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    program: Option<PathBuf>,
    target: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Engine {
    name: String,
    program: PathBuf,
    sha256: String,
    target: Option<String>,
    env: BTreeMap<String, String>,
}

/// What this machine knows about the last run of an engine. It has absolute paths, so it stays out of the evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    setup: String,
    roots: BTreeMap<String, PathBuf>,
}

/// A model that Lox made of one unit in this run.
#[derive(Clone)]
struct Model {
    given: Value,
    inputs: BTreeMap<String, Input>,
    supplied: BTreeMap<String, String>,
    tools: BTreeMap<String, Value>,
    files: BTreeMap<String, PathBuf>,
    call: Call,
}

/// By the name that each file has in the evidence.
type Files = BTreeMap<String, PathBuf>;

/// What one run of an engine gave, compared with the snapshot.
struct Ran {
    answer: Answered,
    code: i32,
    out: PathBuf,
    inputs: BTreeMap<String, Input>,
    files: Files,
}

pub struct Engines {
    tools: BTreeMap<String, Tool>,
    found: BTreeMap<String, Engine>,
    models: BTreeMap<String, Model>,
    known: BTreeMap<String, Known>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answered {
    format: String,
    engine: String,
    version: String,
    inputs: Vec<Input>,
    tools: Vec<Value>,
    claims: Vec<Row>,
    model: Option<Made>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Made {
    unit: String,
    report: String,
    files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    format: String,
    exit: i32,
    roots: BTreeMap<String, PathBuf>,
    #[serde(rename = "changed")]
    _changed: Vec<String>,
}

fn which(program: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return program.canonicalize().ok().filter(|p| p.is_file());
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|dir| dir.join(program)).find(|p| p.is_file())?.canonicalize().ok()
}

fn last_lines(text: &str) -> String {
    let lines: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

fn stop(child: &mut std::process::Child) {
    let pid = child.id().to_string();
    let _ = Command::new("pkill").args(["-TERM", "-P", &pid]).status();
    let _ = Command::new("kill").args(["-TERM", &pid]).status();
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Start an engine in the snapshot and wait for it, unless a newer request comes.
fn start(engine: &Engine, request: &Path, out: &Path, snapshot: &Snapshot, turn: &Turn) -> Result<(i32, Line)> {
    let (said, wrong) = (out.with_extension("out"), out.with_extension("err"));
    let mut command = Command::new(&engine.program);
    command.env_clear().envs(PASSED.iter().filter_map(|name| Some((name, std::env::var_os(name)?)))).envs(&engine.env);
    command.arg("claims").arg(request).arg("--out").arg(out).current_dir(&snapshot.work).stdin(Stdio::null());
    command.stdout(std::fs::File::create(&said)?).stderr(std::fs::File::create(&wrong)?);
    let mut child = command.spawn().with_context(|| format!("can't start {}", engine.program.display()))?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if turn.still().is_err() {
            stop(&mut child);
            return Err(Superseded.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let wrong = String::from_utf8_lossy(&util::read(&wrong)?).into_owned();
    let code = status.code().with_context(|| format!("{} was stopped\n{}", engine.name, last_lines(&wrong)))?;
    ensure!(out.is_dir(), "{} ended with {code} and wrote nothing\n{}", engine.name, last_lines(&wrong));
    let line: Line = serde_json::from_slice(&util::read(&said)?)
        .with_context(|| format!("{} didn't say how its run went\n{}", engine.name, last_lines(&wrong)))?;
    ensure!(line.format == "engine-run-1" && line.exit == code && matches!(code, 0..=2), "{} contradicts its own exit status {code}", engine.name);
    Ok((code, line))
}

fn target_of(unit: &Unit, engine: &Engine) -> String {
    // Rattle reads Rust for this target on every machine. The others work for the machine that they run on.
    let own = || if unit.engine == "rox" { "x86_64-linux".into() } else { format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS) };
    unit.target.clone().or_else(|| engine.target.clone()).unwrap_or_else(own)
}

fn call(engine: &str, operation: &str, unit: &Unit, claims: Vec<String>, target: String) -> Call {
    Call { engine: engine.into(), operation: operation.into(), units: vec![unit.name.clone()], claims, flags: vec![], search: vec![], target }
}

/// Take rat's own digests of all that an engine says it read, and refuse the answer if they aren't the engine's.
fn identify(
    inputs: &[Input],
    roots: &BTreeMap<String, PathBuf>,
    supplied: &BTreeMap<String, String>,
    snapshot: &Snapshot,
) -> Result<BTreeMap<String, Input>> {
    let mut all = BTreeMap::new();
    for input in inputs {
        let path = &input.path;
        let now = if let Some(name) = path.strip_prefix(TOOLCHAIN) {
            let root = roots.get(TOOLCHAIN).context("it doesn't say where its toolchain is")?;
            ensure!(relative(name), "{path} isn't a path");
            Input { sha256: Some(util::sha256(&util::read(&root.join(name))?)), listing: None, absent: false, path: path.clone() }
        } else if path.starts_with("supplied:") {
            let sha256 = supplied.get(path).with_context(|| format!("rat didn't supply {path}"))?;
            Input { sha256: Some(sha256.clone()), listing: None, absent: false, path: path.clone() }
        } else {
            snapshot.identify(input)?
        };
        ensure!(now == *input, "its record of {path} isn't what rat finds there");
        ensure!(all.insert(path.clone(), now).is_none(), "it lists {path} twice");
    }
    Ok(all)
}

impl Engines {
    pub fn read() -> Result<Engines> {
        let file = match std::env::var_os("RAT_ENGINES") {
            Some(file) => Some(PathBuf::from(file)),
            None => std::env::var_os("HOME").map(|home| Path::new(&home).join(".config/rat/engines.toml")).filter(|f| f.is_file()),
        };
        let tools: BTreeMap<String, Tool> = match &file {
            Some(file) => {
                let text = String::from_utf8(util::read(file)?).with_context(|| format!("{} isn't UTF-8", file.display()))?;
                toml::from_str(&text).with_context(|| format!("in {}", file.display()))?
            }
            None => BTreeMap::new(),
        };
        ensure!(
            tools.keys().all(|name| matches!(name.as_str(), "box" | "lox" | "vox" | "rox")),
            "engines.toml names an engine that rat doesn't know"
        );
        Ok(Engines { tools, found: BTreeMap::new(), models: BTreeMap::new(), known: BTreeMap::new() })
    }

    fn engine(&mut self, name: &str) -> Result<Engine> {
        if let Some(engine) = self.found.get(name) {
            return Ok(engine.clone());
        }
        let tool = self.tools.get(name).cloned().unwrap_or_default();
        let program = tool.program.unwrap_or_else(|| name.into());
        let program = which(&program)
            .with_context(|| format!("rat finds no program {} for the engine {name}. Name it in ~/.config/rat/engines.toml", program.display()))?;
        let engine = Engine { name: name.into(), sha256: util::sha256(&util::read(&program)?), program, target: tool.target, env: tool.env };
        self.found.insert(name.into(), engine.clone());
        Ok(engine)
    }

    /// Ask an engine once. Returns the folder that it wrote, read and compared with the snapshot.
    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        project: &Project,
        unit: &Unit,
        claim: Option<&Claim>,
        model: Option<&Model>,
        snapshot: &Snapshot,
        turn: &Turn,
        saved: Option<&Path>,
    ) -> Result<Ran> {
        let engine = self.engine(&unit.engine)?;
        let name = claim.map_or(&unit.name, |c| &c.name);
        let folder = format!("{}/{name}", unit.engine);
        let units: Vec<Value> = claim
            .map_or(std::slice::from_ref(&unit.name), |c| &c.units)
            .iter()
            .map(|name| project.unit(name))
            .map(|u| json!({"name": u.name, "source": u.source, "symbol": u.symbol}))
            .collect();
        let claims: Vec<Value> = claim
            .iter()
            .map(|c| {
                let mut row = json!({"name": c.name, "kind": c.kind, "units": c.units});
                for (key, file) in [("spec", &c.spec), ("proof", &c.proof)] {
                    if let Some(file) = file {
                        row[key] = json!(file);
                    }
                }
                row
            })
            .collect();
        let operation = match (claim, saved) {
            (None, _) => "model",
            (Some(_), None) => "check",
            (Some(_), Some(_)) => "replay",
        };
        let mut request = json!({
            "format": "engine-request-1", "engine": unit.engine, "operation": operation, "root": ".", "target": target_of(unit, &engine),
            "units": units, "claims": claims, "supplied": model.iter().map(|m| &m.given).collect::<Vec<_>>(),
        });
        if let (Some(_), Some(dir)) = (claim, saved) {
            request["saved"] = json!(dir.join(&folder));
        }
        let out = snapshot.beside.join(format!("{}-{name}", unit.engine));
        let file = out.with_extension("json");
        util::write(&file, serde_json::to_string_pretty(&request)?.as_bytes())?;
        let (code, line) = start(&engine, &file, &out, snapshot, turn)?;

        let text = snapshot::regular(&out, "result.json")?.with_context(|| format!("{} wrote no result.json", engine.name))?;
        let base = snapshot.beside.parent().unwrap_or(&snapshot.beside).to_string_lossy().into_owned();
        ensure!(!String::from_utf8_lossy(&text).contains(&base), "{} wrote a path of this run into its result", engine.name);
        let answer: Answered = serde_json::from_slice(&text).with_context(|| format!("rat can't read the result of {}", engine.name))?;
        ensure!(answer.format == "engine-claims-1" && answer.engine == engine.name, "the result isn't one of {}", engine.name);
        let nothing = BTreeMap::new();
        let inputs = identify(&answer.inputs, &line.roots, model.map_or(&nothing, |m| &m.supplied), snapshot)
            .with_context(|| format!("in the result of {}", engine.name))?;
        ensure!(util::sha256(&util::read(&engine.program)?) == engine.sha256, "{} changed during the run", engine.name);
        let known = Known { setup: self.setup(&engine), roots: line.roots };
        if let Some(before) = self.known.insert(engine.name.clone(), known.clone()) {
            ensure!(before == known, "{} moved its toolchain during the run", engine.name);
        }
        let files = snapshot::files(&out)?.into_iter().map(|(name, path)| (format!("{folder}/{name}"), path)).collect();
        Ok(Ran { answer, code, out, inputs, files })
    }

    fn setup(&self, engine: &Engine) -> String {
        util::sha256(json!([engine.program, engine.sha256, engine.target, engine.env]).to_string().as_bytes())
    }

    fn tools(engine: &Engine, answer: &Answered) -> Result<BTreeMap<String, Value>> {
        let mut all = BTreeMap::from([(engine.name.clone(), json!({"name": engine.name, "version": answer.version, "sha256": engine.sha256}))]);
        for tool in &answer.tools {
            let digest = |key: &str| tool[key].as_str().map(|text| text.strip_prefix("sha256:").unwrap_or(text)).is_some_and(util::is_sha256);
            let name = tool["name"].as_str().filter(|n| !n.is_empty() && !n.contains(':')).context("a tool has no name")?;
            ensure!(["sha256", "blake2b256", "image"].iter().any(|key| digest(key)), "the tool {name} has no digest");
            ensure!(all.insert(name.into(), tool.clone()).is_none(), "two tools are called {name}");
        }
        Ok(all)
    }

    fn model(&mut self, project: &Project, unit: &Unit, snapshot: &Snapshot, turn: &Turn) -> Result<Model> {
        if let Some(model) = self.models.get(&unit.name) {
            return Ok(model.clone());
        }
        let Ran { answer, code, out, inputs, files } = self.ask(project, unit, None, None, snapshot, turn, None)?;
        let engine = self.engine(&unit.engine)?;
        let made = answer
            .model
            .as_ref()
            .filter(|m| m.unit == unit.name && code == 0 && answer.claims.is_empty())
            .context("Lox made no model of the unit")?;
        ensure!(inputs.get(&unit.source).is_some_and(|i| i.sha256.is_some()), "Lox doesn't say that it read {}", unit.source);
        let mut supplied = BTreeMap::new();
        for name in std::iter::once(&made.report).chain(&made.files) {
            let bytes = snapshot::regular(&out, name)?.with_context(|| format!("Lox names {name} and didn't write it"))?;
            let short = name.rsplit('/').next().unwrap_or(name);
            ensure!(
                supplied.insert(format!("supplied:{}/{short}", unit.name), util::sha256(&bytes)).is_none(),
                "two files of the model are called {short}"
            );
        }
        let given = json!({"unit": unit.name, "engine": unit.engine, "report": out.join(&made.report), "files": made.files.iter().map(|f| out.join(f)).collect::<Vec<_>>()});
        let call = call(&unit.engine, "model", unit, vec![], target_of(unit, &engine));
        let model = Model { given, inputs, supplied, tools: Engines::tools(&engine, &answer)?, files, call };
        self.models.insert(unit.name.clone(), model.clone());
        Ok(model)
    }

    /// Have one claim answered. `saved` is the evidence that a replay has to give again.
    pub fn answer(&mut self, project: &Project, claim: &Claim, snapshot: &Snapshot, turn: &Turn, saved: Option<&Path>) -> Result<(Part, Files)> {
        let unit = project.unit(&claim.units[0]);
        let model = claim.units.get(1).map(|name| self.model(project, project.unit(name), snapshot, turn)).transpose()?;
        let Ran { mut answer, code, mut inputs, mut files, .. } = self.ask(project, unit, Some(claim), model.as_ref(), snapshot, turn, saved)?;
        let engine = self.engine(&unit.engine)?;
        let mut tools = Engines::tools(&engine, &answer)?;
        ensure!(answer.model.is_none() && answer.claims.len() == 1, "{} didn't answer exactly the claim", engine.name);
        let row = answer.claims.remove(0);
        // A replay that differs also ends with 2. rat finds the difference itself.
        ensure!(code == i32::from(exit([row.verdict])) || saved.is_some() && code == 2, "{} contradicts its own verdict", engine.name);
        if let Some(name) = row.inputs.iter().find(|name| !inputs.contains_key(*name)) {
            bail!("the claim names {name}, which isn't in the result");
        }
        if let Some(name) = row.artifacts.iter().find(|name| !files.contains_key(&format!("{}/{}/{name}", engine.name, claim.name))) {
            bail!("the claim names {name}, which {} didn't write", engine.name);
        }
        if !row.tools.is_empty() {
            ensure!(row.tools.iter().all(|name| tools.contains_key(name)), "the claim names a tool that isn't in the result");
            tools.retain(|name, _| *name == engine.name || row.tools.contains(name));
        }
        let mut row = accept(project, claim, row).with_context(|| format!("rat refuses the answer of {}", engine.name))?;
        let mut calls = vec![];
        if let Some(model) = &model {
            for (path, input) in &model.inputs {
                ensure!(
                    inputs.insert(path.clone(), input.clone()).is_none_or(|before| before == *input),
                    "two engines found different contents of {path}"
                );
            }
            for (name, tool) in &model.tools {
                ensure!(
                    tools.insert(name.clone(), tool.clone()).is_none_or(|before| before == *tool),
                    "two engines have different tools called {name}"
                );
            }
            files.extend(model.files.clone());
            calls.push(model.call.clone());
        }
        calls.push(call(&unit.engine, "check", unit, vec![claim.name.clone()], target_of(unit, &engine)));
        let manifest = Input { path: super::MANIFEST.into(), listing: None, sha256: None, absent: false };
        inputs.insert(manifest.path.clone(), snapshot.identify(&manifest)?);
        if matches!(row.verdict, Verdict::Proved | Verdict::Refuted) {
            let needed = claim.units.iter().map(|name| &project.unit(name).source).chain(&claim.spec).chain(&claim.proof);
            for path in needed {
                ensure!(inputs.get(path).is_some_and(|i| i.sha256.is_some()), "{} doesn't say that it read {path}", engine.name);
            }
        }
        let artifacts = files.iter().map(|(name, path)| Ok((name.clone(), util::sha256(&util::read(path)?)))).collect::<Result<BTreeMap<_, _>>>()?;
        row.inputs = inputs.keys().cloned().collect();
        row.tools = tools.keys().cloned().collect();
        row.artifacts = artifacts.keys().cloned().collect();
        Ok((Part { row, inputs, tools, artifacts, calls }, files))
    }

    fn memory(out: &Path) -> Result<PathBuf> {
        Ok(util::cache()?.join("claims/runs").join(util::sha256(out.to_string_lossy().as_bytes()) + ".json"))
    }

    pub fn remember(&mut self, out: &Path) -> Result<()> {
        // An answer that was kept leaves what is known about its engine as it was.
        let mut all = Engines::remembered(out).unwrap_or_default();
        all.extend(self.known.clone());
        util::write(&Engines::memory(out)?, serde_json::to_string_pretty(&all)?.as_bytes())
    }

    fn remembered(out: &Path) -> Option<BTreeMap<String, Known>> {
        serde_json::from_slice(&std::fs::read(Engines::memory(out).ok()?).ok()?).ok()
    }

    /// Whether the engines of a claim are the ones that answered it: the same programs, set up the same way, with the same
    /// files behind them. Tools that only the engine can measure count by its own program. A replay runs them all.
    pub fn same(&mut self, project: &Project, claim: &Claim, part: &Part, out: &Path) -> bool {
        let Some(known) = Engines::remembered(out) else { return false };
        let mut toolchain: Vec<_> = part.inputs.iter().filter(|(path, _)| path.starts_with(TOOLCHAIN)).collect();
        for name in &claim.units {
            let unit = project.unit(name);
            let Ok(engine) = self.engine(&unit.engine) else { return false };
            let Some(before) = known.get(&engine.name).filter(|k| k.setup == self.setup(&engine)) else { return false };
            let called = part.calls.iter().any(|c| c.engine == engine.name && c.units == [name.clone()] && c.target == target_of(unit, &engine));
            if !called || part.tools.get(&engine.name).is_none_or(|t| t["sha256"] == Value::Null || t["sha256"] != engine.sha256) {
                return false;
            }
            toolchain.retain(|(path, input)| {
                let file = before.roots.get(TOOLCHAIN).map(|root| root.join(&path[TOOLCHAIN.len()..]));
                let now = file.and_then(|f| std::fs::read(f).ok()).map(|bytes| util::sha256(&bytes));
                now.is_none() || now != input.sha256
            });
        }
        toolchain.is_empty()
    }
}
