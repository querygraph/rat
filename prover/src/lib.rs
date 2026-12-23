//! Rattle's prover in Docker: which one it is, how to get it, and how to start it. rat and Rox share this, so both use the
//! same one. What each asks of it, and how each reads the answer, is their own.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;

/// What `rox-dev pack` wrote about the prover that it made.
pub const RECIPE_TEXT: &str = include_str!("../prover.json");
pub static RECIPE: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(RECIPE_TEXT).unwrap_or_default());

/// Changes whenever this crate's code or the prover does. Put it in the key of what you keep from the prover.
pub fn fingerprint() -> String {
    let mut digest = Sha256::new();
    digest.update(include_str!("lib.rs"));
    digest.update([0]);
    digest.update(RECIPE_TEXT);
    digest.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Why there is no prover. It says nothing about any proof.
#[derive(Clone, Debug, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn at(path: &Path) -> impl Fn(std::io::Error) -> Error {
    move |error| Error(format!("{}: {error}", path.display()))
}

/// A word of the recipe, or nothing.
pub fn told(key: &str) -> &'static str {
    RECIPE[key].as_str().unwrap_or_default()
}

/// The commit of Rattle that it was made from.
pub fn rattle() -> &'static str {
    told("rattle")
}

pub fn image() -> String {
    format!("rox-rattle:{}", told("id"))
}

/// Run Docker with these words, and with `input` to read.
pub fn docker(words: &[&str], input: Option<&mut (dyn Read + Send)>) -> Result<Output> {
    let stuck = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => Error("Rattle runs in Docker, and there is no `docker` here".to_string()),
        _ => Error(format!("Docker doesn't answer: {error}")),
    };
    let mut command = Command::new("docker");
    command.args(words).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(stuck)?;
    std::thread::scope(|scope| {
        if let (Some(mut to), Some(from)) = (child.stdin.take(), input) {
            // It may stop early, and then its message says more than a broken pipe does.
            scope.spawn(move || std::io::copy(from, &mut to).is_ok());
        }
        child.wait_with_output().map_err(stuck)
    })
}

/// The same, where failing is an error.
pub fn ran(words: &[&str], input: Option<&mut (dyn Read + Send)>) -> Result<Output> {
    let done = docker(words, input)?;
    if !done.status.success() {
        return Err(Error(format!("docker {}: {}", words.first().unwrap_or(&""), String::from_utf8_lossy(&done.stderr).trim())));
    }
    Ok(done)
}

pub fn processors() -> Result<usize> {
    let asked = ran(&["info", "--format", "{{.NCPU}}"], None)?;
    Ok(String::from_utf8_lossy(&asked.stdout).trim().parse().unwrap_or(2))
}

/// Whether this is the very file that the recipe is about.
fn is_right(place: &Path) -> Result<bool> {
    let mut digest = Sha256::new();
    std::io::copy(&mut std::fs::File::open(place).map_err(at(place))?, &mut digest).map_err(at(place))?;
    Ok(digest.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == told("sha256"))
}

/// Gets an address and writes what it holds.
pub type Fetch<'a> = dyn Fn(&str, &mut dyn Write) -> std::result::Result<(), String> + 'a;

/// How one program uses the prover.
pub struct Setup<'a> {
    /// The container's name. Each program has its own, so none is in another's way.
    pub container: String,
    /// More words for `docker run`, such as `--cpus` and a number.
    pub options: Vec<String>,
    /// Files that may be the prover already. The first one that is there has to be right.
    pub files: Vec<PathBuf>,
    /// Where a downloaded one goes.
    pub cache: PathBuf,
    /// Where to download it, if not where the recipe says.
    pub site: Option<String>,
    pub fetch: &'a Fetch<'a>,
}

