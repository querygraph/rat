//! Rattle, in a container of rat's own. It has no network and mounts nothing: sources go in and results come out as
//! streams, so it works whatever folders Docker shares with this machine, and with a Docker on another one.
//!
//! The image is Rox's prover, which has Rattle with its library and logic already proved. The `grotto-prover` crate gets and
//! starts it, for rat and for Rox. rat adds the library's sources, which Rattle needs to compile a program.
use crate::pack::Files;
use crate::project::Unit;
use crate::util;
use anyhow::{Context, Result, bail};
pub use grotto_prover::{RECIPE, rattle, told};
use grotto_prover::{docker, processors, ran};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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

/// A separate Docker container for a job that needs a prover of its own.
/// Its name changes where a proof is kept, never what that proof says.
pub struct Worker {
    pub name: Option<String>,
    pub requested_cpus: Option<u32>,
    pub container: String,
}

pub fn worker() -> Result<Worker> {
    let setting = |key: &str| std::env::var_os(key).map(|s| s.into_string().map_err(|_| anyhow::anyhow!("{key} must be UTF-8"))).transpose();
    let name = setting("RAT_WORKER")?;
    let mut container = format!("rat-{}", told("id"));
    if let Some(s) = &name {
        if !(1..=24).contains(&s.len()) || !s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
            bail!("RAT_WORKER must have 1 to 24 lowercase ASCII letters, digits or hyphens");
        }
        container.push('-');
        container.push_str(s);
    }
    let requested_cpus = match setting("RAT_WORKER_CPUS")? {
        None => None,
        Some(_) if name.is_none() => bail!("RAT_WORKER_CPUS needs a RAT_WORKER"),
        Some(s) => {
            let count = s.parse::<u32>().ok().filter(|&v| v > 0 && s.bytes().all(|c| c.is_ascii_digit()));
            Some(count.context("RAT_WORKER_CPUS must be a positive whole number")?)
        }
    };
    Ok(Worker { name, requested_cpus, container })
}

impl Worker {
    fn cpus(&self) -> Result<usize> {
        match self.requested_cpus {
            Some(n) => Ok(n as usize),
            None => Ok(processors().context("Docker isn't running")?.div_ceil(2)),
        }
    }

    // Docker keeps --cpus in billionths of a CPU. Zero means no limit.
    // Changing the limit in place would change a job already using this name.
    fn check_limit(&self) -> Result<()> {
        if self.name.is_some() {
            let cpus = self.cpus()?;
            let done = ran(&["inspect", "--type", "container", "--format", "{{.HostConfig.NanoCpus}}", &self.container], None)?;
            let limit: u64 =
                String::from_utf8_lossy(&done.stdout).trim().parse().with_context(|| format!("can't read the CPU limit of {}", self.container))?;
            if limit != cpus as u64 * 1_000_000_000 {
                let actual = if limit == 0 { "no limit".to_owned() } else { format!("{} CPUs", limit as f64 / 1e9) };
                bail!("{} has {actual}, expected {cpus} CPUs. Choose another RAT_WORKER or use the existing limit.", self.container);
            }
        }
        Ok(())
    }
}

