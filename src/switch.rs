//! `rat opam`: the den's OCaml packages in an opam switch. opam checks an archive against its own file and nobody's signature, so
//! rat holds what is installed, and what opam has of the den's repositories, against the list that the den signed.
use crate::den::{Client, HOME};
use crate::opam::{File, Source, Value, is_name, texts};
use crate::said::{found, say};
use crate::shelf;
use crate::vox::{self, COMPILER, CORE, Kind, NAMES, NEW, Release, Vox};
use crate::{count, util};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The packages that say which OCaml a switch has. It has one of them at most.
const COMPILERS: [&str; 3] = [COMPILER, "ocaml-base-compiler", "ocaml-system"];
/// No opam file is as large.
const MOST_BYTES: u64 = 1 << 20;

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
    /// What else there is to know, such as that the release was taken back, and whether that alone is bad.
    also: Vec<(String, bool)>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    /// It was built from the very files that the den's report is about, with the same compiler.
    Same,
    /// opam built it from other files or in another way, or it only has the name of a package that this den had first.
    Other,
    /// opam's file names the archive only by MD5, or not at all.
    Unsure,
    /// The files are the same, and the switch has another compiler than the report is about.
    Compiler,
    /// opam applies other patches on this system than where the package was checked, or rat can't tell.
    System,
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
            State::Compiler => "compiler",
            State::System => "system",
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

fn read_opam(path: &Path) -> Result<File> {
    let text = String::from_utf8(util::read_most(path, MOST_BYTES)?).with_context(|| format!("{} isn't text", path.display()))?;
    File::parse(&text).with_context(|| format!("in {}", path.display()))
}

/// The packages in this switch, each with its version and the folder that says what it was built from.
type Installed = BTreeMap<String, (String, PathBuf)>;

fn version_of<'a>(switch: &'a Installed, name: &str) -> Option<&'a str> {
    switch.get(name).map(|(version, _)| version.as_str())
}

/// By opam's own record of the switch. The folder of a package can stay behind when the package goes.
fn installed() -> Result<Installed> {
    let place = PathBuf::from(opam(&["var", "prefix"])?).join(".opam-switch");
    let (state, mut all) = (place.join("switch-state"), BTreeMap::new());
    if place.is_dir() && !state.exists() {
        // opam writes it with the first package.
        return Ok(all);
    }
    let state = read_opam(&state)?;
    for title in texts(state.field("installed").unwrap_or_default()) {
        // A name has no dot, and a version may have some.
        if let Some((name, version)) = title.split_once('.').filter(|(n, _)| is_name(n)) {
            all.insert(name.to_string(), (version.to_string(), place.join("packages").join(&title)));
        }
    }
    Ok(all)
}

/// The versions in the project's lock files, which `opam lock` writes and a project commits.
fn locked() -> Result<BTreeMap<String, String>> {
    let mut all = BTreeMap::new();
    for entry in std::fs::read_dir(".")?.flatten() {
        if entry.file_name().to_string_lossy().ends_with(".opam.locked") {
            all.extend(read_opam(&entry.path())?.exact_dependencies());
        }
    }
    Ok(all)
}

