mod bazel;
mod cargo;
mod den;
mod iface;
mod manifest;
mod pack;
mod project;
mod prover;
mod release;
mod resolve;
mod rox;
mod site;
mod util;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use manifest::{Cap, ROX};
use project::{Mode, Project};
use semver::{Version, VersionReq};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

/// The package manager for Rattle.
#[derive(Parser)]
#[command(version, disable_help_subcommand = true)]
struct Cli {
    /// Use only what is already on this machine
    #[arg(long, global = true)]
    offline: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a package in a new folder
    New {
        name: String,
        /// Make a program rather than a library
        #[arg(long)]
        bin: bool,
    },
    /// Give this folder a rat.toml
    Init { name: Option<String> },
    /// Add packages, as NAME or NAME@REQUIREMENT
    Add(Add),
    /// Remove packages
    Remove {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Let a package do more than compute: io, foreign, axioms or unproved
    Grant {
        name: String,
        #[arg(required = true)]
        caps: Vec<Cap>,
    },
    /// Bring rat.lock up to date
    Lock {
        /// Fail if it isn't, and change nothing
        #[arg(long)]
        check: bool,
    },
    /// Move to newer versions, of all packages or of these
    Update { names: Vec<String> },
    /// Show what this project uses
    Tree {
        #[arg(long)]
        json: bool,
    },
    /// Show each way that this project comes to use a package
    Why { name: String },
    /// Compile the project, with no proofs
    Build {
        /// Fail if rat.lock is out of date
        #[arg(long)]
        locked: bool,
    },
    /// Compile the program and run it in the container
    Run {
        #[arg(long)]
        locked: bool,
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Check the proofs of the project and of all that it uses, together
    Prove {
        #[arg(long)]
        locked: bool,
        #[arg(long)]
        json: bool,
    },
    /// Copy the sources of all that this project uses into vendor/
    Vendor,
    /// Set the project up for Bazel, which then reads rat.lock by itself
    Bazel {
        /// A checkout of Rattle's folder `rattle`, rather than a download of its sources
        #[arg(long)]
        rattle: Option<String>,
        /// Only say whether the files are up to date
        #[arg(long)]
        check: bool,
    },
    /// Use the den's crates in an ordinary Cargo project, and say what is proved about each
    Cargo {
        /// Only say whether the project has what the den signed, for CI
        #[arg(long)]
        check: bool,
        /// Go back to the originals
        #[arg(long, conflicts_with = "check")]
        remove: bool,
        /// Leave this crate as it is
        #[arg(long, value_name = "NAME")]
        except: Vec<String>,
    },
    /// Say which releases in rat.lock were yanked, and what each package may do
    Audit {
        #[arg(long)]
        json: bool,
    },
    /// Find packages in the den
    Search {
        words: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show a package, or a roxified crate as rox:NAME
    Info {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Compare contracts: this project with its last release, or two releases of a package
    Diff {
        name: Option<String>,
        old: Option<Version>,
        new: Option<Version>,
        #[arg(long)]
        json: bool,
    },
    /// Set the smallest version that the changes since the last release allow
    Bump,
    /// Write the archive that `publish` would
    Pack,
    /// Check this package and put it in a checkout of a den
    Publish {
        /// The folder of the den's repository
        #[arg(long)]
        to: PathBuf,
        /// Publish with no proof. Each project then has to grant `unproved`.
        #[arg(long)]
        unproved: bool,
    },
    /// Get the prover ready. The first build does this too.
    Setup,
    /// Look after a den
    #[command(subcommand)]
    Den(DenCmd),
}

#[derive(clap::Args)]
struct Add {
    #[arg(required = true)]
    names: Vec<String>,
    /// Use a folder on this machine
    #[arg(long, conflicts_with_all = ["git", "rox"])]
    path: Option<String>,
    /// Use a git repository, at the commit that --rev names
    #[arg(long, requires = "rev", conflicts_with = "rox")]
    git: Option<String>,
    #[arg(long, requires = "git")]
    rev: Option<String>,
    /// Use the roxified copy of a Rust crate
    #[arg(long)]
    rox: bool,
    /// Grant these at once
    #[arg(long, value_delimiter = ',')]
    grant: Vec<Cap>,
}

#[derive(Subcommand)]
enum DenCmd {
    /// Make the key that signs a den
    Keygen { key: PathBuf },
    /// Sign what the den now holds
    Sign {
        den: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    /// Check every file of a den, and that it only grew since --base
    Check {
        den: PathBuf,
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// Keep new projects off a release
    Yank { den: PathBuf, name: String, version: Version, why: String },
    /// Prove a release again here, and say so in the den's name
    Prove { den: PathBuf, name: String, version: Version },
    /// Put a folder that `rox roxify` made on the den's shelf for Cargo, or a crate that needs no change: NAME@VERSION
    Rox {
        den: PathBuf,
        copy: PathBuf,
        /// A report of `rox check --json` about it
        #[arg(long)]
        report: Vec<PathBuf>,
        /// The original's .crate file, rather than a download from crates.io
        #[arg(long)]
        original: Option<PathBuf>,
        /// Shelve it with no proof
        #[arg(long)]
        unproved: bool,
        /// Don't see whether Rattle compiles it, which takes Docker
        #[arg(long, requires = "unproved")]
        untried: bool,
        /// The address that the den is served from
        #[arg(long, default_value = den::HOME)]
        url: String,
    },
    /// Write the den's pages
    Site { den: PathBuf },
}

fn main() {
    if let Err(error) = go(Cli::parse()) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn go(cli: Cli) -> Result<()> {
    let offline = cli.offline;
    let open = || Project::open(offline);
    let mode = |locked| if locked || std::env::var_os("CI").is_some() { Mode::Locked } else { Mode::Usual };
    match cli.command {
        Cmd::New { name, bin } => new(&name, bin),
        Cmd::Init { name } => init(name),
        Cmd::Add(add) => self::add(offline, &add),
        Cmd::Remove { names } => edit(offline, &[], |doc| {
            for name in &names {
                if doc.get_mut("dependencies").and_then(Item::as_table_mut).and_then(|t| t.remove(name)).is_none() {
                    bail!("rat.toml has no dependency `{name}`");
                }
                if let Some(grants) = doc.get_mut("grants").and_then(Item::as_table_mut) {
                    grants.remove(name);
                    grants.remove(&format!("{ROX}{name}"));
                }
            }
            Ok(())
        }),
        Cmd::Grant { name, caps } => edit(offline, &[], |doc| grant(doc, &name, &caps)),
        Cmd::Lock { check } => {
            let lock = open()?.settle(if check { Mode::Locked } else { Mode::Usual }, &[])?;
            println!("rat.lock is up to date, with {}", count(lock.packages.len(), "package"));
            Ok(())
        }
        Cmd::Update { names } => {
            let project = open()?;
            let old = project.lock()?.unwrap_or_default();
            let names = if names.is_empty() { vec![String::new()] } else { names };
            changes(&old, &project.settle(Mode::Usual, &names)?);
            Ok(())
        }
        Cmd::Tree { json } => tree(&open()?, json),
        Cmd::Why { name } => why(&open()?, &name),
        Cmd::Build { locked } => {
            let project = open()?;
            let (bytes, is_program) = compile(&project, mode(locked))?;
            if is_program {
                let place = project.dir.join(".rat").join(&project.manifest.package.name);
                write_program(&place, &bytes)?;
                println!(
                    "Built {} for x86-64 Linux, with no proofs. `rat prove` checks them.",
                    place.strip_prefix(&project.dir).unwrap_or(&place).display()
                );
            } else {
                println!("`{}` compiles, with no proofs. `rat prove` checks them.", project.manifest.package.name);
            }
            Ok(())
        }
        Cmd::Run { locked, args } => {
            let (bytes, is_program) = compile(&open()?, mode(locked))?;
            if !is_program {
                bail!("this package is a library, so there is nothing to run");
            }
            std::process::exit(prover::run(&bytes, &args)?)
        }
        Cmd::Prove { locked, json } => prove(&open()?, mode(locked), json),
        Cmd::Vendor => {
            let project = open()?;
            let units = project.units(&project.settle(Mode::Usual, &[])?)?;
            let vendor = project.dir.join("vendor");
            for unit in &units[..units.len() - 1] {
                let place = vendor.join(unit.krate());
                if place.exists() {
                    bail!("{} exists. Move it away first, since rat won't write over your files.", place.display());
                }
            }
            for unit in &units[..units.len() - 1] {
                pack::write_to(&unit.files, &vendor.join(unit.krate()))?;
                println!("vendor/{}  {}", unit.krate(), unit.manifest.package.version);
            }
            Ok(())
        }
        Cmd::Bazel { rattle, check } => {
            let project = open()?;
            project.settle(if check { Mode::Locked } else { Mode::Usual }, &[])?;
            bazel::write(&project, rattle.as_deref(), check)
        }
        Cmd::Cargo { check, remove, except } => cargo::run(some_client(offline)?, &cargo::Asked { check, remove, except: &except, offline }),
        Cmd::Audit { json } => audit(&open()?, json),
        Cmd::Search { words, json } => search(offline, &words, json),
        Cmd::Info { name, json } => info(offline, &name, json),
        Cmd::Diff { name, old, new, json } => diff(offline, name, old, new, json),
        Cmd::Bump => {
            let project = open()?;
            let own = project.own()?;
            let Some((last, found)) = release::since_last(&project.client()?.index(&own.name)?, &mut project.client()?, &own)? else {
                println!("`{}` isn't in the den yet, so any version will do. It has {}.", own.name, own.manifest.package.version);
                return Ok(());
            };
            let need = release::smallest(&last, &found);
            show(&found, false)?;
            if own.manifest.package.version >= need {
                println!("{} is enough, since these changes need {need}.", own.manifest.package.version);
                return Ok(());
            }
            edit_file(&project.dir, |doc| {
                doc["package"]["version"] = toml_edit::value(need.to_string());
                Ok(())
            })?;
            println!("{last} → {need}");
            Ok(())
        }
        Cmd::Pack => {
            let project = open()?;
            let (_, bytes) = release::archive(&project.own()?)?;
            let package = &project.manifest.package;
            let place = project.dir.join(".rat").join(format!("{}-{}.tar.gz", package.name, package.version));
            util::write(&place, &bytes)?;
            println!("{}\nsha256 {}", place.display(), util::sha256(&bytes));
            Ok(())
        }
        Cmd::Publish { to, unproved } => release::publish(&open()?, &den::Folder(to), unproved),
        Cmd::Setup => {
            prover::start()?;
            println!("Rattle {} is ready in the container {}", &prover::rattle()[..9], prover::container());
            Ok(())
        }
        Cmd::Den(command) => den_command(command),
    }
}

fn den_command(command: DenCmd) -> Result<()> {
    match command {
        DenCmd::Keygen { key } => {
            println!("{}", den::new_key(&key)?);
            eprintln!("That is the public key. {} is the secret one: keep it offline, and never in the den's repository.", key.display());
        }
        DenCmd::Sign { den, key } => {
            let key = den::read_key(&key)?;
            let folder = den::Folder(den);
            release::check_den(&folder, None)?;
            match folder.sign(&key)? {
                Some(root) => println!(
                    "Signed list {} with {}, by {}",
                    root.serial,
                    count(root.packages.len(), "package") + " and " + &count(rox::copies(&folder.0)?.len(), "Rust crate"),
                    den::public(&key)
                ),
                None => println!("Nothing changed since the last signature"),
            }
        }
        DenCmd::Check { den, base } => {
            let releases = release::check_den(&den::Folder(den), base.map(den::Folder).as_ref())?;
            println!("The den is sound, with {}", count(releases, "release"));
        }
        DenCmd::Yank { den, name, version, why } => {
            let folder = den::Folder(den);
            let mut index = folder.index(&name)?.with_context(|| format!("the den has no `{name}`"))?;
            index.versions.iter_mut().find(|r| r.version == version).with_context(|| format!("the den has no {name} {version}"))?.yanked = Some(why);
            folder.save(&index)?;
            println!("Yanked {name} {version}. Sign the den to say so.");
        }
        DenCmd::Prove { den, name, version } => release::prove_again(&den::Folder(den), &name, &version)?,
        DenCmd::Rox { den, copy, report, original, unproved, untried, url } => {
            let made = rox::publish(
                &den::Folder(den),
                &copy,
                &rox::Given { unproved, untried, original: original.as_deref(), reports: &report, url: &url },
            )?;
            println!(
                "{} {} {}, with {} and {}\nsha256 {}",
                if made.as_published() { "As published:" } else { "Roxified" },
                made.name,
                made.version,
                count(made.origin.changes.len(), "change"),
                count(made.records.len(), "record"),
                made.sha256
            );
            if let Some(why) = made.unfit {
                println!("For Cargo only: Rattle can't compile it yet. {why}");
            }
        }
        DenCmd::Site { den } => println!("Wrote {}", count(site::write(&den::Folder(den))?, "page")),
    }
    Ok(())
}

pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn new(name: &str, bin: bool) -> Result<()> {
    manifest::check_name(name)?;
    let dir = Path::new(name);
    if dir.exists() {
        bail!("{name} exists");
    }
    util::write(&dir.join(manifest::FILE), start(name).as_bytes())?;
    util::write(&dir.join("proofs/Lib.antt"), project::TACTIC.as_bytes())?;
    util::write(&dir.join(".gitignore"), b"/.rat/\n")?;
    if bin {
        util::write(&dir.join("src/main.rt"), b"#[unconfined]\nfn main() {\n    println!(\"Hello from Rattle\");\n}\n")?;
    } else {
        let source = "/// The next number, if there is one.\n#[total]\npub fn next(n: u8) -> u8\n    requires { n < 255 }\n    ensures { result ≡ n + 1 }\n{\n    n + 1\n}\n";
        util::write(&dir.join("src/lib.rt"), source.as_bytes())?;
    }
    println!("Made {name}. Try: cd {name} && rat {}", if bin { "run" } else { "prove" });
    Ok(())
}

fn start(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"\"\nlicense = \"\"\n\n[dependencies]\n")
}

fn init(name: Option<String>) -> Result<()> {
    let here = std::env::current_dir()?;
    if here.join(manifest::FILE).exists() {
        bail!("this folder has a rat.toml");
    }
    let folder = here.file_name().map(|n| n.to_string_lossy().to_lowercase().replace('-', "_")).unwrap_or_default();
    let name = name.unwrap_or(folder);
    manifest::check_name(&name).context("give a name: rat init NAME")?;
    util::write(&here.join(manifest::FILE), start(&name).as_bytes())?;
    println!("Made rat.toml for `{name}`");
    Ok(())
}

fn edit_file(dir: &Path, change: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<Vec<u8>> {
    let path = dir.join(manifest::FILE);
    let old = util::read(&path)?;
    let mut doc: DocumentMut = std::str::from_utf8(&old)?.parse()?;
    change(&mut doc)?;
    manifest::parse(&doc.to_string())?;
    util::write(&path, doc.to_string().as_bytes())?;
    Ok(old)
}

/// Change rat.toml and settle again. If that fails, rat.toml is as it was.
fn edit(offline: bool, update: &[String], change: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    let dir = manifest::find()?;
    let old = edit_file(&dir, change)?;
    let settled = Project::open(offline).and_then(|p| {
        let before = p.lock()?.unwrap_or_default();
        Ok((before, p.settle(Mode::Usual, update)?))
    });
    match settled {
        Ok((before, after)) => {
            changes(&before, &after);
            Ok(())
        }
        Err(error) => {
            util::write(&dir.join(manifest::FILE), &old)?;
            Err(error.context("rat.toml is unchanged"))
        }
    }
}

fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table> {
    doc.entry(name).or_insert(Item::Table(Table::new())).as_table_mut().with_context(|| format!("[{name}] isn't a table"))
}

fn grant(doc: &mut DocumentMut, name: &str, caps: &[Cap]) -> Result<()> {
    let grants = table(doc, "grants")?;
    let mut all: BTreeSet<String> =
        grants.get(name).and_then(Item::as_array).into_iter().flatten().filter_map(|v| v.as_str()).map(str::to_string).collect();
    all.extend(caps.iter().map(|c| c.to_string()));
    grants.insert(name, toml_edit::value(all.into_iter().collect::<Array>()));
    Ok(())
}

/// A path that was given from here, as rat.toml has to say it.
fn from_manifest(dir: &Path, path: &str) -> Result<String> {
    let here = std::env::current_dir()?;
    let below = here.strip_prefix(dir).unwrap_or(Path::new(""));
    let up: usize = below.components().count();
    let mut path = Path::new(path);
    // From src/, `../../near` is `../near` for rat.toml.
    let mut left = up;
    while let (true, Ok(rest)) = (left > 0, path.strip_prefix("..")) {
        (path, left) = (rest, left - 1);
    }
    let start: PathBuf = below.components().take(left).collect();
    Ok(start.join(path).to_string_lossy().into_owned())
}

fn add(offline: bool, add: &Add) -> Result<()> {
    if add.names.len() > 1 && (add.path.is_some() || add.git.is_some()) {
        bail!("give one name with --path or --git");
    }
    let dir = manifest::find()?;
    let project = Project::open(offline)?;
    let mut wanted = vec![];
    for word in &add.names {
        let (name, req) = match word.split_once('@') {
            Some((name, req)) => (name, Some(VersionReq::parse(req).with_context(|| format!("`{req}` isn't a version requirement"))?.to_string())),
            None => (word.as_str(), None),
        };
        let near = add.path.is_some() || add.git.is_some();
        let req = match req {
            Some(req) => Some(req),
            None if near => None,
            None => {
                let mut client = project.client()?;
                let index = if add.rox { client.fit_copies(name)? } else { client.index(name)? };
                let index = index.with_context(|| {
                    if add.rox {
                        format!("the den has no roxified `{name}`. `rox roxify {name}` can make one.")
                    } else {
                        format!("the den has no package `{name}`")
                    }
                })?;
                let limit = if project.manifest.policy.no_cooldown.contains(name) { 0 } else { project.manifest.policy.cooldown_hours * 3600 };
                let old = |r: &den::Release| util::now().saturating_sub(r.published) >= limit;
                let settled = den::Index { versions: index.versions.iter().filter(|r| old(r)).cloned().collect(), ..index.clone() };
                let best = den::best(&settled).or(den::best(&index)).with_context(|| format!("every release of `{name}` was yanked"))?;
                Some(if add.rox { format!("={}", best.version) } else { best.version.to_string() })
            }
        };
        wanted.push((name.to_string(), req));
    }
    edit(offline, &[], |doc| {
        for (name, req) in &wanted {
            let mut inline = InlineTable::new();
            let mut set = |key: &str, value: &str| {
                inline.insert(key, Value::from(value));
            };
            if let Some(path) = &add.path {
                set("path", &from_manifest(&dir, path)?);
            }
            if let (Some(git), Some(rev)) = (&add.git, &add.rev) {
                set("git", git);
                set("rev", rev);
            }
            let bare = add.path.is_none() && add.git.is_none() && !add.rox;
            if let Some(req) = req.as_ref().filter(|_| !bare) {
                set(if add.rox { "rox" } else { "version" }, req);
            }
            let value = if bare { Value::from(req.clone().unwrap_or_default()) } else { Value::InlineTable(inline) };
            table(doc, "dependencies")?.insert(name, Item::Value(value));
            if !add.grant.is_empty() {
                let key = if add.rox { format!("{ROX}{name}") } else { name.clone() };
                grant(doc, &key, &add.grant)?;
            }
        }
        Ok(())
    })
}

fn changes(old: &project::Lock, new: &project::Lock) {
    let mut any = false;
    for package in &new.packages {
        let was = old.packages.iter().find(|p| p.name == package.name);
        match was {
            Some(was) if was.version == package.version && was.source == package.source && was.sha256 == package.sha256 => continue,
            Some(was) => println!("  {} {} → {}", package.name, was.version, package.version),
            None => println!("+ {} {}", package.name, package.version),
        }
        any = true;
    }
    for gone in old.packages.iter().filter(|p| !new.packages.iter().any(|n| n.name == p.name)) {
        println!("- {} {}", gone.name, gone.version);
        any = true;
    }
    if !any {
        println!("No version changed");
    }
}

fn compile(project: &Project, mode: Mode) -> Result<(Vec<u8>, bool)> {
    let mut units = project.units(&project.settle(mode, &[])?)?;
    let is_program = units.last().is_some_and(|u| u.is_program());
    if !is_program {
        // A library needs a program around it to be compiled.
        let lib = units.last().context("no package")?.name.clone();
        let own = manifest::parse("[package]\nname = \"rat_empty_main\"\nversion = \"0.0.0\"\n")?;
        let files = pack::Files::from([(manifest::FILE.to_string(), vec![]), ("src/main.rt".to_string(), b"fn main() {}\n".to_vec())]);
        let mut unit = project::Unit::new(own, files)?;
        unit.uses.push(lib);
        units.push(unit);
    }
    prover::start()?;
    let (bytes, said) = prover::build(&units.iter().collect::<Vec<_>>())?;
    for line in said.lines().filter(|l| !l.contains("this build checks no proof")) {
        eprintln!("{line}");
    }
    Ok((bytes, is_program))
}

fn write_program(place: &Path, bytes: &[u8]) -> Result<()> {
    util::write(place, bytes)?;
    #[cfg(unix)]
    std::fs::set_permissions(place, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

fn prove(project: &Project, mode: Mode, as_json: bool) -> Result<()> {
    let units = project.units(&project.settle(mode, &[])?)?;
    prover::start()?;
    let started = std::time::Instant::now();
    let verdicts = prover::prove(&units.iter().collect::<Vec<_>>())?;
    let bad = verdicts.iter().filter(|v| !v.proved).count();
    if as_json {
        let list: Vec<_> = verdicts
            .iter()
            .zip(&units)
            .map(|(v, u)| json!({"name": v.name, "version": u.manifest.package.version, "proved": v.proved, "log": v.log}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&json!({"rattle": prover::rattle(), "packages": list}))?);
    } else {
        for (verdict, unit) in verdicts.iter().zip(&units) {
            println!("{} {} {}", if verdict.proved { "✓" } else { "✗" }, verdict.name, unit.manifest.package.version);
            if !verdict.proved || !verdict.log.trim().is_empty() {
                for line in verdict.log.trim().lines() {
                    println!("    {line}");
                }
            }
        }
        if bad == 0 {
            println!("Every proof checks, against these exact versions, in {:.1} s", started.elapsed().as_secs_f32());
        }
    }
    if bad > 0 {
        bail!("{} of {} not proved", bad, count(units.len(), "package"));
    }
    Ok(())
}

fn tree(project: &Project, as_json: bool) -> Result<()> {
    let lock = project.settle(Mode::Usual, &[])?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&lock.packages)?);
        return Ok(());
    }
    fn show(lock: &project::Lock, names: &[String], before: &str, seen: &mut BTreeSet<String>) {
        for (n, name) in names.iter().enumerate() {
            let Some(package) = lock.packages.iter().find(|p| p.name == *name) else { continue };
            let last = n + 1 == names.len();
            let caps: Vec<String> = package.caps.iter().map(|c| c.to_string()).collect();
            let caps = if caps.is_empty() { String::new() } else { format!("  [{}]", caps.join(", ")) };
            let again = !seen.insert(name.clone()) && !package.dependencies.is_empty();
            println!("{before}{} {name} {}{caps}{}", if last { "└─" } else { "├─" }, package.version, if again { "  (above)" } else { "" });
            if !again {
                show(lock, &package.dependencies, &format!("{before}{}  ", if last { " " } else { "│" }), seen);
            }
        }
    }
    let package = &project.manifest.package;
    println!("{} {}", package.name, package.version);
    let direct: Vec<String> = project.manifest.dependencies.iter().map(|(n, d)| d.key(n)).collect();
    show(&lock, &direct, "", &mut BTreeSet::new());
    Ok(())
}

fn why(project: &Project, name: &str) -> Result<()> {
    let lock = project.settle(Mode::Usual, &[])?;
    fn walk(lock: &project::Lock, at: &str, to: &str, path: &mut Vec<String>, found: &mut Vec<String>) {
        let Some(package) = lock.packages.iter().find(|p| p.name == at) else { return };
        path.push(format!("{at} {}", package.version));
        if at == to {
            found.push(path.join(" → "));
        } else if found.len() < 50 {
            for next in &package.dependencies {
                walk(lock, next, to, path, found);
            }
        }
        path.pop();
    }
    let mut found = vec![];
    for (direct, dep) in &project.manifest.dependencies {
        walk(&lock, &dep.key(direct), name, &mut vec![project.manifest.package.name.clone()], &mut found);
    }
    if found.is_empty() {
        bail!("this project doesn't use `{name}`");
    }
    found.sort_by_key(|f| f.matches('→').count());
    println!("{}", found.join("\n"));
    Ok(())
}

fn audit(project: &Project, as_json: bool) -> Result<()> {
    let lock = project.settle(Mode::Locked, &[])?;
    let (mut client, mut rows, mut yanked) = (None, vec![], 0);
    for package in &lock.packages {
        let mut why = None;
        let mut proof = None;
        if ["den", "rox"].contains(&package.source.as_str()) {
            if client.is_none() {
                client = Some(project.client()?);
            }
            let client = client.as_mut().context("no den")?;
            let index = match package.name.strip_prefix(ROX) {
                Some(name) => client.copies(name)?,
                None => client.index(&package.name)?,
            };
            let release = index.and_then(|i| i.versions.into_iter().find(|r| r.version == package.version));
            let release = release.with_context(|| format!("the den doesn't list {} {}", package.name, package.version))?;
            if release.sha256 != package.sha256 {
                bail!("the den and rat.lock have different hashes for {} {}", package.name, package.version);
            }
            (why, proof) = (release.yanked, release.proof);
        }
        yanked += usize::from(why.is_some());
        rows.push((package, why, proof));
    }
    if as_json {
        let list: Vec<_> = rows
            .iter()
            .map(|(p, why, proof)| json!({"name": p.name, "version": p.version, "source": p.source, "caps": p.caps, "yanked": why, "proof": proof}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
    } else {
        for (package, why, proof) in &rows {
            let caps: Vec<String> = package.caps.iter().map(|c| c.to_string()).collect();
            let proof = match proof {
                Some(p) => format!(
                    "proved by the {} with Rattle {}",
                    if p.by == den::Prover::Den { "den" } else { "publisher" },
                    &p.rattle[..p.rattle.len().min(9)]
                ),
                None => format!("no proof on record, from {}", package.source),
            };
            println!(
                "{} {}  {proof}{}",
                package.name,
                package.version,
                if caps.is_empty() { String::new() } else { format!("  may use: {}", caps.join(", ")) }
            );
            if let Some(why) = why {
                println!("    yanked: {why}");
            }
        }
    }
    if yanked > 0 {
        bail!("{} yanked. `rat update` moves off them.", count(yanked, "release"));
    }
    Ok(())
}

fn some_client(offline: bool) -> Result<den::Client> {
    match Project::open(offline) {
        Ok(project) => project.client(),
        Err(_) => den::Client::new(None, offline),
    }
}

fn search(offline: bool, words: &[String], as_json: bool) -> Result<()> {
    let mut client = some_client(offline)?;
    let root = client.root()?;
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let fits = |name: &str, about: &str| words.iter().all(|w| name.contains(w.as_str()) || about.to_lowercase().contains(w.as_str()));
    let mut found: Vec<_> =
        root.packages.iter().filter(|(n, p)| fits(n, &p.description)).map(|(n, p)| (n.clone(), p.latest.clone(), p.description.clone())).collect();
    let copies: BTreeSet<String> = root.rox.keys().filter_map(|p| p.strip_prefix("copies/")?.split('/').next().map(str::to_string)).collect();
    for name in copies.into_iter().filter(|n| fits(n, "")) {
        if let Some(index) = client.copies(&name)? {
            let best = den::best(&index);
            found.push((format!("{ROX}{name}"), best.map(|r| r.version.clone()), best.map_or(String::new(), |r| r.description.clone())));
        }
    }
    if as_json {
        let list: Vec<_> = found.iter().map(|(n, v, d)| json!({"name": n, "latest": v, "description": d})).collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    for (name, latest, description) in &found {
        println!("{name} {}  {description}", latest.as_ref().map_or("(yanked)".to_string(), |v| v.to_string()));
    }
    if found.is_empty() {
        println!("Nothing in the den fits");
    }
    Ok(())
}

fn info(offline: bool, name: &str, as_json: bool) -> Result<()> {
    let mut client = some_client(offline)?;
    if let Some(name) = name.strip_prefix(ROX) {
        let index = client.copies(name)?.with_context(|| format!("the den has no roxified `{name}`"))?;
        for release in &index.versions {
            let copy = client.copy(name, &release.version)?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&copy)?);
                continue;
            }
            let what =
                if copy.as_published() { "as published on crates.io".into() } else { format!("a changed copy made by Rox {}", copy.origin.rox) };
            println!(
                "{} {}, {what}\n  {}\n  original on crates.io: sha256 {}",
                copy.name, copy.version, copy.description, copy.origin.original.checksum
            );
            println!(
                "  {}with features [{}], and {}",
                if copy.as_published() { String::new() } else { format!("for {} ", copy.origin.target) },
                copy.origin.features.join(", "),
                if copy.proof.is_some() { "proved safe" } else { "not proved" }
            );
            if copy.removed() > 0 {
                println!("  Its API is smaller than the original's: {} removed", count(copy.removed(), "item"));
            }
            if let Some(why) = &copy.unfit {
                println!("  For Cargo only: Rattle can't compile it yet. {why}");
            }
            for edit in &copy.origin.changes {
                println!("  {}: {}: {}", edit.kind, edit.place(), edit.why);
            }
            for record in &copy.records {
                println!(
                    "  Rox read {} functions: {} safe, {} safe if the parts set aside are, {} never panic.{}",
                    record.functions,
                    record.safe,
                    record.safe_if,
                    record.never_panics,
                    record.on_callers()
                );
            }
        }
        return Ok(());
    }
    let index = client.index(name)?.with_context(|| format!("the den has no package `{name}`"))?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&index)?);
        return Ok(());
    }
    if let Some(best) = den::best(&index).or(index.versions.last()) {
        println!("{name}: {}\n  licence {}  {}", best.description, best.license, best.repository);
    }
    for r in index.versions.iter().rev() {
        let caps: Vec<String> = r.caps.iter().map(|c| c.to_string()).collect();
        let proof = r
            .proof
            .as_ref()
            .map_or("not proved".to_string(), |p| format!("proved by the {}", if p.by == den::Prover::Den { "den" } else { "publisher" }));
        let yanked = r.yanked.as_ref().map_or(String::new(), |y| format!("  yanked: {y}"));
        println!(
            "  {}  {}  {proof}{}{yanked}",
            r.version,
            util::date(r.published),
            if caps.is_empty() { String::new() } else { format!("  wants {}", caps.join(", ")) }
        );
    }
    Ok(())
}

fn show(found: &[iface::Finding], as_json: bool) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(found)?);
        return Ok(());
    }
    for f in found {
        let word = match f.change {
            iface::Change::Breaks => "breaks",
            iface::Change::Adds => "adds  ",
            iface::Change::Patch => "patch ",
        };
        println!("{word}  {}: {}", f.item, f.why);
    }
    if found.is_empty() {
        println!("No contract changed");
    }
    Ok(())
}

fn diff(offline: bool, name: Option<String>, old: Option<Version>, new: Option<Version>, as_json: bool) -> Result<()> {
    let Some(name) = name else {
        let project = Project::open(offline)?;
        let own = project.own()?;
        let mut client = project.client()?;
        let index = client.index(&own.name)?;
        let Some((last, found)) = release::since_last(&index, &mut client, &own)? else { bail!("`{}` isn't in the den yet", own.name) };
        show(&found, as_json)?;
        if !as_json {
            println!("Since {last}, these need at least {}", release::smallest(&last, &found));
        }
        return Ok(());
    };
    let (Some(old), Some(new)) = (old, new) else { bail!("give two versions: rat diff {name} OLD NEW") };
    let mut client = some_client(offline)?;
    let index = client.index(&name)?.with_context(|| format!("the den has no package `{name}`"))?;
    let mut apis = vec![];
    for version in [&old, &new] {
        let r = index.versions.iter().find(|r| r.version == *version).with_context(|| format!("the den has no {name} {version}"))?;
        apis.push(release::unit(client.files(&name, version, &r.sha256)?)?.api()?);
    }
    show(&iface::compare(&apis[0], &apis[1]), as_json)
}