/// Run a script in the container, with files for it to unpack where it says `$unpack`. Everything that it starts ends
/// when this rat does, even if somebody stops it: rat holds the script's input open, and the script watches it.
/// `$d` is a new folder that goes when it ends.
fn script(name: &str, script: &str, tar: &[u8]) -> Result<Output> {
    let whole = format!(
        "exec 3<&0 < /dev/null; (cat <&3 > /dev/null; kill -TERM 0) & w=$!; mkdir -p /rat/run; find /rat/run -mindepth 1 -maxdepth 1 -mmin +2880 -exec rm -rf {{}} + 2> /dev/null || true; d=$(mktemp -d /rat/run/XXXXXX)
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

/// Have the container up. Only the first time takes long.
pub fn start() -> Result<()> {
    let worker = worker()?;
    let name = &worker.container;
    if has_library(name)? {
        return worker.check_limit();
    }
    let cpus = worker.cpus()?.to_string();
    let fetch = |from: &str, to: &mut dyn Write| {
        let got = util::download(from, 1 << 30).map_err(|e| format!("{e:#}"))?;
        to.write_all(&got).map_err(|e| e.to_string())
    };
    let setup = grotto_prover::Setup {
        container: name.clone(),
        options: ["--cpus", &cpus, "--cap-drop", "ALL", "--security-opt", "no-new-privileges"].map(str::to_string).into(),
        files: vec![],
        cache: util::cache()?,
        site: None,
        fetch: &fetch,
    };
    setup.start(|| {
        worker.check_limit()?;
        ready(name)
    })?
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
    ran(&["exec", "-i", name, "sh", "-ec", "mkdir -p /rat/work /rat/run && rm -rf /rat/library && tar xf - -C /rat"], Some(&mut tar.as_slice()))?;
    ran(&["exec", "-i", name, "sh", "-ec", "cat > /rat/library.sha256"], Some(&mut LIBRARY.as_bytes()))?;
    Ok(())
}

/// Clear finished proofs, and what runs that somebody killed left behind. Says how many went, and how many MB they had.
/// It writes nothing, since a full disk is why somebody would ask. A run can take long and has no lock, so its folder stays for two days. Another rat may be about to use a proof from the last hour.
pub fn clean() -> Result<Option<(usize, u64)>> {
    let worker = worker()?;
    let name = &worker.container;
    if !docker(&["exec", name, "true"], None)?.status.success() {
        return Ok(None);
    }
    worker.check_limit()?;
    let steps = "n=0; kb=0
for old in $(find /rat/work -mindepth 1 -maxdepth 1 -mmin +60 2> /dev/null; find /rat/run -mindepth 1 -maxdepth 1 -mmin +2880 2> /dev/null); do
  size=$(du -sk \"$old\" 2> /dev/null | cut -f1); lock=/rat/locks/${old##*/}
  if [ -e \"$lock\" ]; then flock -n \"$lock\" rm -rf \"$old\" || continue; else rm -rf \"$old\"; fi
  n=$((n + 1)); kb=$((kb + ${size:-0}))
done
echo $n $((kb / 1024))";
    let done = ran(&["exec", name, "sh", "-c", steps], None)?;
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

/// Where a build finds the profile. No package can have this name.
const PROFILE: &str = "rat.profile";

/// What ran most when a program was last measured. Rattle passes over each line that it can't use, so a file of another
/// kind would do nothing, and nobody would know.
pub fn profile(path: &Path) -> Result<Vec<u8>> {
    let bytes = util::read(path).context("rat.toml has a `profile`")?;
    if !std::str::from_utf8(&bytes).is_ok_and(|text| text.lines().any(|l| l.starts_with("f ") || l.starts_with("c "))) {
        bail!("{} isn't a profile: it has no line that Rattle would use", path.display());
    }
    Ok(bytes)
}

/// Compile a program from its units, dependencies first, with no proofs. Gives the executable and what Rattle said.
pub fn build(units: &[&Unit], release: bool, profile: Option<&[u8]>) -> Result<(Vec<u8>, String)> {
    let line = build_words(units, release, profile.is_some())?.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ");
    let steps = format!("mkdir \"$d/in\"; cd \"$d/in\"; $unpack; {line} >&2; cat ../out");
    let files: Vec<_> = sources(units).chain(profile.map(|p| (PROFILE.to_string(), p.to_vec()))).collect();
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = script(&worker()?.container, &steps, &tar)?;
    let said = String::from_utf8_lossy(&done.stderr).into_owned();
    if !done.status.success() {
        bail!("Rattle can't compile it.\n{}", said.trim());
    }
    Ok((done.stdout, said))
}

fn build_words(units: &[&Unit], release: bool, profile: bool) -> Result<Vec<String>> {
    let last = units.last().context("nothing to build")?;
    let program = format!("/rattle/{}", told("program"));
    let mut words: Vec<String> = [&program, "build", "--unproved", "--crate-name", &last.krate(), "--output", "../out"].map(str::to_string).into();
    words.extend(["--library-crates".to_string(), LIBRARY_CRATES.iter().map(|c| c.0).collect::<Vec<_>>().join(",")]);
    if release {
        // All crates as one: rat compiles each of them anyway, so this costs little more.
        words.extend(["-O3", "--whole-program"].map(str::to_string));
        if profile {
            words.extend(["--profile", PROFILE].map(str::to_string));
        }
    }
    for unit in units {
        words.extend(conditions(unit));
    }
    words.extend(LIBRARY_CRATES.iter().map(|(name, uses)| format!("{name}=/rat/library/{name}/src/lib.rt{uses}")));
    for unit in units {
        let uses: String = unit.uses.iter().map(|u| format!(",{}", crate::project::krate(u))).collect();
        words.push(format!("{}={}/{},core,std{uses}", unit.krate(), unit.krate(), unit.root));
    }
    Ok(words)
}

/// Files that a program gets, each with the name that it sees. They are opened here, before anything is compiled, so a
/// wrong name is known at once.
pub fn handed(paths: &[PathBuf]) -> Result<Vec<(String, File)>> {
    let mut files: Vec<(String, File)> = vec![];
    for path in paths {
        let shown = path.display();
        if !std::fs::metadata(path).with_context(|| format!("can't read {shown}"))?.is_file() {
            bail!("`--with` takes files, and {shown} isn't one");
        }
        let name = path.file_name().and_then(|n| n.to_str()).with_context(|| format!("the name of {shown} isn't UTF-8"))?;
        if files.iter().any(|f| f.0 == name) {
            bail!("two of the files are called {name}, and the program could see only one of them");
        }
        files.push((name.to_string(), File::open(path).with_context(|| format!("can't read {shown}"))?));
    }
    Ok(files)
}

/// Whom programs and tests run as in the container.
const NOBODY: &str = "65534:65534";

/// Run an executable in the container as nobody, so it can't touch the prover or its results. It starts in a new folder
/// with copies of the files that it was given, and what it writes there goes with the folder.
pub fn run(program: &[u8], args: &[String], with: &mut [(String, File)]) -> Result<i32> {
    let place = format!("/rat/run/{}-{}", &util::sha256(program)[..16], std::process::id());
    let folder = format!("{place}.with");
    let name = worker()?.container;
    let mut start = || -> Result<i32> {
        ran(&["exec", "-i", &name, "sh", "-ec", &format!("cat > {place} && chmod 755 {place}")], Some(&mut &*program))?;
        if !with.is_empty() {
            // Root has no rights over others' files in this container, so nobody writes the copies itself.
            ran(&["exec", &name, "mkdir", "-m", "777", &folder], None)?;
        }
        for (file, bytes) in with.iter_mut() {
            // A read that fails here only ends the copy early, so its size has to be right too.
            let size = bytes.metadata()?.len().to_string();
            let steps =
                "cat > \"$1\"; n=$(stat -c %s \"$1\"); [ \"$n\" = \"$2\" ] || { echo \"the copy has $n bytes, and the file $2\" >&2; exit 1; }";
            let copy = ["exec", "-i", "-u", NOBODY, &name, "sh", "-ec", steps, "sh", &format!("{folder}/{file}"), &size];
            ran(&copy, Some(bytes)).with_context(|| format!("can't copy {file} into the container"))?;
        }
        let mut command = Command::new("docker");
        command.args(["exec", "-i"]);
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            command.arg("-t");
        }
        let at = if with.is_empty() { "/tmp" } else { &folder };
        let status = command.args(["-u", NOBODY, "-w", at, &name, &place]).args(args).status()?;
        Ok(status.code().unwrap_or(1))
    };
    let ended = start();
    if !with.is_empty() {
        docker(&["exec", "-u", NOBODY, &name, "find", &folder, "-mindepth", "1", "-delete"], None)?;
    }
    docker(&["exec", &name, "rm", "-rf", &place, &folder], None)?;
    ended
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
    /// Those that needn't run.
    pub known: BTreeSet<String>,
}

impl Asked<'_> {
    pub fn wants(&self, name: &str) -> bool {
        !self.known.contains(name) && self.has_name(name)
    }

    pub fn has_name(&self, name: &str) -> bool {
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

/// A hash of all that a test of the last unit can depend on, but for the clock and chance.
pub fn inputs(units: &[&Unit]) -> Option<String> {
    let mut all: String = units.last().and_then(|u| keys(units).remove(&u.name))?;
    HARNESS.iter().for_each(|(path, text)| all += &format!("\n{path}\n{text}"));
    Some(util::sha256(all.as_bytes()))
}

/// Compile the last unit with its tests, dependencies first, and run each test in a process of its own. Nothing is proved.
pub fn test(units: &[&Unit], asked: &Asked) -> Result<Vec<Test>> {
    let tested = units.last().context("nothing to test")?;
    let program = format!("/rattle/{}", told("program"));
    let worker = worker()?;
    let cpus = worker.cpus()?;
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
    let name = worker.container;
    let went = script(&name, &whole, &tar).and_then(|built| {
        if !built.status.success() {
            crate::said::found!("Rattle can't compile `{}` with its tests.\n{}", tested.name, String::from_utf8_lossy(&built.stderr).trim());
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
        "t=$(mktemp -d /tmp/rat-XXXXXX); trap 'rm -rf \"$t\"' EXIT; cat > \"$t/ids\"; ulimit -c 0; ulimit -f 4194304; mkdir \"$t/now\"; cd \"$t/now\"
cat > \"$t/one\" <<'END'
# BusyBox has no finer clock. This one counts hundredths of a second.
clock() {{ read up rest < /proc/uptime; echo \"${{up%.*}}${{up#*.}}\"; }}
from=$(clock); o=$1/$2
# A folder of its own, empty, under the name that Bazel gives it.
TEST_TMPDIR=$o.tmp; export TEST_TMPDIR; mkdir \"$TEST_TMPDIR\"
for h in plain with_io; do
  s=0; {{ timeout -k 5 {} /rat/run/{id}/$h $2 < /dev/null > $o.out 2> $o.err; }} 2> /dev/null || s=$?
  [ $s = 52 ] || break
done
hex() {{ head -c 100000 $1 | od -An -v -tx1 | tr -d ' \\n'; }}
{{ echo \"$2 $s $(( ($(clock) - from) * 10 )) .$(hex $o.out) .$(hex $o.err)\"; }} > $o.said
rm -rf \"$TEST_TMPDIR\" $o.out $o.err
END
xargs -r -n1 -P{jobs} sh \"$t/one\" \"$t\" < \"$t/ids\" || true
cat \"$t\"/*.said",
        asked.seconds
    );
    let ids: String = found.iter().filter(|(k, _)| k.runs).map(|(k, _)| format!("{}\n", k.id)).collect();
    if !ids.is_empty() {
        let done = ran(&["exec", "-i", "-u", NOBODY, "-w", "/tmp", container, "sh", "-c", &script], Some(&mut ids.as_bytes()))?;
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
                // Rattle leaves the message out there, so that such code needs nothing to print with.
                (_, "132") if own_words(&String::from_utf8_lossy(&err)).trim().is_empty() => {
                    "it panicked. For the message, put `use std::{assert, panic};` in the test module".into()
                }
                (_, "132") => "it panicked".into(),
                // The limit above, in blocks of 512 bytes.
                (_, "153") => "it made a file larger than 2 GB".into(),
                (_, "133") => "it ran out of stack or memory".into(),
                (_, other) => format!("it ended with status {other}"),
            };
            test.passed = Some(test.why.is_empty());
            test.seconds = millis.parse::<f64>().unwrap_or(0.0) / 1000.0;
            test.output = own_words(&String::from_utf8_lossy(&[out, err].concat())).to_string();
        }
    }
    if let Some((_, lost)) = found.iter().find(|(k, t)| k.runs && t.passed.is_none()) {
        bail!("the test `{}` has no result", lost.name);
    }
    Ok(found.into_iter().map(|(_, test)| test).collect())
}

/// What a test wrote itself. `timeout` names the signal that ended it, and says so if the machine kept a core. `why` says that better.
fn own_words(said: &str) -> &str {
    let end = said.trim_end();
    let end = end.strip_suffix(" (core dumped)").unwrap_or(end);
    let signals = ["Illegal instruction", "Terminated", "Killed", "Trace/breakpoint trap", "File size limit exceeded"];
    signals.iter().find_map(|signal| end.strip_suffix(signal)).unwrap_or(said)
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

/// A goal that is open, as Rattle names it, and the line that asks for it.
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Goal {
    pub name: String,
    pub line: Option<u32>,
    pub goal: String,
}

/// An error in a proof's log, with its place. `file` is the path inside the package, if the place is in one of its files.
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Place {
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub goals: Vec<Goal>,
}

impl Verdict {
    /// Where the proof fails. Rattle has no answer for programs, so this reads what it says to people, and `log` has all of it.
    pub fn places(&self) -> Vec<Place> {
        let mut places: Vec<Place> = vec![];
        for line in self.log.lines() {
            if let Some(message) = line.strip_prefix("error: ") {
                places.push(Place { message: message.to_string(), file: None, line: None, column: None, goals: vec![] });
                continue;
            }
            let (Some(place), line) = (places.last_mut(), line.trim_start()) else { continue };
            if let (Some(at), None) = (line.strip_prefix("--> "), &place.file) {
                let mut parts = at.trim_end().rsplitn(3, ':');
                let (column, line, file) = (parts.next(), parts.next(), parts.next());
                if let (Some(Ok(column)), Some(Ok(line)), Some(file)) = (column.map(str::parse), line.map(str::parse), file) {
                    let own = file.strip_prefix(&self.name).and_then(|f| f.strip_prefix('/')).unwrap_or(file);
                    (place.file, place.line, place.column) = (Some(own.to_string()), Some(line), Some(column));
                }
            } else if let Some((head, goal)) = line.strip_prefix("goal ").and_then(|l| l.split_once(" : ")) {
                let (name, line) = head.rsplit_once(", line ").map_or((head, None), |(name, line)| (name, line.parse().ok()));
                place.goals.push(Goal { name: name.to_string(), line, goal: goal.to_string() });
            }
        }
        places
    }
}

/// The name of a proof: a hash of all that it depends on.
fn keys(units: &[&Unit]) -> BTreeMap<String, String> {
    keys_of("", units)
}

/// The names that proofs have in one run only. The usual ones belong to no run.
fn keys_of(run: &str, units: &[&Unit]) -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    for unit in units {
        let below: Vec<String> = unit.uses.iter().map(|u| format!("{u} {}", keys.get(u).cloned().unwrap_or_default())).collect();
        let said = format!(
            "{run}{STEPS}\n{}\n{}\n{}\n{}\n{:?}\n{:?}\n{:?}\n{}",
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

/// Which of these have a finished proof here, as they are now. None if the prover isn't running: this starts nothing.
pub fn done(units: &[&Unit]) -> Result<BTreeSet<String>> {
    let keys = keys(units);
    let ask: String = keys.values().map(|key| format!("[ ! -e /rat/work/{key}/proved ] || echo {key}\n")).collect();
    let worker = worker()?;
    let Ok(answer) = ran(&["exec", "-i", &worker.container, "sh"], Some(&mut ask.as_bytes())) else {
        return Ok(BTreeSet::new());
    };
    worker.check_limit()?;
    let said = String::from_utf8_lossy(&answer.stdout);
    Ok(keys.into_iter().filter(|(_, key)| said.lines().any(|l| l == key)).map(|(name, _)| name).collect())
}

/// The words of one step, from the recipe for a sample crate that uses only `std`.
fn step_words(step: &str, unit: &Unit, at: &dyn Fn(&str, &str) -> String, below: &[&Unit]) -> Result<Vec<String>> {
    let sample = told("sample");
    let own = format!("gen/{sample}/{sample}.");
    // A trial is the theorem's step, which then checks the crate's own specs itself.
    let is_trial = step == "trial";
    let step = if is_trial { "theorem" } else { step };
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
        let spec = match path.split_once('/') {
            Some(("specs", rest)) => Some(rest.to_string()),
            Some(("lemmas", rest)) => Some(format!("Lemmas/{rest}")),
            Some(("proofs", _)) if is_impls => Some(format!("../{path}")),
            _ => None,
        };
        if let Some(label) = spec.filter(|_| step == "contracts" || is_trial) {
            let option = if is_trial { "--spec" } else { "--antt" };
            words.extend([option.to_string(), format!("{label}={}", at(name, path))]);
        }
        if let Some(rest) = path.strip_prefix("proofs/").filter(|_| step == "theorem") {
            words.extend(["--antt".to_string(), format!("{rest}={}", at(name, path))]);
        }
    }
    if step == "theorem" {
        for module in &unit.manifest.package.unproved {
            words.extend(["--unproved-module".to_string(), module.clone()]);
        }
        if is_trial {
            words.push("--trial".to_string());
        } else {
            words.extend(["--contracts".to_string(), made(name, "contracts")]);
        }
    }
    if given.contains(&"--untracked") {
        words.push("--untracked".to_string());
    }
    words.push(at(name, &unit.root));
    Ok(words)
}

/// A proof can take 5 GB, so only a few run at once, whoever asked for them.
const SLOT: &str = "while :; do for slot in 1 2 3 4; do exec 7> /rat/locks/slot$slot; flock -n 7 && break 2; done; sleep 1; done";

/// The folder with the paths of the recipe, which start at /rattle, and with rat's own work beside them.
const VIEW: &str = "mkdir -p /rat/work /rat/view /rat/locks; exec 9> /rat/locks/view; flock 9
for p in /rattle/bazel-out /rattle/external /rat/work; do [ -e /rat/view/${p##*/} ] || ln -s $p /rat/view/${p##*/}; done; exec 9>&-";

/// Prints a proof's log for `prove` to read. The first errors matter most, and the last lines say why it stopped, so a very
/// long log loses its middle. awk ends the last line too, or the next package's verdict would be lost in it.
const SHOW: &str = r#"show() {
  size=$(($(wc -c < "$1")))
  if [ "$size" -le 400000 ]; then cat "$1"; else
    head -c 390000 "$1" | sed '$d'
    echo "[rat left out about $(((size - 400000) / 1000 + 1)) KB of the log here]"
    tail -c 10000 "$1" | sed 1d
  fi | LC_ALL=C awk '{ print "| " $0 }'
}
"#;

fn start_of_steps() -> String {
    let each = RECIPE["environment"].as_object().into_iter().flatten();
    let set: String = each.map(|(k, v)| format!("export {k}={}\n", quoted(v.as_str().unwrap_or_default()))).collect();
    format!("cd /rat/view\n{set}")
}

fn step_line(words: &[String], seconds: u32) -> String {
    let line: Vec<String> = words.iter().map(|w| if w == "$threads" { w.clone() } else { quoted(w) }).collect();
    format!("timeout -k 5 {seconds} {}\n", line.join(" "))
}

/// The name of a function in Rattle's proofs. They write `a::b` as `a-b`.
fn in_proofs(name: &str) -> String {
    name.trim_end_matches("::").replace("::", "-")
}

/// Check only the last unit's functions whose names start with one of these, and what they use. The units below it are
/// proved. Says whether they passed, and what Rattle said. This is no proof, and nothing that rat keeps says that it was one.
/// AnTT's cache stays, so the next trial is faster.
pub fn trial(units: &[&Unit], seconds: u32, only: &[String]) -> Result<(bool, String)> {
    let worker = worker()?;
    let (unit, below) = units.split_last().context("nothing to prove")?;
    if let Some(bad) = prove(below, seconds)?.into_iter().find(|v| !v.proved) {
        bail!("`{}` uses `{}`, which isn't proved.\n{}", unit.name, bad.name, bad.log.trim());
    }
    let mut keys = keys(units);
    // The same for each trial of this package on top of the same ones.
    let uses: Vec<String> = unit.uses.iter().map(|u| format!("{u} {}", keys[u])).collect();
    let said = format!("trial\n{STEPS}\n{}\n{}\n{:?}\n{}", told("id"), unit.krate(), conditions(unit), uses.join("\n"));
    let key = util::sha256(said.as_bytes())[..32].to_string();
    keys.insert(unit.name.clone(), format!("{key}/now"));
    let at = |name: &str, path: &str| format!("work/{}/{path}", keys[name]);
    let mut words = step_words("trial", unit, &at, &crate::project::below(units, unit))?;
    let root = words.pop().context("the recipe is empty")?;
    let out = words.iter().position(|w| w == "--output").context("the recipe has no output")? + 1;
    // Beside the sources, which each trial writes anew, so that the cache stays.
    words[out] = format!("work/{key}/{}.theorem", unit.krate());
    words.extend(only.iter().flat_map(|name| ["--only".to_string(), in_proofs(name)]));
    words.push(root);
    let line = start_of_steps() + &step_line(&words, seconds);
    let mut files: Vec<(String, Vec<u8>)> = unit.files.iter().map(|(p, b)| (format!("now/{p}"), b.clone())).collect();
    files.push(("steps".to_string(), line.into_bytes()));
    let steps = format!(
        "export d; export threads={}
{VIEW}
cd \"$d\"; $unpack
exec 8> /rat/locks/{key}; flock 8; mkdir -p /rat/work/{key}; touch /rat/work/{key}
rm -rf /rat/work/{key}/now; mv \"$d/now\" /rat/work/{key}/now
{SLOT}
said=checked; sh -e steps > log 2>&1 || {{
  case $? in 124|137|143) echo 'error: a step took more than {seconds} s, {STOPPED}' >> log;; esac
  said=failed
}}
{SHOW}echo $said; show log\n",
        worker.cpus()?
    );
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = script(&worker.container, &steps, &tar)?;
    if !done.status.success() {
        bail!("the prover stopped. {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let (word, log) = said.split_once('\n').context("the prover said nothing")?;
    let log: String = log.lines().filter_map(|l| l.strip_prefix("| ")).map(|l| format!("{l}\n")).collect();
    Ok((word == "checked", log.replace(&format!("work/{key}/now/"), &format!("{}/", unit.name))))
}

/// Prove each unit against the exact versions below it, dependencies first. A proof that was done before is kept.
pub fn prove(units: &[&Unit], seconds: u32) -> Result<Vec<Verdict>> {
    prove_as("", units, seconds)
}

/// The same from nothing: only what this run did itself counts as done. What it made goes away again.
pub fn prove_anew(units: &[&Unit], seconds: u32, run: &str) -> Result<Vec<Verdict>> {
    let verdicts = prove_as(run, units, seconds);
    let forget: String = keys_of(run, units).values().map(|key| format!("rm -rf /rat/work/{key} /rat/locks/{key}\n")).collect();
    let cleared = ran(&["exec", "-i", &worker()?.container, "sh"], Some(&mut forget.as_bytes()));
    let verdicts = verdicts?;
    cleared?;
    Ok(verdicts)
}

fn prove_as(run: &str, units: &[&Unit], seconds: u32) -> Result<Vec<Verdict>> {
    if units.is_empty() {
        return Ok(vec![]);
    }
    let keys = keys_of(run, units);
    let at = |name: &str, path: &str| format!("work/{}/{path}", keys[name]);
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
    for unit in units {
        let below = crate::project::below(units, unit);
        depth.insert(&unit.name, unit.uses.iter().filter_map(|u| depth.get(u.as_str())).max().map_or(0, |d| d + 1));
        let mut steps = start_of_steps();
        for step in ["interface", "contracts", "theorem", "typing"] {
            steps += &step_line(&step_words(step, unit, &at, &below)?, seconds);
        }
        let key = &keys[&unit.name];
        files.push((format!("{key}.name"), unit.krate().into_bytes()));
        files.push((format!("{key}/steps"), steps.into_bytes()));
        files.push((format!("{key}/needs"), unit.uses.iter().map(|u| format!("{}\n", keys[u])).collect::<String>().into_bytes()));
        files.extend(unit.files.iter().map(|(p, b)| (format!("{key}/{p}"), b.clone())));
    }
    let mut steps = format!(
        "export d
free=$(df -Pk /rat | tail -1 | awk '{{print $4}}')
[ \"$free\" -gt 2000000 ] || {{ echo \"its disk is nearly full, with $((free / 1024)) MB free. Docker holds it: \\`docker system df\\` shows what is there\" >&2; exit 1; }}
{VIEW}
cd \"$d\"; $unpack
cat > one <<'END'
# Another rat may want the same proof. It waits here, and then finds it done.
exec 8> /rat/locks/$1; flock 8; cd /rat/work
if [ -e $1/proved ]; then touch $1; cd $1; else
  rm -rf $1; mv \"$d/$1\" $1; cd $1
  for each in $(cat needs); do [ -e ../$each/proved ] || {{ echo 'error: a package that this one uses is not proved' > \"$d/$1.log\"; exit 0; }}; done
  {SLOT}
  if sh -e steps > log 2>&1; then touch proved; else
    case $? in 124|137|143) echo 'error: a step took more than {seconds} s, {STOPPED}' >> log;; esac
  fi
  # No other step reads these, and they are most of what a proof leaves.
  rm -rf *.cache *.theorem *.typing
fi
cp log \"$d/$1.log\"; [ -e proved ] || exit 0
# Say what was found now, while no other rat can clear it away.
if LC_ALL=C grep -aqE \"(^|[^A-Za-z0-9_:])$(cat \"$d/$1.name\")::\" *.contracts; then echo proved; else echo empty; fi > \"$d/$1.found\"
END
"
    );
    let worker = worker()?;
    let cpus = worker.cpus()?;
    for level in 0..=depth.values().max().copied().unwrap_or(0) {
        let these: Vec<&str> = units.iter().filter(|u| depth[u.name.as_str()] == level).map(|u| keys[&u.name].as_str()).collect();
        // They share the processors.
        let jobs = these.len().min(cpus.div_ceil(2)).min(4);
        steps += &format!("export threads={}; echo {} | xargs -n1 -P{jobs} sh \"$d/one\"\n", (cpus / jobs.max(1)).max(1), these.join(" "));
    }
    steps += SHOW;
    for unit in units {
        let key = &keys[&unit.name];
        steps += &format!("echo \"{key} $(cat {key}.found 2> /dev/null || echo failed)\"; show {key}.log\n");
    }
    // Keep the newest few hundred proofs, and those that another rat may be about to use.
    steps += "cd /rat/work; ls -1t | tail -n +400 | while read -r old; do
  [ -n \"$(find \"$old\" -maxdepth 0 -mmin +360 2> /dev/null)\" ] || continue
  (flock -n 8 || exit 0; rm -rf \"$old\") 8> \"/rat/locks/$old\" 2> /dev/null || true
done\n";
    let tar = tar_of(files.iter().map(|(p, b)| (p.clone(), b.as_slice())))?;
    let done = script(&worker.container, &steps, &tar)?;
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
    fn a_signal_isnt_the_tests_own_word() {
        for said in ["", "Illegal instruction\n", "Illegal instruction (core dumped)\n"] {
            assert_eq!(own_words(said), "", "{said}");
        }
        assert_eq!(own_words("two\nKilled (core dumped)\n"), "two\n");
        for said in ["a line\n", "it was (core dumped)\n"] {
            assert_eq!(own_words(said), said);
        }
    }

    #[test]
    fn a_log_tells_where_a_proof_fails() {
        let log = "error: `get` has goals that proofs/ doesn't answer
 --> shop/src/lib.rt:12:5
  |
12 | pub fn get(s: &[u8], i: usize) -> u8 {
  | ^
      i : \u{2115}; --> not/a/place:1:1
    goal get_unchecked-requires, line 14 : \u{27e6}fits index self\u{27e7} where self = args.s
    goal returns, line 12 : \u{27e6}result : u8\u{27e7}
error: nothing here has a place

found 2 errors
";
        let verdict = Verdict { name: "shop".into(), proved: false, covers_code: false, log: log.into() };
        let goal = |name: &str, line, goal: &str| Goal { name: name.into(), line: Some(line), goal: goal.into() };
        let places = verdict.places();
        assert_eq!(places.len(), 2);
        assert_eq!((places[0].file.as_deref(), places[0].line, places[0].column), (Some("src/lib.rt"), Some(12), Some(5)));
        assert_eq!(places[0].message, "`get` has goals that proofs/ doesn't answer");
        assert_eq!(
            places[0].goals,
            [
                goal("get_unchecked-requires", 14, "\u{27e6}fits index self\u{27e7} where self = args.s"),
                goal("returns", 12, "\u{27e6}result : u8\u{27e7}")
            ]
        );
        assert_eq!((places[1].file.as_deref(), places[1].line, places[1].goals.len()), (None, None, 0));
    }

    #[test]
    fn only_a_release_build_follows_a_profile() {
        let own = crate::manifest::parse("[package]\nname = \"profile\"\nversion = \"1.0.0\"\n").unwrap();
        let unit = Unit::new(own, [("rat.toml".into(), vec![]), ("src/main.rt".into(), b"fn main() {}".to_vec())].into()).unwrap();
        let words = |release, profile| build_words(&[&unit], release, profile).unwrap().join(" ");
        assert!(words(true, true).contains(" -O3 --whole-program --profile rat.profile "));
        assert!(!words(true, false).contains("--profile") && !words(false, true).contains("--profile"));
    }

    #[test]
    fn a_long_log_keeps_its_start_and_its_end() {
        let folder = tempfile::tempdir().unwrap();
        let shown = |log: &str| {
            std::fs::write(folder.path().join("log"), log).unwrap();
            let done = Command::new("sh").args(["-ec", &format!("{SHOW}show log; echo next")]).current_dir(&folder).output().unwrap();
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
            String::from_utf8(done.stdout).unwrap()
        };
        assert_eq!(shown(""), "next\n");
        assert_eq!(shown("a\n\nb"), "| a\n| \n| b\nnext\n");
        let lines = |count: usize| (0..count).map(|i| format!("error {i}: ℕ is not 𝓁\n")).collect::<String>();
        let whole = lines(10_000);
        assert_eq!(shown(&whole).matches("| error").count(), 10_000);
        let (log, long) = (lines(30_000), shown(&lines(30_000)));
        assert!(log.len() > 600_000 && long.len() < 480_000);
        assert!(long.starts_with("| error 0: ") && long.ends_with("| error 29999: ℕ is not 𝓁\nnext\n"));
        assert_eq!(long.matches("KB of the log here]").count(), 1);
        // Every line is whole.
        assert!(long.lines().all(|l| l == "next" || l.starts_with("| [rat left out about ") || (l.starts_with("| error ") && l.ends_with("𝓁"))));
    }

    #[test]
    fn a_trials_names() {
        assert_eq!(["a::b", "a::", "impl-P-get", "next"].map(in_proofs), ["a-b", "a", "impl-P-get", "next"]);
    }

    #[test]
    fn a_panics_message() {
        assert!(has_message(b"thread panicked at src/lib.rt:3:4:\ntoo big\n", b"too big"));
        assert!(has_message(b"panicked: a\nnoise\npanicked: b\n", b"b"));
        assert!(!has_message(b"panicked: a\npanicked: b\n", b"a"));
        assert!(has_message(b"", b"") && !has_message(b"too big", b"too big"));
    }
}
