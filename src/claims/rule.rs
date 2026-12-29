//! What `rat claims` holds true about a project, a record and an answer. Nothing here reads a file or starts a program.
use anyhow::{Context, Result, bail, ensure};
use grotto_verdicts::Verdict;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MANIFEST: &str = "rox.toml";
const KERNELS: [&str; 2] = ["antt-new", "antt-proved"];
/// The postcondition for the runs that end normally. It says nothing about whether there are any others.
const IF_RETURNS: &str = "postcondition-if-returns";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    format: String,
    pub unit: Vec<Unit>,
    pub claim: Vec<Claim>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub name: String,
    pub engine: String,
    pub source: String,
    pub symbol: String,
    pub target: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub name: String,
    pub owner: String,
    pub kind: String,
    pub units: Vec<String>,
    pub spec: Option<String>,
    pub proof: Option<String>,
}

/// A path inside a project, written the one way that all engines write it.
pub fn relative(path: &str) -> bool {
    !path.contains(['\\', ':', '\0', '\r', '\n']) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Names of units and claims become names of folders.
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Project {
    pub fn read(text: &str) -> Result<Project> {
        let project: Project = toml::from_str(text).context(MANIFEST)?;
        ensure!(project.format == "rox-project-1", "{MANIFEST} has to have the format rox-project-1");
        ensure!(!project.unit.is_empty() && !project.claim.is_empty(), "{MANIFEST} needs a unit and a claim");
        let mut names = BTreeSet::new();
        for unit in &project.unit {
            let symbol = !unit.symbol.trim().is_empty() && !unit.symbol.starts_with('-') && !unit.symbol.contains(char::is_control);
            let target = unit.target.as_ref().is_none_or(|t| plain(t));
            let engine = matches!(unit.engine.as_str(), "box" | "lox" | "vox" | "rox");
            ensure!(plain(&unit.name) && names.insert(&unit.name), "each unit needs its own plain name, and `{}` isn't one", unit.name);
            ensure!(symbol && target && engine && relative(&unit.source), "the unit `{}` has a bad engine, source, symbol or target", unit.name);
        }
        names.clear();
        for claim in &project.claim {
            ensure!(plain(&claim.name) && names.insert(&claim.name), "each claim needs its own plain name, and `{}` isn't one", claim.name);
            let units: BTreeSet<_> = claim.units.iter().collect();
            ensure!(units.len() == claim.units.len(), "the claim `{}` names a unit twice", claim.name);
            for name in &claim.units {
                ensure!(project.unit.iter().any(|u| u.name == *name), "the claim `{}` is about `{name}`, which is no unit", claim.name);
            }
            let equality = claim.kind == "equality";
            let known = match claim.owner.as_str() {
                "box" => matches!(claim.kind.as_str(), "checks" | "safety" | "postcondition" | IF_RETURNS | "equality"),
                "vox" | "rox" => matches!(claim.kind.as_str(), "contract" | "safety" | "property"),
                _ => false,
            };
            ensure!(known, "`{}` answers no claims of the kind `{}`", claim.owner, claim.kind);
            let companion = [&claim.spec, &claim.proof].iter().all(|file| match file {
                Some(file) => equality && relative(file),
                None => !equality,
            });
            ensure!(
                claim.units.len() == if equality { 2 } else { 1 } && companion,
                "the units, `spec` or `proof` of the claim `{}` don't fit its kind",
                claim.name
            );
            ensure!(project.unit(&claim.units[0]).engine == claim.owner, "the first unit of the claim `{}` belongs to another engine", claim.name);
            ensure!(!equality || project.unit(&claim.units[1]).engine == "lox", "the second unit of the claim `{}` has to be one of Lox", claim.name);
        }
        Ok(project)
    }

    /// In the order of the project, whatever the order of the request. No name means all.
    pub fn select(&self, names: &[String]) -> Result<Vec<&Claim>> {
        let wanted: BTreeSet<_> = names.iter().collect();
        ensure!(wanted.len() == names.len(), "a claim is named twice");
        if let Some(name) = names.iter().find(|n| !self.claim.iter().any(|c| c.name == **n)) {
            bail!("{MANIFEST} has no claim `{name}`");
        }
        Ok(self.claim.iter().filter(|c| names.is_empty() || wanted.contains(&c.name)).collect())
    }

    /// The units of a claim were looked up when the project was read.
    pub fn unit(&self, name: &str) -> &Unit {
        self.unit.iter().find(|u| u.name == name).expect("a unit of the project")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub file: String,
    pub line: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub proved: u64,
    pub remaining: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traps: Option<bool>,
    /// The result that breaks a postcondition. The engine computes it. The kernels confirm that the function returns there and that the clause fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<BTreeMap<String, String>>,
    pub checked_by: Vec<String>,
}

/// One answer. An engine leaves out `owner`, and it may leave out `tools`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub name: String,
    #[serde(default)]
    pub owner: String,
    pub kind: String,
    pub units: Vec<String>,
    pub statement: String,
    pub given: Vec<String>,
    pub source: Source,
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<Witness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theorem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub why: Vec<Value>,
    /// What only Vox says: the text of the contract, and the statements that the kernels read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antt: Option<Value>,
    pub inputs: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    pub checkers: Vec<String>,
    pub artifacts: Vec<String>,
}

fn kernels(names: &[String]) -> bool {
    names.len() == 2 && KERNELS.iter().all(|kernel| names.iter().any(|name| name == kernel))
}

/// Two texts of one number are no difference.
fn differ(one: &str, other: &str) -> bool {
    let number = |text: &str| text.parse::<u64>().ok().filter(|n| n.to_string() == text);
    match (number(one), number(other)) {
        (Some(one), Some(other)) => one != other,
        _ => matches!((one, other), ("true", "false") | ("false", "true")),
    }
}

/// Take an engine's answer to a claim, or refuse it. A proof or a refutation has to come with what makes it one.
pub fn accept(project: &Project, claim: &Claim, mut row: Row) -> Result<Row> {
    use Verdict::{Open, Proved, Refuted, Unknown};
    ensure!(row.name == claim.name && row.kind == claim.kind && row.units == claim.units, "it answers another claim");
    ensure!(row.owner.is_empty() || row.owner == claim.owner, "it answers for another engine");
    let unit = project.unit(&claim.units[0]);
    ensure!(row.source.file == unit.source, "it is about another file than {}", unit.source);
    ensure!(!row.statement.trim().is_empty(), "it doesn't say what it is about");
    ensure!(row.verdict == Unknown || row.source.line.is_some_and(|line| line > 0), "it doesn't say where the function is");
    row.owner.clone_from(&claim.owner);
    let conditional = claim.kind == IF_RETURNS;
    let says = row.statement.contains("if the function returns normally");
    ensure!(!conditional || row.verdict == Unknown || says, "it doesn't say that it holds only if the function returns");
    let equality = claim.kind == "equality";

    if claim.kind == "checks" {
        let expected = match &row.counts {
            Some(counts) if counts.remaining > 0 => Open,
            Some(counts) if counts.proved > 0 => Proved,
            _ => Unknown,
        };
        ensure!(row.verdict == expected, "its verdict doesn't follow from the counts of Blood's checks");
    } else {
        ensure!(row.counts.is_none(), "only Blood's own checks have counts");
    }
    // The kernels compare values of a model, which has one even where the program stops. So it also has to return.
    if equality && row.verdict == Proved && row.returns.is_none() {
        row.verdict = Open;
        row.theorem = None;
        row.checkers.clear();
        row.why.push(json!({"cause": "no answer", "message": "The values agree in the model, but it isn't proved that the function returns.", "line": row.source.line}));
    }
    ensure!(row.returns.is_none() || equality && row.verdict == Proved, "only a proved equality says that its function returns");
    match row.verdict {
        Proved => {
            let checked = match (claim.owner.as_str(), claim.kind.as_str()) {
                ("box", "checks") => row.checkers == ["blood"],
                ("box" | "vox", _) => kernels(&row.checkers),
                _ => row.checkers == ["rattle"],
            };
            ensure!(checked, "it is called proved, but the checkers of such a claim didn't all confirm it");
            let named = |theorem: &Option<String>| theorem.as_ref().is_some_and(|t| !t.trim().is_empty());
            ensure!(!equality || named(&row.theorem) && named(&row.returns), "a proved equality has to name both of its theorems");
            let all = row.asked.iter().all(|question| question["verdict"] == "proved");
            ensure!(all && (claim.owner != "rox" || !row.asked.is_empty()), "it is called proved, but not each of its questions is");
        }
        Unknown => ensure!(row.checkers.is_empty(), "nothing can confirm that there is no answer"),
        _ => (),
    }
    ensure!(row.witness.is_some() == (row.verdict == Refuted), "a refutation has an input that shows it, and no other answer has");
    if let Some(witness) = &row.witness {
        let returned = witness.returned.as_ref().map(|all| !all.is_empty() && !all.iter().any(|(name, value)| name.is_empty() || value.is_empty()));
        ensure!(returned == conditional.then_some(true), "its counterexample has to show a returned result exactly if the claim is about one");
        ensure!(!witness.inputs.iter().any(|(name, value)| name.is_empty() || value.is_empty()), "a value of its counterexample is missing");
        if equality {
            let left = claim.units[0].as_str();
            let shown = match (&witness.results, witness.traps) {
                (None, Some(true)) => true,
                (Some(results), None) => {
                    results.len() == 2 && matches!((results.get(left), results.get("specification")), (Some(one), Some(other)) if differ(one, other))
                }
                _ => false,
            };
            ensure!(shown, "a refuted equality needs two results that differ, or a program that stops");
        } else {
            ensure!(witness.results.is_none() && witness.traps.is_none(), "only an equality compares two results");
        }
        let checked = match claim.owner.as_str() {
            "box" => kernels(&witness.checked_by) && kernels(&row.checkers),
            "vox" => witness.checked_by == ["vox"] && row.checkers.is_empty(),
            _ => witness.checked_by == ["rattle"] && row.checkers == ["rattle"],
        };
        ensure!(checked, "its counterexample wasn't confirmed as such a claim needs");
    }
    Ok(row)
}

/// 0 if all is proved, 1 if something was answered and isn't, 2 if an answer is missing. No claim at all is no answer.
pub fn exit(verdicts: impl IntoIterator<Item = Verdict>) -> u8 {
    let worst = verdicts.into_iter().map(|v| if v == Verdict::Unknown { 2 } else { u8::from(v != Verdict::Proved) }).max();
    worst.unwrap_or(2)
}

/// A file, a folder's names, or a file that isn't there, on which an answer depends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absent: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub engine: String,
    pub operation: String,
    pub units: Vec<String>,
    /// The claims that it answered. A model answers none.
    pub claims: Vec<String>,
    pub flags: Vec<String>,
    pub search: Vec<String>,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub format: String,
    pub manifest: String,
    pub selection: Vec<String>,
    pub tools: Vec<Value>,
    pub calls: Vec<Call>,
    pub inputs: Vec<Input>,
    pub artifacts: Vec<Artifact>,
    pub claims: Vec<Row>,
}

