//! Rattle, in a container of rat's own. It has no network and mounts nothing: sources go in and results come out as
//! streams, so it works whatever folders Docker shares with this machine, and with a Docker on another one.
//!
//! The image is Rox's prover, which has Rattle with its library and logic already proved. rat adds the library's
//! sources, which Rattle needs to compile a program.
use crate::pack::Files;
use crate::project::Unit;
use crate::util;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;

pub static RECIPE: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("../assets/prover.json")).unwrap_or_default());
const RATTLE: &str = "https://github.com/anthropics/rattle";
/// The .rt and .rs files of Rattle's library at the recipe's commit, as `digest` sees them.
const LIBRARY: &str = include_str!("../assets/library.sha256");
const LIBRARY_CRATES: &[(&str, &str)] = &[
    ("core", ""),
    ("os", ",core"),
    ("access", ",core,os"),
    ("heap", ",core,access,os"),
    ("global", ",core"),
    ("alloc", ",core,global"),
    ("std", ",core,access,alloc,global,heap,os"),
];
/// Part of each proof's name, so a change here proves everything again.
const STEPS: &str = "1";

pub fn told(key: &str) -> &'static str {
    RECIPE[key].as_str().unwrap_or_default()
}

pub fn rattle() -> &'static str {
    told("rattle")
}

fn image() -> String {
    format!("rox-rattle:{}", told("id"))
}

pub fn container() -> String {
    format!("rat-{}", told("id"))
}

fn docker(args: &[&str], input: Option<&[u8]>) -> Result<Output> {
    let mut command = Command::new("docker");
    command.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().context("rat runs Rattle in Docker, and can't start `docker`")?;
    std::thread::scope(|scope| {
        if let (Some(bytes), Some(mut pipe)) = (input, child.stdin.take()) {
            // It may stop early, and then its message says more than a broken pipe does.
            scope.spawn(move || pipe.write_all(bytes));
        }
        Ok(child.wait_with_output()?)
    })
}

fn ran(args: &[&str], input: Option<&[u8]>) -> Result<Output> {
    let done = docker(args, input)?;
    if !done.status.success() {
        bail!("docker {}: {}", args[0], String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(done)
}

fn tar_of<'a>(files: impl Iterator<Item = (String, &'a [u8])>) -> Result<Vec<u8>> {
    let mut tar = tar::Builder::new(vec![]);
    for (path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, path, bytes)?;
    }
    Ok(tar.into_inner()?)
}

fn digest(files: &Files) -> String {
    crate::pack::digest(files)
}

/// The library's sources, from a checkout or from GitHub.
fn library() -> Result<Files> {
    fn walk(dir: &Path, inside: &str, files: &mut Files) -> Result<()> {
        for entry in std::fs::read_dir(dir).with_context(|| format!("can't read {}", dir.display()))? {
            let entry = entry?;
            let path = format!("{inside}/{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &path, files)?;
            } else if path.ends_with(".rt") || path.ends_with(".rs") {
                files.insert(path, util::read(&entry.path())?);
            }
        }
        Ok(())
    }
    let mut files = Files::new();
    let work = tempfile::tempdir()?;
    if let Some(home) = std::env::var_os("RATTLE_HOME") {
        walk(&Path::new(&home).join("library"), "library", &mut files)?;
    } else {
        eprintln!("Getting the library of Rattle {} from GitHub", &rattle()[..9]);
        for args in [
            &["init", "--quiet"][..],
            &["sparse-checkout", "set", "--no-cone", "/rattle/library/"],
            &["fetch", "--quiet", "--depth", "1", "--filter=blob:none", RATTLE, rattle()],
            &["checkout", "--quiet", "FETCH_HEAD"],
        ] {
            let done = Command::new("git").args(args).current_dir(work.path()).stdin(Stdio::null()).output().context("rat needs `git`")?;
            if !done.status.success() {
                bail!("git {}: {}", args[0], String::from_utf8_lossy(&done.stderr).trim());
            }
        }
        walk(&work.path().join("rattle/library"), "library", &mut files)?;
    }
    let is = digest(&files);
    if is != LIBRARY.trim() {
        bail!("this isn't the library of Rattle {}: its hash is {is}. Unset RATTLE_HOME, or check out that commit there.", rattle());
    }
    Ok(files)
}

