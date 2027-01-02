mod account;
mod backlog;
mod bazel;
mod blood;
mod cargo;
mod claims;
mod den;
mod iface;
mod manifest;
mod map;
mod opam;
mod outdated;
mod pack;
mod people;
mod project;
mod proofs;
mod prover;
mod proving;
mod rattle_index;
mod release;
mod resolve;
mod rox;
mod said;
mod script;
mod shelf;
mod site;
mod soundness;
mod switch;
mod util;
mod vox;

use anyhow::{Context, Result, bail};
use blood::Blood;
use clap::{Parser, Subcommand};
use grotto_verdicts::{Verdict, Verdicts};
use manifest::{Cap, ROX};
use project::{Member, Mode, Project};
use proofs::Outcome;
use said::{found, say};
use semver::{Version, VersionReq};
use serde_json::json;
use shelf::Language as _;
use soundness::Soundness;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};
use vox::Vox;

/// The package manager for Rattle.
#[derive(Parser)]
#[command(version, disable_help_subcommand = true)]
struct Cli {
    /// Use only what is already on this machine
    #[arg(long, global = true)]
    offline: bool,
    /// Only this package of a workspace
    #[arg(short, long, global = true, value_name = "NAME")]
    package: Vec<String>,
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
        /// Make a workspace: a folder for packages that share a lock file
        #[arg(long, conflicts_with = "bin")]
        workspace: bool,
    },
    /// Give this folder a rat.toml
    Init { name: Option<String> },
    /// Add packages, as NAME or NAME@REQUIREMENT. A Rust crate is rox:NAME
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
        /// Optimize it. That takes longer to compile
        #[arg(long)]
        release: bool,
        /// Fail if rat.lock is out of date
        #[arg(long)]
        locked: bool,
    },
    /// Compile the program and run it in the container
    Run {
        /// Optimize it. That takes longer to compile
        #[arg(long)]
        release: bool,
        /// Copy these files into the folder where it runs, under their own names. It can change its copies, and they go when it ends
        #[arg(long, value_name = "FILE", num_args = 1..)]
        with: Vec<PathBuf>,
        #[arg(long)]
        locked: bool,
        /// What the program gets as its arguments
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Compile the project with its tests, and run each in a process of its own
    Test {
        /// Only tests with one of these in their names
        names: Vec<String>,
        /// Run those marked #[ignore] too
        #[arg(long)]
        ignored: bool,
        /// Leave out tests that passed before, if nothing in their package or in what it uses has changed since
        #[arg(long)]
        affected: bool,
        /// Check the proofs too, of the tests and of all that they use
        #[arg(long)]
        prove: bool,
        /// How many seconds one test may take
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..))]
        timeout: u32,
        #[arg(long)]
        locked: bool,
        #[arg(long)]
        json: bool,
    },
    /// Check the proofs of the project and of all that it uses, together
    Prove {
        /// While you work: check just this package's functions whose names start with PREFIX, and what they use. That is no proof
        #[arg(long, value_name = "PREFIX", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        only: Vec<String>,
        /// How many seconds one step may take
        #[arg(long, default_value_t = prover::PATIENCE, value_parser = clap::value_parser!(u32).range(1..))]
        timeout: u32,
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
    /// Use the den's OCaml packages in this opam switch, and say what is proved about those that it has
    Opam {
        /// Only say whether the switch has what the den signed, for CI
        #[arg(long)]
        check: bool,
        /// Take the den's repositories out of the switch
        #[arg(long, conflicts_with = "check")]
        remove: bool,
        /// Also offer the changed copies, whose versions end with +vox
        #[arg(long, conflicts_with_all = ["check", "remove"])]
        copies: bool,
        /// Say it for programs
        #[arg(long, conflicts_with = "remove")]
        json: bool,
    },
    /// Have the claims of a project in several languages checked, as its rox.toml lists them, and keep the evidence
    Claims {
        operation: claims::Operation,
        /// The folder with rox.toml
        project: PathBuf,
        /// Only this claim, by its name in rox.toml
        #[arg(long = "claim", value_name = "NAME")]
        claims: Vec<String>,
        /// Read the files of this folder over those of the project, for text that isn't saved yet
        #[arg(long, value_name = "DIR")]
        overlay: Option<PathBuf>,
        /// Where the evidence goes, or for a replay where it is. It has to lie outside the project
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
        /// Say it for programs
        #[arg(long)]
        json: bool,
    },
    /// Print a script from the den, to the byte. rat never runs it
    Script {
        /// NAME for the newest release, or NAME@VERSION
        name: String,
        /// Refuse it if it is in another dialect of Rust
        #[arg(long)]
        dialect: Option<String>,
        /// Write it to this new file instead
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Say all that the den says about it, for programs
        #[arg(long)]
        json: bool,
    },
    /// Use the den's crates in an ordinary Cargo project, and say what is proved about each
    Cargo {
        /// Only say whether the project has what the den signed, for CI
        #[arg(long)]
        check: bool,
        /// Go back to the originals
        #[arg(long, conflicts_with = "check")]
        remove: bool,
        /// Only show what this would write, and change nothing
        #[arg(long, conflicts_with_all = ["check", "prove"])]
        dry_run: bool,
        /// Leave this crate as it is
        #[arg(long, value_name = "NAME")]
        except: Vec<String>,
        /// Do each of the den's proofs that fits this project again, on this machine, rather than trust the den
        #[arg(long, conflicts_with = "remove")]
        prove: bool,
        /// How many seconds one step of a proof may take
        #[arg(long, default_value_t = prover::PATIENCE, requires = "prove", value_parser = clap::value_parser!(u32).range(1..))]
        timeout: u32,
        /// Say it for programs
        #[arg(long, conflicts_with = "prove")]
        json: bool,
    },
    /// Show newer releases of what this project uses, and what holds each back
    Outdated {
        #[arg(long)]
        json: bool,
    },
    /// Say which releases in rat.lock were yanked, and what each package may do
    Audit {
        #[arg(long)]
        json: bool,
    },
    /// Find packages and scripts in the den, including scripts by dialect
    Search {
        words: Vec<String>,
        /// Only scripts in this dialect
        #[arg(long)]
        dialect: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Retrieve moxies (Soundness modules) and evidence without executing them
    #[command(subcommand)]
    Soundness(SoundnessCmd),
    /// Show a package, rox:NAME, soundness:NAME or script:NAME
    Info {
        name: String,
        /// What Rox found about each function of rox:NAME, or of rox:NAME@VERSION
        #[arg(long)]
        functions: bool,
        #[arg(long)]
        json: bool,
    },
    /// List what packages offer: this project's own, or whatever a pattern such as `json.*` finds in those that it uses too
    Map {
        /// Starts of names, or names with `*` for any text. Both `json::parse` and `json.parse` will do
        patterns: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show a function or type: what it requires and ensures, the definitions that this uses, and what is proved
    Show {
        /// A path like `json::parse`, or just its end
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Compare contracts with a release or a saved archive, or compare two releases
    Diff {
        name: Option<String>,
        old: Option<Version>,
        new: Option<Version>,
        /// Compare this project with an archive made by rat pack, without consulting the den
        #[arg(long, value_name = "ARCHIVE", conflicts_with_all = ["name", "old", "new"])]
        against: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Set the smallest version that the changes since the last release allow
    Bump,
    /// Write the archive that `publish` would
    Pack,
    /// Prove this package and send it to the den, or put it in a checkout of one
    Publish {
        /// The folder of a den's repository, to open a pull request there. Without it, rat sends the package with your token
        #[arg(long)]
        to: Option<PathBuf>,
        /// Publish with no proof. Each project then has to grant `unproved`
        #[arg(long, requires = "to")]
        unproved: bool,
    },
    /// Keep a token for `rat publish` on this machine. It reads the token from you, or from a pipe
    Login,
    /// Forget the token on this machine
    Logout,
    /// Get the prover ready. The first build does this too.
    Setup {
        /// Show which container rat would use, without contacting Docker
        #[arg(long)]
        show: bool,
        /// Say it as JSON
        #[arg(long)]
        json: bool,
    },
    /// Clear old proofs from the prover's disk. They are made again when a project needs them
    Clean,
    /// Write completions for a shell: bash, zsh, fish, elvish or powershell
    Completions { shell: clap_complete::Shell },
    /// Look after a den
    #[command(subcommand)]
    Den(DenCmd),
}

#[derive(Subcommand)]
enum SoundnessCmd {
    /// Verify and copy the signed release into a new folder
    Fetch {
        name: String,
        #[arg(long)]
        version: Option<String>,
        #[arg(long)]
        out: PathBuf,
    },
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
    /// Only for this package's own tests
    #[arg(long)]
    dev: bool,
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
        /// A copy of opam's repository, or of OxCaml's: say which names of this den's own OCaml packages it has by now
        #[arg(long)]
        repository: Vec<PathBuf>,
    },
    /// Read every list that a den ever signed, and see that nothing in them went or changed places
    History {
        #[arg(long)]
        json: bool,
    },
    /// Keep new projects off a release
    Yank {
        den: PathBuf,
        /// A package, a roxified crate as rox:NAME, a Blood package as blood:NAME, an OCaml package as vox:NAME, a moxie as soundness:NAME, or a script as script:NAME
        name: String,
        version: String,
        why: String,
        /// Which copy of the roxified crate, if there are more than one
        #[arg(long)]
        revision: Option<u32>,
    },
    /// Prove a release again here, and say so in the den's name
    Prove { den: PathBuf, name: String, version: Version },
    /// Prove releases again from nothing, with the newest versions below them, and put the results in the den's record
    Reprove {
        den: PathBuf,
        /// NAME or NAME@VERSION. Without any, all that say that they are proved
        names: Vec<String>,
        /// How many seconds one step of a proof may take
        #[arg(long, default_value_t = prover::PATIENCE, value_parser = clap::value_parser!(u32).range(1..))]
        timeout: u32,
        #[arg(long)]
        json: bool,
    },
    /// Put what another prover found in the den's record, from a JSON list
    Record { den: PathBuf, results: PathBuf },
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
        /// Exactly these features, for a crate as published, such as `std,alloc`, or `-` for none. Give it again to prove
        /// another set too. Without this, the default ones
        #[arg(long, value_name = "LIST", allow_hyphen_values = true)]
        features: Vec<String>,
        /// Put it beside the copy of this version that the den has, and say what is better about it
        #[arg(long, value_name = "WHY")]
        revise: Option<String>,
        /// Withdraw the reports that the den has about it, and say what is wrong with them
        #[arg(long, value_name = "WHY")]
        withdraw: Option<String>,
        /// Shelve it with no proof
        #[arg(long)]
        unproved: bool,
        /// Shelve a copy that leaves something of the original out, once you have read what
        #[arg(long)]
        smaller: bool,
        /// Don't see whether Rattle compiles it, which takes Docker
        #[arg(long, requires = "unproved")]
        untried: bool,
        /// How many seconds one step of the proof may take
        #[arg(long, default_value_t = prover::PATIENCE, value_parser = clap::value_parser!(u32).range(1..))]
        timeout: u32,
        /// The address that the den is served from
        #[arg(long, default_value = den::HOME)]
        url: String,
    },
    /// Admit a checked moxie (Soundness module) from a folder with report.json and files/
    Soundness {
        den: PathBuf,
        checked: PathBuf,
        /// Allow reviewed changes to previous claims
        #[arg(long, value_delimiter = ',')]
        approve: Vec<String>,
    },
    /// Take in a Blood package that was checked in a container: a folder with report.json and source.bundle
    Blood {
        den: PathBuf,
        checked: PathBuf,
        /// What you have looked at and allow: what it asks for, such as `Net,ffi`, or `contracts` that it drops
        #[arg(long, value_delimiter = ',')]
        approve: Vec<String>,
    },
    /// Take in an OCaml package that Vox checked in a container: a folder with report.json, and with opam and parts/ if the den serves it
    Opam {
        den: PathBuf,
        checked: PathBuf,
        /// What you have looked at and allow: `commands` that opam runs, `foreign` code, or `contracts` that it drops
        #[arg(long, value_delimiter = ',')]
        approve: Vec<String>,
        /// A copy of opam's repository, and one of OxCaml's. They say which names are taken
        #[arg(long, required = true)]
        repository: Vec<PathBuf>,
    },
    /// Take in a script: one file of Rust source
    Script {
        den: PathBuf,
        file: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: Version,
        /// Which dialect of Rust it is written in: `rats`. rat takes your word for it
        #[arg(long)]
        dialect: String,
        #[arg(long)]
        license: String,
        /// What it does, in a sentence
        #[arg(long, value_name = "TEXT")]
        about: String,
    },
    /// Say what an `opam` file has in it that a report needs, for the program that writes the report
    OpamFile { file: PathBuf },
    /// Put down what the same checks of a Blood package, OCaml package or moxie find with a newer compiler or prover: folders with a report.json about a release of the den
    Recount {
        den: PathBuf,
        #[arg(required = true)]
        checked: Vec<PathBuf>,
    },
    /// Write the den's pages
    Site { den: PathBuf },
    /// List releases for `cargo rattle` too, in an index of its own format. Only those that `cargo rattle prove` accepts:
    /// it proves a package's own tests too, which `rat prove` leaves out
    Index {
        den: PathBuf,
        /// NAME for its newest release, or NAME@VERSION
        #[arg(required = true)]
        names: Vec<String>,
        /// The address that the den is served from
        #[arg(long, default_value = den::HOME)]
        url: String,
        /// The GitHub account that keeps the index, which its format asks for
        #[arg(long, value_name = "ID=LOGIN", default_value = rattle_index::OWNER)]
        owner: String,
    },
}

fn main() {
    let cli = Cli::parse();
    let asks = asks(&cli.command);
    if let Err(error) = go(cli) {
        eprintln!("error: {error:#}");
        std::process::exit(said::status(&error, asks));
    }
}

/// Whether a command answers a question, so that no answer is something else than a bad one.
fn asks(command: &Cmd) -> bool {
    match command {
        Cmd::Prove { .. } | Cmd::Test { .. } | Cmd::Audit { .. } => true,
        Cmd::Lock { check } | Cmd::Bazel { check, .. } => *check,
        Cmd::Cargo { check, prove, .. } => *check || *prove,
        Cmd::Opam { check, .. } => *check,
        _ => false,
    }
}

fn go(cli: Cli) -> Result<()> {
    let offline = cli.offline;
    let only = cli.package;
    let open = || Project::open(offline, &only);
    let mode = |locked| if locked || std::env::var_os("CI").is_some() { Mode::Locked } else { Mode::Usual };
    match cli.command {
        Cmd::New { name, bin, workspace } => new(&name, bin, workspace),
        Cmd::Init { name } => init(name),
        Cmd::Add(add) => self::add(&open()?, &add),
        Cmd::Remove { names } => {
            let names: Vec<String> = names.iter().map(|n| n.strip_prefix(ROX).unwrap_or(n).to_string()).collect();
            let project = open()?;
            let own = project.one()?;
            let of_others = |name: &String| {
                let mut others = project.members.iter().filter(|m| m.name() != own.name());
                others.any(|m| m.manifest.dependencies.contains_key(name) || m.manifest.dev_dependencies.contains_key(name))
            };
            let remove = |doc: &mut DocumentMut| {
                for name in &names {
                    let mut gone = ["dependencies", "dev-dependencies"]
                        .into_iter()
                        .filter(|t| doc.get_mut(t).and_then(Item::as_table_mut).and_then(|t| t.remove(name)).is_some())
                        .collect::<Vec<_>>();
                    gone.pop().with_context(|| format!("rat.toml has no dependency `{name}`"))?;
                }
                Ok(())
            };
            let ungrant = |doc: &mut DocumentMut| {
                for name in names.iter().filter(|n| !of_others(n)) {
                    if let Some(grants) = doc.get_mut("grants").and_then(Item::as_table_mut) {
                        grants.remove(name);
                        grants.remove(&format!("{ROX}{name}"));
                    }
                }
                Ok(())
            };
            edit(&project, Some(&remove), &ungrant)
        }
        Cmd::Grant { name, caps } => edit(&open()?, None, &|doc| grant(doc, &name, &caps)),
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
        Cmd::Build { release, locked } => {
            let project = open()?;
            for member in project.some()? {
                let (bytes, is_program) = compile(&project, member, mode(locked), release)?;
                if is_program {
                    let place = member.dir.join(".rat").join(member.name());
                    write_program(&place, &bytes)?;
                    let from = if project.chosen().len() == 1 { &member.dir } else { &project.home };
                    println!(
                        "Built {}{} for x86-64 Linux, with no proofs. `rat prove` checks them.",
                        place.strip_prefix(from).unwrap_or(&place).display(),
                        if release { ", optimized," } else { "" }
                    );
                } else {
                    println!("`{}` compiles, with no proofs. `rat prove` checks them.", member.name());
                }
            }
            Ok(())
        }
        Cmd::Run { release, with, locked, args } => {
            let project = open()?;
            let mut programs = vec![];
            for member in project.some()? {
                if member.own()?.is_program() {
                    programs.push(member);
                }
            }
            let member = match programs[..] {
                [program] => program,
                [] => bail!("there is no program here to run, only a library"),
                _ => bail!("which program? Say `-p NAME`, with one of {}", programs.iter().map(|m| m.name()).collect::<Vec<_>>().join(", ")),
            };
            let mut with = prover::handed(&with)?;
            let (bytes, is_program) = compile(&project, member, mode(locked), release)?;
            if !is_program {
                bail!("this package is a library, so there is nothing to run");
            }
            std::process::exit(prover::run(&bytes, &args, &mut with)?)
        }
        Cmd::Test { names, ignored, affected, prove, timeout, locked, json } => {
            let asked = prover::Asked { filters: &names, ignored, seconds: timeout, known: BTreeSet::new() };
            test(&open()?, mode(locked), asked, affected, prove, json)
        }
        Cmd::Prove { only, timeout, locked, json } if only.is_empty() => prove(&open()?, mode(locked), timeout, json),
        Cmd::Prove { only, timeout, locked, json } => trial(&open()?, mode(locked), timeout, &only, json),
        Cmd::Vendor => {
            let project = open()?;
            let mut units = project.units(&project.settle(Mode::Usual, &[])?, &project.chosen(), false)?;
            units.retain(|u| !project.members.iter().any(|m| m.name() == u.name));
            let vendor = project.home.join("vendor");
            for unit in &units {
                let place = vendor.join(unit.krate());
                if place.exists() {
                    bail!("{} exists. Move it away first, since rat won't write over your files.", place.display());
                }
            }
            for unit in &units {
                pack::write_to(&unit.files, &vendor.join(unit.krate()))?;
                println!("vendor/{}  {}", unit.krate(), unit.manifest.package.version);
            }
            if units.is_empty() {
                println!("This project uses no other package");
            }
            Ok(())
        }
        Cmd::Bazel { rattle, check } => {
            let project = open()?;
            let lock = project.settle(if check { Mode::Locked } else { Mode::Usual }, &[])?;
            bazel::write(&project, &lock, rattle.as_deref(), check)
        }
        Cmd::Opam { check, remove, copies, json } => switch::run(some_client(offline, &only)?, &switch::Asked { check, remove, copies, json }),
        Cmd::Claims { operation, project, claims, overlay, out, json } => {
            let asked = claims::Asked { operation, project: &project, claims: &claims, overlay: overlay.as_deref(), out: &out, json };
            std::process::exit(claims::run(&asked).into())
        }
        Cmd::Soundness(SoundnessCmd::Fetch { name, version, out }) => {
            soundness::fetch(&mut any_client(offline, &only)?, &name, version.as_deref(), &out)
        }
        Cmd::Script { name, dialect, output, json } => {
            let asked = script::Asked { name: &name, dialect: dialect.as_deref(), output: output.as_deref(), json };
            script::hand_over(any_client(offline, &only)?, &asked)
        }
        Cmd::Cargo { check, remove, dry_run, except, prove, timeout, json } => {
            let asked = cargo::Asked { check, remove, dry_run, prove: prove.then_some(timeout), except: &except, offline, json };
            cargo::run(some_client(offline, &only)?, &asked)
        }
        Cmd::Outdated { json } => outdated::run(&open()?, json),
        Cmd::Audit { json } => audit(&open()?, json),
        Cmd::Search { words, dialect, json } => search(any_client(offline, &only)?, &words, dialect.as_deref(), json),
        Cmd::Info { name, functions: true, json } => functions(any_client(offline, &only)?, &name, json),
        Cmd::Info { name, functions: false, json } => info(any_client(offline, &only)?, &name, json),
        Cmd::Map { patterns, json } => map::list(&open()?, &patterns, json),
        Cmd::Show { name, json } => map::show(&open()?, &name, json),
        Cmd::Diff { against: Some(path), json, .. } => {
            let current = open()?.one()?.own()?;
            let saved = release::unit(pack::read_archive(&path)?).with_context(|| format!("in {}", path.display()))?;
            if saved.name != current.name {
                bail!("{} holds `{}`, but the project is `{}`", path.display(), saved.name, current.name);
            }
            show(&release::compare(&saved, &current)?, json)
        }
        Cmd::Diff { name, old, new, json, .. } => diff(offline, &only, name, old, new, json),
        Cmd::Bump => {
            let project = open()?;
            let member = project.one()?;
            let own = member.own()?;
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
            edit_file(&member.dir, |doc| {
                doc["package"]["version"] = toml_edit::value(need.to_string());
                Ok(())
            })?;
            println!("{last} → {need}");
            Ok(())
        }
        Cmd::Pack => {
            let project = open()?;
            let member = project.one()?;
            let (_, bytes) = release::archive(&member.own()?)?;
            let package = &member.manifest.package;
            let place = member.dir.join(".rat").join(format!("{}-{}.tar.gz", package.name, package.version));
            util::write(&place, &bytes)?;
            println!("{}\nsha256 {}", place.display(), util::sha256(&bytes));
            Ok(())
        }
        Cmd::Publish { to: Some(to), unproved } => {
            let folder = den::Folder(to.clone());
            let new = release::publish(&open()?, &folder, unproved)?;
            for (name, release) in &new {
                let how = if release.proof.is_some() { "proved" } else { "not proved" };
                println!("{name} {} is in the den at {}, {how}\nsha256 {}", release.version, to.display(), release.sha256);
            }
            if new.is_empty() {
                return Ok(());
            }
            // A den that takes pull requests wants to know whose a new name is.
            let owners = to.join("owners");
            let unowned = |name: &&str| owners.is_dir() && !owners.join(format!("{name}.json")).exists();
            let names: Vec<&str> = new.iter().map(|(name, _)| name.as_str()).filter(unowned).collect();
            if !names.is_empty() {
                let whose = if names.len() == 1 { "This name is new. To say that it's" } else { "These names are new. To say that they're" };
                println!("\n{whose} yours, run this in {}:\n", to.display());
                println!("  for name in {}; do gh api user -q '{{(.login): .id}}' > owners/$name.json; done\n", names.join(" "));
            }
            println!("Commit it there and open a pull request. The den's keeper checks it again and signs.");
            Ok(())
        }
        Cmd::Publish { to: None, .. } => account::publish(&open()?),
        Cmd::Login => account::login(),
        Cmd::Logout => account::logout(),
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut <Cli as clap::CommandFactory>::command(), "rat", &mut std::io::stdout());
            Ok(())
        }
        Cmd::Setup { show, json } => {
            let worker = prover::worker()?;
            if !show {
                prover::start()?;
            }
            if json {
                return say(
                    "setup-1",
                    json!({
                        "rattle": prover::rattle(), "container": worker.container, "worker": worker.name,
                        "requested_cpus": worker.requested_cpus, "ready": (!show).then_some(true),
                    }),
                );
            }
            if show {
                println!("{}", worker.container);
            } else {
                println!("Rattle {} is ready in the container {}", &prover::rattle()[..9], worker.container);
            }
            Ok(())
        }
        Cmd::Clean => {
            match prover::clean()? {
                Some((many, size)) => println!("Cleared {} with {size} MB. Those from the last hour stay.", count(many, "old folder")),
                None => println!("The prover isn't running here, so there is nothing to clear"),
            }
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
            rox::look_for_unsafe(&folder)?;
            rattle_index::refresh(&folder)?;
            release::check_den(&folder, None)?;
            let signed = folder.sign(&key)?;
            site::status(&folder)?;
            match signed {
                Some(root) => {
                    let packages = count(root.packages.len(), "package");
                    let crates = count(rox::copies(&folder.0)?.iter().filter(|c| c.revision == 1).count(), "Rust crate");
                    let contents = if root.scripts.is_empty() {
                        format!("{packages} and {crates}")
                    } else {
                        format!("{packages}, {crates} and {}", count(root.scripts.len(), "script"))
                    };
                    let extra = if root.soundness.is_empty() { String::new() } else { format!(", {}", count(root.soundness.len(), "moxie")) };
                    println!("Signed list {} with {contents}{extra}, by {}", root.serial, den::public(&key));
                }
                None => println!("Nothing changed since the last signature"),
            }
        }
        DenCmd::Check { den, base, repository } => {
            let den = den::Folder(den);
            let base = base.map(den::Folder);
            let releases = release::check_den(&den, base.as_ref())?;
            if let Some(root) = den.root()? {
                site::units::check(&den, &root)?;
            }
            if let Some(base) = &base {
                for shelf in shelf::ALL {
                    shelf.news(&den, base)?.iter().for_each(|news| eprintln!("look at this: {news}"));
                }
                for (name, near) in vox::near_names(&den, base, &repository)? {
                    eprintln!("look at this: vox:{name} is new and looks much like opam's `{near}`");
                }
            }
            if !repository.is_empty() {
                for name in vox::clashes(&den, &repository)? {
                    eprintln!("warning: opam's or OxCaml's repository has a package named `{name}` too, and opam takes both for one. Tell people");
                }
            }
            println!("The den is sound, with {}", count(releases, "release"));
        }
        DenCmd::History { json } => {
            let mut client = some_client(false, &[])?;
            let lists = client.history()?;
            if json {
                let list: Vec<_> = lists.iter().map(|(n, hash, r)| json!({"serial": n, "sha256": hash, "time": r.time, "packages": r.packages.len(), "crates": r.rox.keys().filter(|p| rox::record_path(p).is_some()).count()})).collect();
                return say("history-1", json!({"lists": list}));
            }
            for (serial, hash, root) in &lists {
                let crates = root.rox.keys().filter(|p| rox::record_path(p).is_some()).count();
                println!("{serial}  {}  {hash}  {}, {}", util::date(root.time), count(root.packages.len(), "package"), count(crates, "Rust crate"));
            }
            println!(
                "\nEach list keeps all that the one before it had. If somebody sees another hash for one of these numbers, the den lied to one of you."
            );
        }
        DenCmd::Yank { den, name, version, why, revision } => {
            let folder = den::Folder(den);
            if let Some((shelf, name)) = shelf::of(&name).filter(|_| revision.is_none()) {
                shelf.yank(&folder, name, &version, why)?;
                println!("Yanked the {} {name} {version}. Sign the den to say so.", shelf.kind());
                return Ok(());
            }
            let version = Version::parse(&version).with_context(|| format!("{version} is no version"))?;
            if let Some(name) = name.strip_prefix(ROX) {
                let mut copies = rox::copies(&folder.0)?;
                copies.retain(|c| c.name == name && c.version == version && revision.is_none_or(|r| r == c.revision));
                let mut copy = match copies.len() {
                    0 => bail!("the den has no such copy of {name} {version}"),
                    1 => copies.remove(0),
                    _ => bail!("the den has {} copies of {name} {version}. Say which one with --revision.", copies.len()),
                };
                copy.yanked = Some(why);
                util::write(&folder.0.join("rox").join(copy.path()), &den::pretty(&copy)?)?;
                println!("Yanked roxified {name} {}. Sign the den to say so.", copy.shown());
                return Ok(());
            }
            if let Some(name) = name.strip_prefix(script::PREFIX).filter(|_| revision.is_none()) {
                script::yank(&folder, name, &version, why)?;
                println!("Yanked the script {name} {version}. Sign the den to say so.");
                return Ok(());
            }
            if revision.is_some() {
                bail!("only a roxified crate has revisions, and its name starts with {ROX}");
            }
            let mut index = folder.index(&name)?.with_context(|| format!("the den has no `{name}`"))?;
            index.versions.iter_mut().find(|r| r.version == version).with_context(|| format!("the den has no {name} {version}"))?.yanked = Some(why);
            folder.save(&index)?;
            println!("Yanked {name} {version}. Sign the den to say so.");
        }
        DenCmd::Prove { den, name, version } => release::prove_again(&den::Folder(den), &name, &version)?,
        DenCmd::Reprove { den, names, timeout, json } => {
            let found = proofs::again(&den::Folder(den), &names, timeout)?;
            if json {
                let list: Vec<_> = found.iter().map(|(name, check)| json!({"name": name, "check": check})).collect();
                return say("reprove-1", json!({"releases": list}));
            }
            let many = |result| found.iter().filter(|(_, c)| c.result == result).count();
            for (name, check) in &found {
                let sign = match check.result {
                    Outcome::Proved => "✓",
                    Outcome::Failed => "✗",
                    Outcome::Unfinished => "?",
                };
                println!("{sign} {name} {} with {}", check.version, check.using());
                if !check.why.is_empty() {
                    println!("    {}", check.why);
                }
            }
            println!(
                "{} checked: {} proved, {} failed, {} without an answer. Sign the den to say so.",
                count(found.len(), "release"),
                many(Outcome::Proved),
                many(Outcome::Failed),
                many(Outcome::Unfinished)
            );
        }
        DenCmd::Record { den, results } => {
            println!("Put down {}. Sign the den to say so.", count(proofs::record(&den::Folder(den), &results)?, "result"))
        }
        DenCmd::Rox { den, copy, report, original, features, revise, withdraw, unproved, smaller, untried, timeout, url } => {
            let made = rox::publish(
                &den::Folder(den),
                &copy,
                &rox::Given {
                    unproved,
                    smaller,
                    untried,
                    original: original.as_deref(),
                    reports: &report,
                    features: &features,
                    revise: revise.as_deref(),
                    withdraw: withdraw.as_deref(),
                    url: &url,
                    seconds: timeout,
                },
            )?;
            println!(
                "{} {} {}, {}, with {} and {}\nsha256 {}",
                if made.as_published() { "As published:" } else { "Roxified" },
                made.name,
                made.shown(),
                made.status(),
                count(made.origin.changes.len(), "change"),
                count(made.records.len(), "record"),
                made.sha256
            );
            if let Some(why) = made.unfit {
                println!("For Cargo only: Rattle can't compile it yet. {why}");
            }
        }
        DenCmd::Soundness { den, checked, approve } => {
            let (name, release) = shelf::take::<Soundness>(&den::Folder(den), &checked, &approve)?;
            println!("Took in the moxie soundness:{name} {} ({}). Sign the den to say so.", release.version, release.module);
        }
        DenCmd::Blood { den, checked, approve } => {
            let (name, release) = shelf::take::<Blood>(&den::Folder(den), &checked, &approve)?;
            println!("Took in the Blood package {name} {}, {}. Sign the den to say so.", release.version, release.hash);
        }
        DenCmd::Opam { den, checked, approve, repository } => {
            let (name, release) = vox::take(&den::Folder(den), &checked, &approve, &repository)?;
            println!("Took in the OCaml package {name} {}. Sign the den to say so.", release.version);
        }
        DenCmd::Script { den, file, name, version, dialect, license, about } => {
            let new = script::New { name: &name, version, dialect: &dialect, license: &license, about: &about };
            let release = script::take(&den::Folder(den), &file, new)?;
            println!(
                "Took in the script {name} {}, marked {}.\nsha256 {}\nSign the den to say so.",
                release.version, release.dialect, release.sha256
            );
        }
        DenCmd::OpamFile { file } => {
            let text = String::from_utf8(util::read(&file)?).with_context(|| format!("{} isn't text", file.display()))?;
            say("opam-file-1", opam::File::parse(&text)?.about()?)?;
        }
        DenCmd::Recount { den, checked } => {
            for from in &checked {
                let den = den::Folder(den.clone());
                let found = if soundness::is_report(from)? {
                    shelf::recount::<Soundness>(&den, from)
                } else if vox::is_report(from) {
                    shelf::recount::<Vox>(&den, from)
                } else {
                    shelf::recount::<Blood>(&den, from)
                };
                let (name, c) = found.with_context(|| format!("in {}", from.display()))?;
                println!("{name} {} with {}: {}", c.version, c.compiler, if c.report.is_some() { "counted" } else { c.why.as_str() });
            }
            println!("Sign the den to say so.");
        }
        DenCmd::Site { den } => {
            let den = den::Folder(den);
            for shelf in shelf::ALL {
                shelf.derive(&den)?;
            }
            println!("Wrote {}", count(site::write(&den)?, "page"));
        }
        DenCmd::Index { den, names, url, owner } => {
            let made = rattle_index::add(&den::Folder(den), &names, &url, &owner)?;
            for at in &made {
                println!("Listed {at}");
            }
            if made.is_empty() {
                println!("The index has them already");
            } else {
                println!("Now `rat den site`, which tells how to use the index, and `rat den check`");
            }
        }
    }
    Ok(())
}

pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn new(name: &str, bin: bool, workspace: bool) -> Result<()> {
    if !workspace {
        manifest::check_name(name)?;
    }
    let dir = Path::new(name);
    if dir.exists() {
        bail!("{name} exists");
    }
    let here = std::env::current_dir()?;
    if workspace {
        if let Some((home, ..)) = project::workspace_above(&here)? {
            bail!("{} is a workspace, and one can't hold another", home.display());
        }
        util::write(&dir.join(manifest::FILE), b"[workspace]\nmembers = []\n")?;
        util::write(&dir.join(".gitignore"), b".rat/\n")?;
        println!("Made the workspace {name}. Try: cd {name} && rat new NAME");
        return Ok(());
    }
    let around = free_name(&here, name)?;
    util::write(&dir.join(manifest::FILE), start(name).as_bytes())?;
    util::write(&dir.join("proofs/Lib.antt"), project::TACTIC.as_bytes())?;
    util::write(&dir.join(".gitignore"), b"/.rat/\n")?;
    if bin {
        util::write(&dir.join("src/main.rt"), b"#[unconfined]\nfn main() {\n    println!(\"Hello from Rattle\");\n}\n")?;
    } else {
        let source = "/// The next number, if there is one.\n#[total]\npub fn next(n: u8) -> u8\n    requires { n < 255 }\n    ensures { result ≡ n + 1 }\n{\n    n + 1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn after_one() {\n        assert!(super::next(1) == 2);\n    }\n}\n";
        util::write(&dir.join("src/lib.rt"), source.as_bytes())?;
    }
    join(around, &here.join(name))?;
    println!("Made {name}. Try: cd {name} && rat {}", if bin { "run" } else { "prove" });
    Ok(())
}

