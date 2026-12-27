//! The archive of a package: the same files always give the same bytes.
use crate::manifest::{self, Dep, DepTable, Manifest};
use crate::util;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path};

/// Each path in a package, with `/` between its parts, and what it holds.
pub type Files = BTreeMap<String, Vec<u8>>;

const MOST_FILES: usize = 20_000;
const MOST_BYTES: u64 = 64 << 20;

/// A path of plain names that stays inside its folder, and means the same to a shell.
pub fn is_safe(path: &str) -> bool {
    path.len() < 240
        && path
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with(['.', '-']) && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-+".contains(&b)))
}

/// Whether a package may carry it. Proofs may be skipped in a review, so nothing else can be there.
fn belongs(path: &str) -> bool {
    match path.split_once('/') {
        Some(("src", _)) => true,
        Some(("specs" | "lemmas" | "proofs", _)) => path.ends_with(".antt"),
        Some(_) => false,
        None => path == manifest::FILE || ["README", "LICENSE", "LICENCE", "NOTICE", "CHANGELOG"].iter().any(|n| path.starts_with(n)),
    }
}

/// The files of the package in a folder.
pub fn collect(dir: &Path) -> Result<Files> {
    fn walk(dir: &Path, inside: &str, files: &mut Files, total: &mut u64) -> Result<()> {
        for entry in std::fs::read_dir(dir).with_context(|| format!("can't read {}", dir.display()))? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                bail!("{} has a name that isn't UTF-8", entry.path().display());
            };
            if name.starts_with('.') {
                continue;
            }
            let path = if inside.is_empty() { name.clone() } else { format!("{inside}/{name}") };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if !inside.is_empty() || ["src", "specs", "lemmas", "proofs"].contains(&name.as_str()) {
                    walk(&entry.path(), &path, files, total)?;
                }
                continue;
            }
            if !belongs(&path) {
                // An editor's settings, notes and Bazel's files can be there too, and a package goes without them.
                if !inside.is_empty() && !name.ends_with(".md") && !["antt-project.json", "BUILD.bazel", "BUILD"].contains(&name.as_str()) {
                    bail!("{path} isn't a .antt file, and specs/, lemmas/ and proofs/ hold nothing else");
                }
                continue;
            }
            if !kind.is_file() {
                bail!("{path} is a link, and a package holds only files");
            }
            if !is_safe(&path) {
                bail!("{path} has a character that a package's paths can't have");
            }
            *total += entry.metadata()?.len();
            if *total > MOST_BYTES || files.len() >= MOST_FILES {
                bail!("the package is over {} MB or {MOST_FILES} files", MOST_BYTES >> 20);
            }
            files.insert(path, util::read(&entry.path())?);
        }
        Ok(())
    }
    let mut files = Files::new();
    walk(dir, "", &mut files, &mut 0)?;
    check(&files)?;
    Ok(files)
}

fn check(files: &Files) -> Result<()> {
    if !files.contains_key(manifest::FILE) {
        bail!("the package has no rat.toml");
    }
    let mut seen = BTreeSet::new();
    for path in files.keys() {
        if !seen.insert(path.to_lowercase()) {
            bail!("{path} differs from another file only in case");
        }
    }
    Ok(())
}

/// What the world sees: no paths of this machine, and none of this project's own choices.
pub fn published(manifest: &Manifest) -> Result<Manifest> {
    let mut out = manifest.clone();
    for (name, dep) in &mut out.dependencies {
        if let Dep::Table(DepTable { version, path, git, .. }) = dep {
            let from = if path.is_some() { "path" } else { "git" };
            match version.clone() {
                Some(req) => *dep = Dep::Version(req),
                None if path.is_some() || git.is_some() => {
                    bail!("`{name}` has only a {from}. Give it a `version` too, for those who install yours from the den.")
                }
                None => {}
            }
        }
    }
    out.package.profile = None;
    out.dev_dependencies.clear();
    out.grants.clear();
    out.policy = Default::default();
    out.den = None;
    out.workspace = None;
    Ok(out)
}

pub fn archive(files: &Files) -> Result<Vec<u8>> {
    let gz = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    for (path, bytes) in files {
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        tar.append_data(&mut header, path, bytes.as_slice())?;
    }
    Ok(tar.into_inner()?.finish()?)
}

