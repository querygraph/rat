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
/// How long one step of a proof may take, unless somebody says otherwise. Most take seconds.
pub const PATIENCE: u32 = 1800;

/// What rat writes into a log when time was up, which says nothing about the proof.
pub const STOPPED: &str = "so rat stopped it";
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

/// Run a script in the container, with files for it to unpack where it says `$unpack`. Everything that it starts ends
/// when this rat does, even if somebody stops it: rat holds the script's input open, and the script watches it.
/// `$d` is a new folder that goes when it ends.
fn script(name: &str, script: &str, tar: &[u8]) -> Result<Output> {
    let whole = format!(
        "exec 3<&0 < /dev/null; (cat <&3 > /dev/null; kill -TERM 0) & w=$!; mkdir -p /rat/run; find /rat/run -mindepth 1 -maxdepth 1 -mmin +2880 -exec rm -rf {{}} +; d=$(mktemp -d /rat/run/XXXXXX)
trap 'kill $w 2> /dev/null; rm -rf \"$d\"' EXIT; trap 'exit 143' TERM INT
{script}"
    );
    // The watcher may only read what comes after the files.
    let whole =
        whole.replacen("exec 3<&0 < /dev/null;", &format!("exec 3<&0 < /dev/null; f=$(mktemp /tmp/rat-XXXXXX); head -c {} <&3 > $f;", tar.len()), 1);
    let whole = whole.replace("$unpack", "{ tar xf $f; rm -f $f; }");
    let mut command = Command::new("docker");
    command.args(["exec", "-i", name, "sh", "-ec", &whole]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().context("rat runs Rattle in Docker, and can't start `docker`")?;
    let mut pipe = child.stdin.take();
    std::thread::scope(|scope| {
        let sent = scope.spawn(move || {
            if let Some(pipe) = &mut pipe {
                let _ = pipe.write_all(tar).and_then(|()| pipe.flush());
            }
            pipe
        });
        let done = child.wait_with_output();
        drop(sent.join());
        Ok(done?)
    })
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
            whole.extend(util::download(&from, 1 << 30)?);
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

/// Clear finished proofs, and what runs that somebody killed left behind. Says how many went, and how many MB they had.
/// It writes nothing, since a full disk is why somebody would ask. A run can take long and has no lock, so its folder stays for two days. Another rat may be about to use a proof from the last hour.
pub fn clean() -> Result<Option<(usize, u64)>> {
    let name = container();
    if !docker(&["exec", &name, "true"], None)?.status.success() {
        return Ok(None);
    }
    let steps = "n=0; kb=0
for old in $(find /rat/work -mindepth 1 -maxdepth 1 -mmin +60 2> /dev/null; find /rat/run -mindepth 1 -maxdepth 1 -mmin +2880 2> /dev/null); do
  size=$(du -sk \"$old\" 2> /dev/null | cut -f1); lock=/rat/locks/${old##*/}
  if [ -e \"$lock\" ]; then flock -n \"$lock\" rm -rf \"$old\" || continue; else rm -rf \"$old\"; fi
  n=$((n + 1)); kb=$((kb + ${size:-0}))
done
echo $n $((kb / 1024))";
    let done = ran(&["exec", &name, "sh", "-c", steps], None)?;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let (many, size) = said.trim().split_once(' ').context("the prover didn't say what it cleared")?;
    Ok(Some((many.parse()?, size.parse()?)))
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
    for (key, value) in &unit.environment {
        words.extend(["--env".to_string(), format!("{}/{key}={value}", unit.krate())]);
    }
    if unit.tests {
        words.push("--tests".to_string());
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
    let steps = format!("mkdir \"$d/in\"; cd \"$d/in\"; $unpack; {line} >&2; cat ../out");
    let files: Vec<_> = sources(units).collect();
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = script(&container(), &steps, &tar)?;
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

/// One `#[test]`, and how it went.
pub struct Test {
    pub name: String,
    /// None if it's marked `#[ignore]` and wasn't asked for.
    pub passed: Option<bool>,
    /// Why it failed.
    pub why: String,
    pub seconds: f64,
    pub output: String,
}

/// What Rattle's own harness programs say. They and the protocol between them are Rattle's.
const HARNESS: &[(&str, &str)] = &[
    ("plain.rt", include_str!("../assets/harness/plain.rt")),
    ("with_io.rt", include_str!("../assets/harness/with_io.rt")),
    ("protocol.rt", include_str!("../assets/harness/protocol.rt")),
];

/// The program that runs those tests with `io` clauses. It proves what they require of the world before them.
pub fn io_harness(tested: &Unit) -> Result<Unit> {
    let own = crate::manifest::parse("[package]\nname = \"rat_io_tests\"\nversion = \"0.0.0\"\nroot = \"src/with_io.rt\"\n")?;
    let mut files: Files = HARNESS.iter().filter(|h| h.0 != "plain.rt").map(|(p, b)| (format!("src/{p}"), b.as_bytes().to_vec())).collect();
    files.insert("proofs/Lib.antt".into(), crate::project::TACTIC.as_bytes().to_vec());
    let mut unit = Unit::new(own, files)?;
    unit.uses.push(tested.name.clone());
    Ok(unit)
}

pub struct Asked<'a> {
    /// Parts of names. A test runs if it has one of them, or if there are none.
    pub filters: &'a [String],
    pub ignored: bool,
    pub seconds: u32,
}

impl Asked<'_> {
    fn wants(&self, name: &str) -> bool {
        self.filters.is_empty() || self.filters.iter().any(|f| name.contains(f.as_str()))
    }
}

/// The steps from source to object that `rattle build` doesn't do for a crate with its tests.
/// `at` says where each crate's results are, and `before` has every crate below this one.
fn object_steps(krate: &str, root: &str, conditions: &[String], uses: &[&str], before: &[String], at: &dyn Fn(&str) -> String) -> [String; 3] {
    let library = LIBRARY_CRATES.iter().map(|c| c.0).collect::<Vec<_>>().join(",");
    let line = |step: &str, words: &[String]| {
        let words: Vec<String> = words.iter().map(|w| quoted(w)).collect();
        format!("$R {step} --crate-name {} --library-crates {library} --threads $threads {}\n", quoted(krate), words.join(" "))
    };
    let own = |ending: &str| format!("{}.{ending}", at(krate));
    let mut reads: Vec<String> = conditions.to_vec();
    for used in uses {
        reads.extend(["--interface".to_string(), format!("{}.rti", at(used)), "--codegen-interface".to_string(), format!("{}.rtc", at(used))]);
    }
    reads.push(root.to_string());
    let with = |given: &[(&str, &str)], rest: &[String]| -> Vec<String> {
        given.iter().flat_map(|(option, ending)| [option.to_string(), own(ending)]).chain(rest.iter().cloned()).collect()
    };
    let mut object = vec![own("rtb")];
    object.extend(before.iter().map(|b| format!("{}.rtg", at(b))));
    [
        line("interface", &with(&[("--output", "rti"), ("--codegen-output", "rtc")], &reads)),
        line("bodies", &with(&[("--output", "rtb"), ("--export-output", "rtg")], &reads)),
        line("object", &with(&[("--output", "rts")], &object)),
    ]
}

/// Compile the last unit with its tests, dependencies first, and run each test in a process of its own. Nothing is proved.
pub fn test(units: &[&Unit], asked: &Asked) -> Result<Vec<Test>> {
    let tested = units.last().context("nothing to test")?;
    let program = format!("/rattle/{}", told("program"));
    let cpus = processors()?.div_ceil(2);
    let at = |name: &str| {
        let shelf = if LIBRARY_CRATES.iter().any(|c| c.0 == name) { "/rat/built" } else { "../o" };
        format!("{shelf}/{name}")
    };
    // Rattle's own library, once for each container.
    let mut before: Vec<String> = vec![];
    let mut library = String::new();
    for (name, uses) in LIBRARY_CRATES {
        let uses: Vec<&str> = uses.split(',').filter(|u| !u.is_empty()).collect();
        library += &object_steps(name, &format!("/rat/library/{name}/src/lib.rt"), &[], &uses, &before, &at).concat();
        before.push(name.to_string());
    }
    let mut steps = String::new();
    for unit in units {
        let names: Vec<String> = unit.uses.iter().map(|u| crate::project::krate(u)).collect();
        let uses: Vec<&str> = ["core", "std"].into_iter().chain(names.iter().map(String::as_str)).collect();
        let (krate, root) = (unit.krate(), format!("{}/{}", unit.krate(), unit.root));
        let own = object_steps(&krate, &root, &conditions(unit), &uses, &before, &at);
        if unit.tests {
            // The list needs only what is below, so a crate with no tests is found out before the slow part.
            let list = own[0].replacen("$R interface", "$R test-list", 1).replacen(&quoted(&format!("{}.rti", at(&krate))), "../list", 1);
            let list = list.replacen(&format!("{} {}", quoted("--codegen-output"), quoted(&format!("{}.rtc", at(&krate)))), "", 1);
            steps += &format!(
                "if ! {} 2> ../said; then if grep -q 'has no tests' ../said; then exit 0; fi; cat ../said >&2; exit 1; fi\n",
                list.trim_end()
            );
        }
        steps += &own.concat();
        before.push(krate);
    }
    let krate = tested.krate();
    for harness in ["plain", "with_io"] {
        let own = object_steps(harness, &format!("rat_harness/{harness}.rt"), &[], &["core", "std", &krate], &before, &at);
        steps += &own[1..].concat();
        let objects: String = before.iter().map(|b| format!("{}.rts ", quoted(&at(b)))).collect();
        steps += &format!("$R link --crate-name {harness} --unproved --threads $threads --output ../{harness} {objects} ../o/{harness}.rts\n");
    }
    let id = format!("test-{}-{}", std::process::id(), &util::sha256(format!("{:?}{krate}", std::time::SystemTime::now()).as_bytes())[..8]);
    let whole = format!(
        "R={}; threads={cpus}; mkdir -p /rat/built /rat/run/{id}/in /rat/run/{id}/o; chmod 755 /rat/run /rat/run/{id}; cd /rat/run/{id}/in; $unpack
exec 9> /rat/built.lock; flock 9
if [ \"$(cat /rat/built/whole 2> /dev/null)\" != {} ]; then rm -rf /rat/built/*
{library}echo {} > /rat/built/whole; fi
flock -u 9
{steps}chmod 755 ../plain ../with_io; cat ../list",
        quoted(&program),
        LIBRARY.trim(),
        LIBRARY.trim()
    );
    let mut files: Vec<(String, Vec<u8>)> = sources(units).collect();
    files.extend(HARNESS.iter().map(|(p, b)| (format!("rat_harness/{p}"), b.as_bytes().to_vec())));
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let name = container();
    let went = script(&name, &whole, &tar).and_then(|built| {
        if !built.status.success() {
            bail!("Rattle can't compile `{}` with its tests.\n{}", tested.name, String::from_utf8_lossy(&built.stderr).trim());
        }
        for line in String::from_utf8_lossy(&built.stderr).lines().filter(|l| !l.contains("this build checks no proof")) {
            eprintln!("{line}");
        }
        run_tests(&name, &id, &krate, &String::from_utf8_lossy(&built.stdout), asked, cpus)
    });
    docker(&["exec", &name, "rm", "-rf", &format!("/rat/run/{id}")], None)?;
    went
}

fn run_tests(container: &str, id: &str, krate: &str, list: &str, asked: &Asked, jobs: usize) -> Result<Vec<Test>> {
    struct Known {
        id: String,
        /// The text that the panic has to have, if it should panic.
        panics: Option<Vec<u8>>,
        runs: bool,
    }
    let mut found: Vec<(Known, Test)> = vec![];
    for line in list.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let (Some(own), Some(name)) = (words.first(), words.get(1)) else { bail!("Rattle's list of tests has the line `{line}`") };
        if own.is_empty() || !own.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("Rattle's list of tests has the line `{line}`");
        }
        let name = name.strip_prefix(krate).and_then(|n| n.strip_prefix("::")).unwrap_or(name).to_string();
        if !asked.wants(&name) {
            continue;
        }
        let ignored = words.get(2) == Some(&"ignored");
        let panics = (words.get(2) == Some(&"panics")).then(|| util::unhex(words.get(3).copied().unwrap_or_default())).transpose()?;
        let known = Known { id: own.to_string(), panics, runs: !ignored || asked.ignored };
        found.push((known, Test { name, passed: None, why: String::new(), seconds: 0.0, output: String::new() }));
    }
    // As nobody, so a test can't touch the prover, its results or what is built. The output comes back in hexadecimal.
    let script = format!(
        "t=$(mktemp -d /tmp/rat-XXXXXX); trap 'rm -rf \"$t\"' EXIT; cat > \"$t/ids\"; ulimit -c 0; ulimit -f 40960; mkdir \"$t/now\"; cd \"$t/now\"
cat > \"$t/one\" <<'END'
# BusyBox has no finer clock. This one counts hundredths of a second.
clock() {{ read up rest < /proc/uptime; echo \"${{up%.*}}${{up#*.}}\"; }}
from=$(clock); o=$1/$2
for h in plain with_io; do
  s=0; {{ timeout -k 5 {} /rat/run/{id}/$h $2 < /dev/null > $o.out 2> $o.err; }} 2> /dev/null || s=$?
  [ $s = 52 ] || break
done
hex() {{ head -c 100000 $1 | od -An -v -tx1 | tr -d ' \\n'; }}
{{ echo \"$2 $s $(( ($(clock) - from) * 10 )) .$(hex $o.out) .$(hex $o.err)\"; }} > $o.said
END
xargs -r -n1 -P{jobs} sh \"$t/one\" \"$t\" < \"$t/ids\" || true
cat \"$t\"/*.said",
        asked.seconds
    );
    let ids: String = found.iter().filter(|(k, _)| k.runs).map(|(k, _)| format!("{}\n", k.id)).collect();
    if !ids.is_empty() {
        let done = ran(&["exec", "-i", "-u", "65534:65534", "-w", "/tmp", container, "sh", "-c", &script], Some(ids.as_bytes()))?;
        for line in String::from_utf8_lossy(&done.stdout).lines() {
            let words: Vec<&str> = line.split(' ').collect();
            let [own, status, millis, out, err] = words[..] else { bail!("a test's result can't be read") };
            let Some((known, test)) = found.iter_mut().find(|(k, _)| k.id == own) else { bail!("a test that nobody asked for has a result") };
            let (out, err) = (util::unhex(&out[1..])?, util::unhex(&err[1..])?);
            test.why = match (&known.panics, status) {
                (None, "50") => String::new(),
                (Some(text), "132") if has_message(&err, text) => String::new(),
                (Some(text), "132") => format!("it panicked without the message `{}`", String::from_utf8_lossy(text)),
                (_, "50") => "it didn't panic".into(),
                (_, "51") => "it returned an error".into(),
                (_, "52") => "the harness doesn't have it".into(),
                (_, "124" | "137" | "143") if millis.parse::<u64>().is_ok_and(|m| m + 100 >= u64::from(asked.seconds) * 1000) => {
                    format!("it took more than {} s", asked.seconds)
                }
                (_, "132") => "it panicked".into(),
                (_, "133") => "it ran out of stack or memory".into(),
                (_, other) => format!("it ended with status {other}"),
            };
            test.passed = Some(test.why.is_empty());
            test.seconds = millis.parse::<f64>().unwrap_or(0.0) / 1000.0;
            test.output = String::from_utf8_lossy(&[out, err].concat()).into_owned();
            // `timeout` names the signal that ended it, and `why` says that better.
            for signal in ["Illegal instruction", "Terminated", "Killed", "Trace/breakpoint trap"] {
                if let Some(rest) = test.output.trim_end().strip_suffix(signal) {
                    test.output = rest.to_string();
                }
            }
        }
    }
    if let Some((_, lost)) = found.iter().find(|(k, t)| k.runs && t.passed.is_none()) {
        bail!("the test `{}` has no result", lost.name);
    }
    Ok(found.into_iter().map(|(_, test)| test).collect())
}

/// Whether the panic's message has this text. It follows the last `panicked: ` or `panicked at PLACE:` that starts a line,
/// or else the first one, as in Rattle's own runner.
fn has_message(said: &[u8], text: &[u8]) -> bool {
    let said = String::from_utf8_lossy(said);
    let after = |from: usize| {
        let rest = &said[from + "panicked".len()..];
        match rest.strip_prefix(": ") {
            Some(message) => Some(message),
            None => rest.strip_prefix(" at ")?.split_once('\n').filter(|(place, _)| place.ends_with(':')).map(|(_, message)| message),
        }
    };
    let all: Vec<(usize, &str)> = said.match_indices("panicked").filter_map(|(i, _)| Some((i, after(i)?))).collect();
    let starts = |i: usize| i == 0 || said.as_bytes()[i - 1] == b'\n';
    let message = all.iter().rev().find(|(i, _)| starts(*i)).or(all.first()).map_or("", |m| m.1);
    message.contains(&*String::from_utf8_lossy(text))
}

pub struct Verdict {
    pub name: String,
    pub proved: bool,
    /// Whether anything in it was there to prove: Rattle's contracts name each item.
    pub covers_code: bool,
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
pub fn prove(units: &[&Unit], seconds: u32) -> Result<Vec<Verdict>> {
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
            steps += &format!("timeout -k 5 {seconds} {}\n", line.join(" "));
        }
        let key = &keys[&unit.name];
        files.push((format!("{key}.name"), unit.krate().into_bytes()));
        files.push((format!("{key}/steps"), steps.into_bytes()));
        files.push((format!("{key}/needs"), unit.uses.iter().map(|u| format!("{}\n", keys[u])).collect::<String>().into_bytes()));
        files.extend(unit.files.iter().map(|(p, b)| (format!("{key}/{p}"), b.clone())));
    }
    // The recipe's paths start at /rattle, and rat's own work is beside them.
    let mut steps = format!(
        "export d
free=$(df -Pk /rat | tail -1 | awk '{{print $4}}')
[ \"$free\" -gt 2000000 ] || {{ echo \"its disk is nearly full, with $((free / 1024)) MB free. Docker holds it: \\`docker system df\\` shows what is there\" >&2; exit 1; }}
mkdir -p /rat/work /rat/view /rat/locks; exec 9> /rat/locks/view; flock 9
for p in /rattle/bazel-out /rattle/external /rat/work; do [ -e /rat/view/${{p##*/}} ] || ln -s $p /rat/view/${{p##*/}}; done; exec 9>&-
cd \"$d\"; $unpack
cat > one <<'END'
# Another rat may want the same proof. It waits here, and then finds it done.
exec 8> /rat/locks/$1; flock 8; cd /rat/work
if [ -e $1/proved ]; then touch $1; cd $1; else
  rm -rf $1; mv \"$d/$1\" $1; cd $1
  for each in $(cat needs); do [ -e ../$each/proved ] || {{ echo 'error: a package that this one uses is not proved' > \"$d/$1.log\"; exit 0; }}; done
  # A proof can take 5 GB, so only a few run at once, whoever asked for them.
  while :; do for slot in 1 2 3 4; do exec 7> /rat/locks/slot$slot; flock -n 7 && break 2; done; sleep 1; done
  if sh -e steps > log 2>&1; then touch proved; else
    case $? in 124|137|143) echo 'error: a step took more than {seconds} s, {STOPPED}' >> log;; esac
  fi
  rm -rf *.cache
fi
cp log \"$d/$1.log\"; [ -e proved ] || exit 0
# Say what was found now, while no other rat can clear it away.
if LC_ALL=C grep -aqE \"(^|[^A-Za-z0-9_:])$(cat \"$d/$1.name\")::\" *.contracts; then echo proved; else echo empty; fi > \"$d/$1.found\"
END
"
    );
    let cpus = processors()?.div_ceil(2);
    for level in 0..=depth.values().max().copied().unwrap_or(0) {
        let these: Vec<&str> = units.iter().filter(|u| depth[u.name.as_str()] == level).map(|u| keys[&u.name].as_str()).collect();
        // They share the processors.
        let jobs = these.len().min(cpus.div_ceil(2)).min(4);
        steps += &format!("export threads={}; echo {} | xargs -n1 -P{jobs} sh \"$d/one\"\n", (cpus / jobs.max(1)).max(1), these.join(" "));
    }
    for unit in units {
        let key = &keys[&unit.name];
        steps += &format!("echo \"{key} $(cat {key}.found 2> /dev/null || echo failed)\"; tail -c 4000 {key}.log | sed 's/^/| /'\n");
    }
    // Keep the newest few hundred proofs, and those that another rat may be about to use.
    steps += "cd /rat/work; ls -1t | tail -n +400 | while read -r old; do
  [ -n \"$(find \"$old\" -maxdepth 0 -mmin +360 2> /dev/null)\" ] || continue
  (flock -n 8 || exit 0; rm -rf \"$old\") 8> \"/rat/locks/$old\" 2> /dev/null || true
done\n";
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = script(&container(), &steps, &tar)?;
    if !done.status.success() {
        bail!("the prover stopped. {}", String::from_utf8_lossy(&done.stderr).trim());
    }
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
            verdicts.push(Verdict { name: unit.name.clone(), proved: word != "failed", covers_code: word == "proved", log: String::new() });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panics_message() {
        assert!(has_message(b"thread panicked at src/lib.rt:3:4:\ntoo big\n", b"too big"));
        assert!(has_message(b"panicked: a\nnoise\npanicked: b\n", b"b"));
        assert!(!has_message(b"panicked: a\npanicked: b\n", b"a"));
        assert!(has_message(b"", b"") && !has_message(b"too big", b"too big"));
    }
}