/// All that a record says about one claim. The parts of a record can come from different runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub row: Row,
    pub inputs: BTreeMap<String, Input>,
    pub tools: BTreeMap<String, Value>,
    pub artifacts: BTreeMap<String, String>,
    pub calls: Vec<Call>,
}

fn by_name<'a, T>(all: &'a [T], name: impl Fn(&'a T) -> &'a str) -> Result<BTreeMap<&'a str, &'a T>> {
    let mut found = BTreeMap::new();
    for each in all {
        ensure!(found.insert(name(each), each).is_none(), "the record lists {} twice", name(each));
    }
    Ok(found)
}

fn pick<T: Clone>(names: &[String], from: &BTreeMap<&str, &T>) -> Result<BTreeMap<String, T>> {
    let mut found = BTreeMap::new();
    for name in names {
        let each = from.get(name.as_str()).with_context(|| format!("the record doesn't list {name}"))?;
        ensure!(found.insert(name.clone(), (*each).clone()).is_none(), "a claim lists {name} twice");
    }
    Ok(found)
}

/// Two engines can bring tools of one name. Then each says whose it is.
fn owned(owner: &str, name: &str) -> String {
    format!("{owner}:{name}")
}

impl Evidence {
    pub fn read(bytes: &[u8]) -> Result<Evidence> {
        let record: Evidence = serde_json::from_slice(bytes).context("the record can't be read")?;
        ensure!(record.format == "evidence-1" && record.manifest == MANIFEST, "the record has another format");
        Ok(record)
    }