fn import() -> Result<()> {
    let place = util::cache()?.join(told("file"));
    if !std::fs::read(&place).is_ok_and(|b| util::sha256(&b) == told("sha256")) {
        let mut whole = vec![];
        for part in RECIPE["parts"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
            let from = format!("{}/{part}", told("site").trim_end_matches('/'));
            eprintln!("Downloading {from}");
            let mut answer = ureq::get(&from).call().with_context(|| format!("can't get {from}"))?;
            whole.extend(answer.body_mut().with_config().limit(1 << 30).read_to_vec()?);
        }
        if util::sha256(&whole) != told("sha256") {
            bail!("the prover that {} gave isn't the one that this rat was made with", told("site"));
        }
        util::write(&place, &whole)?;
    }
    eprintln!("Unpacking the prover, which takes a minute and 1.4 GB");
    let path = "ENV PATH=/usr/sbin:/usr/bin:/sbin:/bin";
    ran(&["import", "--platform", "linux/amd64", "--change", path, "-", &image()], Some(&util::read(&place)?))?;
    Ok(())
}

/// Have the container up. Only the first time takes long.
pub fn start() -> Result<()> {
    let name = container();
    if has_library(&name)? {
        return Ok(());
    }
    // One rat at a time sets it up. The others wait here, and then find it done.
    let home = std::env::var("HOME").unwrap_or_default();
    let place = std::env::temp_dir().join(format!("{name}-{}.lock", &util::sha256(home.as_bytes())[..8]));
    let lock = std::fs::File::create(&place).with_context(|| format!("can't write {}", place.display()))?;
    lock.lock()?;
    let asked = docker(&["container", "inspect", "--format", "{{.State.Running}}", &name], None)?;
    if asked.status.success() && String::from_utf8_lossy(&asked.stdout).trim() == "true" {
        return ready(&name);
    }
    if asked.status.success() {
        ran(&["start", &name], None)?;
        return ready(&name);
    }
    ran(&["info", "--format", "{{.ServerVersion}}"], None).context("Docker isn't running")?;
    if !docker(&["image", "inspect", &image()], None)?.status.success() {
        import()?;
    }
    // Half the machine at most, since others may be at work on it.
    let cpus = processors()?.div_ceil(2).to_string();
    ran(
        &[
            "run",
            "-d",
            "--init",
            "--platform",
            "linux/amd64",
            "--network",
            "none",
            "--cpus",
            &cpus,
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--name",
            &name,
            &image(),
            "sleep",
            "2147483647",
        ],
        None,
    )?;
    ready(&name)
}

fn processors() -> Result<usize> {
    let asked = ran(&["info", "--format", "{{.NCPU}}"], None)?;
    Ok(String::from_utf8_lossy(&asked.stdout).trim().parse().unwrap_or(2))
}

/// Whether the container runs, with the library whole.
fn has_library(name: &str) -> Result<bool> {
    let has = docker(&["exec", name, "cat", "/rat/library.sha256"], None)?;
    Ok(has.status.success() && util::is_sha256(LIBRARY.trim()) && String::from_utf8_lossy(&has.stdout).trim() == LIBRARY.trim())
}

fn ready(name: &str) -> Result<()> {
    if has_library(name)? {
        return Ok(());
    }
    let files = library()?;
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    ran(&["exec", "-i", name, "sh", "-ec", "mkdir -p /rat/work /rat/run && rm -rf /rat/library && tar xf - -C /rat"], Some(&tar))?;
    ran(&["exec", "-i", name, "sh", "-ec", "cat > /rat/library.sha256"], Some(LIBRARY.as_bytes()))?;
    Ok(())
}

