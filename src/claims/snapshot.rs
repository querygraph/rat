//! Two copies of a project. The engines work in one of them. rat takes all digests from the other, which no engine ever sees.
use super::rule::{Input, relative};
use crate::util;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

pub struct Snapshot {
    pub work: PathBuf,
    pub clean: PathBuf,
    /// For requests and answers, outside both copies.
    pub beside: PathBuf,
    _dir: tempfile::TempDir,
}

/// Whether a path leads through ordinary folders to something, and to what. A link anywhere is refused.
fn found(root: &Path, path: &str) -> Result<Option<(PathBuf, std::fs::Metadata)>> {
    ensure!(relative(path), "{path:?} isn't a path inside the project");
    let mut at = root.to_path_buf();
    let mut last = None;
    for part in path.split('/') {
        at.push(part);
        let kind = match at.symlink_metadata() {
            Err(error) if error.kind() == NotFound => return Ok(None),
            other => other.with_context(|| format!("can't read {path}"))?,
        };
        ensure!(kind.is_dir() || kind.is_file(), "{path} leads through a link");
        if last.as_ref().is_some_and(|before: &std::fs::Metadata| before.is_file()) {
            return Ok(None);
        }
        last = Some(kind);
    }
    Ok(last.map(|kind| (at, kind)))
}

/// The contents of a regular file, or none if there is nothing.
pub fn regular(root: &Path, path: &str) -> Result<Option<Vec<u8>>> {
    match found(root, path)? {
        None => Ok(None),
        Some((at, kind)) if kind.is_file() => util::read(&at).map(Some),
        Some(_) => bail!("{path} is a folder"),
    }
}

fn walk(dir: &Path, prefix: &str, each: &mut dyn FnMut(String, PathBuf)) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("can't read {}", dir.display()))? {
        let entry = entry?;
        let name =
            entry.file_name().into_string().ok().filter(|n| relative(n)).with_context(|| format!("a name in {} can't be recorded", dir.display()))?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), &format!("{prefix}{name}/"), each)?;
        } else if kind.is_file() {
            each(format!("{prefix}{name}"), entry.path());
        } else {
            bail!("{prefix}{name} is a link or something else than a file");
        }
    }
    Ok(())
}

/// All files of a folder that a program wrote, by their paths in it.
pub fn files(dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut all = BTreeMap::new();
    walk(dir, "", &mut |name, path| {
        all.insert(name, path);
    })?;
    Ok(all)
}

/// The digest over the names below a folder that have an ending: sorted by their bytes, a line feed after each.
fn listing(root: &Path, folder: &str, ending: &str) -> Result<String> {
    ensure!(!ending.is_empty() && !ending.contains(['/', '\\', '\0', '\n', '\r']), "{ending:?} isn't an ending of names");
    let dir = match folder {
        "." => root.to_path_buf(),
        _ => found(root, folder)?.filter(|(_, kind)| kind.is_dir()).with_context(|| format!("there is no folder {folder}"))?.0,
    };
    let mut names = BTreeSet::new();
    walk(&dir, "", &mut |name, _| {
        if name.ends_with(ending) {
            names.insert(name + "\n");
        }
    })?;
    Ok(util::sha256(names.into_iter().collect::<String>().as_bytes()))
}

fn look(root: &Path, input: &Input) -> Result<Input> {
    let path = &input.path;
    let (sha256, absent) = match &input.listing {
        Some(ending) => (Some(listing(root, path, ending)?), false),
        None => match regular(root, path) {
            // A folder of that name also hides what was looked for.
            Err(error) => return Err(error),
            Ok(None) => (None, true),
            Ok(Some(bytes)) => (Some(util::sha256(&bytes)), false),
        },
    };
    Ok(Input { path: path.clone(), listing: input.listing.clone(), sha256, absent })
}

/// Lay a folder over another. Version control and caches that say what they are stay out, since a project has nothing of its own there.
fn copy(from: &Path, to: &Path) -> Result<()> {
    if !to.is_dir() {
        std::fs::create_dir(to).with_context(|| format!("can't make {}", to.display()))?;
    }
    for entry in std::fs::read_dir(from).with_context(|| format!("can't read {}", from.display()))? {
        let entry = entry?;
        let (path, goal) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if entry.file_name() == ".git" || kind.is_dir() && path.join("CACHEDIR.TAG").is_file() {
            continue;
        }
        if kind.is_dir() {
            copy(&path, &goal)?;
        } else if kind.is_file() {
            // An overlay's file replaces what was there, also a link, and never writes through it.
            if goal.symlink_metadata().is_ok_and(|k| !k.is_dir()) {
                std::fs::remove_file(&goal)?;
            }
            std::fs::copy(&path, &goal).with_context(|| format!("can't copy {}", path.display()))?;
        } else if kind.is_symlink() && goal.symlink_metadata().is_err() {
            // It stays a link, so whoever wants to read through it sees that and refuses.
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&path)?, &goal)?;
        } else {
            bail!("rat can't copy {}", path.display());
        }
    }
    Ok(())
}