type Workspace = (PathBuf, BTreeSet<String>, manifest::Shared);

/// The workspace that a new package here would be in, if it has no package of this name.
fn free_name(here: &Path, name: &str) -> Result<Option<Workspace>> {
    let around = project::workspace_above(here)?;
    if let Some((home, folders, _)) = &around {
        for folder in folders {
            if manifest::load(&home.join(folder))?.package.name == name {
                bail!("the workspace in {} has a package called `{name}`, in {}", home.display(), project::shown(folder));
            }
        }
    }
    Ok(around)
}

/// Have the workspace list a new package, unless a `FOLDER/*` does already.
fn join(around: Option<Workspace>, dir: &Path) -> Result<()> {
    let Some((home, ..)) = around else { return Ok(()) };
    let inside = dir.strip_prefix(&home)?.to_string_lossy().into_owned();
    if project::workspace_above(dir)?.is_some_and(|w| w.1.contains(&inside)) {
        return Ok(());
    }
    edit_file(&home, |doc| {
        let members = doc["workspace"]["members"].as_array_mut().context("`members` isn't a list")?;
        members.push(inside.as_str());
        Ok(())
    })?;
    println!("Listed {inside} in {}", home.join(manifest::FILE).display());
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
    let around = free_name(&here, &name)?;
    util::write(&here.join(manifest::FILE), start(&name).as_bytes())?;
    join(around, &here)?;
    println!("Made rat.toml for `{name}`");
    Ok(())
}