/// Whether opam built it from the parts that a report is about. Each file has to have a hash that tells, and the ones beside the
/// archive have to have the same names, since the package and its patches go by them.
fn compare(release: &Release, sources: &[Source]) -> State {
    let hash = |source: &Source, kind: &str| source.checksums.iter().find_map(|c| c.strip_prefix(kind).map(str::to_lowercase));
    let Some(pairs) = vox::pairs(&release.parts, sources) else { return State::Other };
    let mut state = State::Same;
    for (part, source) in pairs {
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

/// An installed package beside the den's release of the same version: whether it was built from the same.
fn hold(client: &Client, release: &Release, folder: &Path) -> Result<(State, Option<String>)> {
    let has = read_opam(&folder.join("opam"))?;
    let another = |field: &str| Ok((State::Other, Some(format!("its opam file has another `{field}`"))));
    match vox::opam_file(client, release)? {
        // The den has the opam file only of what it serves itself. opam's own repository can change those of all others.
        Some(signed) => {
            let taken_back = File::parse(&signed.avoided())?;
            match signed.differs(&has).filter(|_| taken_back.differs(&has).is_some()) {
                Some(field) => another(&field),
                None => Ok((State::Same, None)),
            }
        }
        None if has.patches() != release.patches => another("patches"),
        // Whatever rat can't read there may be something that the report isn't about.
        None => match has.sources() {
            Ok(sources) => Ok((compare(release, &sources), None)),
            Err(why) => Ok((State::Other, Some(format!("{why:#}")))),
        },
    }
}

/// `5.4.0+ox (oxcaml-compiler 5.4.0-ox9)`, or what else a switch has.
fn compiler(switch: &Installed) -> String {
    let Some(is) = COMPILERS.iter().find_map(|name| version_of(switch, name)) else { return "no OCaml".into() };
    match version_of(switch, CORE) {
        Some(core) => format!("{is} ({CORE} {core})"),
        None => format!("OCaml {is}"),
    }
}

fn look(client: &mut Client) -> Result<Vec<Found>> {
    let (switch, locked) = (installed()?, locked()?);
    let known: Vec<String> = client.root()?.vox.keys().cloned().collect();
    let mut found = vec![];
    for name in known {
        // What is installed counts, whatever the lock says.
        let (place, wanted) = (switch.get(&name), locked.get(&name));
        let Some(version) = place.map(|(version, _)| version).or(wanted).cloned() else { continue };
        let index = shelf::fetch::<Vox>(client, &name)?.context("no index")?;
        let release = index.versions.iter().find(|r| r.version.to_string() == version);
        let mut also = vec![];
        let mut state = match (release, place) {
            // Somebody else has the name too, or a copy says that it is from this den and isn't. A package that went to opam's
            // repository later has releases there that the den never saw.
            (None, _) if index.versions.last().is_some_and(|r| r.kind == Kind::New) || vox::is_copy(&version) => State::Other,
            (None, _) => State::Unknown,
            (Some(_), None) => State::Absent,
            (Some(release), Some((_, folder))) => {
                let (state, why) = hold(client, release, folder).with_context(|| format!("can't check {name} {version}"))?;
                also.extend(why.map(|why| (why, false)));
                state
            }
        };
        if let Some(wanted) = wanted.filter(|w| **w != version) {
            also.push((format!("the project's lock says {wanted}"), false));
        }
        let mut note = String::new();
        if let Some(release) = release {
            // A report about this very compiler counts, also if a newer one is about another.
            let (report, fits) = vox::latest_for(client, &name, release, |name| version_of(&switch, name))?;
            note = report.note();
            if place.is_some() && state != State::Other {
                if !fits {
                    state = State::Compiler;
                    also.push((format!("the report is about {}, and this switch has {}", report.compiled_by(), compiler(&switch)), false));
                }
                if let Some(why) = report.other_patch(|name| opam(&["var", name]).ok())? {
                    state = if state == State::Same { State::System } else { state };
                    also.push((why, false));
                }
                // Another version below can have another type or another rule, so people have to hear of it.
                if let [first, more @ ..] = report.others(|name| version_of(&switch, name)).as_slice() {
                    let more = if more.is_empty() { String::new() } else { format!(", and {} more", more.len()) };
                    also.push((format!("the report is about another version of a package here: {} {}{more}", first.0, first.1), false));
                }
            }
            let refusals = vox::refusals(client, &name, &release.version)?.into_iter();
            also.extend(refusals.filter(|(on, _)| fits && *on == report.compiled_by()).map(|(_, why)| (why, true)));
            also.extend(release.yanked.as_ref().map(|why| (format!("yanked: {why}"), true)));
        }
        found.push(Found { name, version, state, note, also });
    }
    Ok(found)
}

/// A repository that this switch uses.
struct Used {
    name: String,
    address: String,
}

/// By opam's own record of them.
fn used() -> Result<Vec<Used>> {
    let known = PathBuf::from(opam(&["var", "root"])?).join("repo/repos-config");
    let mut all = BTreeMap::new();
    if known.exists() {
        let file = read_opam(&known)?;
        let list = match file.field("repositories") {
            Some([Value::List(list)]) => list.as_slice(),
            Some(list) => list,
            None => &[],
        };
        for pair in list.windows(2) {
            if let [Value::Text(name), Value::Filter(at)] = pair {
                all.insert(name.clone(), texts(at).into_iter().next().unwrap_or_default());
            }
        }
    }
    let names = opam(&["repository", "list", "--short", "--this-switch"])?;
    Ok(names.split_whitespace().map(|n| Used { name: n.into(), address: all.get(n).cloned().unwrap_or_default() }).collect())
}

/// The den that a repository belongs to by its address. opam writes a folder as an address, and somebody may leave out the `s`.
fn den_of(address: &str) -> String {
    let address = address.trim_start_matches("file://").trim_end_matches('/');
    let folder = std::fs::canonicalize(address).ok().and_then(|f| f.to_str().map(str::to_string));
    folder.unwrap_or_else(|| address.replacen(&HOME.replacen("https", "http", 1), HOME, 1))
}

/// Whether it is one of this den's, under whatever name. A den in a folder is a copy to try out: its opam files name their archives
/// at the public den, and somebody may serve it on this machine.
fn is_ours(den: &str, address: &str, place: &str) -> bool {
    let Some(from) = address.trim_end_matches('/').strip_suffix(place).and_then(|d| d.strip_suffix('/')) else { return false };
    let local = |address: &str| ["http://127.0.0.1:", "http://localhost:"].iter().any(|l| address.starts_with(l));
    let (from, den) = (den_of(from), den_of(den));
    from == den || ((local(&den) || !den.starts_with("http")) && (from == HOME || local(&from)))
}

/// What opam has of a repository of the den.
struct Kept {
    name: String,
    /// Unsure if rat can't look into it.
    state: State,
    /// It has less than the den's list, or doesn't know yet that a release was taken back.
    old: bool,
    /// Files that the den didn't sign.
    odd: Vec<String>,
}

/// Every file below a folder. One that is no plain file, or too large, has no bytes here.
fn files(folder: &Path) -> Result<BTreeMap<String, Option<Vec<u8>>>> {
    let (mut all, mut left) = (BTreeMap::new(), vec![String::new()]);
    while let Some(at) = left.pop() {
        for entry in std::fs::read_dir(folder.join(&at)).with_context(|| format!("can't read {}", folder.join(&at).display()))? {
            let entry = entry?;
            let path = format!("{at}{}{}", if at.is_empty() { "" } else { "/" }, entry.file_name().to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                left.push(path);
            } else {
                let bytes = kind.is_file().then(|| util::read_most(&entry.path(), MOST_BYTES).ok()).flatten();
                all.insert(path, bytes);
            }
        }
    }
    Ok(all)
}

/// opam takes the versions, dependencies and commands of these packages from its own copy of a repository, and nobody signed
/// that copy. So every file in it has to be one that the den signed.
fn kept(client: &mut Client) -> Result<Vec<Kept>> {
    let mut all = vec![];
    for used in used()? {
        let Some((_, place)) = NAMES.into_iter().find(|(_, place)| is_ours(client.url(), &used.address, place)) else {
            if den_of(&used.address).starts_with(HOME) {
                eprintln!("note: rat didn't check the repository `{}` of {HOME}, because this project's den is {}", used.name, client.url());
            }
            continue;
        };
        let name = used.name;
        let folder = PathBuf::from(opam(&["var", "root"])?).join("repo").join(&name);
        if !folder.is_dir() {
            all.push(Kept { name, state: State::Unsure, old: false, odd: vec![] });
            continue;
        }
        let (served, there) = (vox::served(client, place)?, files(&folder)?);
        let (mut old, mut odd) = (served.keys().any(|path| !there.contains_key(path)), vec![]);
        for (path, bytes) in &there {
            let fits = match (served.get(path), bytes.as_deref()) {
                (Some((signed, avoided, yanked)), Some(bytes)) => {
                    old |= *yanked && bytes == signed.as_bytes();
                    bytes == signed.as_bytes() || (*yanked && bytes == avoided.as_bytes())
                }
                (None, Some(bytes)) => path == "repo" && bytes == vox::REPO,
                (_, None) => false,
            };
            if !fits {
                odd.push(path.clone());
            }
        }
        all.push(Kept { name, state: if odd.is_empty() { State::Same } else { State::Other }, old, odd });
    }
    Ok(all)
}

/// Add the den's repositories that have something for this switch, behind all others, so that nothing here stands in front of a
/// package of the same version.
fn add(client: &mut Client, asked: &Asked) -> Result<()> {
    let mut served = [false; 2];
    for name in client.root()?.vox.keys().cloned().collect::<Vec<_>>() {
        for release in shelf::fetch::<Vox>(client, &name)?.context("no index")?.versions {
            served[0] |= release.kind == Kind::New;
            served[1] |= release.kind == Kind::Changed;
        }
    }
    let has = used()?;
    for ((name, place), served) in NAMES.into_iter().zip(served) {
        if !served || (place != NEW && !asked.copies) || has.iter().any(|u| is_ours(client.url(), &u.address, place)) {
            continue;
        }
        if let Some(other) = has.iter().find(|u| u.name == name) {
            bail!(
                "this switch has another repository called `{name}`, at {}. Add the den's under a name of your own: opam repository add NAME {HOME}/{place} --rank=-1",
                other.address
            );
        }
        // Every opam file that a den serves names its archive under this address.
        if client.url().starts_with("http") && client.url() != HOME {
            bail!("opam gets the packages of {HOME} only, and this project uses {}. `rat opam --check` works with any den.", client.url());
        }
        opam(&["repository", "add", name, &format!("{HOME}/{place}"), "--this-switch", "--rank=-1"])?;
        if !asked.json {
            println!("Added {HOME}/{place} to this switch, as `{name}`");
        }
    }
    Ok(())
}

pub fn run(mut client: Client, asked: &Asked) -> Result<()> {
    if asked.remove {
        for used in used()?.iter().filter(|u| NAMES.iter().any(|(_, place)| is_ours(client.url(), &u.address, place))) {
            opam(&["repository", "remove", &used.name, "--this-switch"])?;
            println!("Took the repository `{}` out of this switch. What is installed stays.", used.name);
        }
        return Ok(());
    }
    if !asked.check {
        add(&mut client, asked)?;
    }
    let (found, kept) = (look(&mut client)?, kept(&mut client)?);
    let is_wrong = |state: State| matches!(state, State::Other | State::Unsure | State::Compiler | State::System);
    let wrong = found.iter().filter(|f| is_wrong(f.state)).count();
    let taken_back = found.iter().filter(|f| !is_wrong(f.state) && f.also.iter().any(|(_, bad)| *bad)).count();
    if asked.json {
        let list: Vec<_> = found
            .iter()
            .map(|f| {
                let also: Vec<&String> = f.also.iter().map(|(text, _)| text).collect();
                json!({"name": f.name, "version": f.version, "state": f.state.word(), "note": f.note, "also": also})
            })
            .collect();
        let kept: Vec<_> = kept.iter().map(|k| json!({"name": k.name, "state": k.state.word(), "old": k.old, "odd": k.odd})).collect();
        say("opam-1", json!({"packages": list, "repositories": kept}))?;
    } else {
        for f in &found {
            let what = match f.state {
                State::Same => f.note.clone(),
                State::Other => "this isn't what the den signed, so the den's report isn't about it".into(),
                State::Unsure => format!("{}, if it is the same package: opam's file has no sha256 or sha512 of it", f.note),
                State::Compiler => "nothing is proved about it with this compiler".into(),
                State::System => "nothing is proved about it with the patches for this system".into(),
                State::Unknown => "the den has reports only about other versions".into(),
                State::Absent => format!("{}. It isn't installed", f.note),
            };
            println!("{} {}: {what}", f.name, f.version);
            for (text, _) in &f.also {
                println!("    {text}");
            }
        }
        if found.is_empty() {
            println!("The den knows none of the packages here");
        }
        for k in &kept {
            if k.state == State::Unsure {
                println!("rat can't look into opam's copy of the repository `{}`: it is packed, or not there. Try: opam update {}", k.name, k.name);
            }
            for odd in k.odd.iter().take(5) {
                println!("The den didn't sign what opam has as {odd} in the repository `{}`", k.name);
            }
            if k.old {
                println!("opam's copy of the repository `{}` is older than the den's list. Try: opam update {}", k.name, k.name);
            }
        }
    }
    if !asked.check {
        return Ok(());
    }
    if let Some(closed) = kept.iter().find(|k| k.state == State::Unsure) {
        bail!("rat can't check opam's copy of the repository `{}`", closed.name);
    }
    let odd = kept.iter().filter(|k| k.state != State::Same).count();
    if odd > 0 {
        found!("opam has {} from the den with something in it that the den didn't sign", count(odd, "repository").replace("ys", "ies"));
    }
    if wrong > 0 {
        found!("the den's reports aren't about {} here", count(wrong, "package"));
    }
    if taken_back > 0 {
        found!(
            "{} here {} yanked, or the prover doesn't accept it any more",
            count(taken_back, "package"),
            if taken_back == 1 { "was" } else { "were" }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_belongs_to_one_den() {
        let folder = tempfile::tempdir().unwrap();
        let den = folder.path().join("den");
        std::fs::create_dir(&den).unwrap();
        let den = den.to_str().unwrap();
        let at = |den: &str| format!("{den}/opam/new");
        for (client, address, ours) in [
            (HOME, at(HOME), true),
            (HOME, at("http://den.rattle.fast"), true),
            (HOME, at("http://127.0.0.1:80/den"), false),
            (HOME, at(den), false),
            ("https://den.example", at("https://den.example"), true),
            ("https://den.example", at(HOME), false),
            // One in a folder is a copy to try out.
            (den, at(den), true),
            (den, format!("file://{}/", at(den)), true),
            (den, at(HOME), true),
            (den, at("http://127.0.0.1:80/den"), true),
            (den, at("https://den.example"), false),
            (den, "https://opam.ocaml.org".into(), false),
        ] {
            assert_eq!(is_ours(client, &address, NEW), ours, "{client} {address}");
        }
        #[cfg(unix)]
        {
            let link = folder.path().join("link");
            std::os::unix::fs::symlink(den, &link).unwrap();
            assert!(is_ours(link.to_str().unwrap(), &at(den), NEW) && is_ours(den, &at(link.to_str().unwrap()), NEW));
        }
    }
}