/// A word that a shell takes as it is.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn sources(units: &[&Unit]) -> impl Iterator<Item = (String, Vec<u8>)> {
    units.iter().flat_map(|u| u.files.iter().map(|(p, b)| (format!("{}/{p}", u.krate()), b.clone()))).collect::<Vec<_>>().into_iter()
}

fn conditions(unit: &Unit) -> Vec<String> {
    let mut words = vec![];
    if let Some(edition) = &unit.edition {
        words.extend(["--edition".to_string(), format!("{}/{edition}", unit.krate())]);
    }
    for feature in &unit.features {
        words.extend(["--feature".to_string(), format!("{}/{feature}", unit.krate())]);
    }
    words
}

/// Compile a program from its units, dependencies first, with no proofs. Gives the executable and what Rattle said.
pub fn build(units: &[&Unit]) -> Result<(Vec<u8>, String)> {
    let last = units.last().context("nothing to build")?;
    let program = format!("/rattle/{}", told("program"));
    let mut words: Vec<String> = [&program, "build", "--unproved", "--crate-name", &last.krate(), "--output", "../out"].map(str::to_string).into();
    words.extend(["--library-crates".to_string(), LIBRARY_CRATES.iter().map(|c| c.0).collect::<Vec<_>>().join(",")]);
    for unit in units {
        words.extend(conditions(unit));
    }
    words.extend(LIBRARY_CRATES.iter().map(|(name, uses)| format!("{name}=/rat/library/{name}/src/lib.rt{uses}")));
    for unit in units {
        let uses: String = unit.uses.iter().map(|u| format!(",{}", crate::project::krate(u))).collect();
        words.push(format!("{}={}/{},core,std{uses}", unit.krate(), unit.krate(), unit.root));
    }
    let line = words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ");
    let script =
        format!("d=$(mktemp -d /rat/run/XXXXXX); trap 'rm -rf \"$d\"' EXIT; mkdir \"$d/in\"; cd \"$d/in\"; tar xf -; {line} >&2; cat ../out");
    let files: Vec<_> = sources(units).collect();
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = docker(&["exec", "-i", &container(), "sh", "-ec", &script], Some(&tar))?;
    let said = String::from_utf8_lossy(&done.stderr).into_owned();
    if !done.status.success() {
        bail!("Rattle can't compile it.\n{}", said.trim());
    }
    Ok((done.stdout, said))
}

/// Run an executable in the container as nobody, so it can't touch the prover or its results.
pub fn run(program: &[u8], args: &[String]) -> Result<i32> {
    let place = format!("/rat/run/{}-{}", &util::sha256(program)[..16], std::process::id());
    let name = container();
    ran(&["exec", "-i", &name, "sh", "-ec", &format!("cat > {place} && chmod 755 {place}")], Some(program))?;
    let mut command = Command::new("docker");
    command.args(["exec", "-i"]);
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        command.arg("-t");
    }
    let status = command.args(["-u", "65534:65534", "-w", "/tmp", &name, &place]).args(args).status()?;
    docker(&["exec", &name, "rm", "-f", &place], None)?;
    Ok(status.code().unwrap_or(1))
}

pub struct Verdict {
    pub name: String,
    pub proved: bool,
    pub log: String,
}

/// The name of a proof: a hash of all that it depends on.
fn keys(units: &[&Unit]) -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    for unit in units {
        let below: Vec<String> = unit.uses.iter().map(|u| format!("{u} {}", keys.get(u).cloned().unwrap_or_default())).collect();
        let said = format!(
            "{STEPS}\n{}\n{}\n{}\n{}\n{:?}\n{:?}\n{:?}\n{}",
            told("id"),
            unit.krate(),
            unit.root,
            digest(&unit.files),
            unit.manifest.package.axioms,
            unit.manifest.package.unproved,
            conditions(unit),
            below.join("\n")
        );
        keys.insert(unit.name.clone(), util::sha256(said.as_bytes())[..32].to_string());
    }
    keys
}