fn edit_file(dir: &Path, change: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<Vec<u8>> {
    let path = dir.join(manifest::FILE);
    let old = util::read(&path)?;
    let mut doc: DocumentMut = std::str::from_utf8(&old)?.parse()?;
    change(&mut doc)?;
    if manifest::parse_shared(&doc.to_string())?.is_none_or(|s| s.is_package) {
        manifest::parse(&doc.to_string())?;
    }
    util::write(&path, doc.to_string().as_bytes())?;
    Ok(old)
}

type Change<'a> = &'a dyn Fn(&mut DocumentMut) -> Result<()>;

/// Change a package's rat.toml and the one that holds the grants, which are the same file but in a workspace. Then settle
/// again. If that fails, both are as they were.
fn edit(project: &Project, own: Option<Change>, shared: Change) -> Result<()> {
    let mut old: Vec<(&Path, Vec<u8>)> = vec![];
    let mut settle = || {
        if let Some(own) = own {
            let dir = &project.one()?.dir;
            old.push((dir, edit_file(dir, own)?));
        }
        old.push((&project.home, edit_file(&project.home, shared)?));
        let only: Vec<String> = project.chosen().iter().map(|m| m.name().to_string()).collect();
        let now = Project::open(project.offline, &only)?;
        Ok((now.lock()?.unwrap_or_default(), now.settle(Mode::Usual, &[])?))
    };
    let settled: Result<_> = settle();
    match settled {
        Ok((before, after)) => {
            changes(&before, &after);
            Ok(())
        }
        Err(error) => {
            for (dir, bytes) in old.iter().rev() {
                util::write(&dir.join(manifest::FILE), bytes)?;
            }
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

/// A path that was given from here, as the rat.toml in `dir` has to say it.
fn from_manifest(here: &Path, dir: &Path, path: &str) -> String {
    if Path::new(path).is_absolute() {
        return path.to_string();
    }
    let to = project::tidy(&here.join(path).to_string_lossy());
    let (to, dir): (Vec<_>, Vec<_>) = (Path::new(&to).components().collect(), dir.components().collect());
    let same = to.iter().zip(&dir).take_while(|(a, b)| a == b).count();
    let up = dir[same..].iter().map(|_| std::path::Component::ParentDir);
    up.chain(to[same..].iter().copied()).collect::<PathBuf>().to_string_lossy().into_owned()
}

fn add(project: &Project, add: &Add) -> Result<()> {
    if add.names.len() > 1 && (add.path.is_some() || add.git.is_some()) {
        bail!("give one name with --path or --git");
    }
    let own = project.one()?;
    let mut wanted = vec![];
    for word in &add.names {
        let (name, req) = match word.split_once('@') {
            Some((name, req)) => (name, Some(VersionReq::parse(req).with_context(|| format!("`{req}` isn't a version requirement"))?.to_string())),
            None => (word.as_str(), None),
        };
        if let Some((shelf, _)) = shelf::of(name) {
            bail!("`{name}` is {}, and this is a Rattle project. `rat info {name}` says how to use it.", shelf.one());
        }
        // As `search` and `tree` write it.
        let (name, rox) = name.strip_prefix(ROX).map_or((name, add.rox), |bare| (bare, true));
        let near = add.path.is_some() || add.git.is_some();
        if near && rox {
            bail!("a roxified crate comes from the den, and not from --path or --git");
        }
        let req = match req {
            Some(req) => Some(req),
            None if near => None,
            // Another package of this workspace, which the version finds with no path.
            None if !rox && project.members.iter().any(|m| m.name() == name) => {
                project.members.iter().find(|m| m.name() == name).map(|m| m.manifest.package.version.to_string())
            }
            None => {
                let mut client = project.client()?;
                let index = if rox { client.fit_copies(name)? } else { client.index(name)? };
                let Some(index) = index else {
                    if rox {
                        bail!("the den has no roxified `{name}`. `rox roxify {name}` can make one.");
                    }
                    if client.fit_copies(name)?.is_some() {
                        bail!("the den has no Rattle package `{name}`, but it has the Rust crate: rat add {ROX}{name}");
                    }
                    bail!("the den has no package `{name}`");
                };
                let limit = if project.policy.no_cooldown.contains(name) { 0 } else { project.policy.cooldown_hours * 3600 };
                let old = |r: &den::Release| util::now().saturating_sub(r.published) >= limit;
                let settled = den::Index { versions: index.versions.iter().filter(|r| old(r)).cloned().collect(), ..index.clone() };
                let best = den::best(&settled).or(den::best(&index)).with_context(|| format!("every release of `{name}` was yanked"))?;
                Some(if rox { format!("={}", best.version) } else { best.version.to_string() })
            }
        };
        wanted.push((name.to_string(), req, rox));
    }
    let list = |doc: &mut DocumentMut| {
        for (name, req, rox) in &wanted {
            let mut inline = InlineTable::new();
            let mut set = |key: &str, value: &str| {
                inline.insert(key, Value::from(value));
            };
            if let Some(path) = &add.path {
                set("path", &from_manifest(&std::env::current_dir()?, &own.dir, path));
            }
            if let (Some(git), Some(rev)) = (&add.git, &add.rev) {
                set("git", git);
                set("rev", rev);
            }
            let bare = add.path.is_none() && add.git.is_none() && !rox;
            if let Some(req) = req.as_ref().filter(|_| !bare) {
                set(if *rox { "rox" } else { "version" }, req);
            }
            let value = if bare { Value::from(req.clone().unwrap_or_default()) } else { Value::InlineTable(inline) };
            // It is on one of the two lists.
            let (to, from) = if add.dev { ("dev-dependencies", "dependencies") } else { ("dependencies", "dev-dependencies") };
            if let Some(other) = doc.get_mut(from).and_then(Item::as_table_mut) {
                other.remove(name);
                if from == "dev-dependencies" && other.is_empty() {
                    doc.remove(from);
                }
            }
            table(doc, to)?.insert(name, Item::Value(value));
        }
        Ok(())
    };
    let allow = |doc: &mut DocumentMut| {
        for (name, _, rox) in wanted.iter().filter(|_| !add.grant.is_empty()) {
            let key = if *rox { format!("{ROX}{name}") } else { name.clone() };
            grant(doc, &key, &add.grant)?;
        }
        Ok(())
    };
    edit(project, Some(&list), &allow)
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

fn compile(project: &Project, member: &Member, mode: Mode, release: bool) -> Result<(Vec<u8>, bool)> {
    let mut units = project.units(&project.settle(mode, &[])?, &[member], false)?;
    let is_program = units.last().is_some_and(|u| u.is_program());
    let profile = match &member.manifest.package.profile {
        Some(path) if release && is_program => Some(prover::profile(&member.dir.join(path))?),
        _ => None,
    };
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
    let (bytes, said) = prover::build(&units.iter().collect::<Vec<_>>(), release, profile.as_deref())?;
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

fn prove(project: &Project, mode: Mode, seconds: u32, as_json: bool) -> Result<()> {
    let units = project.units(&project.settle(mode, &[])?, &project.some()?, false)?;
    prover::start()?;
    let started = std::time::Instant::now();
    let verdicts = prover::prove(&units.iter().collect::<Vec<_>>(), seconds)?;
    if as_json {
        say("prove-1", json!({"rattle": prover::rattle(), "packages": verdict_list(&verdicts, &units)}))?;
    } else {
        show_verdicts(&verdicts, &units);
    }
    let bad = verdicts.iter().filter(|v| !v.proved).count();
    if bad > 0 {
        return Err(unproved(&verdicts, format!("{} of {} not proved", bad, count(units.len(), "package"))));
    }
    if !as_json {
        println!("Every proof checks, against these exact versions, in {:.1} s", started.elapsed().as_secs_f32());
    }
    Ok(())
}

/// The first that isn't proved says which kind of end this is. If time ran out for it, nobody knows whether it can be proved.
fn unproved(verdicts: &[prover::Verdict], said: String) -> anyhow::Error {
    let stopped = verdicts.iter().find(|v| !v.proved).is_some_and(|v| v.log.contains(prover::STOPPED));
    if stopped { anyhow::anyhow!(said) } else { said::Found(said).into() }
}

/// Check some functions of one package.
fn trial(project: &Project, mode: Mode, seconds: u32, only: &[String], as_json: bool) -> Result<()> {
    let member = project.one()?;
    let units = project.units(&project.settle(mode, &[])?, &[member], false)?;
    prover::start()?;
    let started = std::time::Instant::now();
    let (passed, log) = prover::trial(&units.iter().collect::<Vec<_>>(), seconds, only)?;
    let names = format!("`{}`", only.join("`, `"));
    if as_json {
        let said = json!({"rattle": prover::rattle(), "trial": true, "name": member.name(), "only": only, "checked": passed, "log": log});
        say("trial-1", said)?;
    } else {
        log.trim().lines().for_each(|line| println!("    {line}"));
    }
    if log.contains("no function's name starts with") {
        bail!("Rattle writes `a::b` as `a-b`, and the method `get` of `P` as `impl-P-get`. Its messages have each function's name.");
    }
    if !passed {
        if log.contains(prover::STOPPED) {
            bail!("{names} took too long, so there is no answer");
        }
        found!("not all of {names} checks");
    }
    if !as_json {
        println!(
            "{names} checks, with what it uses, in {:.1} s. This was a trial: only `rat prove` proves the package.",
            started.elapsed().as_secs_f32()
        );
    }
    Ok(())
}

fn verdict_list(verdicts: &[prover::Verdict], units: &[project::Unit]) -> Vec<serde_json::Value> {
    let each = verdicts.iter().zip(units);
    each.map(|(v, u)| json!({"name": v.name, "version": u.manifest.package.version, "proved": v.proved, "places": v.places(), "log": v.log}))
        .collect()
}

fn show_verdicts(verdicts: &[prover::Verdict], units: &[project::Unit]) {
    for (verdict, unit) in verdicts.iter().zip(units) {
        let with = if unit.tests { ", with its tests" } else { "" };
        println!("{} {} {}{with}", if verdict.proved { "✓" } else { "✗" }, verdict.name, unit.manifest.package.version);
        for line in verdict.log.trim().lines() {
            println!("    {line}");
        }
    }
}

/// What a package's tests said, for `rat test --affected`. It is about one state of the sources: `inputs` is their hash.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Tested {
    inputs: String,
    /// Whether all of its tests are below, and not just some that somebody asked for.
    whole: bool,
    /// `passed`, `failed` or `ignored`.
    tests: BTreeMap<String, String>,
}

fn result(test: &prover::Test) -> &'static str {
    test.passed.map_or("ignored", |p| if p { "passed" } else { "failed" })
}

fn test(project: &Project, mode: Mode, mut asked: prover::Asked, affected: bool, prove: bool, as_json: bool) -> Result<()> {
    let members = project.some()?;
    let lock = project.settle(mode, &[])?;
    prover::start()?;
    let started = std::time::Instant::now();
    let (mut passed, mut failed, mut ignored, mut unchanged, mut missing, mut list) = (0, 0, 0, 0, vec![], vec![]);
    for member in members {
        let mut units = project.units(&lock, &[member], true)?;
        let version = &member.manifest.package.version;
        let inputs = prover::inputs(&units.iter().collect::<Vec<_>>()).context("no package")?;
        let place = member.dir.join(".rat/tested.json");
        let kept = std::fs::read(&place).ok().and_then(|b| serde_json::from_slice::<Tested>(&b).ok());
        let mut kept = kept.filter(|k| k.inputs == inputs).unwrap_or(Tested { inputs, ..Tested::default() });
        let has_passed = kept.tests.iter().filter(|(name, said)| affected && *said == "passed" && asked.has_name(name));
        asked.known = has_passed.map(|(name, _)| name.clone()).collect();
        // Building them takes most of the time, so don't if none will run.
        let left = kept.tests.iter().any(|(name, said)| asked.wants(name) && (said != "ignored" || asked.ignored));
        let tests = if affected && kept.whole && !left { vec![] } else { prover::test(&units.iter().collect::<Vec<_>>(), &asked)? };
        kept.whole |= asked.filters.is_empty();
        kept.tests.extend(
            tests
                .iter()
                .filter(|t| t.passed.is_some() || !kept.tests.contains_key(&t.name))
                .map(|t| (t.name.clone(), result(t).into()))
                .collect::<Vec<_>>(),
        );
        // This only saves time, so a folder that can't be written to is no error.
        let _ = util::write(&place, &serde_json::to_vec(&kept)?);
        let same = asked.known.len();
        unchanged += same;
        if !as_json {
            let said = match (tests.is_empty(), same) {
                (true, 0) => ": no tests to run".to_string(),
                (_, 0) => String::new(),
                (_, n) => format!(": {} passed before, and nothing changed since", count(n, "test")),
            };
            println!("{} {version}{said}", member.name());
        }
        for test in &tests {
            let mark = match test.passed {
                Some(true) => (passed += 1, "✓").1,
                Some(false) => (failed += 1, "✗").1,
                None => (ignored += 1, "-").1,
            };
            if as_json {
                continue;
            }
            match test.passed {
                Some(true) => println!("  {mark} {}", test.name),
                Some(false) => println!("  {mark} {}: {}", test.name, test.why),
                None => println!("  {mark} {} (ignored)", test.name),
            }
            for line in test.output.trim_end().lines().filter(|_| test.passed == Some(false)) {
                println!("      {line}");
            }
        }
        let mut proofs = json!(null);
        if prove && (same > 0 || !tests.is_empty()) {
            units.push(prover::io_harness(units.last().context("no package")?)?);
            let verdicts = prover::prove(&units.iter().collect::<Vec<_>>(), prover::PATIENCE)?;
            proofs = json!(verdict_list(&verdicts, &units));
            if !as_json {
                show_verdicts(&verdicts, &units);
            }
            missing.extend(verdicts.into_iter().filter(|v| !v.proved));
        }
        let mut tests: Vec<_> =
            tests.iter().map(|t| json!({"name": t.name, "result": result(t), "why": t.why, "seconds": t.seconds, "output": t.output})).collect();
        tests.extend(asked.known.iter().map(|name| json!({"name": name, "result": "unchanged"})));
        list.push(json!({"name": member.name(), "version": version, "tests": tests, "proofs": proofs}));
    }
    if as_json {
        say("test-1", json!({"rattle": prover::rattle(), "packages": list}))?;
    } else {
        let mut more = if ignored > 0 { format!(", {ignored} ignored") } else { String::new() };
        if unchanged > 0 {
            more += &format!(", {unchanged} not run again");
        }
        println!("{passed} passed, {failed} failed{more}, in {:.1} s", started.elapsed().as_secs_f32());
    }
    if passed + failed + ignored + unchanged == 0 && !asked.filters.is_empty() {
        bail!("no test has `{}` in its name", asked.filters.join("` or `"));
    }
    match (failed, missing.len()) {
        (0, 0) => Ok(()),
        (0, n) => Err(unproved(&missing, format!("{} not proved", count(n, "package")))),
        (n, _) => found!("{} failed", count(n, "test")),
    }
}

fn tree(project: &Project, as_json: bool) -> Result<()> {
    let lock = project.settle(Mode::Usual, &[])?;
    if as_json {
        say("tree-1", json!({"packages": lock.packages}))?;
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
    for member in project.chosen() {
        println!("{} {}", member.name(), member.manifest.package.version);
        let (seen, tests) = (&mut BTreeSet::new(), &member.manifest.dev_dependencies);
        show(&lock, &member.manifest.dependencies.iter().map(|(n, d)| d.key(n)).collect::<Vec<_>>(), "", seen);
        if !tests.is_empty() {
            println!("only for its tests:");
            show(&lock, &tests.iter().map(|(n, d)| d.key(n)).collect::<Vec<_>>(), "", seen);
        }
    }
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
    for member in project.chosen() {
        for (direct, dep) in &member.manifest.dependencies {
            walk(&lock, &dep.key(direct), name, &mut vec![member.name().to_string()], &mut found);
        }
        for (direct, dep) in &member.manifest.dev_dependencies {
            walk(&lock, &dep.key(direct), name, &mut vec![format!("{}'s tests", member.name())], &mut found);
        }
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
    let (mut client, mut rows, mut yanked, mut wrong) = (None, vec![], 0, 0);
    let mut record = proofs::Proofs::default();
    for package in &lock.packages {
        let (mut why, mut proof, mut fault) = (None, None, None);
        if ["den", "rox"].contains(&package.source.as_str()) {
            if client.is_none() {
                record = proof_record(client.insert(project.client()?));
            }
            let client = client.as_mut().context("no den")?;
            let mut releases = match package.name.strip_prefix(ROX) {
                Some(name) => client.revisions(name)?.iter().map(|c| c.release()).collect(),
                None => client.index(&package.name)?.map_or(vec![], |i| i.versions),
            };
            releases.retain(|r| r.version == package.version);
            let listed = !releases.is_empty();
            match releases.into_iter().find(|r| r.sha256 == package.sha256) {
                Some(release) => (why, proof) = (release.yanked, release.proof),
                None if listed => fault = Some("the den signed another hash for it"),
                None => fault = Some("the den doesn't list it"),
            }
        }
        yanked += usize::from(why.is_some());
        wrong += usize::from(fault.is_some());
        rows.push((package, why, proof, fault));
    }
    // The last run of the den, and whether it had the versions that this project has.
    let checked = |p: &project::Locked| {
        let check = record.last(&p.name, &p.version, proofs::RATTLE).filter(|_| p.source == "den")?;
        Some((check, check.with.iter().all(|(n, v)| lock.packages.iter().any(|l| l.name == *n && l.version == *v))))
    };
    if as_json {
        let list: Vec<_> = rows
            .iter()
            .map(|(p, why, proof, fault)| {
                let check = checked(p).map(|(check, _)| check);
                // Whether these are the very bytes that the den signed. Nobody signed what comes from a folder or from Git.
                let signed = ["den", "rox"].contains(&p.source.as_str()).then_some(fault.is_none());
                json!({
                    "name": p.name, "version": p.version, "source": p.source, "sha256": p.sha256, "caps": p.caps,
                    "signed": signed, "fault": fault, "yanked": why, "proof": proof, "checked": check,
                })
            })
            .collect();
        say("audit-1", json!({"packages": list}))?;
    } else {
        for (package, why, proof, fault) in &rows {
            let caps: Vec<String> = package.caps.iter().map(|c| c.to_string()).collect();
            let proof = match proof {
                Some(p) => format!(
                    "proved by the {} with Rattle {}",
                    if p.by == den::Prover::Den { "den" } else { "publisher" },
                    &p.rattle[..p.rattle.len().min(9)]
                ),
                None if fault.is_some() => "NOT WHAT THE DEN SIGNED".into(),
                None => format!("no proof on record, from {}", package.source),
            };
            println!(
                "{} {}  {proof}{}",
                package.name,
                package.version,
                if caps.is_empty() { String::new() } else { format!("  may use: {}", caps.join(", ")) }
            );
            if let Some(fault) = fault {
                println!("    {fault}: rat.lock has {}", package.sha256);
                continue;
            }
            if let Some(why) = why {
                println!("    yanked: {why}");
            }
            match checked(package) {
                Some((c, true)) if c.result == Outcome::Proved => println!("    proved again on {} with these versions", util::date(c.last)),
                Some((c, same)) if c.result == Outcome::Failed => {
                    let with = if same { "these versions".into() } else { c.using() };
                    println!("    not proved any more: the den's run of {} failed with {with}. {}", util::date(c.last), c.why);
                }
                _ => {}
            }
        }
    }
    if wrong > 0 {
        found!("{} in rat.lock {} what the den signed", count(wrong, "package"), if wrong == 1 { "isn't" } else { "aren't" });
    }
    if yanked > 0 {
        found!("{} yanked. `rat update` moves off them.", count(yanked, "release"));
    }
    Ok(())
}

/// What the den found when it proved its releases again. A project can go on without it.
fn proof_record(client: &mut den::Client) -> proofs::Proofs {
    client.proofs().unwrap_or_else(|error| {
        eprintln!("warning: {error:#}");
        proofs::Proofs::default()
    })
}

/// The den, held to what this project's rat.lock saw if there is a project.
fn some_client(offline: bool, only: &[String]) -> Result<den::Client> {
    match Project::open(offline, only) {
        Ok(project) => project.client(),
        Err(error) => without_project(error, offline),
    }
}

/// The den without a package for Rattle here. A rat.toml with nothing but `[den]` names one for a project in another language.
/// Any other rat.toml has a mistake, and the den that it names may be the point.
fn without_project(error: anyhow::Error, offline: bool) -> Result<den::Client> {
    let Ok(dir) = manifest::find() else { return den::Client::new(None, offline) };
    match manifest::only_den(&dir)? {
        Some(den) => den::Client::new(Some(&den), offline),
        None => Err(error),
    }
}

/// The same to look something up, which a damaged rat.lock doesn't stop.
fn any_client(offline: bool, only: &[String]) -> Result<den::Client> {
    match Project::open(offline, only) {
        Ok(project) => match project.lock() {
            Ok(_) => project.client(),
            Err(error) => {
                eprintln!("warning: {error:#}, so rat can't hold the den to what it says");
                project.client_alone()
            }
        },
        Err(error) => without_project(error, offline),
    }
}

fn search(mut client: den::Client, words: &[String], dialect: Option<&str>, as_json: bool) -> Result<()> {
    if let Some(d) = dialect {
        script::check_dialect(d)?;
    }
    let root = client.root()?;
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let fits = |name: &str, about: &str| words.iter().all(|w| name.contains(w.as_str()) || about.to_lowercase().contains(w.as_str()));
    let package_fits = |name: &str, about: &str| dialect.is_none() && fits(name, about);
    let own = root.packages.iter().filter(|(n, p)| package_fits(n, &p.description));
    let mut found: Vec<_> = own.map(|(n, p)| (n.clone(), p.latest.as_ref().map(Version::to_string), p.description.clone())).collect();
    let mut others = vec![];
    for shelf in shelf::ALL {
        for (name, entry) in shelf.listed(root) {
            let full = format!("{}{name}", shelf.prefix());
            if package_fits(&full, &entry.description) {
                others.push((full, entry.latest.clone(), entry.description.clone()));
            }
        }
    }
    let mut scripts = vec![];
    for (name, entry) in &root.scripts {
        if dialect.is_none_or(|d| d == entry.dialect) && fits(&format!("script:{name}"), &format!("{} {}", entry.dialect, entry.description)) {
            scripts.push((name.clone(), entry.clone()));
        }
    }
    let copies: BTreeSet<String> = root.rox.keys().filter_map(|p| p.strip_prefix("copies/")?.split('/').next().map(str::to_string)).collect();
    for name in copies.into_iter().filter(|n| package_fits(n, "")) {
        if let Some(index) = client.copies(&name)? {
            let best = den::best(&index);
            found.push((format!("{ROX}{name}"), best.map(|r| r.version.to_string()), best.map_or(String::new(), |r| r.description.clone())));
        }
    }
    found.extend(others);
    if as_json {
        let list: Vec<_> = found.iter().map(|(n, v, d)| json!({"name": n, "latest": v, "description": d})).collect();
        let scripts: Vec<_> =
            scripts.iter().map(|(name, s)| json!({"name":name, "latest":s.latest, "description":s.description, "dialect":s.dialect})).collect();
        return say("search-1", json!({"packages": list, "scripts": scripts}));
    }
    for (name, latest, description) in &found {
        println!("{name} {}  {description}", latest.as_deref().unwrap_or("(yanked)"));
    }
    for (name, s) in &scripts {
        let version = s.latest.as_ref().map_or_else(|| "(yanked)".to_string(), Version::to_string);
        println!("script:{name} {version}  {}  {}", s.dialect, s.description);
    }
    if found.is_empty() && scripts.is_empty() {
        if let Some(d) = dialect {
            println!("No {d} script fits.");
        } else {
            println!("Nothing in the den fits. Rust crates are found only by their names.");
        }
    }
    Ok(())
}

fn blood_info(client: &mut den::Client, name: &str, as_json: bool) -> Result<()> {
    let index = shelf::fetch::<Blood>(client, name)?.with_context(|| format!("the den has no Blood package `{name}`"))?;
    let record = proof_record(client);
    if as_json {
        let mut said = json!(index);
        for (release, shown) in index.versions.iter().zip(said["versions"].as_array_mut().context("no releases")?) {
            shown["counts"] = json!(blood::counted(client, &record, name, release)?);
        }
        return say("info-blood-1", said);
    }
    let top = shelf::best(&index).or(index.versions.last()).context("it has no release")?;
    println!("{name}, a Blood package: {}\n  {}\n  {}\n\n{}\n", top.description, top.repository, blood::asks(top), blood::command(name, top));
    for r in index.versions.iter().rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |y| format!("  yanked: {y}"));
        println!("  {}  {}  {}{yanked}", r.version, util::date(r.published), r.hash);
    }
    println!("\n{} was last counted {}\n", top.version, blood::last_count(client, &record, name, top)?);
    println!("  What was proved and checked: {}/blood/p/{name}.html", den::HOME);
    Ok(())
}

fn info(mut client: den::Client, name: &str, as_json: bool) -> Result<()> {
    if let Some(name) = name.strip_prefix(Soundness::PREFIX) {
        return soundness::info(&mut client, name, as_json);
    }
    if let Some(name) = name.strip_prefix(script::PREFIX) {
        return script::info(&mut client, name, as_json);
    }
    if let Some(name) = name.strip_prefix(Blood::PREFIX) {
        return blood_info(&mut client, name, as_json);
    }
    if let Some(name) = name.strip_prefix(Vox::PREFIX) {
        return vox::info(&mut client, name, as_json);
    }
    if let Some(name) = name.strip_prefix(ROX) {
        let copies = client.revisions(name)?;
        if copies.is_empty() {
            bail!("the den has no roxified `{name}`");
        }
        if as_json {
            return say("info-rox-1", json!({"name": name, "copies": copies}));
        }
        for copy in copies {
            let what =
                if copy.as_published() { "as published on crates.io".into() } else { format!("a changed copy made by Rox {}", copy.origin.rox) };
            println!(
                "{} {}, {what}\n  {}\n  original on crates.io: sha256 {}",
                copy.name,
                copy.shown(),
                copy.description,
                copy.origin.original.checksum
            );
            if let Some(why) = &copy.revised {
                println!("  Better than the one before: {why}");
            }
            if let Some(why) = &copy.yanked {
                println!("  Yanked: {why}");
            }
            println!(
                "  {}with features [{}], and {}",
                if copy.as_published() { String::new() } else { format!("for {} ", copy.origin.target) },
                {
                    let sets: Vec<String> = copy.proved_with().map(|s| s.join(", ")).collect();
                    if sets.is_empty() { copy.origin.features.join(", ") } else { sets.join("] or [") }
                },
                copy.status()
            );
            if copy.removed() > 0 {
                println!("  Its API is smaller than the original's: {} removed", count(copy.removed(), "item"));
            }
            if let Some(why) = &copy.unfit {
                println!("  For Cargo only: Rattle can't compile it yet. {why}");
            }
            if copy.unsafe_code != Some(false) {
                println!(
                    "  It has unsafe code, so this doesn't count for a Cargo build unless its profile has {}",
                    rox::LIKE_RATTLE.replace('\n', ", ")
                );
            }
            for edit in &copy.origin.changes {
                println!("  {}: {}: {}", edit.kind, edit.place(), edit.why);
            }
            for record in &copy.records {
                if let Some(why) = &record.withdrawn {
                    println!("  A report of Rox was withdrawn: {why}");
                    continue;
                }
                println!(
                    "  Rox read {} functions{}: {} safe, {} safe if the parts set aside are, {} never panic.{}",
                    record.functions,
                    record.features.as_ref().map_or(String::new(), |f| format!(" with features [{}]", f.join(", "))),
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
    let record = proof_record(&mut client);
    if as_json {
        let mut said = json!(index);
        said["checks"] = json!(record.packages.get(name).map_or(&[][..], |c| c));
        return say("info-1", said);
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
        for check in record.of(name, &r.version).rev() {
            let word = match check.result {
                Outcome::Proved => "proved again",
                Outcome::Failed => "not proved",
                Outcome::Unfinished => "no answer",
            };
            println!(
                "    {}: {word} with {}{}",
                check.when(),
                check.using(),
                if check.why.is_empty() { String::new() } else { format!(". {}", check.why) }
            );
        }
    }
    Ok(())
}

/// What Rox or Vox found about each function. With `--json` it is `verdicts-1`, which `rox verdicts` and `vox verdicts` print too.
fn functions(mut client: den::Client, name: &str, as_json: bool) -> Result<()> {
    if name.starts_with(Soundness::PREFIX) {
        bail!("see `rat info {name}` for the model claims. Soundness reports have no per-function verdicts");
    }
    if let Some(name) = name.strip_prefix(Blood::PREFIX) {
        bail!("the functions of a Blood package are on its page: {}/blood/p/{name}.html", den::HOME);
    }
    if let Some(name) = name.strip_prefix(Vox::PREFIX) {
        let (what, said) = vox::verdicts(&mut client, name)?;
        return list_functions(&what, &said, as_json);
    }
    let Some(wanted) = name.strip_prefix(ROX) else {
        bail!(
            "Rattle proves a package as a whole, so `rat info {name}` says it for all its functions. `rat map` lists them for a project that uses it"
        );
    };
    let (name, version) = wanted.split_once('@').map_or((wanted, None), |(n, v)| (n, Some(v)));
    let index = client.copies(name)?.with_context(|| format!("the den has no roxified `{name}`"))?;
    let version = match version {
        Some(v) => Version::parse(v).with_context(|| format!("{v} is no version"))?,
        None => den::best(&index).or(index.versions.last()).context("it has no release")?.version.clone(),
    };
    let copy = client.copy(name, &version)?;
    let what = format!("{name} {}", copy.shown());
    let Some(record) = copy.standing().last() else {
        bail!(
            "the den has no report of Rox about {what}{}",
            if copy.best_proof().is_some() { ". It was proved as a whole, to have no undefined behavior" } else { "" }
        );
    };
    let said = copy.verdicts(&client.report(&rox::report_path(&record.report), &record.report).context("can't get Rox's report")?)?;
    let what = format!("{what}, with features [{}]", record.features.as_ref().unwrap_or(&copy.origin.features).join(", "));
    list_functions(&what, &said, as_json)?;
    if copy.unsafe_code != Some(false) && !as_json {
        println!("It has unsafe code, so this doesn't count for a Cargo build unless its profile has {}", rox::LIKE_RATTLE.replace('\n', ", "));
    }
    Ok(())
}

fn list_functions(what: &str, said: &Verdicts, as_json: bool) -> Result<()> {
    if as_json {
        print!("{}", said.write());
        return Ok(());
    }
    let words = [Verdict::Proved, Verdict::Partial, Verdict::Refuted, Verdict::Open, Verdict::Unknown];
    let counts = words.iter().map(|w| (said.functions.iter().filter(|f| f.verdict == *w).count(), w.word())).filter(|c| c.0 > 0);
    let counts: Vec<String> = counts.map(|(n, word)| format!("{n} {word}")).collect();
    println!("{what}: {}{}{}", count(said.functions.len(), "function"), if counts.is_empty() { "" } else { ", " }, counts.join(", "));
    // A tool's words on one line, without anything that a terminal would act on.
    let line = |text: &str| text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    for f in &said.functions {
        println!("  {:<8} {}  {}:{}", f.verdict.word(), line(&f.function), line(&f.file), f.line);
        if f.verdict != Verdict::Proved {
            for each in f.asked.iter().filter(|a| a.verdict != Verdict::Proved) {
                println!("           {}: {}", line(&each.text), each.verdict.word());
            }
            if let Some(why) = f.why.first().filter(|w| !f.given.contains(&w.message)) {
                println!("           {}", line(why.message.lines().next().unwrap_or_default()));
            }
        }
        for given in &f.given {
            println!("           given: {}", line(given));
        }
    }
    Ok(())
}

fn show(found: &[iface::Finding], as_json: bool) -> Result<()> {
    if as_json {
        return say("diff-1", json!({"changes": found}));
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

fn diff(offline: bool, only: &[String], name: Option<String>, old: Option<Version>, new: Option<Version>, as_json: bool) -> Result<()> {
    let Some(name) = name else {
        let project = Project::open(offline, only)?;
        let own = project.one()?.own()?;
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
    let mut client = some_client(offline, only)?;
    let index = client.index(&name)?.with_context(|| format!("the den has no package `{name}`"))?;
    let mut units = vec![];
    for version in [&old, &new] {
        let r = index.versions.iter().find(|r| r.version == *version).with_context(|| format!("the den has no {name} {version}"))?;
        units.push(release::unit(client.files(&name, version, &r.sha256)?)?);
    }
    show(&release::compare(&units[0], &units[1])?, as_json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_from_here() {
        let from = |here: &str, path: &str| from_manifest(Path::new(here), Path::new("/w/util"), path);
        assert_eq!(from("/w/util", "../dep"), "../dep");
        assert_eq!(from("/w/util/src", "../../dep"), "../dep");
        assert_eq!(from("/w", "../dep"), "../../dep");
        assert_eq!(from("/w", "core"), "../core");
        assert_eq!(from("/w/app", "near"), "../app/near");
        assert_eq!(from("/w", "/else/dep"), "/else/dep");
    }
}