/// Apply the den's size limit to a local archive too, before unpacking it.
pub fn read_archive(path: &Path) -> Result<Files> {
    let file = std::fs::File::open(path).with_context(|| format!("can't open {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes).with_context(|| format!("can't read {}", path.display()))?;
    if bytes.len() as u64 > MOST_BYTES {
        bail!("{} is too large", path.display());
    }
    unpack(&bytes).with_context(|| format!("in {}", path.display()))
}

/// Read an archive that a stranger made. Nothing is written, and nothing odd is let through.
pub fn unpack(bytes: &[u8]) -> Result<Files> {
    let limited = flate2::read::GzDecoder::new(bytes).take(MOST_BYTES * 2);
    let mut tar = tar::Archive::new(limited);
    let (mut files, mut total) = (Files::new(), 0u64);
    for entry in tar.entries()? {
        let mut entry = entry.context("the archive is damaged")?;
        let path = entry.path()?.into_owned();
        let plain = path.components().all(|c| matches!(c, Component::Normal(_)));
        let Some(path) = path.to_str().map(str::to_string).filter(|p| plain && is_safe(p) && belongs(p)) else {
            bail!("the archive has a path that a package can't have: {}", path.display());
        };
        if entry.header().entry_type() != tar::EntryType::Regular {
            bail!("{path} isn't a plain file");
        }
        total += entry.size();
        if total > MOST_BYTES || files.len() >= MOST_FILES {
            bail!("the archive is too large");
        }
        let mut content = Vec::new();
        entry.read_to_end(&mut content).context("the archive is damaged")?;
        if files.insert(path.clone(), content).is_some() {
            bail!("the archive has {path} twice");
        }
    }
    check(&files)?;
    Ok(files)
}

/// One hash for all the files, whatever the compression.
pub fn digest(files: &Files) -> String {
    let lines: String = files.iter().map(|(path, bytes)| format!("{path} {}\n", util::sha256(bytes))).collect();
    util::sha256(lines.as_bytes())
}

pub fn write_to(files: &Files, dir: &Path) -> Result<()> {
    for (path, bytes) in files {
        util::write(&dir.join(path), bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Files {
        [("rat.toml", "x"), ("src/lib.rt", "y")].map(|(p, t)| (p.to_string(), t.as_bytes().to_vec())).into()
    }

    #[test]
    fn same_files_same_bytes() {
        let one = archive(&files()).unwrap();
        assert_eq!(one, archive(&files()).unwrap());
        assert_eq!(unpack(&one).unwrap(), files());
        assert!(unpack(&one[..one.len() / 2]).is_err());
    }

    #[test]
    fn notes_and_settings_stay_out() {
        let dir = tempfile::tempdir().unwrap();
        write_to(&files(), dir.path()).unwrap();
        for at in ["proofs/Lib.antt", "specs/antt-project.json", "specs/AGENTS.md", "lemmas/BUILD.bazel"] {
            util::write(&dir.path().join(at), b"{}").unwrap();
        }
        let all = collect(dir.path()).unwrap();
        assert_eq!(all.keys().collect::<Vec<_>>(), ["proofs/Lib.antt", "rat.toml", "src/lib.rt"]);
        util::write(&dir.path().join("specs/notes.json"), b"{}").unwrap();
        assert!(collect(dir.path()).unwrap_err().to_string().contains("specs/notes.json isn't a .antt file"));
    }

    fn hostile(path: &str, kind: tar::EntryType) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), Default::default()));
        for (at, kind) in [("rat.toml", tar::EntryType::Regular), (path, kind)] {
            let mut header = tar::Header::new_ustar();
            header.as_mut_bytes()[..at.len()].copy_from_slice(at.as_bytes());
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(kind);
            if kind == tar::EntryType::Symlink {
                header.set_link_name("/etc/passwd").unwrap();
            }
            header.set_cksum();
            tar.append(&header, &[][..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn hostile_archives() {
        use tar::EntryType::{Link, Regular, Symlink};
        assert!(unpack(&hostile("src/fine.rt", Regular)).is_ok());
        for (path, kind) in [
            ("../evil.rt", Regular),
            ("/etc/evil", Regular),
            ("src/../../evil.rt", Regular),
            ("src/$(reboot).rt", Regular),
            ("src/-rf", Regular),
            ("src/link.rt", Symlink),
            ("src/hard.rt", Link),
            ("build.sh", Regular),
            ("proofs/hidden.rt", Regular),
            ("RAT.TOML", Regular),
            ("rat.toml", Regular),
        ] {
            assert!(unpack(&hostile(path, kind)).is_err(), "{path}");
        }
    }
}