    /// Every claim once, in the order asked for, each with all that it names.
    pub fn parts(&self) -> Result<Vec<Part>> {
        ensure!(self.selection.iter().eq(self.claims.iter().map(|c| &c.name)), "the record doesn't answer its own selection");
        by_name(&self.claims, |c| &c.name)?;
        let inputs = by_name(&self.inputs, |i| &i.path)?;
        let artifacts = by_name(&self.artifacts, |a| &a.path)?;
        let tools = by_name(&self.tools, |t| t["name"].as_str().unwrap_or_default())?;
        ensure!(artifacts.keys().all(|path| relative(path)), "the record has a path that leads out of its folder");
        let mut parts = vec![];
        for claim in &self.claims {
            let mut row = claim.clone();
            let mut own = BTreeMap::new();
            for (name, mut tool) in pick(&row.tools, &tools)? {
                let short = name.strip_prefix(&owned(&row.owner, "")).unwrap_or(&name).to_string();
                tool["name"] = json!(short);
                own.insert(short, tool);
            }
            row.tools = own.keys().cloned().collect();
            let calls =
                self.calls.iter().filter(|c| c.claims.contains(&row.name) || c.claims.is_empty() && c.units.iter().all(|u| row.units.contains(u)));
            parts.push(Part {
                inputs: pick(&row.inputs, &inputs)?,
                artifacts: pick(&row.artifacts, &artifacts)?.into_iter().map(|(path, a)| (path, a.sha256)).collect(),
                calls: calls.cloned().collect(),
                tools: own,
                row,
            });
        }
        Ok(parts)
    }