impl Setup<'_> {
    /// The prover's file, from here or from its site.
    fn file(&self) -> Result<PathBuf> {
        if let Some(given) = self.files.iter().find(|p| p.exists()) {
            return match is_right(given)? {
                true => Ok(given.clone()),
                false => Err(Error(format!("{} isn't the prover that this program was made with, or it is damaged", given.display()))),
            };
        }
        let whole = self.cache.join(told("file"));
        if whole.exists() && is_right(&whole)? {
            return Ok(whole);
        }
        std::fs::create_dir_all(&self.cache).map_err(at(&self.cache))?;
        // Under another name until it is known to be right. `start` lets one process at a time in here.
        let partial = self.cache.join(format!("{}.{}.partial", told("file"), std::process::id()));
        let done = self.download(&partial).and_then(|()| std::fs::rename(&partial, &whole).map_err(at(&whole)));
        if done.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        done.map(|()| whole)
    }

    fn download(&self, to: &Path) -> Result<()> {
        let site = self.site.as_deref().unwrap_or(told("site")).trim_end_matches('/');
        let mut file = std::fs::File::create(to).map_err(at(to))?;
        for part in RECIPE["parts"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
            let from = format!("{site}/{part}");
            eprintln!("Downloading {from}");
            (self.fetch)(&from, &mut file).map_err(Error)?;
        }
        file.sync_all().map_err(at(to))?;
        match is_right(to)? {
            true => Ok(()),
            false => Err(Error(format!("the prover that {site} gave isn't the one that this program was made with"))),
        }
    }

    fn import(&self) -> Result<()> {
        let place = self.file()?;
        eprintln!("Unpacking the prover, which takes a minute and 1.4 GB");
        let path = "ENV PATH=/usr/sbin:/usr/bin:/sbin:/bin";
        let mut file = std::fs::File::open(&place).map_err(at(&place))?;
        ran(&["import", "--platform", "linux/amd64", "--change", path, "-", &image()], Some(&mut file)).map(|_| ())
    }

    fn runs(&self) -> Result<Option<bool>> {
        let asked = docker(&["container", "inspect", "--format", "{{.State.Running}}", &self.container], None)?;
        Ok(asked.status.success().then(|| String::from_utf8_lossy(&asked.stdout).trim() == "true"))
    }

    /// Have the container up. Only the first time takes long. It has no network and sees no folder of this machine.
    /// One process at a time does this for a container, and `ready` too. The others wait, and then find it done.
    pub fn start<T>(&self, ready: impl FnOnce() -> T) -> Result<T> {
        let home = std::env::var("HOME").unwrap_or_default();
        let whose: String = Sha256::digest(home.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect();
        let place = std::env::temp_dir().join(format!("{}-{whose}.lock", self.container));
        let lock = std::fs::File::create(&place).map_err(at(&place))?;
        lock.lock().map_err(at(&place))?;
        match self.runs()? {
            Some(true) => {}
            Some(false) => {
                ran(&["start", &self.container], None)?;
            }
            None => {
                ran(&["info", "--format", "{{.ServerVersion}}"], None).map_err(|e| Error(format!("Docker isn't running: {e}")))?;
                if !docker(&["image", "inspect", &image()], None)?.status.success() {
                    self.import()?;
                }
                let mut words = vec!["run", "-d", "--init", "--platform", "linux/amd64", "--network", "none"];
                words.extend(self.options.iter().map(String::as_str));
                let image = image();
                words.extend(["--name", &self.container, &image, "sleep", "2147483647"]);
                ran(&words, None)?;
            }
        }
        Ok(ready())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recipe_is_whole() {
        for key in ["id", "file", "sha256", "site", "rattle", "program", "sample"] {
            assert!(!told(key).is_empty(), "{key}");
        }
        assert!(told("sha256").len() == 64 && rattle().len() == 40 && image().ends_with(told("id")));
        assert!(RECIPE["parts"].as_array().is_some_and(|p| !p.is_empty()));
        for step in ["interface", "contracts", "theorem", "typing"] {
            assert!(RECIPE["steps"][step].as_array().is_some_and(|s| !s.is_empty()), "{step}");
        }
    }

    #[test]
    fn only_the_right_file_is_taken() {
        let dir = std::env::temp_dir().join(format!("ratrox-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wrong = dir.join("given");
        std::fs::write(&wrong, "x").unwrap();
        let bad = |_: &str, to: &mut dyn Write| to.write_all(b"not it").map_err(|e| e.to_string());
        let mut setup = Setup { container: "none".into(), options: vec![], files: vec![wrong], cache: dir.join("cache"), site: None, fetch: &bad };
        assert!(setup.file().unwrap_err().0.contains("isn't the prover"));
        setup.files.clear();
        setup.site = Some("https://example.org/".into());
        assert!(setup.file().unwrap_err().0.contains("https://example.org gave isn't the one"));
        // Nothing of it stays.
        assert_eq!(std::fs::read_dir(dir.join("cache")).unwrap().count(), 0);
        setup.fetch = &|_, _| Err("no network".to_string());
        assert_eq!(setup.file().unwrap_err().0, "no network");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// It needs Docker with the image, and makes and removes a container of its own.
    #[test]
    #[ignore]
    fn a_container_starts() {
        let container = format!("ratrox-test-{}", std::process::id());
        let options = ["--cpus", "1", "--cap-drop", "ALL"].map(str::to_string).into();
        let fetch = |_: &str, _: &mut dyn Write| Err("the image should be there".to_string());
        let setup = Setup { container: container.clone(), options, files: vec![], cache: std::env::temp_dir(), site: None, fetch: &fetch };
        let made = setup.start(|| 7);
        let again = setup.start(|| 8);
        let said = docker(&["exec", "-i", &container, "sh", "-c", "cat; ls /sys/class/net"], Some(&mut "hello\n".as_bytes()));
        let mounts = docker(&["inspect", "--format", "{{len .Mounts}} {{.HostConfig.NetworkMode}}", &container], None);
        ran(&["stop", "-t", "1", &container], None).unwrap();
        let after = setup.start(|| 9);
        ran(&["rm", "-f", &container], None).unwrap();
        assert_eq!((made, again, after), (Ok(7), Ok(8), Ok(9)));
        assert_eq!(String::from_utf8_lossy(&said.unwrap().stdout), "hello\nlo\n");
        assert_eq!(String::from_utf8_lossy(&mounts.unwrap().stdout).trim(), "0 none");
    }
}