/// The words of one step, from the recipe for a sample crate that uses only `std`.
fn step_words(step: &str, unit: &Unit, at: &dyn Fn(&str, &str) -> String, below: &[&Unit]) -> Result<Vec<String>> {
    let sample = told("sample");
    let own = format!("gen/{sample}/{sample}.");
    let given: Vec<&str> = RECIPE["steps"][step].as_array().into_iter().flatten().filter_map(|w| w.as_str()).collect();
    let (name, krate) = (&unit.name, unit.krate());
    let mut words = vec![given.first().context("the recipe is empty")?.to_string(), step.to_string()];
    let mut i = 2;
    while i < given.len() {
        let (option, value) = (given[i], given.get(i + 1).copied().unwrap_or_default());
        match option {
            "--crate-name" => words.extend([option.to_string(), krate.clone()]),
            "--output" | "--codegen-output" => {
                let ending = value.rsplit_once('.').map_or("", |v| v.1);
                words.extend([option.to_string(), at(name, &format!("{krate}.{ending}"))]);
            }
            "--threads" => words.extend([option.to_string(), "$threads".to_string()]),
            _ if !option.starts_with("--") || option == "--untracked" => break,
            _ if value.contains(&own) => {}
            _ => words.extend([option.to_string(), value.to_string()]),
        }
        i += 2;
    }
    let made = |u: &str, ending: &str| at(u, &format!("{}.{ending}", crate::project::krate(u)));
    if step == "typing" {
        for u in below {
            words.extend(["--contracts".to_string(), made(&u.name, "contracts")]);
        }
        words.push(made(name, "theorem"));
        return Ok(words);
    }
    words.extend(conditions(unit));
    for u in &unit.uses {
        words.extend(["--interface".to_string(), made(u, "rti"), "--codegen-interface".to_string(), made(u, "rtc")]);
        if step != "interface" {
            words.extend(["--contracts".to_string(), made(u, "contracts")]);
        }
    }
    for axiom in unit.manifest.package.axioms.iter().filter(|_| step != "interface") {
        words.extend(["--axiom".to_string(), axiom.clone()]);
    }
    for path in unit.files.keys().filter(|p| p.ends_with(".antt")) {
        let is_impls = path == "proofs/Impls.antt" || path.starts_with("proofs/Impls/");
        let label = match path.split_once('/') {
            Some(("specs", rest)) if step == "contracts" => rest.to_string(),
            Some(("lemmas", rest)) if step == "contracts" => format!("Lemmas/{rest}"),
            Some(("proofs", _)) if step == "contracts" && is_impls => format!("../{path}"),
            Some(("proofs", rest)) if step == "theorem" => rest.to_string(),
            _ => continue,
        };
        words.extend(["--antt".to_string(), format!("{label}={}", at(name, path))]);
    }
    if step == "theorem" {
        for module in &unit.manifest.package.unproved {
            words.extend(["--unproved-module".to_string(), module.clone()]);
        }
        words.extend(["--contracts".to_string(), made(name, "contracts")]);
    }
    if given.contains(&"--untracked") {
        words.push("--untracked".to_string());
    }
    words.push(at(name, &unit.root));
    Ok(words)
}