    /// The same parts always give the same record.
    pub fn of(parts: &[Part]) -> Result<Evidence> {
        let mut tools: BTreeMap<String, Value> = BTreeMap::new();
        let mut inputs: BTreeMap<String, Input> = BTreeMap::new();
        let mut artifacts: BTreeMap<String, Artifact> = BTreeMap::new();
        let (mut calls, mut claims) = (vec![], vec![]);
        for part in parts {
            let mut row = part.row.clone();
            row.tools.clear();
            for (name, tool) in &part.tools {
                let shared = parts.iter().filter_map(|other| other.tools.get(name)).all(|other| other == tool);
                let name = if shared { name.clone() } else { owned(&row.owner, name) };
                let mut tool = tool.clone();
                tool["name"] = json!(name);
                let before = tools.insert(name.clone(), tool.clone());
                ensure!(before.is_none_or(|b| b == tool), "two claims were answered with different tools called {name}");
                row.tools.push(name);
            }
            for (path, input) in &part.inputs {
                let before = inputs.insert(path.clone(), input.clone());
                ensure!(before.is_none_or(|b| b == *input), "two claims read different contents of {path}");
            }
            for (path, sha256) in &part.artifacts {
                let artifact = Artifact { path: path.clone(), sha256: sha256.clone() };
                let before = artifacts.insert(path.clone(), artifact.clone());
                ensure!(before.is_none_or(|b| b == artifact), "two claims have different files called {path}");
            }
            for call in &part.calls {
                if !calls.contains(call) {
                    calls.push(call.clone());
                }
            }
            claims.push(row);
        }
        Ok(Evidence {
            format: "evidence-1".into(),
            manifest: MANIFEST.into(),
            selection: claims.iter().map(|c| c.name.clone()).collect(),
            tools: tools.into_values().collect(),
            calls,
            inputs: inputs.into_values().collect(),
            artifacts: artifacts.into_values().collect(),
            claims,
        })
    }

    pub fn text(&self) -> Result<String> {
        Ok(format!("{}\n", serde_json::to_string_pretty(self)?))
    }
}