impl Snapshot {
    pub fn take(root: &Path, overlay: Option<&Path>) -> Result<Snapshot> {
        let dir = tempfile::Builder::new().prefix("rat-claims-").tempdir()?;
        let base = dir.path().canonicalize()?;
        let (work, clean, beside) = (base.join("project"), base.join("clean"), base.join("run"));
        copy(root, &clean)?;
        if let Some(over) = overlay {
            copy(over, &clean)?;
        }
        copy(&clean, &work)?;
        std::fs::create_dir(&beside)?;
        Ok(Snapshot { work, clean, beside, _dir: dir })
    }

    /// What a path of the project is now. The engine must have seen the same.
    pub fn identify(&self, input: &Input) -> Result<Input> {
        let now = look(&self.clean, input)?;
        ensure!(look(&self.work, input)? == now, "{} changed while the engine ran", input.path);
        Ok(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, text: &str) {
        util::write(&root.join(name), text.as_bytes()).unwrap();
    }

    fn input(path: &str, listing: Option<&str>) -> Input {
        Input { path: path.into(), listing: listing.map(Into::into), sha256: None, absent: false }
    }

    #[test]
    fn an_overlay_lies_over_a_copy_and_leaves_the_project_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (root, over) = (dir.path().join("project"), dir.path().join("over"));
        write(&root, "words/a.blood", "1");
        write(&root, ".git/config", "secret");
        write(&root, "target/CACHEDIR.TAG", "");
        write(&root, "target/big", "");
        write(&over, "words/a.blood", "2");
        write(&over, "words/b.blood", "3");
        let snapshot = Snapshot::take(&root, Some(&over)).unwrap();
        for copy in [&snapshot.work, &snapshot.clean] {
            assert_eq!(files(copy).unwrap().into_keys().collect::<Vec<_>>(), ["words/a.blood", "words/b.blood"]);
            assert_eq!(regular(copy, "words/a.blood").unwrap().unwrap(), b"2");
        }
        assert_eq!(files(&root.join("words")).unwrap().len(), 1);
        assert_eq!(regular(&root, "words/a.blood").unwrap().unwrap(), b"1");
    }

    #[test]
    fn what_an_engine_changes_is_no_input() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "words/words.blood", "1");
        write(dir.path(), "words/package.blood", "2");
        write(dir.path(), "words/note.txt", "3");
        let snapshot = Snapshot::take(dir.path(), None).unwrap();
        let (names, file, none) = (input("words", Some(".blood")), input("words/words.blood", None), input("words/other.blood", None));
        // The same digest is in Box's and Rox's tests.
        assert_eq!(snapshot.identify(&names).unwrap().sha256.unwrap(), "17287723ede27f40afba68c9c4b377e84dac8f1919d9225387db6a87865430f1");
        assert_eq!(snapshot.identify(&file).unwrap().sha256.unwrap(), util::sha256(b"1"));
        assert!(snapshot.identify(&none).unwrap().absent);
        write(&snapshot.work, "words/other.blood", "4");
        assert!(snapshot.identify(&names).is_err() && snapshot.identify(&none).is_err());
        assert!(snapshot.identify(&file).is_ok());
        write(&snapshot.work, "words/words.blood", "5");
        assert!(snapshot.identify(&file).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        write(dir.path(), "outside/words.blood", "1");
        write(&root, "words/words.blood", "1");
        std::os::unix::fs::symlink(dir.path().join("outside"), root.join("other")).unwrap();
        std::os::unix::fs::symlink("words.blood", root.join("words/same.blood")).unwrap();
        let snapshot = Snapshot::take(&root, None).unwrap();
        for bad in
            [input("other/words.blood", None), input("words/same.blood", None), input("words", Some(".blood")), input("../outside/words.blood", None)]
        {
            assert!(snapshot.identify(&bad).is_err(), "{}", bad.path);
        }
        assert!(snapshot.identify(&input("words/words.blood", None)).is_ok());
        // Unsaved text over a link replaces it and doesn't reach what it leads to.
        let over = dir.path().join("over");
        write(&over, "words/same.blood", "9");
        let snapshot = Snapshot::take(&root, Some(&over)).unwrap();
        assert_eq!(regular(&snapshot.clean, "words/words.blood").unwrap().unwrap(), b"1");
        assert_eq!(regular(&snapshot.clean, "words/same.blood").unwrap().unwrap(), b"9");
    }
}