/// Prove each unit against the exact versions below it, dependencies first. A proof that was done before is kept.
pub fn prove(units: &[&Unit]) -> Result<Vec<Verdict>> {
    let keys = keys(units);
    let at = |name: &str, path: &str| format!("work/{}/{path}", keys[name]);
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
    for unit in units {
        let below = crate::project::below(units, unit);
        depth.insert(&unit.name, unit.uses.iter().filter_map(|u| depth.get(u.as_str())).max().map_or(0, |d| d + 1));
        let mut steps = String::from("cd /rat/view\n");
        let set: String = RECIPE["environment"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("export {k}={}\n", quoted(v.as_str().unwrap_or_default())))
            .collect();
        steps += &set;
        for step in ["interface", "contracts", "theorem", "typing"] {
            let words = step_words(step, unit, &at, &below)?;
            let line: Vec<String> = words.iter().map(|w| if w == "$threads" { "$threads".to_string() } else { quoted(w) }).collect();
            steps += &format!("{}\n", line.join(" "));
        }
        let key = &keys[&unit.name];
        files.push((format!("{key}/steps"), steps.into_bytes()));
        files.push((format!("{key}/needs"), unit.uses.iter().map(|u| format!("{}\n", keys[u])).collect::<String>().into_bytes()));
        files.extend(unit.files.iter().map(|(p, b)| (format!("{key}/{p}"), b.clone())));
    }
    // The recipe's paths start at /rattle, and rat's own work is beside them.
    let mut script = String::from(
        "mkdir -p /rat/view /rat/work; for p in /rattle/bazel-out /rattle/external /rat/work; do ln -sfn $p /rat/view/$(basename $p); done
n=$(mktemp -d /rat/run/XXXXXX); trap 'rm -rf \"$n\"' EXIT; tar xf - -C \"$n\"
cat > \"$n/one\" <<'END'
cd /rat/work/$1 && touch . && [ ! -e proved ] || exit 0
for each in $(cat needs); do [ -e ../$each/proved ] || { echo 'error: a package that this one uses is not proved' > log; exit 0; }; done
if sh -e steps > log 2>&1; then rm -rf *.cache; touch proved; else rm -rf *.cache; fi
END
exec 9> /rat/lock; flock 9
(cd \"$n\"; for k in */; do [ -e /rat/work/$k/proved ] || { rm -rf /rat/work/$k; mv $k /rat/work/; }; done)
",
    );
    let cpus = processors()?.div_ceil(2);
    for level in 0..=depth.values().max().copied().unwrap_or(0) {
        let these: Vec<&str> = units.iter().filter(|u| depth[u.name.as_str()] == level).map(|u| keys[&u.name].as_str()).collect();
        // A proof can take 5 GB, so few run at once, and they share the processors.
        let jobs = these.len().min(cpus.div_ceil(2)).min(4);
        script += &format!("export threads={}; echo {} | xargs -n1 -P{jobs} sh \"$n/one\"\n", (cpus / jobs.max(1)).max(1), these.join(" "));
    }
    script += "cd /rat/work\n";
    for unit in units {
        let key = &keys[&unit.name];
        script += &format!("[ -e {key}/proved ] && echo '{key} proved' || echo '{key} failed'; tail -c 4000 {key}/log | sed 's/^/| /'\n");
    }
    // Keep the newest few hundred proofs.
    script += "ls -1t | tail -n +400 | xargs -r rm -rf\n";
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = ran(&["exec", "-i", &container(), "sh", "-ec", &script], Some(&tar))?;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let mut verdicts: Vec<Verdict> = vec![];
    for line in said.lines() {
        if let Some(text) = line.strip_prefix("| ") {
            if let Some(last) = verdicts.last_mut() {
                last.log += text;
                last.log += "\n";
            }
        } else if let Some((key, word)) = line.split_once(' ')
            && let Some(unit) = units.iter().find(|u| keys[&u.name] == key)
        {
            verdicts.push(Verdict { name: unit.name.clone(), proved: word == "proved", log: String::new() });
        }
    }
    // Rattle names the folder of a proof, and a reader knows the package.
    for verdict in &mut verdicts {
        for (name, key) in &keys {
            verdict.log = verdict.log.replace(&format!("work/{key}/"), &format!("{name}/"));
        }
    }
    if verdicts.len() != units.len() {
        bail!("the prover stopped early. {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(verdicts)
}