/// Where a new run of a claim gave something else than the record has: what kind of thing, and which.
pub fn differences(old: &Part, new: &Part) -> Vec<(&'static str, String)> {
    fn keys<T: PartialEq>(what: &'static str, old: &BTreeMap<String, T>, new: &BTreeMap<String, T>, found: &mut Vec<(&'static str, String)>) {
        let all: BTreeSet<_> = old.keys().chain(new.keys()).collect();
        found.extend(all.into_iter().filter(|key| old.get(*key) != new.get(*key)).map(|key| (what, key.clone())));
    }
    let mut found = vec![];
    keys("stale", &old.inputs, &new.inputs, &mut found);
    keys("tool", &old.tools, &new.tools, &mut found);
    keys("differs", &old.artifacts, &new.artifacts, &mut found);
    if found.is_empty() && old != new {
        found.push(("differs", "evidence.json".into()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = include_str!("../../tests/claims/project/rox.toml");
    const PASSING: &str = include_str!("../../tests/claims/passing/evidence.json");
    const CHANGED: &str = include_str!("../../tests/claims/changed/evidence.json");

    /// The hand-written records say that they are examples, and rat refuses them as they stand.
    fn record(text: &str) -> Evidence {
        assert!(Evidence::read(text.as_bytes()).is_err());
        let mut value: Value = serde_json::from_str(text).unwrap();
        value.as_object_mut().unwrap().remove("example");
        for call in value["calls"].as_array_mut().unwrap() {
            let none = call["operation"] == "model";
            call["claims"] = if none { json!([]) } else { value_names() };
        }
        Evidence::read(value.to_string().as_bytes()).unwrap()
    }

    fn value_names() -> Value {
        json!(["pair_checks", "pair_safe", "pair_post", "pair_is_under"])
    }

    fn judged(text: &str, claim: usize, change: impl FnOnce(&mut Row)) -> Result<Row> {
        let project = Project::read(PROJECT)?;
        let mut row = record(text).claims.remove(claim);
        change(&mut row);
        accept(&project, &project.claim[claim], row)
    }

    #[test]
    fn a_project_has_to_make_sense() {
        let project = Project::read(PROJECT).unwrap();
        assert_eq!(project.select(&[]).unwrap().len(), 4);
        for (old, new) in [
            ("rox-project-1", "rox-project-2"),
            ("pair_safe", "pair_post"),
            ("pair_safe", "../safe"),
            ("name = \"under\"", "name = \"pair\""),
            ("owner = \"box\"", "owner = \"lox\""),
            ("\"pair\", \"under\"", "\"under\", \"pair\""),
            ("\"pair\", \"under\"", "\"pair\", \"none\""),
            ("\"pair\", \"under\"", "\"pair\", \"pair\""),
            ("bridge/Proof.antt", "../secret"),
            ("bridge/Spec.antt", "/tmp/rule"),
            ("words/words.blood", "words//words.blood"),
            ("postcondition", "terminates"),
            ("symbol = \"words.pair\"", "symbol = \"words.pair\"\nmore = 1"),
        ] {
            assert!(Project::read(&PROJECT.replacen(old, new, 1)).is_err(), "{old} -> {new}");
        }
    }

    #[test]
    fn a_record_and_its_parts_say_the_same() {
        for text in [PASSING, CHANGED] {
            let record = record(text);
            let parts = record.parts().unwrap();
            let again = Evidence::of(&parts).unwrap();
            assert_eq!(Evidence::of(&again.parts().unwrap()).unwrap(), again);
            assert_eq!(again.claims.iter().map(|c| &c.verdict).collect::<Vec<_>>(), record.claims.iter().map(|c| &c.verdict).collect::<Vec<_>>());
            assert_eq!((again.inputs, again.artifacts), (record.inputs, record.artifacts));
        }
    }

    #[test]
    fn tools_of_one_name_stay_apart() {
        let mut parts = record(PASSING).parts().unwrap();
        parts.truncate(2);
        parts[1].row.owner = "vox".into();
        parts[0].tools.insert("antt".into(), json!({"name": "antt", "sha256": "1"}));
        parts[1].tools.insert("antt".into(), json!({"name": "antt", "sha256": "2"}));
        for part in &mut parts {
            part.row.tools = part.tools.keys().cloned().collect();
        }
        let record = Evidence::of(&parts).unwrap();
        assert!(record.claims[0].tools.contains(&"box:antt".into()) && record.claims[1].tools.contains(&"vox:antt".into()));
        assert_eq!(record.parts().unwrap(), parts);
    }

    #[test]
    fn the_examples_are_acceptable_answers() {
        for claim in 0..4 {
            assert_eq!(judged(PASSING, claim, |_| ()).unwrap().verdict, Verdict::Proved);
        }
        assert_eq!(judged(CHANGED, 3, |_| ()).unwrap().verdict, Verdict::Refuted);
        let trap = judged(CHANGED, 3, |row| {
            let witness = row.witness.as_mut().unwrap();
            (witness.results, witness.traps) = (None, Some(true));
        });
        assert_eq!(trap.unwrap().verdict, Verdict::Refuted);
    }

    #[test]
    fn values_that_agree_are_no_equality_until_the_function_returns() {
        let row = judged(PASSING, 3, |row| row.returns = None).unwrap();
        assert_eq!((row.verdict, row.checkers.len(), row.theorem, row.why.len()), (Verdict::Open, 0, None, 1));
    }

    #[test]
    fn a_verdict_needs_what_makes_it_one() {
        type Change = fn(&mut Row);
        let proved: [(usize, Change); 12] = [
            (0, |r| r.counts = None),
            (0, |r| r.counts = Some(Counts { proved: 0, remaining: 0 })),
            (0, |r| r.counts = Some(Counts { proved: 2, remaining: 1 })),
            (0, |r| r.checkers = vec!["antt-new".into()]),
            (1, |r| r.counts = Some(Counts { proved: 2, remaining: 0 })),
            (1, |r| drop(r.checkers.pop())),
            (1, |r| r.returns = Some("boxproof.checked_safe_pair".into())),
            (1, |r| r.statement = " ".into()),
            (1, |r| r.kind = "postcondition".into()),
            (1, |r| r.source.line = None),
            (1, |r| r.source.file = "words/package.blood".into()),
            (3, |r| r.theorem = None),
        ];
        for (number, (claim, change)) in proved.into_iter().enumerate() {
            assert!(judged(PASSING, claim, change).is_err(), "change {number} of a proof");
        }
        let refuted: [Change; 7] = [
            |r| r.witness = None,
            |r| r.witness.as_mut().unwrap().results = None,
            |r| r.witness.as_mut().unwrap().traps = Some(true),
            |r| r.witness.as_mut().unwrap().checked_by = vec!["vox".into()],
            |r| r.verdict = Verdict::Open,
            |r| drop(r.witness.as_mut().unwrap().results.as_mut().unwrap().insert("specification".into(), "4294967296".into())),
            |r| drop(r.witness.as_mut().unwrap().inputs.insert("a".into(), String::new())),
        ];
        for (number, change) in refuted.into_iter().enumerate() {
            assert!(judged(CHANGED, 3, change).is_err(), "change {number} of a refutation");
        }
    }

    #[test]
    fn a_result_that_is_returned_can_break_only_a_claim_about_one() {
        let project = Project::read(&PROJECT.replace("\"postcondition\"", "\"postcondition-if-returns\"")).unwrap();
        let ask = |change: fn(&mut Row)| {
            let mut row = record(PASSING).claims.remove(2);
            row.kind = IF_RETURNS.into();
            row.statement = "words.pair: if the function returns normally, the result satisfies ensures { r => r != 10 }".into();
            change(&mut row);
            accept(&project, &project.claim[2], row)
        };
        fn refute(row: &mut Row) {
            let one = |name: &str, value: &str| BTreeMap::from([(name.to_string(), value.to_string())]);
            row.verdict = Verdict::Refuted;
            let checked_by = row.checkers.clone();
            row.witness = Some(Witness { inputs: one("n", "9"), results: None, traps: None, returned: Some(one("result", "10")), checked_by });
        }
        assert_eq!(ask(|_| ()).unwrap().verdict, Verdict::Proved);
        assert_eq!(ask(refute).unwrap().verdict, Verdict::Refuted);
        let wrong: [fn(&mut Row); 5] = [
            |r| r.statement = "words.pair: the result satisfies ensures { r => r != 10 }".into(),
            |r| r.kind = "postcondition".into(),
            |r| {
                refute(r);
                r.witness.as_mut().unwrap().returned = None;
            },
            |r| {
                refute(r);
                r.witness.as_mut().unwrap().returned = Some(BTreeMap::new());
            },
            |r| {
                refute(r);
                r.witness.as_mut().unwrap().traps = Some(true);
            },
        ];
        for (number, change) in wrong.into_iter().enumerate() {
            assert!(ask(change).is_err(), "change {number}");
        }
        assert!(judged(PASSING, 2, refute).is_err(), "the plain postcondition has no such result");
    }

    #[test]
    fn a_missing_answer_outweighs_a_bad_one() {
        use Verdict::{Open, Partial, Proved, Refuted, Unknown};
        for (verdicts, expected) in
            [(vec![], 2), (vec![Proved, Proved], 0), (vec![Proved, Refuted], 1), (vec![Open], 1), (vec![Partial], 1), (vec![Refuted, Unknown], 2)]
        {
            assert_eq!(exit(verdicts), expected);
        }
    }
}
