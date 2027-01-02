//! Whole runs of `rat` against a den in a folder or behind HTTP. None of these needs Docker.
mod original;

use serde_json::Value;
use sha2::Digest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

struct World {
    dir: tempfile::TempDir,
    key: String,
}

const DAY: u64 = 86400;

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("den/index")).unwrap();
        let mut world = World { dir, key: String::new() };
        world.key = world.ok(".", &["den", "keygen", "den.key"]).lines().next().unwrap().to_string();
        world
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn command(&self, den: &str, dir: &str, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rat"));
        command.args(args).current_dir(self.at(dir)).env("RAT_DEN", den).env("RAT_DEN_KEY", &self.key);
        command.env("RAT_CACHE", self.at("cache")).env_remove("CI");
        command
    }

    fn rat_at(&self, den: &str, dir: &str, args: &[&str]) -> (bool, String) {
        let done = self.command(den, dir, args).output().unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    }

    fn rat(&self, dir: &str, args: &[&str]) -> (bool, String) {
        self.rat_at(self.at("den").to_str().unwrap(), dir, args)
    }

    #[track_caller]
    fn ok(&self, dir: &str, args: &[&str]) -> String {
        let (good, said) = self.rat(dir, args);
        assert!(good, "rat {args:?}\n{said}");
        said
    }

    #[track_caller]
    fn fails(&self, dir: &str, args: &[&str], why: &str) -> String {
        let (good, said) = self.rat(dir, args);
        assert!(!good && said.contains(why), "rat {args:?} should say `{why}`\n{said}");
        said
    }

    /// How rat ends, and the one document that it prints for programs.
    #[track_caller]
    fn told(&self, dir: &str, args: &[&str]) -> (i32, Value) {
        let done = self.command(self.at("den").to_str().unwrap(), dir, args).arg("--json").output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        (done.status.code().unwrap(), serde_json::from_str(&said).unwrap_or_else(|e| panic!("rat {args:?}: {e}\n{said}")))
    }

    fn package(&self, name: &str, version: &str, source: &str, dependencies: &str) {
        let text = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\ndescription = \"About {name}\"\nlicense = \"MIT\"\n\n[dependencies]\n{dependencies}\n"
        );
        for (path, text) in [("rat.toml", text.as_str()), ("src/lib.rt", source), ("LICENSE", "MIT")] {
            let path = self.at(name).join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    /// Publish with no proof, as if so many days ago, and sign.
    #[track_caller]
    fn publish(&self, name: &str, version: &str, source: &str, dependencies: &str, days: u64) {
        self.package(name, version, source, dependencies);
        self.ok(name, &["publish", "--to", "../den", "--unproved"]);
        self.edit(name, |index| {
            let last = index["versions"].as_array_mut().unwrap().iter_mut().find(|r| r["version"] == version).unwrap();
            last["published"] = (last["published"].as_u64().unwrap() - days * DAY).into();
        });
        self.sign();
    }

    fn sign(&self) {
        self.ok(".", &["den", "sign", "den", "--key", "den.key"]);
    }

    fn edit(&self, name: &str, change: impl FnOnce(&mut Value)) {
        let path = self.at(&format!("den/index/{name}.json"));
        let mut index: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        change(&mut index);
        std::fs::write(path, serde_json::to_vec_pretty(&index).unwrap()).unwrap();
    }

    fn lock(&self, name: &str) -> String {
        std::fs::read_to_string(self.at(name).join("rat.lock")).unwrap()
    }
}

const F: &str = "pub fn f(n: u8) -> u8 { n }";

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        if entry.path().is_dir() {
            copy(&entry.path(), &to.join(entry.file_name()))
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).map(|_| ()).unwrap()
        }
    }
}

#[test]
fn compare_to_the_archive_a_reviewer_kept() {
    let w = World::new();
    let first = format!("ghost {{ from native.List use get_or }}; {F}");
    w.package("words", "0.1.1", &first, r#"base = "1""#);
    w.ok("words", &["pack"]);
    std::fs::rename(w.at("words/.rat/words-0.1.1.tar.gz"), w.at("reviewed.tar.gz")).unwrap();

    // Neither package is in the den. Both have exactly the same version.
    let args = &["diff", "--offline", "--against", "../reviewed.tar.gz"];
    assert!(w.ok("words", args).contains("No contract changed"));
    let changed = format!("ghost {{ from native.List use get_or, elements }}; {F}");
    w.package("words", "0.1.1", &first, r#"base = "2""#);
    let said = w.ok("words", args);
    assert!(said.contains("breaks  base"), "{said}");
    w.package("words", "0.1.1", &changed, r#"base = "1""#);
    let said = w.ok("words", args);
    assert!(said.contains("ghost") && said.contains("breaks"), "{said}");
    let json = w.ok("words", &["diff", "--against", "../reviewed.tar.gz", "--json"]);
    let _: Value = serde_json::from_str(&json).unwrap();
    assert!(json.contains("ghost"));

    w.package("other", "0.1.1", &first, "");
    w.fails("other", args, "words");
    w.fails("words", &["diff", "words", "0.1.0", "0.1.1", "--against", "../reviewed.tar.gz"], "cannot be used with");
    w.fails("words", &["diff", "--against", "rat.toml"], "rat.toml");
    w.fails("words", &["diff", "--against", "none.tar.gz"], "none.tar.gz");
    // A large local file must be rejected before rat tries to unpack it.
    let huge = w.at("big.tar.gz");
    std::fs::copy(w.at("reviewed.tar.gz"), &huge).unwrap();
    std::fs::File::options().write(true).open(&huge).unwrap().set_len((64 << 20) + 1).unwrap();
    w.fails("words", &["diff", "--against", "../big.tar.gz"], "too large");
}

#[test]
fn a_number_has_to_fit_its_contracts() {
    let w = World::new();
    w.publish("json", "1.0.0", F, "", 30);
    let stricter = "pub fn f(n: u8) -> u8 requires { n < 9 } { n }";
    w.package("json", "1.0.1", stricter, "");
    w.fails("json", &["publish", "--to", "../den", "--unproved"], "at least 2.0.0");
    let said = w.ok("json", &["bump"]);
    assert!(said.contains("callers now have to show") && said.contains("1.0.0 → 2.0.0"), "{said}");
    w.ok("json", &["publish", "--to", "../den", "--unproved"]);
    w.fails("json", &["publish", "--to", "../den", "--unproved"], "a release never changes");
    // A fix to an old line is held to that line.
    w.package("json", "1.0.1", &format!("{F} fn helper() {{}}"), "");
    w.ok("json", &["publish", "--to", "../den", "--unproved"]);
    w.sign();
    let said = w.ok("json", &["diff", "json", "1.0.0", "2.0.0"]);
    assert!(said.contains("breaks  f"), "{said}");
}

#[test]
fn one_version_of_each_and_a_clear_reason() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    w.publish("base", "1.1.0", &format!("{F} pub fn g() {{}}"), "", 20);
    w.publish("base", "2.0.0", "pub fn g() {}", "", 10);
    w.publish("left", "1.0.0", F, "base = \"1\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    w.publish("right", "1.0.0", F, "base = \"2\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    // The code of a release can stay as it was while what it needs shuts out its users.
    w.publish("needy", "1.0.0", F, "base = \"1\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    w.publish("needy", "2.0.0", F, "base = \"2\"\n[grants]\nbase = [\"io\", \"unproved\"]", 8);
    let said: Value = serde_json::from_str(&w.ok("needy", &["diff", "needy", "1.0.0", "2.0.0", "--json"])).unwrap();
    assert_eq!((said["format"].as_str(), said["changes"].as_array().map(Vec::len)), (Some("rat-diff-1"), Some(1)), "{said}");
    assert_eq!((said["changes"][0]["item"].as_str(), said["changes"][0]["now"].as_str()), (Some("base"), Some("^2")), "{said}");
    // Both together leave no choice for `base`, though each alone would do.
    granted(&w, &["base", "left"], "left = \"1\"\nbase = \"*\"");
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains("version = \"1.1.0\""));
    granted(&w, &["base", "right"], "right = \"1\"\nbase = \"*\"");
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains("version = \"2.0.0\""));
}

#[test]
fn grants_reach_all_the_way_down() {
    let w = World::new();
    w.publish("base", "1.0.0", "#[unconfined] pub fn f() {}", "", 30);
    w.publish("left", "1.0.0", F, "base = \"1\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    w.publish("right", "1.0.0", F, "base = \">=1, <3\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    w.package("app", "0.1.0", F, "");
    let said = w.fails("app", &["add", "left", "--grant", "unproved"], "which left uses");
    assert!(said.contains("rat grant base io unproved") && said.contains("rat.toml is unchanged"), "{said}");
    assert!(!w.at("app/rat.lock").exists());
    let path = w.at("app/rat.toml");
    let text = std::fs::read_to_string(&path).unwrap() + "\n[grants]\nbase = [\"io\", \"unproved\"]\n";
    std::fs::write(&path, text).unwrap();
    w.ok("app", &["add", "left", "right", "--grant", "unproved"]);
    let said = w.ok("app", &["tree"]);
    assert!(said.contains("base 1.0.0  [io, unproved]"), "{said}");
    assert_eq!(w.ok("app", &["why", "base"]).lines().count(), 2);
    w.ok("app", &["vendor"]);
    assert!(w.at("app/vendor/base/src/lib.rt").exists());
}

fn granted(w: &World, names: &[&str], dependencies: &str) {
    w.package("app", "0.1.0", F, dependencies);
    let grants: String = names.iter().map(|n| format!("{n} = [\"unproved\"]\n")).collect();
    let path = w.at("app/rat.toml");
    let text = std::fs::read_to_string(&path).unwrap() + "\n[grants]\n" + &grants;
    std::fs::write(path, text).unwrap();
}

#[test]
fn conflicts_are_explained() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    w.publish("base", "2.0.0", "pub fn g() {}", "", 20);
    w.publish("left", "1.0.0", F, "base = \"1\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    w.publish("right", "1.0.0", F, "base = \"2\"\n[grants]\nbase = [\"io\", \"unproved\"]", 9);
    granted(&w, &["base", "left", "right"], "left = \"1\"\nright = \"1\"");
    let said = w.fails("app", &["lock"], "no set of versions fits");
    assert!(said.contains("left") && said.contains("right") && said.contains("base") && !said.contains("-0"), "{said}");
    granted(&w, &["base", "left"], "left = \"1\"\nnowhere = \"1\"");
    w.fails("app", &["lock"], "The den has no package `nowhere`");
}

#[test]
fn updates_wait_and_locks_hold() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    granted(&w, &["base"], "base = \"1\"");
    w.ok("app", &["lock"]);
    let locked = w.lock("app");
    w.publish("base", "1.0.1", &format!("{F} fn g() {{}}"), "", 10);
    w.ok("app", &["lock", "--check"]);
    assert_eq!(w.lock("app"), locked, "a new release alone moves nothing");
    w.publish("base", "1.0.2", &format!("{F} fn h() {{}}"), "", 1);
    let said = w.ok("app", &["update"]);
    assert!(said.contains("base 1.0.0 → 1.0.1") && said.contains("1.0.2 is 24 h old"), "{said}");
    // Yanked: nobody new gets it, and those who have it keep it, and are told.
    w.ok(".", &["den", "yank", "den", "base", "1.0.1", "it panics"]);
    w.sign();
    w.fails("app", &["audit"], "1 release yanked");
    w.ok("app", &["lock", "--check"]);
    w.ok("app", &["update", "base"]);
    assert!(w.lock("app").contains("version = \"1.0.0\""));
    // A change to rat.toml needs a new lock, which --check won't write.
    let text = std::fs::read_to_string(w.at("app/rat.toml")).unwrap().replace("base = \"1\"", "base = \"=1.0.2\"");
    std::fs::write(w.at("app/rat.toml"), text).unwrap();
    w.fails("app", &["lock", "--check"], "doesn't fit");
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains("version = \"1.0.2\""), "an exact version is a choice, so it doesn't wait");
    w.ok("app", &["--offline", "lock"]);
}

#[test]
fn a_new_package_does_not_wait() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 0);
    w.package("app", "0.1.0", F, "");
    w.ok("app", &["add", "base", "--grant", "unproved"]);
}

#[test]
fn a_den_that_lies_is_refused() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    w.publish("other", "1.0.0", F, "", 30);
    granted(&w, &["base", "other"], "base = \"1\"");
    w.ok("app", &["lock"]);
    copy(&w.at("den"), &w.at("before"));

    // An index that nobody signed.
    let root: Value = serde_json::from_slice(&std::fs::read(w.at("den/den.json")).unwrap()).unwrap();
    let signed = format!("den/by-hash/{}", root["packages"]["other"]["index"].as_str().unwrap());
    let good = std::fs::read_to_string(w.at(&signed)).unwrap();
    std::fs::write(w.at(&signed), good.replace("MIT", "evil")).unwrap();
    w.fails(".", &["den", "check", "den"], "was changed");
    let add = ["add", "other@1", "--grant", "unproved"];
    w.fails("app", &add, "isn't the one that the den signed");
    std::fs::write(w.at(&signed), good).unwrap();

    // Another archive under the same name.
    std::fs::copy(w.at("den/pkg/base/1.0.0.tar.gz"), w.at("den/pkg/other/1.0.0.tar.gz")).unwrap();
    w.fails("app", &add, "isn't what was signed or locked");
    w.fails(".", &["den", "check", "den"], "isn't the one that its index names");
    std::fs::copy(w.at("before/pkg/other/1.0.0.tar.gz"), w.at("den/pkg/other/1.0.0.tar.gz")).unwrap();
    w.ok("app", &add);

    // An old list in place of a new one.
    w.publish("third", "1.0.0", F, "", 1);
    w.ok("app", &["search", "third"]);
    for file in ["den.json", "den.signed"] {
        std::fs::copy(w.at("den").join(file), w.at(&format!("new-{file}"))).unwrap();
        std::fs::copy(w.at("before").join(file), w.at("den").join(file)).unwrap();
    }
    w.fails("app", &["search", "base"], "went back in time");

    // A key that isn't the den's.
    w.ok(".", &["den", "keygen", "evil.key"]);
    std::fs::remove_file(w.at("den/den.json")).unwrap();
    w.ok(".", &["den", "sign", "den", "--key", "evil.key"]);
    w.fails("app", &["search", "base"], "isn't signed with this den's key");
    for file in ["den.json", "den.signed"] {
        std::fs::copy(w.at(&format!("new-{file}")), w.at("den").join(file)).unwrap();
    }
    w.ok("app", &["search", "base"]);
}

#[test]
fn even_the_keeper_cannot_rewrite_history() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    granted(&w, &["base"], "base = \"1\"");
    w.ok("app", &["lock"]);
    copy(&w.at("den"), &w.at("before"));
    // The same number with other content, properly signed.
    let mut other = World::new();
    std::fs::copy(w.at("den.key"), other.at("den.key")).unwrap();
    other.key = w.key.clone();
    other.publish("base", "1.0.0", "pub fn f(n: u8) -> u8 { 0 }", "", 30);
    std::fs::remove_dir_all(w.at("den")).unwrap();
    copy(&other.at("den"), &w.at("den"));
    w.fails("app", &["update"], "two different lists");
    w.publish("later", "1.0.0", F, "", 1);
    w.fails("app", &["update"], "two histories: this machine has its list 1");
    w.fails(".", &["den", "check", "den", "--base", "before"], "changed after it was published");
}

#[test]
fn names_and_paths() {
    let w = World::new();
    w.publish("file_path", "1.0.0", F, "", 30);
    w.package("filepath", "1.0.0", F, "");
    w.fails("filepath", &["publish", "--to", "../den", "--unproved"], "looks too much like `file_path`");
    w.package("near", "1.0.0", F, "");
    w.package("app", "0.1.0", F, "");
    w.ok("app/src", &["add", "near", "--path", "../../near"]);
    assert!(std::fs::read_to_string(w.at("app/rat.toml")).unwrap().contains("path = \"../near\""));
    w.fails("app", &["publish", "--to", "../den", "--unproved"], "has only a path");
    w.ok("app", &["add", "near@1", "--path", "../near"]);
    w.fails("app", &["publish", "--to", "../den", "--unproved"], "Publish that first");
    w.ok("near", &["publish", "--to", "../den", "--unproved"]);
    w.ok("app", &["publish", "--to", "../den", "--unproved"]);
    let index = std::fs::read_to_string(w.at("den/index/app.json")).unwrap();
    assert!(index.contains("\"near\": \"^1\""), "{index}");
}

#[test]
fn git_commits() {
    let w = World::new();
    w.package("near", "1.2.0", F, "");
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(w.at("near"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    let rev = git(&["rev-parse", "HEAD"]);
    std::fs::write(w.at("near/src/lib.rt"), "pub fn changed() {}").unwrap();
    w.package("app", "0.1.0", F, "");
    let url = format!("file://{}", w.at("near").display());
    w.fails("app", &["add", "near", "--git", &url, "--rev", "main"], "whole commit id");
    w.ok("app", &["add", "near", "--git", &url, "--rev", &rev, "--grant", "unproved"]);
    w.ok("app", &["vendor"]);
    assert_eq!(std::fs::read_to_string(w.at("app/vendor/near/src/lib.rt")).unwrap(), F);
}

/// Serve a folder for as long as the test runs.
fn serve(folder: PathBuf) -> String {
    serve_and_note(folder).0
}

/// The server, and what it was asked for in vain.
fn serve_and_note(folder: PathBuf) -> (String, Arc<Mutex<Vec<String>>>) {
    let missing = Arc::new(Mutex::new(vec![]));
    let note = missing.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0; 4096];
            let n = stream.read(&mut request).unwrap_or(0);
            let line = String::from_utf8_lossy(&request[..n]).into_owned();
            // Like any web server for files, it looks past a question mark.
            let path = line.split([' ', '?']).nth(1).unwrap_or("/").trim_start_matches('/').to_string();
            let (status, body) = std::fs::read(folder.join(&path)).map_or(("404 Not Found", vec![]), |b| ("200 OK", b));
            if status != "200 OK" {
                note.lock().unwrap().push(path);
            }
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    (url, missing)
}

#[test]
fn over_http() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let url = serve(w.at("den"));
    w.package("app", "0.1.0", F, "");
    let (good, said) = w.rat_at(&url, "app", &["add", "base", "--grant", "unproved"]);
    assert!(good, "{said}");
    let (good, said) = w.rat_at("http://den.example.com", "app", &["search"]);
    assert!(!good && said.contains("isn't https"), "{said}");
}

/// A cache may hold an old root beside new files. Readers then see the old den, whole.
#[test]
fn an_old_root_beside_new_files() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let old = std::fs::read(w.at("den/den.signed")).unwrap();
    w.publish("base", "1.1.0", &format!("{F} pub fn g() {{}}"), "", 20);
    std::fs::write(w.at("den/den.signed"), old).unwrap();
    granted(&w, &["base"], "base = \"1\"");
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains("version = \"1.0.0\""));
}

/// Cargo ignores a version whose features name a dependency that the index leaves out, even one for tests only.
#[test]
fn cargo_takes_a_feature_of_a_dev_dependency() {
    let w = World::new();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    write(
        "some/Cargo.toml",
        "[package]\nname = \"some-crate\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n[dev-dependencies]\nbumpalo = \"3\"\n\n[dependencies]\nitoa = { version = \"1\", optional = true }\nryu = { version = \"1\", optional = true }\nfnv = { version = \"1\", optional = true }\n\n[features]\nnightly = [\"bumpalo/allocator_api\"]\nnumbers = [\"dep:itoa\", \"ryu?/small\"]\n",
    );
    write("some/src/lib.rs", "");
    write("some/LICENSE", "MIT");
    write("some/ROXIFIED.md", "# A changed copy\n");
    let sum = original::pack(&w.at("some.crate"), "some-crate-1.2.0", &[("src/lib.rs", "")]);
    let origin = serde_json::json!({
        "format": "roxified-1", "rox": "0.1.0", "rattle": "0", "prover": "0", "features": ["numbers", "fnv"], "target": "x86_64-unknown-linux-gnu",
        "original": {"name": "some-crate", "version": "1.2.0", "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": sum},
        "changes": [{"file": "src/lib.rs", "line": 1, "kind": "checked", "item": null, "why": "x"}],
    });
    write("some/roxified.json", &origin.to_string());
    let url = serve(w.at("den"));
    w.ok(".", &["den", "rox", "den", "some", "--original", "some.crate", "--unproved", "--untried", "--url", &url]);
    // Rattle needs the optional dependencies that these features turn on, and no others.
    let copy: Value = serde_json::from_slice(&std::fs::read(w.at("den/rox/copies/some-crate/1.2.0.json")).unwrap()).unwrap();
    assert_eq!(copy["dependencies"], serde_json::json!({"fnv": "^1", "itoa": "^1"}));
    w.ok(".", &["den", "check", "den"]);
    write(
        "user/Cargo.toml",
        "[package]\nname = \"user\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nsome-crate = { version = \"1\", registry = \"den\" }\n",
    );
    write("user/src/lib.rs", "");
    write("user/.cargo/config.toml", &format!("[registries.den]\nindex = \"sparse+{url}/rox/\"\n"));
    let done = Command::new("cargo").arg("check").current_dir(w.at("user")).env("CARGO_HOME", w.at("cargo")).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));

    // The check sees an entry that Cargo would ignore.
    let entry = w.at("den/rox/so/me/some-crate");
    let mut line: Value = serde_json::from_slice(&std::fs::read(&entry).unwrap()).unwrap();
    line["deps"] = serde_json::json!([]);
    std::fs::write(&entry, format!("{line}\n")).unwrap();
    w.fails(".", &["den", "check", "den"], "which its index entry doesn't explain");
}

#[test]
fn files_for_bazel() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    w.package("app", "0.1.0", F, "");
    std::fs::write(w.at("app/MODULE.bazel"), "module(name = \"mine\")\n").unwrap();
    w.ok("app", &["bazel", "--rattle", "../rattle"]);
    let module = || std::fs::read_to_string(w.at("app/MODULE.bazel")).unwrap();
    assert!(module().starts_with("module(name = \"mine\")\n") && module().contains("path = \"../rattle\""), "{}", module());
    std::fs::write(w.at("app/BUILD.bazel"), "# mine\n").unwrap();
    // Bazel reads the lock, so a new dependency changes no other file.
    let before = module();
    w.ok("app", &["add", "base", "--grant", "unproved"]);
    w.ok("app", &["bazel", "--check"]);
    assert!(w.lock("app").contains("dependencies = [\"base\"]") && w.lock("app").contains("root = \"src/lib.rt\""));
    // A second run keeps the choice of Rattle, and the project's own build file.
    w.ok("app", &["bazel"]);
    assert_eq!(module(), before);
    assert_eq!(std::fs::read_to_string(w.at("app/BUILD.bazel")).unwrap(), "# mine\n");
    std::fs::write(w.at("app/rat.bzl"), "").unwrap();
    w.fails("app", &["bazel", "--check"], "rat.bzl isn't up to date");
}

/// For the home page of another site.
#[test]
fn a_den_says_how_it_is() {
    let w = World::new();
    let status = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(w.at("den/assets/status.json")).unwrap()).unwrap();
    w.publish("part", "1.0.0", F, "", 30);
    w.publish("whole", "1.0.0", F, "part = \"1\"\n[grants]\npart = [\"unproved\"]", 30);
    w.publish("old", "1.0.0", F, "", 900);
    w.ok(".", &["den", "site", "den"]);
    let said = status();
    let names = |list: &str| said[list].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    // Of two from one day, the one that uses the other comes first.
    assert_eq!(names("latest"), ["whole", "part", "old"], "{said}");
    assert_eq!(names("most_used"), ["part"]);
    assert_eq!((said["scutes"].as_u64(), said["scutes_proved"].as_u64(), said["crates"].as_u64()), (Some(3), Some(0), Some(0)));
    // A new list brings it up to date by itself.
    w.publish("new", "1.0.0", F, "", 1);
    assert_eq!((status()["scutes"].as_u64(), status()["latest"][0]["name"].as_str()), (Some(4), Some("new")));
    assert!(status()["list"].as_u64() > said["list"].as_u64());
    // Two versions of a crate are one crate, as on the front page.
    for version in ["1.0.0", "1.2.0"] {
        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
            std::fs::write(w.at(path), text).unwrap();
        };
        let sum = original::pack(&w.at("some.crate"), &format!("some-crate-{version}"), &[("src/lib.rs", "pub fn a() {}\n")]);
        write("some/Cargo.toml", &format!("[package]\nname = \"some-crate\"\nversion = \"{version}\"\nedition = \"2021\"\nlicense = \"MIT\"\n"));
        write("some/LICENSE", "MIT");
        write("some/ROXIFIED.md", "# A changed copy\n");
        write("some/src/lib.rs", "pub fn a() { }\n");
        let origin = serde_json::json!({
            "format": "roxified-1", "rox": "0.1.0", "rattle": "0", "prover": "0", "features": [], "target": "x86_64-unknown-linux-gnu",
            "original": {"name": "some-crate", "version": version, "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": sum},
            "changes": [{"file": "src/lib.rs", "line": 1, "kind": "checked", "item": null, "why": "x"}],
        });
        write("some/roxified.json", &origin.to_string());
        w.ok(".", &["den", "rox", "den", "some", "--original", "some.crate", "--unproved", "--untried"]);
    }
    w.ok(".", &["den", "site", "den"]);
    assert_eq!(status()["crates"].as_u64(), Some(1));
    let front = || std::fs::read_to_string(w.at("den/index.html")).unwrap();
    assert!(front().contains("Not proved</a> <small>1</small>"));

    // Who sent what, once the keeper says it.
    assert!(!front().contains("Latest submitters"));
    let people = |list: Value| std::fs::write(w.at("den/assets/people.json"), serde_json::json!({"format": 1, "people": list}).to_string()).unwrap();
    people(serde_json::json!([
        {"name": "late", "scutes": ["old", "not_here_yet"]},
        {"name": "ghost", "link": "https://a.example/", "scutes": ["not_here_yet"]},
        {"name": "me<b>", "link": "https://a.example/?a&b", "scutes": ["part", "whole"], "drops": ["nothing"]},
        {"name": "Rox", "link": "https://b.example/", "roxies": true},
        {"name": "early", "scutes": ["new"]},
    ]));
    w.ok(".", &["den", "site", "den"]);
    let html = front();
    let at = |text: &str| html.find(text).unwrap_or_else(|| panic!("no {text} in {html}"));
    // The newest first, and of two that came together the one that uses the other.
    assert!(at("<strong><a href=\"https://b.example/\">Rox</a>") < at("<strong>early</strong>"));
    assert!(at("<strong>early</strong>") < at("<a href=\"https://a.example/?a&amp;b\">me&lt;b&gt;</a>") && at(">whole</a>") < at(">part</a>"));
    assert!(at(">part</a>") < at("<strong>late</strong>") && at("title=\"some-crate, a roxie\"") > 0);
    assert!(!html.contains("ghost") && !html.contains("not_here_yet") && !html.contains(", a drop"));
    assert!(html.contains("scute, a Rattle package") && html.contains("roxie, a changed Rust crate") && !html.contains("a Blood package</span>"));
    w.ok(".", &["den", "check", "den"]);
    people(serde_json::json!([{"name": "me", "link": "javascript:alert(1)", "scutes": ["part"]}]));
    w.fails(".", &["den", "site", "den"], "the link of me isn't https");
}

#[test]
fn build_variables() {
    let w = World::new();
    w.package("said", "0.1.0", "pub fn f() -> usize { env!(\"SAID\").len() }", "");
    let plain = std::fs::read_to_string(w.at("said/rat.toml")).unwrap();
    let with = |env: &str| std::fs::write(w.at("said/rat.toml"), plain.replacen("[package]\n", &format!("[package]\nenv = {env}\n"), 1)).unwrap();
    with("{ SAID = 'it is $HOME = c' }");
    w.package("app", "0.1.0", F, "said = { path = \"../said\" }\n");
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains("env = [\"SAID=it is $HOME = c\"]"), "{}", w.lock("app"));
    w.ok("said", &["bazel"]);
    let build = std::fs::read_to_string(w.at("said/BUILD.bazel")).unwrap();
    assert!(build.contains(r#"crate_env = {"SAID": "it is $HOME = c"},"#), "{build}");
    with("{ SAID = 'a \"b\"' }");
    w.fails("said", &["lock"], "with no `\"`");
    with("{ 'NOT ONE' = 'x' }");
    w.fails("said", &["lock"], "can't name a variable");
    with("{ SAID = \"two\\nlines\" }");
    w.fails("said", &["lock"], "plain ASCII on one line");
}

/// A copy that builds alone can still lack what its users need.
#[test]
fn a_copy_tells_what_it_lost() {
    let w = World::new();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    let full = "macro_rules! all { () => { pub fn a() {} } }\nall!();\npub struct S;\nimpl S { pub fn b(&self) {} }\nimpl<T> From<T> for S where T: Copy { fn from(_: T) -> S { S } }\nfn mine() {}\n#[path = \"far/off.rs\"]\npub mod off;\n";
    let sum = original::pack(&w.at("some.crate"), "some-crate-1.2.0", &[("src/lib.rs", full), ("src/far/off.rs", "pub fn c() {}\n")]);
    write("some/Cargo.toml", "[package]\nname = \"some-crate\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n");
    write("some/LICENSE", "MIT");
    write("some/ROXIFIED.md", "# A changed copy\n");
    write("some/src/far/off.rs", "pub fn c() {}\n");
    let origin = |sum: &str, items: &[&str]| {
        let changes: Vec<Value> =
            items.iter().map(|i| serde_json::json!({"file": "src/lib.rs", "line": 1, "kind": "removed", "item": i, "why": "x"})).collect();
        let text = serde_json::json!({
            "format": "roxified-1", "rox": "0.1.0", "rattle": "0", "prover": "0", "features": [], "target": "x86_64-unknown-linux-gnu",
            "original": {"name": "some-crate", "version": "1.2.0", "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": sum},
            "changes": changes,
        });
        write("some/roxified.json", &text.to_string());
    };
    let publish = ["den", "rox", "den", "some", "--original", "some.crate", "--unproved", "--untried"];

    // What is private can go without a word.
    let cases = [
        ("\nall!();", "all!()", "macro all!"),
        ("impl S { pub fn b(&self) {} }", "S::b", "fn impl S::b"),
        ("impl<T> From<T> for S where T: Copy { fn from(_: T) -> S { S } }", "impl<T> From<T> for S where T: Copy,", "impl impl < T > From"),
        ("#[path = \"far/off.rs\"]\npub mod off;", "off::c", "fn off::c"),
    ];
    for (gone, _, says) in cases {
        write("some/src/lib.rs", &full.replace(gone, "").replace("fn mine() {}", ""));
        origin(&sum, &["mine"]);
        w.fails(".", &publish, says);
    }
    // A listed impl or trait takes its members along, but one that stays doesn't.
    let more = "pub trait Two { const ONE: u8; const TWO: u8 = 2; }\nimpl Two for S { const ONE: u8 = 1; }\npub mod two { pub fn d() {} }\n";
    let whole = format!("{full}{more}");
    let two = original::pack(&w.at("some.crate"), "some-crate-1.2.0", &[("src/lib.rs", &whole), ("src/far/off.rs", "pub fn c() {}\n")]);
    write("some/src/lib.rs", full);
    origin(&two, &["Two", "impl Two for S", "two"]);
    w.fails(".", &publish, "two::d");
    write("some/src/lib.rs", &whole.replace("const TWO: u8 = 2;", ""));
    origin(&two, &["impl Two for S"]);
    w.fails(".", &publish, "Two::TWO");
    write("some/src/lib.rs", &format!("{full}pub mod two {{ pub fn d() {{}} }}\n"));
    origin(&two, &["Two", "impl Two for S"]);
    let other = ["den", "rox", "other", "some", "--original", "some.crate", "--unproved", "--untried"];
    w.fails(".", &other, "leaves these out");
    assert!(!w.at("other/rox").exists());
    let said = w.ok(".", &[&other[..], &["--smaller"]].concat());
    assert!(said.contains("2 changes"), "{said}");
    original::pack(&w.at("some.crate"), "some-crate-1.2.0", &[("src/lib.rs", full), ("src/far/off.rs", "pub fn c() {}\n")]);
    origin(&"a".repeat(64), &["mine"]);
    w.fails(".", &publish, "isn't the one that roxified.json names");
    let less = cases.iter().fold(full.to_string(), |text, (gone, ..)| text.replace(gone, ""));
    write("some/src/lib.rs", &less);
    origin(&sum, &cases.map(|c| c.1));
    w.ok(".", &[&publish[..], &["--smaller"]].concat());
}

/// Rox may find nothing to change. Then the den holds the author's own archive.
#[test]
fn a_crate_as_published() {
    let w = World::new();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    let toml = "[package]\nname = \"some-crate\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n[features]\ndefault = [\"a\"]\na = [\"b\"]\nb = []\nc = []\n";
    let lib = "pub fn a() {}\n";
    // A crate can't make Cargo or rustup run something here.
    let files = [("Cargo.toml", toml), ("src/lib.rs", lib), ("LICENSE", "MIT"), ("rust-toolchain.toml", "[toolchain]\npath = \"/nowhere\"\n")];
    let sum = original::pack(&w.at("some.crate"), "some-crate-1.2.0", &files);
    let entry = |sum: &str, yanked: bool| {
        let line = serde_json::json!({"name": "some-crate", "vers": "1.2.0", "deps": [], "cksum": sum, "features": {}, "yanked": yanked});
        write("io/so/me/some-crate", &format!("{line}\n"));
    };
    let report = |lib: &str| {
        let hash = original::hash(lib.as_bytes());
        let text = serde_json::json!({"format": "rox-check-1", "folder": "/secret/place", "sources": {"lib.rs": hash}, "notes": ["One <b>remark</b>."], "functions": [{"safe": "yes", "panics": "never", "id": "fine"}, {"safe": "no", "id": "S::<T>::bad", "file": "lib.rs", "line": 7}, {"safe": "no", "id": "x", "file": "lib.rs", "line": "<img>"}]});
        write("report.json", &text.to_string());
    };
    let url = serve(w.at("io"));
    let run = |args: &[&str]| {
        let base = ["den", "rox", "den", "some-crate@1.2.0", "--original", "some.crate", "--unproved", "--untried"];
        let done = Command::new(env!("CARGO_BIN_EXE_rat"))
            .args(base.iter().chain(args))
            .current_dir(w.at("."))
            .envs([("RAT_CACHE", w.at("cache")), ("RAT_CRATES_IO", url.clone().into())])
            .output()
            .unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    };
    let refused = |args: &[&str], why: &str| {
        let (good, said) = run(args);
        assert!(!good && said.contains(why), "{said}");
    };
    report(lib);
    entry(&sum, false);
    refused(&[], "needs a proof or a --report");
    entry(&sum, true);
    refused(&["--report", "report.json"], "yanked");
    entry(&"a".repeat(64), false);
    refused(&["--report", "report.json"], "isn't the one");
    entry(&sum, false);
    report("pub fn other() {}\n");
    refused(&["--report", "report.json"], "another src/lib.rs");
    report(lib);
    refused(&["--report", "report.json", "--features", "a,d"], "no feature `d`");
    refused(&["--report", "report.json", "--features", "a", "--features", "-"], "only a proof");
    let (good, said) = run(&["--report", "report.json"]);
    assert!(good && said.contains("As published: some-crate 1.2.0") && said.contains(&sum), "{said}");
    w.ok(".", &["den", "check", "den"]);
    w.ok(".", &["den", "site", "den"]);
    let html = std::fs::read_to_string(w.at("den/c/some-crate.html")).unwrap();
    assert!(
        html.contains("2 functions that Rox")
            && !html.contains("<img>")
            && html.contains("S::&lt;T&gt;::bad</code>, lib.rs:7")
            && html.contains("One &lt;b&gt;remark"),
        "{html}"
    );
    assert!(!html.contains("<code>fine"), "{html}");
    assert!(html.contains("It has no <code>unsafe</code> code of its own") && !html.contains("overflow-checks"), "{html}");
    assert!(html.contains("the author’s own archive") && !html.contains("changed copy") && !html.contains("[patch"), "{html}");

    // A report that turned out wrong is withdrawn: it stays, and its counts don't.
    copy(&w.at("den"), &w.at("base"));
    let mut better: Value = serde_json::from_str(&std::fs::read_to_string(w.at("report.json")).unwrap()).unwrap();
    better["functions"].as_array_mut().unwrap().truncate(1);
    better["program"] = "xyz".into();
    write("better.json", &better.to_string());
    refused(&["--report", "better.json", "--withdraw", "Counted <wrong>"], "isn't a SHA-256");
    better["program"] = "7".repeat(64).into();
    write("better.json", &better.to_string());
    refused(&["--report", "better.json", "--withdraw", " "], "say what is wrong");
    refused(&["--report", "report.json", "--withdraw", "x"], "was withdrawn");
    let (good, said) = run(&["--report", "better.json", "--withdraw", "Counted <wrong>"]);
    assert!(good && said.contains("2 records"), "{said}");
    refused(&["--report", "report.json"], "was withdrawn");
    w.ok(".", &["den", "check", "den", "--base", "base"]);
    w.ok(".", &["den", "site", "den"]);
    let html = std::fs::read_to_string(w.at("den/c/some-crate.html")).unwrap();
    assert!(html.contains("Counted &lt;wrong&gt;") && html.contains("Rox read 1 function") && !html.contains("Rox read 3"), "{html}");
    assert!(html.contains("own macros write aren’t listed") && html.contains("types with a size"), "{html}");
    let said = std::fs::read_to_string(w.at("den/rox/copies/some-crate/1.2.0.json")).unwrap();
    assert!(said.contains(&"7".repeat(64)));
    copy(&w.at("den"), &w.at("later"));
    w.fails(".", &["den", "check", "base", "--base", "later"], "");

    // It can't pass for a copy that was changed, nor the other way around.
    let place = w.at("den/rox/copies/some-crate/1.2.0.json");
    let text = std::fs::read_to_string(&place).unwrap();
    let copy: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(copy["features"], serde_json::json!(["a", "b", "default"]));
    assert!(!text.contains("secret"));
    std::fs::write(&place, text.replace("as-published-1", "roxified-1")).unwrap();
    w.fails(".", &["den", "check", "den"], "whether it was changed");

    std::fs::write(&place, text).unwrap();

    // What Rox found about each function, in the form that its own `rox verdicts` prints. It has no file for these.
    w.sign();
    w.fails(".", &["info", "rox:some-crate", "--functions"], "can't read Rox's report about some-crate 1.2.0");
    better["functions"] = serde_json::json!([
        {"id": "fine", "file": "lib.rs", "line": 1, "safe": "yes", "panics": "never", "ends": "yes", "rules": []},
        {"id": "S::<T>::far", "file": "far/off.rs", "line": 7, "safe": "unknown", "panics": "may", "ends": "not asked", "rules": []}
    ]);
    write("best.json", &better.to_string());
    let (good, said) = run(&["--report", "best.json", "--withdraw", "It names no files"]);
    assert!(good, "{said}");
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "base"]);
    let said = w.ok(".", &["info", "rox:some-crate@1.2.0", "--functions"]);
    assert!(said.contains("some-crate 1.2.0, with features [") && said.contains("2 functions, 1 proved, 1 unknown"), "{said}");
    assert!(said.contains("proved   fine  src/lib.rs:1") && said.contains("unknown  S::<T>::far  src/far/off.rs:7"), "{said}");
    let said: Value = serde_json::from_str(&w.ok(".", &["info", "rox:some-crate", "--functions", "--json"])).unwrap();
    assert!(said["format"] == "verdicts-1" && said["tool"] == "rox" && said["unit"] == "some-crate 1.2.0", "{said}");
    assert!(said["functions"][0]["verdict"] == "proved" && said["functions"][1]["file"] == "src/far/off.rs", "{said}");
    w.fails(".", &["info", "rox:some-crate@1.3.0", "--functions"], "the den has no roxified some-crate 1.3.0");
    w.fails(".", &["info", "some-crate", "--functions"], "proves a package as a whole");
}

/// The den's host limits how often one address may ask.
#[test]
fn rat_waits_when_the_den_is_busy() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let folder = w.at("den");
    std::thread::spawn(move || {
        for (n, mut stream) in listener.incoming().flatten().enumerate() {
            let mut request = [0; 4096];
            let size = stream.read(&mut request).unwrap_or(0);
            let text = String::from_utf8_lossy(&request[..size]).to_lowercase();
            let path = text.split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_string();
            let (status, body) = match std::fs::read(folder.join(path)) {
                _ if !text.contains("user-agent: rat/") => ("403 Forbidden", vec![]),
                _ if n % 2 == 0 => ("429 Too Many Requests\r\nRetry-After: 1", vec![]),
                Ok(body) => ("200 OK", body),
                Err(_) => ("404 Not Found", vec![]),
            };
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    w.package("app", "0.1.0", F, "");
    let (good, said) = w.rat_at(&url, "app", &["add", "base", "--grant", "unproved"]);
    assert!(good && said.contains("+ base 1.0.0"), "{said}");
}

#[test]
fn what_only_tests_use() {
    let w = World::new();
    w.publish("check", "1.0.0", F, "", 30);
    w.publish("json", "1.0.0", F, "", 30);
    w.package("app", "1.0.0", F, "json = \"1\"");
    w.ok("app", &["grant", "json", "unproved"]);
    let old = w.lock("app");
    w.fails("app", &["add", "--dev", "check"], "check 1.0.0 wants unproved");
    assert_eq!(w.lock("app"), old);
    w.ok("app", &["add", "--dev", "check", "--grant", "unproved"]);
    let toml = std::fs::read_to_string(w.at("app/rat.toml")).unwrap();
    assert!(toml.contains("[dev-dependencies]\ncheck = \"1.0.0\""), "{toml}");
    assert!(w.lock("app").contains("dependencies = [\"json\"]\ndev-dependencies = [\"check\"]"), "{}", w.lock("app"));
    assert!(w.ok("app", &["tree"]).contains("only for its tests:\n└─ check 1.0.0"));
    assert!(w.ok("app", &["why", "check"]).contains("app's tests → check 1.0.0"));
    // Those who use it never see them.
    w.ok("app", &["publish", "--to", "../den", "--unproved"]);
    w.sign();
    assert!(!std::fs::read_to_string(w.at("den/index/app.json")).unwrap().contains("check"));
    w.package("user", "1.0.0", F, "");
    w.ok("user", &["grant", "json", "unproved"]);
    w.ok("user", &["add", "app", "--grant", "unproved"]);
    assert!(!w.lock("user").contains("check"));
    // A package is on one list, and a requirement that can't be met names the tests.
    w.ok("app", &["add", "check"]);
    assert!(!std::fs::read_to_string(w.at("app/rat.toml")).unwrap().contains("dev-dependencies"));
    w.ok("app", &["remove", "check"]);
    let said = w.fails("app", &["add", "--dev", "check@9"], "no set of versions fits");
    assert!(said.contains("app's tests"), "{said}");
}

#[test]
fn a_workspace_has_one_lock_file() {
    let w = World::new();
    w.publish("json", "1.0.0", F, "", 30);
    w.publish("json", "1.1.0", F, "", 20);
    w.ok(".", &["new", "work", "--workspace"]);
    for name in ["base", "tool"] {
        w.ok("work", &["new", name]);
        w.package(&format!("work/{name}"), "0.1.0", F, "");
        let toml = std::fs::read_to_string(w.at(&format!("work/{name}/rat.toml"))).unwrap();
        std::fs::write(w.at(&format!("work/{name}/rat.toml")), toml.replace("work/", "")).unwrap();
    }
    w.fails("work", &["new", "base"], "exists");
    w.fails("work/base", &["new", "tool"], "has a package called `tool`");
    w.fails("work", &["add", "json"], "Say `-p NAME`");
    // The grant goes to the top, and the requirement to the package.
    w.ok("work", &["add", "-p", "base", "json@=1.0.0", "--grant", "unproved"]);
    // Another member needs no path, and its version is held to.
    w.ok("work/tool", &["add", "base"]);
    assert!(std::fs::read_to_string(w.at("work/tool/rat.toml")).unwrap().contains("base = \"0.1.0\""));
    let top = std::fs::read_to_string(w.at("work/rat.toml")).unwrap();
    assert!(top.contains("members = [\"base\", \"tool\"]") && top.contains("json = [\"unproved\"]"), "{top}");
    assert!(!w.at("work/tool/rat.lock").exists() && w.lock("work").contains("members = [\"base\", \"tool\"]"));
    w.ok("work/tool", &["lock", "--check"]);
    assert!(w.ok("work/tool", &["why", "json"]).contains("tool → base 0.1.0 → json 1.0.0"));
    // One build holds one json, so two members can't want two.
    let said = w.fails("work/tool", &["add", "json@1.1"], "no set of versions fits");
    assert!(said.contains("rat.toml is unchanged"), "{said}");
    assert!(!std::fs::read_to_string(w.at("work/tool/rat.toml")).unwrap().contains("json"));
    // What only the top decides.
    let tool = std::fs::read_to_string(w.at("work/tool/rat.toml")).unwrap();
    std::fs::write(w.at("work/tool/rat.toml"), format!("{tool}\n[grants]\njson = [\"io\"]\n")).unwrap();
    w.fails("work", &["lock"], "for the whole workspace");
    std::fs::write(w.at("work/tool/rat.toml"), tool).unwrap();
    // All of it goes out in order, and a second time there is nothing to do.
    let said = w.ok("work", &["publish", "--to", "../den", "--unproved"]);
    assert!(said.find("base 0.1.0 is in the den").unwrap() < said.find("tool 0.1.0 is in the den").unwrap(), "{said}");
    assert!(w.ok("work", &["publish", "--to", "../den", "--unproved"]).contains("tool 0.1.0 is in the den already"));
    std::fs::write(w.at("work/base/src/lib.rt"), format!("{F}\npub fn g() {{}}")).unwrap();
    w.fails("work", &["publish", "--to", "../den", "--unproved"], "the den has another base 0.1.0");
    w.ok("work", &["bazel"]);
    let build = std::fs::read_to_string(w.at("work/tool/BUILD.bazel")).unwrap();
    assert!(build.contains("@scutes//tool:defs.bzl") && !w.at("work/tool/rat.bzl").exists(), "{build}");
    w.ok("work/base", &["bazel", "--check"]);
    // A package that no list names stands alone.
    let toml = "[package]\nname = \"other\"\nversion = \"0.1.0\"\n";
    w.package("work/other", "0.1.0", F, "");
    std::fs::write(w.at("work/other/rat.toml"), toml).unwrap();
    assert!(w.ok("work/other", &["lock"]).contains("doesn't list this package"));
    std::fs::write(w.at("work/rat.toml"), "[workspace]\nmembers = [\"../work\"]\n").unwrap();
    w.fails("work", &["lock"], "folders below this one");
}

/// It runs while Cargo builds, and never counts as proved.
#[test]
fn a_procedural_macro() {
    let w = World::new();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    let lib = "use proc_macro::TokenStream;\n#[proc_macro]\npub fn same(it: TokenStream) -> TokenStream { it }\n";
    let toml = "[package]\nname = \"some-macro\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n[lib]\nproc-macro = true\n";
    let sum = original::pack(&w.at("some.crate"), "some-macro-1.2.0", &[("src/lib.rs", lib), ("Cargo.toml", toml), ("LICENSE", "MIT")]);
    for (path, text) in [("Cargo.toml", toml), ("src/lib.rs", lib), ("LICENSE", "MIT"), ("ROXIFIED.md", "# A changed copy\n")] {
        write(&format!("some/{path}"), text);
    }
    let origin = serde_json::json!({
        "format": "roxified-1", "rox": "0.2.0", "rattle": "0", "prover": "0", "features": [], "target": "x86_64-unknown-linux-gnu",
        "original": {"name": "some-macro", "version": "1.2.0", "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": sum},
        "changes": [{"file": "src/lib.rs", "line": 1, "kind": "checked", "item": null, "why": "no <unsafe> code"}],
    });
    write("some/roxified.json", &origin.to_string());
    write("report.json", "{}");
    let base = ["den", "rox", "den", "some", "--original", "some.crate"];
    w.fails(".", &base, "can have no proof and no report");
    w.fails(".", &[&base[..], &["--unproved", "--report", "report.json"]].concat(), "can have no proof and no report");
    let said = w.ok(".", &[&base[..], &["--unproved"]].concat());
    assert!(said.contains("runs while building, not proved"), "{said}");
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    w.ok(".", &["den", "site", "den"]);
    let home = std::fs::read_to_string(w.at("den/index.html")).unwrap();
    // It was changed, so it's among the roxies, and not among the crates as published.
    assert!(home.contains("id=\"roxies-macros\"") && !home.contains("id=\"macros\""), "{home}");
    assert!(!home.contains("proved\"><h3>"), "{home}");
    let page = std::fs::read_to_string(w.at("den/c/some-macro.html")).unwrap();
    assert!(page.contains("Runs while building, not proved") && page.contains("no &lt;unsafe&gt; code") && !page.contains("rat add"), "{page}");
    let status: Value = serde_json::from_str(&std::fs::read_to_string(w.at("den/assets/status.json")).unwrap()).unwrap();
    assert_eq!((status["crates"].as_u64(), status["crates_proved"].as_u64(), status["macros"].as_u64()), (Some(0), Some(0), Some(1)));

    // It can't pass for another crate.
    let place = w.at("den/rox/copies/some-macro/1.2.0.json");
    let text = std::fs::read_to_string(&place).unwrap();
    std::fs::write(&place, text.replace("\"is_macro\": true,", "")).unwrap();
    w.fails(".", &["den", "check", "den"], "whether it is a procedural macro");
}

/// A published copy never changes, so a better one stands beside it, and a project moves to it when it says so.
#[test]
fn a_better_copy() {
    let w = World::new();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    let sum = original::pack(&w.at("some.crate"), "some-crate-1.2.0", &[("src/lib.rs", "pub fn a() {}\n")]);
    write("some/Cargo.toml", "[package]\nname = \"some-crate\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n");
    write("some/LICENSE", "MIT");
    write("some/ROXIFIED.md", "# A changed copy\n");
    let origin = serde_json::json!({
        "format": "roxified-1", "rox": "0.1.0", "rattle": "0", "prover": "0", "features": [], "target": "x86_64-unknown-linux-gnu",
        "original": {"name": "some-crate", "version": "1.2.0", "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": sum},
        "changes": [{"file": "src/lib.rs", "line": 1, "kind": "checked", "item": null, "why": "x"}],
    });
    write("some/roxified.json", &origin.to_string());
    let publish = |lib: &str, more: &[&str]| {
        write("some/src/lib.rs", lib);
        let words = ["den", "rox", "den", "some", "--original", "some.crate", "--unproved", "--untried"];
        w.rat(".", &[&words[..], more].concat())
    };
    // The records of copies are files, and a test can change when they came.
    let record = |shelf: &str, change: &dyn Fn(&mut Value)| {
        let path = w.at(&format!("den/rox/{shelf}copies/some-crate/1.2.0.json"));
        let mut copy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        change(&mut copy);
        std::fs::write(&path, serde_json::to_vec_pretty(&copy).unwrap()).unwrap();
        copy["sha256"].as_str().unwrap().to_string()
    };
    let aged = |days: u64| move |c: &mut Value| c["published"] = (c["published"].as_u64().unwrap() - days * DAY).into();

    let (good, said) = publish("pub fn a() { }\n", &["--revise", "x"]);
    assert!(!good && said.contains("no copy in the den to revise"), "{said}");
    assert!(publish("pub fn a() { }\n", &[]).0);
    let one = record("", &aged(30));
    w.sign();
    copy(&w.at("den"), &w.at("base"));
    w.package("app", "0.1.0", F, "");
    w.ok("app", &["add", "some-crate", "--rox", "--grant", "io,unproved"]);
    assert!(w.lock("app").contains(&one));

    let (good, said) = publish("pub fn a() { () }\n", &[]);
    assert!(!good && said.contains("as revision 2"), "{said}");
    assert!(!publish("pub fn a() { () }\n", &["--revise", " "]).0);
    let (good, said) = publish("pub fn a() { () }\n", &["--revise", "Rattle can compile it"]);
    assert!(good && said.contains("1.2.0 (revision 2)"), "{said}");
    // The same files again are the same copy, and not a third.
    assert!(publish("pub fn a() { () }\n", &["--revise", "x"]).1.contains("(revision 2)"));
    assert!(publish("pub fn a() { }\n", &[]).1.contains("1.2.0, not proved, with"));
    let two = record("r2/", &|_| {});
    assert_ne!(one, two);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "base"]);

    // A lock file holds on to its copy, and a new project waits for the cooldown.
    // The name that `search` shows works too, and a bare one gets a hint.
    w.fails("app", &["add", "some-crate"], "it has the Rust crate: rat add rox:some-crate");
    w.fails("app", &["add", "rox:some-crate", "--path", "../x"], "comes from the den");
    w.ok("app", &["add", "rox:some-crate"]);
    w.ok("app", &["add", "some-crate", "--rox"]);
    assert!(w.lock("app").contains(&one));
    w.package("new", "0.1.0", F, "");
    w.ok("new", &["add", "rox:some-crate", "--grant", "io,unproved"]);
    w.ok("new", &["remove", "rox:some-crate"]);
    assert!(!std::fs::read_to_string(w.at("new/rat.toml")).unwrap().contains("some-crate"));
    w.ok("new", &["add", "some-crate", "--rox", "--grant", "io,unproved"]);
    assert!(w.lock("new").contains(&one));
    record("r2/", &aged(9));
    w.sign();
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains(&one));
    let said = w.ok("app", &["update", "rox:some-crate"]);
    assert!(w.lock("app").contains(&two), "{said}");
    assert!(w.ok("app", &["audit"]).contains("rox:some-crate 1.2.0"));
    let said = w.ok("app", &["info", "rox:some-crate"]);
    assert!(said.contains("some-crate 1.2.0,") && said.contains("1.2.0 (revision 2)") && said.contains("Rattle can compile it"), "{said}");
    w.ok(".", &["den", "site", "den"]);
    let html = std::fs::read_to_string(w.at("den/c/some-crate.html")).unwrap();
    assert!(html.contains("rox/r2/\"") && html.contains("registry = \"den-r2\"") && html.contains("registry = \"den\""), "{html}");

    let catalog_row = || {
        let data: Value = serde_json::from_slice(&std::fs::read(w.at("den/assets/units.json")).unwrap()).unwrap();
        data["units"].as_array().unwrap().iter().find(|row| row["name"] == "some-crate").unwrap().clone()
    };
    assert_eq!(catalog_row()["version"], "1.2.0");
    assert_eq!(catalog_row()["revision"], 2);

    // One that Rattle can't compile gives way to one that it can, however new.
    record("r2/", &|c| c["published"] = (c["published"].as_u64().unwrap() + 9 * DAY).into());
    record("", &|c| c["unfit"] = "no".into());
    w.sign();
    w.package("third", "0.1.0", F, "");
    w.ok("third", &["add", "some-crate", "--rox", "--grant", "io,unproved"]);
    assert!(w.lock("third").contains(&two));
    // Yanked, it goes the other way.
    w.fails(".", &["den", "yank", "den", "rox:some-crate", "1.2.0", "bad"], "Say which one with --revision");
    w.ok(".", &["den", "yank", "den", "rox:some-crate", "1.2.0", "bad", "--revision", "2"]);
    record("", &|c| {
        c.as_object_mut().unwrap().remove("unfit");
    });
    w.sign();
    assert_eq!(catalog_row()["version"], "1.2.0");
    assert!(catalog_row().get("revision").is_none());
    assert!(!w.rat("third", &["audit"]).0);
    w.ok("third", &["update"]);
    assert!(w.lock("third").contains(&one));

    // Nobody can put one revision in the place of another.
    std::fs::copy(w.at("den/rox/r2/copies/some-crate/1.2.0.json"), w.at("den/rox/copies/some-crate/1.2.0.json")).unwrap();
    w.fails(".", &["den", "check", "den"], "is about some-crate 1.2.0 (revision 2)");
}

#[test]
fn circles_and_empty_workspaces() {
    let w = World::new();
    w.ok(".", &["new", "work", "--workspace"]);
    for words in [&["test"][..], &["build"], &["prove"], &["run"], &["publish", "--to", "../den"]] {
        w.fails("work", words, "this workspace has no packages");
    }
    w.fails("work", &["new", "more", "--workspace"], "one can't hold another");
    w.ok("work", &["new", "x"]);
    std::fs::create_dir_all(w.at("work/deep/y")).unwrap();
    w.ok("work/deep/y", &["init"]);
    assert!(std::fs::read_to_string(w.at("work/rat.toml")).unwrap().contains("members = [\"x\", \"deep/y\"]"));
    std::fs::create_dir_all(w.at("work/deep/y/src")).unwrap();
    std::fs::write(w.at("work/deep/y/src/lib.rt"), F).unwrap();
    w.ok("work", &["add", "-p", "y", "x"]);
    w.fails("work", &["add", "-p", "x", "--dev", "y"], "x's tests → y → x. Move those tests");
    w.fails("work", &["add", "-p", "x", "y"], "depend on each other");
    assert!(!std::fs::read_to_string(w.at("work/x/rat.toml")).unwrap().contains("y ="));
    // The same with no workspace, where the way back is a path.
    w.package("one", "0.1.0", F, "");
    w.package("two", "0.1.0", F, "one = { path = \"../one\" }");
    w.fails("one", &["add", "--dev", "two", "--path", "../two"], "one's tests → two → one");
}

#[test]
fn outdated_says_what_holds_a_release_back() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 90);
    w.publish("mid", "1.0.0", F, "base = \"^1.0\"\n\n[grants]\nbase = [\"unproved\"]", 80);
    w.package("app", "0.1.0", F, "mid = \"^1.0\"\n\n[grants]\nbase = [\"unproved\"]\nmid = [\"unproved\"]");
    w.ok("app", &["lock"]);
    assert!(w.ok("app", &["outdated"]).contains("All 2 packages from the den are the newest"));
    w.publish("base", "1.1.0", F, "", 40);
    w.publish("base", "2.0.0", F, "", 30);
    w.publish("mid", "1.0.1", F, "base = \"^1.0\"\n\n[grants]\nbase = [\"unproved\"]", 0);
    let before = w.lock("app");
    let said = w.ok("app", &["outdated"]);
    assert!(said.contains("base 1.0.0\n  1.1.0 fits\n  2.0.0 is out, but mid wants ^1.0"), "{said}");
    assert!(said.contains("mid 1.0.0\n  1.0.1 is out, but it is 0 min old, and this project waits 72 h"), "{said}");
    let list: Value = serde_json::from_str(&w.ok("app", &["outdated", "--json"])).unwrap();
    let of = |n: usize, key: &str| list["packages"][n][key].clone();
    assert_eq!((of(0, "fits"), of(0, "newest"), of(1, "fits"), &list["trouble"]), ("1.1.0".into(), "2.0.0".into(), Value::Null, &Value::Null));
    assert_eq!(w.lock("app"), before, "it only looks");
    // What it says fits is what `rat update` takes.
    w.ok("app", &["update"]);
    let said = w.ok("app", &["outdated"]);
    assert!(said.contains("base 1.1.0\n  2.0.0 is out") && !said.contains(" fits"), "{said}");
}

#[test]
fn programs_get_one_document_that_names_its_form() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    w.publish("top", "1.0.0", F, "", 30);
    granted(&w, &["base", "top"], "base = \"1\"\ntop = \"1\"");
    w.ok("app", &["lock"]);
    let forms: [(&[&str], &str, &str); 7] = [
        (&["tree"], "rat-tree-1", "packages"),
        (&["audit"], "rat-audit-1", "packages"),
        (&["outdated"], "rat-outdated-1", "packages"),
        (&["search", "base"], "rat-search-1", "packages"),
        (&["map"], "rat-map-1", "items"),
        (&["info", "base"], "rat-info-1", "versions"),
        (&["den", "history"], "rat-history-1", "lists"),
    ];
    for (args, form, key) in forms {
        let (ended, said) = w.told("app", args);
        assert_eq!((ended, &said["format"], said[key].is_array()), (0, &form.into(), true), "{args:?} {said}");
    }
    let signed = |said: &Value| said["packages"].as_array().unwrap().iter().map(|p| p["signed"].clone()).collect::<Vec<_>>();
    let (_, said) = w.told("app", &["audit"]);
    assert_eq!((signed(&said), &said["packages"][0]["fault"]), (vec![true.into(), true.into()], &Value::Null), "{said}");

    // A hash that the den didn't sign is an answer about one package, and the others have theirs too.
    let lock = w.lock("app");
    let own = said["packages"][0]["sha256"].as_str().unwrap().to_string();
    std::fs::write(w.at("app/rat.lock"), lock.replace(&own, &"0".repeat(64))).unwrap();
    let (ended, said) = w.told("app", &["audit"]);
    assert_eq!((ended, signed(&said)), (1, vec![false.into(), true.into()]), "{said}");
    assert_eq!(said["packages"][0]["fault"], "the den signed another hash for it");
    let said = w.fails("app", &["audit"], "1 package in rat.lock isn't what the den signed");
    assert!(said.contains("base 1.0.0  NOT WHAT THE DEN SIGNED") && said.contains(&"0".repeat(64)), "{said}");

    // An answer that isn't good ends with 1. No answer ends with 2, for a command that was asked something.
    std::fs::write(w.at("app/rat.lock"), &lock).unwrap();
    std::fs::rename(w.at("den/den.signed"), w.at("away")).unwrap();
    let ends = |args: &[&str]| w.command(w.at("den").to_str().unwrap(), "app", args).output().unwrap().status.code().unwrap();
    assert_eq!((ends(&["audit"]), ends(&["search", "base"])), (2, 1));
    std::fs::rename(w.at("away"), w.at("den/den.signed")).unwrap();
    let text = std::fs::read_to_string(w.at("app/rat.toml")).unwrap().replace("base = \"1\"", "base = \"2\"");
    std::fs::write(w.at("app/rat.toml"), text).unwrap();
    assert_eq!(ends(&["lock", "--check"]), 1);
}

/// Whoever has a rat.lock can catch a den that shows two histories, with nothing else to go by.
#[test]
fn a_lock_file_is_a_witness() {
    let w = World::new();
    let grants = "[grants]\nbase = [\"unproved\"]\nmore = [\"unproved\"]";
    w.publish("base", "1.0.0", F, "", 90);
    copy(&w.at("den"), &w.at("other"));
    w.package("app", "0.1.0", F, &format!("base = \"1\"\n\n{grants}"));
    w.publish("base", "1.1.0", F, "", 80);
    w.ok("app", &["lock"]);
    let line = w.lock("app").lines().find(|l| l.starts_with("den = ")).unwrap().to_string();
    let list = original::hash(&std::fs::read(w.at("den/den.json")).unwrap());
    assert_eq!(line, format!("den = \"{} 2 {list}\"", &w.key[..16]));
    // The den goes on, and the lock file keeps the list that it came from until its packages change.
    w.publish("more", "1.0.0", F, "", 70);
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains(&line));
    w.package("app", "0.1.0", F, &format!("base = \"1\"\nmore = \"1\"\n\n{grants}"));
    w.ok("app", &["lock"]);
    assert!(w.lock("app").contains(&format!("den = \"{} 3 ", &w.key[..16])));
    let said = w.ok(".", &["den", "history"]);
    assert!(said.contains(&list) && said.lines().filter(|l| l.contains("package")).count() == 3, "{said}");
    w.ok(".", &["den", "check", "den", "--base", "other"]);

    // The keeper shows someone else another history, with proper signatures. Its lists 2 and 3 aren't these.
    std::fs::rename(w.at("den"), w.at("shown")).unwrap();
    std::fs::rename(w.at("other"), w.at("den")).unwrap();
    for (version, days) in [("1.0.1", 60), ("1.2.0", 50), ("1.3.0", 40)] {
        w.publish("base", version, F, "", days);
    }
    w.fails(".", &["den", "check", "den", "--base", "shown"], "");
    // This machine never saw a den before. Only the lock file knows.
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    w.fails("app", &["update"], "two histories: rat.lock has its list 3");
    w.ok(".", &["den", "history"]);

    // Nor can it leave the log out, or start a new one after what people saw.
    let forged = |serial: u64| {
        let mut root: Value = serde_json::from_slice(&std::fs::read(w.at("den/den.json")).unwrap()).unwrap();
        root["serial"] = serial.into();
        root.as_object_mut().unwrap().remove("log");
        let text = serde_json::to_string_pretty(&root).unwrap();
        let signed = std::fs::read_to_string(w.at("den/den.signed")).unwrap();
        std::fs::write(w.at("den/den.signed"), format!("{}\n{text}", signed.lines().next().unwrap())).unwrap();
        std::fs::write(w.at("den/den.json"), text).unwrap();
    };
    copy(&w.at("den"), &w.at("kept"));
    forged(7);
    w.publish("base", "1.4.0", F, "", 30);
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    for command in ["update", "outdated", "audit"] {
        w.fails("app", &[command], "rat.lock has the den's list 3, and the den's log doesn't");
    }
    // The false list isn't kept, so the true den still works.
    std::fs::rename(w.at("den"), w.at("false")).unwrap();
    copy(&w.at("shown"), &w.at("den"));
    w.ok("app", &["update"]);
    // Offline, the lock file keeps what it had.
    let line = w.lock("app").lines().find(|l| l.starts_with("den = ")).unwrap().to_string();
    w.package("app", "0.1.0", F, &format!("base = \"1\"\n\n{grants}"));
    w.ok("app", &["lock", "--offline"]);
    assert!(w.lock("app").contains(&line));
    std::fs::remove_dir_all(w.at("den")).unwrap();
    std::fs::rename(w.at("kept"), w.at("den")).unwrap();

    // A log that somebody changed isn't the one that was signed.
    let root: Value = serde_json::from_slice(&std::fs::read(w.at("den/den.json")).unwrap()).unwrap();
    let log = w.at("den/by-hash").join(root["log"].as_str().unwrap());
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.lines().count(), 3);
    std::fs::write(&log, text.replacen("2 ", "9 ", 1)).unwrap();
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    w.fails(".", &["den", "history"], "isn't what was signed");
    w.fails(".", &["den", "check", "den"], "isn't the one that was signed");
}

/// A release that goes is noticed by whoever reads all lists, even on a machine that never saw it.
#[test]
fn history_misses_nothing() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 90);
    w.publish("base", "1.1.0", F, "", 80);
    w.ok(".", &["den", "history"]);
    w.edit("base", |index| {
        index["versions"].as_array_mut().unwrap().remove(0);
    });
    w.sign();
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    w.fails(".", &["den", "history"], "base 1.0.0 is gone");
}

#[test]
fn outdated_agrees_with_update() {
    let w = World::new();
    let grants = "[grants]\nbase = [\"unproved\"]\nmid = [\"unproved\"]\nnew = [\"unproved\"]";
    w.publish("base", "1.0.0", F, "", 90);
    w.publish("mid", "1.0.0", F, &format!("base = \"1\"\n\n{grants}"), 80);
    w.publish("new", "1.0.0", F, "", 1);
    w.package("app", "0.1.0", F, &format!("base = \"1\"\nmid = \">=1\"\nnew = \"1\"\n\n{grants}"));
    w.ok("app", &["lock"]);
    // mid 2.0.0 is allowed by its number and not by what it uses. `new` is all young, so nothing waits.
    w.publish("base", "2.0.0", F, "", 70);
    w.publish("mid", "2.0.0", F, &format!("base = \"2\"\n\n{grants}"), 60);
    w.publish("new", "1.0.1", F, "", 0);
    let said = w.ok("app", &["outdated"]);
    assert!(said.contains("mid 1.0.0\n  2.0.0 is out, but something that it uses doesn't fit here"), "{said}");
    assert!(said.contains("new 1.0.0\n  1.0.1 fits") && said.contains("2.0.0 is out, but app wants ^1, and mid wants ^1"), "{said}");
    w.ok("app", &["update"]);
    let lock = w.lock("app");
    assert!(lock.contains("name = \"new\"\nversion = \"1.0.1\"") && lock.contains("name = \"mid\"\nversion = \"1.0.0\""), "{lock}");

    // Packages whose tests use each other.
    w.ok(".", &["new", "work", "--workspace"]);
    w.ok("work", &["new", "one"]);
    w.ok("work", &["new", "two"]);
    w.ok("work", &["add", "-p", "one", "--dev", "two"]);
    w.ok("work", &["add", "-p", "two", "--dev", "one"]);
    w.ok("work", &["add", "-p", "one", "base@1", "--grant", "unproved"]);
    assert!(w.ok("work", &["outdated"]).contains("base 1.0.0\n  2.0.0 is out, but one wants ^1"));
}

/// What is locked was yanked, and rat.toml asks for that very version.
#[test]
fn outdated_with_nothing_that_fits() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 90);
    w.publish("base", "1.1.0", F, "", 80);
    w.package("app", "0.1.0", F, "base = \"=1.0.0\"\n\n[grants]\nbase = [\"unproved\"]");
    w.ok("app", &["lock"]);
    w.ok(".", &["den", "yank", "den", "base", "1.0.0", "wrong"]);
    w.sign();
    let said = w.fails("app", &["outdated"], "`rat update` can't move: no set of versions fits");
    assert!(said.contains("base 1.0.0, which was yanked\n  1.1.0 is out, but app wants =1.0.0"), "{said}");
    let said = w.fails("app", &["outdated", "--json"], "`rat update` can't move");
    assert!(said.contains("\"yanked\": true"));

    // A download that went wrong isn't a conflict.
    w.publish("under", "1.0.0", F, "", 60);
    w.publish("base", "1.1.1", F, "under = \"1\"\n\n[grants]\nunder = [\"unproved\"]", 50);
    w.package("app", "0.1.0", F, "base = \"1\"\n\n[grants]\nbase = [\"unproved\"]\nunder = [\"unproved\"]");
    w.ok("app", &["lock"]);
    w.publish("more", "1.0.0", F, "", 45);
    w.publish("base", "1.1.2", F, "more = \"1\"\n\n[grants]\nmore = [\"unproved\"]", 40);
    let more = std::fs::read_to_string(w.at("den/index/more.json")).unwrap();
    for entry in std::fs::read_dir(w.at("den/by-hash")).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        if text == more {
            std::fs::write(entry.path(), text + " ").unwrap();
        }
    }
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    let said = w.fails("app", &["outdated"], "the index of `more` isn't the one that the den signed");
    assert!(!said.contains("no set of versions"), "{said}");

    // A damaged lock file stops only what needs it.
    std::fs::write(w.at("app/rat.lock"), "<<<<<<< mine\n").unwrap();
    let said = w.ok("app", &["info", "base"]);
    assert!(said.contains("1.1.0"), "{said}");
    w.fails("app", &["outdated"], "rat.lock has a mistake");
    // What holds the den to its word needs it too.
    w.fails("app", &["den", "history"], "rat.lock has a mistake");
}

/// Offline, a lock file names the list that its versions came from, even if another project fetched that.
#[test]
fn offline_locks_name_the_list_they_used() {
    let w = World::new();
    let grants = "[grants]\nbase = [\"unproved\"]\nmore = [\"unproved\"]";
    w.publish("base", "1.0.0", F, "", 90);
    w.package("app", "0.1.0", F, &format!("base = \"1\"\n\n{grants}"));
    w.ok("app", &["lock"]);
    let serial = |lock: &str| lock.lines().find_map(|l| l.strip_prefix("den = ")).unwrap().split(' ').nth(1).unwrap().parse::<u64>().unwrap();
    let first = serial(&w.lock("app"));
    w.publish("more", "1.0.0", F, "", 90);
    w.package("other", "0.1.0", F, &format!("more = \"1\"\n\n{grants}").replace("base = [\"unproved\"]\n", ""));
    w.ok("other", &["lock"]);
    w.package("app", "0.1.0", F, &format!("base = \"1\"\nmore = \"1\"\n\n{grants}"));
    w.ok("app", &["lock", "--offline"]);
    assert!(serial(&w.lock("app")) > first && serial(&w.lock("app")) == serial(&w.lock("other")));

    // This machine was shown another den with the same key, and the lock file is from the true one. That is the only sign of it.
    let mut other = World::new();
    std::fs::copy(w.at("den.key"), other.at("den.key")).unwrap();
    other.key = w.key.clone();
    for (name, age) in [("base", 90), ("odd", 80), ("more", 70), ("late", 60)] {
        other.publish(name, "1.0.0", F, "", age);
    }
    let lock = w.lock("app");
    std::fs::remove_dir_all(w.at("cache")).unwrap();
    std::fs::remove_dir_all(w.at("den")).unwrap();
    copy(&other.at("den"), &w.at("den"));
    w.package("other", "0.1.0", F, &format!("base = \"1\"\nmore = \"1\"\n\n{grants}"));
    std::fs::remove_file(w.at("other/rat.lock")).unwrap();
    w.ok("other", &["lock"]);
    assert!(serial(&w.lock("other")) > serial(&lock));
    w.package("app", "0.1.0", F, &format!("base = \"1\"\n\n{grants}").replace("\nmore = [\"unproved\"]", ""));
    w.ok("app", &["lock", "--offline"]);
    let line = |text: &str| text.lines().find(|l| l.starts_with("den = ")).unwrap().to_string();
    assert_eq!(line(&w.lock("app")), line(&lock));
}

/// A publishing service that knows one token. It keeps every request, and answers a wrong token as the real one does.
fn service(token: &'static str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (seen, kept) = (std::sync::Arc::new(std::sync::Mutex::new(vec![])), url.clone());
    let all = seen.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 8192];
            let size = stream.read(&mut request).unwrap_or(0);
            let text = String::from_utf8_lossy(&request[..size]).into_owned();
            let (status, body) = match () {
                _ if text.contains("den_moved") => (format!("302 Found\r\nLocation: {kept}/elsewhere"), "".to_string()),
                _ if text.contains(&format!("Bearer {token}\r\n")) => ("200 OK".into(), r#"{"handle":"ann","expires":1800000000}"#.into()),
                _ => ("401 Unauthorized".into(), "{\"errors\":[{\"detail\":\"This token is wrong\\u001b[31m\"}]}".into()),
            };
            all.lock().unwrap().push(text);
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    (url, seen)
}

#[test]
fn login_and_logout() {
    let w = World::new();
    let (url, seen) = service("den_good");
    let run = |service: &str, dir: &str, args: &[&str], input: &str, token: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rat"));
        command.args(args).current_dir(w.at(dir)).env("RAT_PUBLISH", service).env("RAT_CONFIG", w.at("config")).env_remove("RAT_TOKEN");
        command.env("RAT_DEN", w.at("den")).env("RAT_DEN_KEY", &w.key).env("RAT_CACHE", w.at("cache"));
        command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        if let Some(token) = token {
            command.env("RAT_TOKEN", token);
        }
        let mut child = command.spawn().unwrap();
        // It may end before it reads anything.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let done = child.wait_with_output().unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    };
    let file = w.at("config/credentials.toml");

    let (good, said) = run(&url, ".", &["login"], "den_bad\n", None);
    assert!(!good && said.contains("This token is wrong") && !said.contains('\u{1b}') && !said.contains("den_bad"), "{said}");
    let (good, said) = run(&url, ".", &["login"], "den_good\r\nInjected: x", None);
    assert!(!good && said.contains("isn't a token"), "{said}");
    assert!(!file.exists());
    let (good, said) = run(&url, ".", &["login"], "den_good\n", None);
    assert!(good && said.contains("Logged in as ann") && said.contains("2027-01-15") && !said.contains("den_good"), "{said}");
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);

    // A token goes to its own service, over https, and never along a redirect.
    for bad in ["http://den.example.com", "http://127.0.0.1:80@evil.example", "http://localhost.evil.example:80", "ftp://x"] {
        let (good, said) = run(bad, ".", &["login"], "den_good\n", None);
        assert!(!good && said.contains("isn't https"), "{bad}: {said}");
    }
    let before = seen.lock().unwrap().len();
    let (good, said) = run(&url, ".", &["login"], "den_moved\n", None);
    assert!(!good && said.contains("answers 302"), "{said}");
    assert_eq!(seen.lock().unwrap().len(), before + 1);

    // Another service has no token here, and a mistake in the file doesn't show what's in it.
    let (good, said) = run("http://127.0.0.1:1", ".", &["logout"], "", None);
    assert!(good && said.contains("no token here"), "{said}");
    let (good, said) = run(&url, ".", &["logout"], "", None);
    assert!(good && said.contains("forgot"), "{said}");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("den_good"));

    // Publishing says what is wrong before it proves anything.
    w.package("shape", "1.0.0", F, "");
    let (good, said) = run(&url, "shape", &["publish"], "", None);
    assert!(!good && said.contains("aren't logged in"), "{said}");
    let (good, said) = run(&url, "shape", &["publish"], "", Some("den_bad"));
    assert!(!good && said.contains("This token is wrong"), "{said}");
    w.publish("shapes", "1.0.0", F, "", 30);
    let (good, said) = run(&url, "shape", &["publish"], "", Some("den_good"));
    assert!(!good && said.contains("too much like `shapes`"), "{said}");
    let (good, said) = run(&url, "shape", &["publish", "--unproved"], "", Some("den_good"));
    assert!(!good && said.contains("--to"), "{said}");

    std::fs::write(&file, "x = den_secret").unwrap();
    let (good, said) = run(&url, ".", &["logout"], "", None);
    assert!(!good && said.contains("has a mistake") && !said.contains("den_secret"), "{said}");
}

/// Many repositories have a library at the top, and its parts in folders beside src/.
#[test]
fn a_package_at_the_top_of_a_workspace() {
    let w = World::new();
    w.publish("json", "1.0.0", F, "", 30);
    let top = "[workspace]\nmembers = [\"parts/*\"]\n\n[package]\nname = \"frame\"\nversion = \"0.1.0\"\ndescription = \"Frames\"\nlicense = \"MIT\"\n\n[dependencies]\nfloats = { version = \"0.1.0\", path = \"parts/floats\" }\n";
    let part = |name: &str, more: &str| {
        w.package(&format!("frame/parts/{name}"), "0.1.0", F, "");
        let text = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"Part\"\nlicense = \"MIT\"\n\n{more}\n");
        std::fs::write(w.at(&format!("frame/parts/{name}/rat.toml")), text).unwrap();
    };
    part("floats", "[dependencies]");
    // A whole path to another member leads to the same package as its name does.
    let whole = w.at("frame/parts/floats").display().to_string();
    part("codecs", &format!("[dependencies]\nfloats = {{ version = \"0.1.0\", path = {whole:?} }}"));
    // Its parts can use the one at the top.
    part("tour", "[dependencies]\nframe = { version = \"0.1.0\", path = \"../..\" }\ncodecs = { version = \"0.1.0\", path = \"../codecs\" }");
    w.package("frame", "0.1.0", F, "");
    std::fs::write(w.at("frame/rat.toml"), top).unwrap();
    w.ok("frame", &["lock"]);
    let lock = w.lock("frame");
    assert!(lock.contains("members = [\"frame\", \"codecs\", \"floats\", \"tour\"]") && lock.contains("source = \"path:\"\n"), "{lock}");
    assert!(!lock.contains(&*w.dir.path().to_string_lossy()), "{lock}");
    assert!(w.ok("frame/parts/tour", &["why", "floats"]).contains("tour → frame 0.1.0 → floats 0.1.0"));

    // At the top a command is about all, and one that needs a single package takes the one that is there.
    w.ok("frame", &["add", "json", "--grant", "unproved"]);
    let now = std::fs::read_to_string(w.at("frame/rat.toml")).unwrap();
    assert!(
        now.contains("json = [\"unproved\"]")
            && now.contains("path = \"parts/floats\" }\njson = \"1.0.0\"")
            && now.contains("members = [\"parts/*\"]"),
        "{now}"
    );
    w.ok("frame", &["remove", "json"]);
    w.ok("frame", &["add", "-p", "tour", "json", "--grant", "unproved"]);
    w.ok("frame", &["remove", "-p", "tour", "json"]);
    assert!(std::fs::read_to_string(w.at("frame/rat.toml")).unwrap().starts_with(top));

    // All of it goes out, with what others use first. What the den gets says nothing of the workspace.
    std::fs::create_dir(w.at("den/owners")).unwrap();
    std::fs::write(w.at("den/owners/codecs.json"), "{}").unwrap();
    let said = w.ok("frame", &["publish", "--to", "../den", "--unproved"]);
    let order: Vec<_> = ["floats", "frame", "codecs", "tour"].iter().map(|n| said.find(&format!("{n} 0.1.0 is in the den")).unwrap()).collect();
    assert!(order[0] < order[1] && order[0] < order[2] && order[1] < order[3] && order[2] < order[3], "{said}");
    let names = said.split("for name in ").nth(1).unwrap().split(';').next().unwrap();
    let names: std::collections::BTreeSet<_> = names.split(' ').collect();
    assert_eq!(names, ["floats", "frame", "tour"].into(), "{said}");
    assert_eq!(said.matches("open a pull request").count(), 1, "{said}");
    w.ok(".", &["den", "check", "den"]);
    w.sign();
    w.package("user", "0.1.0", F, "");
    w.ok("user", &["add", "frame", "floats", "--grant", "unproved"]);
    w.ok("user", &["vendor"]);
    let theirs = std::fs::read_to_string(w.at("user/vendor/frame/rat.toml")).unwrap();
    assert!(!theirs.contains("workspace") && theirs.contains("floats = \"^0.1.0\""), "{theirs}");
    assert!(!w.at("user/vendor/frame/parts").exists());
    let again = w.ok("frame", &["publish", "--to", "../den", "--unproved"]);
    assert!(again.contains("tour 0.1.0 is in the den already") && !again.contains("pull request"), "{again}");

    // Bazel's files, where the top has both parts.
    w.ok("frame", &["bazel"]);
    let build = |folder: &str| std::fs::read_to_string(w.at(folder).join("BUILD.bazel")).unwrap();
    assert!(build("frame").contains("@scutes//frame:defs.bzl") && build("frame/parts/tour").contains("@scutes//tour:defs.bzl"));
    w.ok("frame/parts/tour", &["bazel", "--check"]);

    // A new package joins the list. One in the top's own src/ would be in two packages.
    w.ok("frame", &["new", "extra"]);
    assert!(std::fs::read_to_string(w.at("frame/rat.toml")).unwrap().contains("members = [\"parts/*\", \"extra\"]"));
    w.fails("frame", &["new", "frame"], "has a package called `frame`, in the folder at the top");
    std::fs::write(w.at("frame/rat.toml"), top.replace("parts/*", "src/deep")).unwrap();
    w.fails("frame", &["lock"], "inside the package at the top");
    std::fs::write(w.at("frame/rat.toml"), "[workspace]\nmembers = []\n\n[dependencies]\njson = \"1\"\n").unwrap();
    w.fails("frame", &["lock"], "there is no [package]");
}

/// A den that was made by hand could hold one, and rat 0.2.0 can't read that.
#[test]
fn a_published_package_lists_no_others() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let place = w.at("den/pkg/base/1.0.0.tar.gz");
    let place = if place.exists() { place } else { find(&w.at("den/pkg"), "gz") };
    let mut old = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(&place).unwrap()));
    let mut new = tar::Builder::new(flate2::write::GzEncoder::new(vec![], Default::default()));
    for entry in old.entries().unwrap() {
        let mut entry = entry.unwrap();
        let (mut header, path, mut bytes) = (entry.header().clone(), entry.path().unwrap().into_owned(), vec![]);
        entry.read_to_end(&mut bytes).unwrap();
        if path.ends_with("rat.toml") {
            bytes.extend(b"\n[workspace]\nmembers = []\n");
        }
        header.set_size(bytes.len() as u64);
        new.append_data(&mut header, path, &bytes[..]).unwrap();
    }
    let bytes = new.into_inner().unwrap().finish().unwrap();
    std::fs::write(&place, &bytes).unwrap();
    let hash: String = <sha2::Sha256 as sha2::Digest>::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    w.edit("base", |index| index["versions"][0]["sha256"] = hash.into());
    std::fs::remove_file(w.at("den/den.json")).unwrap();
    std::fs::remove_file(w.at("den/den.signed")).unwrap();
    w.fails(".", &["den", "check", "den"], "lists other packages");
}

fn find(dir: &Path, end: &str) -> PathBuf {
    let mut open = vec![dir.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            match entry.path() {
                p if p.is_dir() => open.push(p),
                p if p.extension().is_some_and(|e| e == end) => return p,
                _ => {}
            }
        }
    }
    panic!("no .{end}");
}

/// A long download can break in the middle. rat gets it again, and gives up in the end.
#[test]
fn a_connection_that_breaks() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let run = |whole_from: usize| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let folder = w.at("den");
        std::thread::spawn(move || {
            for (n, mut stream) in listener.incoming().flatten().enumerate() {
                let mut request = [0; 4096];
                let size = stream.read(&mut request).unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..size]).split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                let (status, body) = std::fs::read(folder.join(path)).map_or(("404 Not Found", vec![]), |b| ("200 OK", b));
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = stream.write_all(if n < whole_from { &body[..body.len() / 2] } else { &body });
            }
        });
        w.package("app", "0.1.0", F, "");
        let _ = std::fs::remove_file(w.at("app/rat.lock"));
        let _ = std::fs::remove_dir_all(w.at("cache"));
        w.rat_at(&url, "app", &["add", "base", "--grant", "unproved"])
    };
    let (good, said) = run(2);
    assert!(good && said.contains("+ base 1.0.0") && said.matches("the connection broke").count() == 2, "{said}");
    let (good, said) = run(usize::MAX);
    assert!(!good && said.matches("the connection broke").count() == 3 && said.contains("can't get"), "{said}");
}

/// The files of a zip that isn't compressed, by the list at its end.
fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let half = |at: usize| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) as usize;
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let end = bytes.len() - 22;
    assert_eq!((&bytes[end..end + 4], word(end + 16) + word(end + 12)), (&b"PK\x05\x06"[..], end));
    let (mut at, mut files) = (word(end + 16), vec![]);
    for _ in 0..half(end + 10) {
        let (size, long, from) = (word(at + 24), half(at + 28), word(at + 42));
        let name = String::from_utf8(bytes[at + 46..at + 46 + long].to_vec()).unwrap();
        assert_eq!((half(at + 10), word(at + 20), &bytes[from..from + 4]), (0, size, &b"PK\x03\x04"[..]));
        assert_eq!((word(from + 14), &bytes[from + 30..from + 30 + long]), (word(at + 16), name.as_bytes()));
        files.push((name, bytes[from + 30 + long..from + 30 + long + size].to_vec()));
        at += 46 + long;
    }
    files
}

#[test]
fn an_index_for_cargo_rattle() {
    let w = World::new();
    fn index<'a>(args: &[&'a str]) -> Vec<&'a str> {
        [&["den", "index", "den"], args].concat()
    }
    let read = |path: &str| std::fs::read_to_string(w.at("den/rattle-index").join(path)).unwrap();
    let lines = |name: &str| -> Vec<Value> {
        read(&format!("packages/{}/{name}.json", &name[..2])).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    };
    let proved = |name: &str, with: &[(&str, &str)]| {
        let with: Value = with.iter().map(|(n, v)| (n.to_string(), Value::from(*v))).collect::<serde_json::Map<_, _>>().into();
        w.edit(name, |index| {
            for release in index["versions"].as_array_mut().unwrap() {
                release["proof"] = serde_json::json!({"by": "publisher", "rattle": "a".repeat(40), "with": with});
            }
        });
        w.sign();
    };
    w.publish("part", "1.0.0", F, "", 30);
    w.publish("part", "1.1.0", F, "", 29);
    w.publish("whole", "1.0.0", F, "part = \"1\"\n[grants]\npart = [\"unproved\"]", 28);
    // Without an index nothing changes in a den.
    w.ok(".", &["den", "site", "den"]);
    assert!(!w.at("den/rattle-index").exists());
    w.fails(".", &index(&["part"]), "can't list part 1.1.0: nobody has proved it");
    proved("part", &[]);
    proved("whole", &[("part", "1.1.0")]);
    w.fails(".", &index(&["whole"]), "whole 1.0.0 needs part ^1, which isn't in the index");
    w.fails(".", &index(&["part", "nothing"]), "the den has no `nothing`");
    w.fails(".", &index(&["part@3.0.0"]), "the den has no part 3.0.0");
    w.fails(".", &index(&["part", "--url", "http://den.example.com"]), "isn't an address");
    w.fails(".", &index(&["part", "--owner", "someone"]), "--owner is a GitHub account");
    assert!(!w.at("den/rattle-index").exists(), "a refusal leaves nothing behind");

    // What another needs goes first, and it asks for the version that it was proved with.
    let said = w.ok(".", &index(&["whole", "part@1.0.0"]));
    assert!(said.contains("Listed part 1.0.0\nListed whole 1.0.0"), "{said}");
    assert_eq!(lines("whole")[1]["requires"]["part"], "1.0.0", "1.1.0 isn't there");
    w.ok(".", &index(&["part"]));
    assert!(w.ok(".", &index(&["part", "whole"])).contains("has them already"));
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den"]);
    copy(&w.at("den"), &w.at("before"));

    let part = lines("part");
    assert_eq!(part[0], serde_json::json!({"t": "owners", "github": [{"id": 276401898, "login": "querygraph"}]}));
    assert_eq!(part.iter().skip(1).map(|l| l["vers"].as_str().unwrap()).collect::<Vec<_>>(), ["1.0.0", "1.1.0"]);
    let start = "{\"t\":\"version\",\"vers\":\"1.0.0\",\"url\":\"https://den.rattle.fast/rattle-index/archives/part/part-1.0.0.zip\",\"sha256\":\"";
    assert!(read("packages/pa/part.json").lines().nth(1).unwrap().starts_with(start));
    let bytes = std::fs::read(w.at("den/rattle-index/archives/whole/whole-1.0.0.zip")).unwrap();
    assert_eq!(lines("whole")[1]["size"], bytes.len());
    let files = unzip(&bytes);
    assert_eq!(
        files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["whole-1.0.0/LICENSE", "whole-1.0.0/Rattle.json", "whole-1.0.0/src/lib.rt"]
    );
    assert_eq!(files[2].1, F.as_bytes());
    let about: Value = serde_json::from_slice(&files[1].1).unwrap();
    let want = serde_json::json!({
        "name": "whole", "version": "1.0.0", "rattle": "a".repeat(40), "requires": {"part": "1.0.0"},
        "crates": {"whole": {"path": ".", "deps": ["std", "part"]}},
    });
    assert_eq!(about, want);
    let found: Value = serde_json::from_str(&read("search.json")).unwrap();
    assert_eq!(found[0], serde_json::json!({"name": "part", "version": "1.1.0", "yanked": false, "description": "About part"}));
    assert_eq!((read("config.json").as_str(), read("hosts.txt").as_str()), ("{\"schema\":1}\n", "den.rattle.fast\n"));
    let page = std::fs::read_to_string(w.at("den/p/whole.html")).unwrap();
    let at = "https://den.rattle.fast/rattle-index/";
    let how = format!("</code>:</p>\n<pre>cargo rattle add whole --index {at}\ncargo rattle update --index {at}</pre>");
    assert!(page.contains(&how), "{page}");
    assert!(std::fs::read_to_string(w.at("den/p/part.html")).unwrap().contains(&format!("<pre>cargo rattle add part --index {at}</pre>")));

    // A yank in the den is one there too, once the den is signed.
    w.ok(".", &["den", "yank", "den", "part", "1.1.0", "Counts\nwrong"]);
    w.fails(".", &["den", "check", "den"], "doesn't say rightly whether it is yanked");
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert_eq!(lines("part")[3], serde_json::json!({"t": "yank", "vers": "1.1.0", "reason": "Counts wrong"}));
    assert_eq!(serde_json::from_str::<Value>(&read("search.json")).unwrap()[0]["version"], "1.0.0");
    w.fails(".", &index(&["part@1.1.0"]), "part 1.1.0 is yanked");

    // A page says so if the index has an older version than the den.
    w.publish("whole", "1.0.1", "pub fn f(n: u8) -> u8 { n + 0 }", "part = \"1\"\n[grants]\npart = [\"unproved\"]", 1);
    w.ok(".", &["den", "site", "den"]);
    assert!(std::fs::read_to_string(w.at("den/p/whole.html")).unwrap().contains("</code>, which gets version 1.0.0:</p>"));

    // Nothing else gets in, and nothing that was said changes.
    let (file, zip) = (w.at("den/rattle-index/packages/wh/whole.json"), w.at("den/rattle-index/archives/whole/whole-1.0.0.zip"));
    let refused = |path: &Path, bytes: &[u8], why: &str| {
        let old = std::fs::read(path).ok();
        std::fs::write(path, bytes).unwrap();
        w.fails(".", &["den", "check", "den", "--base", "before"], why);
        old.map_or_else(|| std::fs::remove_file(path), |old| std::fs::write(path, old)).unwrap();
    };
    let text = std::fs::read_to_string(&file).unwrap();
    refused(&zip, &[&bytes[..], b"x"].concat(), "whole 1.0.0 in rattle-index isn't what the den's release gives");
    refused(&file, text.replace("About whole", "About it").as_bytes(), "isn't what the den's release gives");
    refused(&file, text.replace("\"part\":\"1.0.0\"", "\"part\":\"1.2.0\"").as_bytes(), "asks for other packages");
    refused(&file, text.replace("276401898", "1").as_bytes(), "it may only grow");
    refused(&file, (text.clone() + "{\"t\":\"unyank\",\"vers\":\"1.0.0\"}\n").as_bytes(), "line 3 is none that rat writes");
    refused(&w.at("den/rattle-index/search.json"), b"[]\n", "isn't up to date");
    refused(&w.at("den/rattle-index/odd.txt"), b"", "rattle-index/odd.txt doesn't belong there");
    w.ok(".", &["den", "check", "den", "--base", "before"]);
}

/// A check of Rattle's own as `rat den reprove` writes it, which would need Docker.
fn checked(w: &World, name: &str, version: &str, with: Value, why: &str, at: u64) {
    let path = w.at("den/assets/proofs.json");
    let mut all: Value = std::fs::read(&path).map_or(serde_json::json!({"packages": {}}), |b| serde_json::from_slice(&b).unwrap());
    let mut check = serde_json::json!({
        "version": version, "prover": {"name": "Rattle", "version": "a".repeat(40)}, "with": with,
        "result": if why.is_empty() { "proved" } else { "failed" }, "first": at, "last": at, "runs": 1
    });
    if !why.is_empty() {
        check["why"] = why.into();
    }
    let list = &mut all["packages"][name];
    if list.is_null() {
        *list = Value::Array(vec![]);
    }
    list.as_array_mut().unwrap().push(check);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(&all).unwrap()).unwrap();
}

#[test]
fn a_den_remembers_every_proof() {
    let w = World::new();
    let read = |path: &str| std::fs::read_to_string(w.at(path)).unwrap();
    w.publish("base", "1.0.0", F, "", 30);
    w.publish("top", "1.0.0", F, "base = \"1\"\n[grants]\nbase = [\"io\", \"unproved\"]", 20);
    w.edit("top", |i| i["versions"][0]["proof"] = serde_json::json!({"by": "publisher", "rattle": "a", "with": {"base": "1.0.0"}}));
    w.ok(".", &["den", "site", "den"]);
    // A den that proved nothing again claims nothing.
    assert!(!read("den/index.html").contains("Continuous Proving") && !w.at("den/assets/proving.html").exists());
    w.sign();
    copy(&w.at("den"), &w.at("before"));

    let day = 1_800_000_000;
    checked(&w, "top", "1.0.0", serde_json::json!({"base": "1.0.0"}), "", day);
    w.ok(".", &["den", "site", "den"]);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert!(
        read("den/index.html")
            .contains("Last proved again on 2027-01-15, from nothing and with the newest versions below: 1 of 1 scute release passed.")
    );
    assert!(read("den/p/top.html").contains("Proved by the den</span> with Rattle aaaaaaaaa, last on 2027-01-15"));
    assert!(read("den/p/top.svg").contains("proved</text>") && !read("den/p/top.svg").contains("not proved"));
    assert!(w.ok(".", &["info", "top"]).contains("2027-01-15: proved again with Rattle aaaaaaaaa, base 1.0.0"));
    granted(&w, &["base", "top"], "top = \"1\"");
    w.ok("app", &["lock"]);
    assert!(w.ok("app", &["audit"]).contains("proved again on 2027-01-15 with these versions"));

    // A newer version below breaks it, and every place says so. The project that has the old one stays as it is.
    copy(&w.at("den"), &w.at("good"));
    w.publish("base", "1.0.1", &format!("{F} fn helper() {{}}"), "", 1);
    checked(&w, "top", "1.0.0", serde_json::json!({"base": "1.0.1"}), "error: <no> proof", day + 2 * DAY);
    w.ok(".", &["den", "site", "den"]);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "good"]);
    let (front, own) = (read("den/index.html"), read("den/p/top.html"));
    assert!(front.contains("0 of 1 scute release passed, 1 failed.") && front.contains("Not proved any more"), "{front}");
    assert!(front.contains("rat</a>. The white paper <a href=\"https://firstpair.org/books/continuous-proving/\">Continuous Proving</a>"), "{front}");
    assert!(own.contains("Not proved any more</span>: it failed on 2027-01-17") && own.contains("error: &lt;no&gt; proof"), "{own}");
    assert!(own.contains("Proved</span> 2027-01-15, with Rattle aaaaaaaaa, base 1.0.0"), "the older check stays on the page");
    assert!(read("den/p/top.svg").contains("not proved"));
    let status: Value = serde_json::from_str(&read("den/assets/status.json")).unwrap();
    assert_eq!((&status["proving"]["failed"], &status["scutes_proved"]), (&1.into(), &0.into()));
    let said = w.ok("app", &["audit"]);
    assert!(said.contains("not proved any more: the den's run of 2027-01-17 failed with Rattle aaaaaaaaa, base 1.0.1. error: <no> proof"), "{said}");
    let said: Value = serde_json::from_str(&w.ok(".", &["info", "top", "--json"])).unwrap();
    assert_eq!((said["name"].as_str(), said["checks"].as_array().unwrap().len()), (Some("top"), 2));
    assert!(w.ok(".", &["den", "history"]).contains('1'));

    // Nobody can take the failure back, or the whole record. A client that saw it notices as well.
    copy(&w.at("den"), &w.at("bad"));
    let path = w.at("bad/assets/proofs.json");
    let mut all: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    all["packages"]["top"].as_array_mut().unwrap().pop();
    std::fs::write(&path, serde_json::to_vec_pretty(&all).unwrap()).unwrap();
    w.ok(".", &["den", "sign", "bad", "--key", "den.key"]);
    w.fails(".", &["den", "check", "bad", "--base", "den"], "a check of top 1.0.0 is gone");
    let bad = w.at("bad").to_str().unwrap().to_string();
    let (good, said) = w.rat_at(&bad, ".", &["den", "history"]);
    assert!(!good && said.contains("a check of top 1.0.0 is gone"), "{said}");
    std::fs::remove_file(&path).unwrap();
    w.ok(".", &["den", "sign", "bad", "--key", "den.key"]);
    let (good, said) = w.rat_at(&bad, ".", &["info", "top"]);
    assert!(!good && said.contains("no longer has its record of proofs"), "{said}");
}

#[test]
fn other_provers_have_a_say() {
    let w = World::new();
    w.publish("top", "1.0.0", F, "", 20);
    let given = |change: &dyn Fn(&mut Value)| {
        let mut one = serde_json::json!({"name": "top", "version": "1.0.0", "prover": {"name": "Lean", "version": "4.30"}, "result": "proved", "at": 1_800_000_000});
        change(&mut one);
        std::fs::write(w.at("results.json"), Value::Array(vec![one]).to_string()).unwrap();
    };
    let record = ["den", "record", "den", "results.json"];
    given(&|_| ());
    w.ok(".", &record);
    given(&|r| r["at"] = 1_800_100_000.into());
    w.ok(".", &record);
    w.sign();
    assert!(w.ok(".", &["info", "top"]).contains("2027-01-15 to 2027-01-16, 2 runs: proved again with Lean 4.30"));
    type Change<'a> = &'a dyn Fn(&mut Value);
    let bad: [(Change, &str); 7] = [
        (&|r| r["at"] = 5.into(), "has a later check"),
        (&|r| (r["at"], r["version"]) = (1_800_200_000.into(), "2.0.0".into()), "is about a release that the den doesn't have"),
        (&|r| (r["at"], r["name"]) = (1_800_200_000.into(), "other".into()), "which the den doesn't have"),
        (&|r| (r["at"], r["result"]) = (1_800_200_000.into(), "failed".into()), "has to say why"),
        (&|r| (r["at"], r["with"]) = (1_800_200_000.into(), serde_json::json!({"gone": "1.0.0"})), "was made with gone 1.0.0"),
        (&|r| r["prover"]["name"] = "Rattle".into(), "come from `rat den reprove`"),
        (&|r| r["prover"]["name"] = "a\nb".into(), "words that don't belong there"),
    ];
    let before = std::fs::read(w.at("den/assets/proofs.json")).unwrap();
    for (change, why) in bad {
        given(change);
        w.fails(".", &record, why);
    }
    assert_eq!(std::fs::read(w.at("den/assets/proofs.json")).unwrap(), before, "what is refused leaves the record alone");
}

/// What the checks of a Blood release leave, for a package with these files: a report, and a bundle with one commit.
fn blood_release(w: &World, version: &str, change: impl FnOnce(&mut Value)) -> String {
    let (name, tag) = (format!("checked-{version}"), format!("v{version}"));
    let dir = w.at(&name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let manifest = format!("package {{\n  name: \"ferry\"\n  version: \"{version}\"\n  caps: []\n}}\n");
    for (path, text) in [("package.blood", manifest.as_str()), ("LICENSE", "MIT"), ("src/ferry.blood", version)] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"];
        let done = Command::new("git").args(who).args(args).current_dir(&dir).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["add", "package.blood", "LICENSE", "src"]);
    git(&["commit", "-q", "-m", &tag]);
    git(&["tag", &tag]);
    git(&["bundle", "create", "-q", "source.bundle", &format!("refs/tags/{tag}")]);
    let run = serde_json::json!({"picked": 3, "passed": 3});
    let mut report = serde_json::json!({
        "name": "ferry", "version": version, "tag": tag, "commit": git(&["rev-parse", "HEAD"]), "hash": format!("blake3:{}", "b".repeat(64)),
        "author_url": "https://example.com/ferry.git", "author_commit": "c".repeat(40), "caps": [], "ffi": false, "summary": "Boats <and> seats",
        "compiler": "blood 0.0.24 (x)", "api": ["fn board()"], "tests": {"native": run, "vm": run},
        "safety": {"proved": 4, "total": 5, "at_run_time": ["src/ferry.blood:1"]}, "contracts": [{"name": "board", "requires": 1, "ensures": 2}]
    });
    change(&mut report);
    std::fs::write(dir.join("report.json"), report.to_string()).unwrap();
    name
}

#[test]
fn a_program_gets_only_files() {
    let w = World::new();
    w.ok(".", &["new", "reader", "--bin"]);
    for folder in ["a", "b"] {
        std::fs::create_dir(w.at(folder)).unwrap();
        std::fs::write(w.at(folder).join("data"), folder).unwrap();
    }
    // It says so before it compiles anything, so this needs no Docker.
    for (with, why) in [
        (vec!["../a/data", "../b/data"], "two of the files are called data"),
        (vec!["../a"], "`--with` takes files, and ../a isn't one"),
        (vec!["../none"], "can't read ../none"),
    ] {
        let args: Vec<&str> = ["run", "--with"].into_iter().chain(with).collect();
        w.fails("reader", &args, why);
    }
}

#[test]
fn two_languages_in_one_den() {
    let w = World::new();
    w.publish("ferry", "0.1.0", F, "", 9);
    assert!(!std::fs::read_to_string(w.at("den/den.json")).unwrap().contains("blood"), "a den for one language looks as before");
    let take = |folder: &str| w.rat(".", &["den", "blood", "den", folder]);

    // The same name in both languages, on one list.
    let first = blood_release(&w, "0.1.0", |_| ());
    let (good, said) = take(&first);
    assert!(good && said.contains("Took in the Blood package ferry 0.1.0"), "{said}");
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den"]);
    copy(&w.at("den"), &w.at("before"));
    assert_eq!(w.ok(".", &["search", "ferry"]), "ferry 0.1.0  About ferry\nblood:ferry 0.1.0  Boats <and> seats\n");
    let said = w.ok(".", &["info", "blood:ferry"]);
    assert!(said.contains("blood pkg add https://den.blood.fast/ferry.git --name ferry --tag v0.1.0 --hash blake3:bbbb"), "{said}");
    w.package("app", "0.1.0", F, "");
    w.fails("app", &["add", "blood:ferry"], "is a Blood package");
    let page = std::fs::read_to_string(w.at("den/blood/p/ferry.html")).unwrap();
    assert!(page.contains("Boats &lt;and&gt; seats") && page.contains("Blood proved 4 of 5 overflow and bounds checks in advance"), "{page}");
    let front = |path: &str| std::fs::read_to_string(w.at(path)).unwrap();
    assert!(front("den/index.html").contains("Show the Blood packages") && front("den/blood/index.html").contains("Show the Rattle packages"));
    assert!(front("den/blood/index.html").contains("rat</a>. The white paper <a href=\"https://firstpair.org/books/continuous-proving/\">"));

    // Git reads it from a plain web server, with no Git there.
    let (at, missing) = serve_and_note(w.at("den"));
    let done = Command::new("git")
        .args(["clone", "-q", "--branch", "v0.1.0", &format!("{at}/blood/git/ferry.git"), "cloned"])
        .current_dir(w.at("."))
        .output();
    let done = done.unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(std::fs::read_to_string(w.at("cloned/src/ferry.blood")).unwrap(), "0.1.0");
    // Apple's Git can hang on a compressed "not found", so it has to find whatever it asks for.
    assert!(missing.lock().unwrap().is_empty(), "{missing:?}");

    // A den can't forget it, and rat refuses a list without it.
    copy(&w.at("den"), &w.at("lost"));
    std::fs::remove_file(w.at("lost/blood/index/ferry.json")).unwrap();
    w.ok(".", &["den", "sign", "lost", "--key", "den.key"]);
    w.fails(".", &["den", "check", "lost", "--base", "before"], "never forgets a package");
    let (good, said) = w.rat_at(w.at("lost").to_str().unwrap(), ".", &["search", "ferry"]);
    assert!(!good && said.contains("no longer has the Blood package `ferry`"), "{said}");

    // The den's rules for the next release.
    let refused = |version: &str, why: &str, change: fn(&mut Value)| {
        let folder = blood_release(&w, version, change);
        let (good, said) = take(&folder);
        std::fs::remove_dir_all(w.at(&folder)).unwrap();
        assert!(!good && said.contains(why), "{version} should say `{why}`\n{said}");
    };
    std::fs::remove_dir_all(w.at(&first)).unwrap();
    refused("0.1.0", "isn't newer", |_| ());
    refused("0.1.1", "breaks something", |r| r["api"] = serde_json::json!(["fn leave()"]));
    refused("0.1.1", "comes from", |r| r["author_url"] = "https://example.com/other.git".into());
    refused("0.1.1", "asks for Net, ffi", |r| (r["caps"], r["ffi"]) = (serde_json::json!(["Net"]), true.into()));
    refused("0.1.1", "one commit", |r| r["commit"] = "d".repeat(40).into());
    refused("0.1.1", "another name", |r| r["name"] = "other_boat".into());
    w.ok(".", &["den", "check", "den", "--base", "before"]);

    let next = blood_release(&w, "0.1.1", |r| r["caps"] = serde_json::json!(["Net"]));
    w.ok(".", &["den", "blood", "den", &next, "--approve", "Net"]);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert!(w.ok(".", &["info", "blood:ferry"]).contains("--caps Net"));
    // A new release adds files to the repository. The old ones stay as they were.
    let (old, mut kept) = (w.at("before/blood/git/ferry.git/objects"), 0);
    for folder in std::fs::read_dir(&old).unwrap().flatten().filter(|f| f.file_name().len() == 2) {
        for entry in std::fs::read_dir(folder.path()).unwrap().flatten() {
            let now = w.at("den/blood/git/ferry.git/objects").join(folder.file_name()).join(entry.file_name());
            assert_eq!(std::fs::read(entry.path()).unwrap(), std::fs::read(now).unwrap());
            kept += 1;
        }
    }
    assert!(kept >= 5, "a commit, two trees and at least two files, not {kept}");

    // A contract that goes away waits for a person, whatever the number says.
    let weaker = blood_release(&w, "0.2.0", |r| (r["caps"], r["contracts"]) = (serde_json::json!(["Net"]), serde_json::json!([])));
    let (good, said) = take(&weaker);
    assert!(!good && said.contains("3 contracts of board") && said.contains("--approve contracts"), "{said}");
    std::fs::remove_dir_all(w.at(&weaker)).unwrap();

    // A newer Blood counts again, about the same files.
    let again = |change: &dyn Fn(&mut Value)| {
        let mut report: Value = serde_json::from_slice(&std::fs::read(w.at(&next).join("report.json")).unwrap()).unwrap();
        change(&mut report);
        std::fs::create_dir_all(w.at("again")).unwrap();
        std::fs::write(w.at("again/report.json"), report.to_string()).unwrap();
        w.rat(".", &["den", "recount", "den", "again"])
    };
    let better = |r: &mut Value| {
        r["compiler"] = "blood 0.0.25 (y)".into();
        r["safety"] = serde_json::json!({"proved": 5, "total": 6, "at_run_time": ["src/ferry.blood:3:4 int_add"], "skipped_functions": 1});
        r["functions"] = serde_json::json!([
            {"name": "ferry.board", "public": true, "proved": 5, "open": []},
            {"name": "ferry.hidden", "public": false, "proved": 0, "open": ["src/ferry.blood:3:4 int_add"]},
            {"name": "ferry.pair", "public": true, "proved": 0, "open": [], "skipped": "generic"},
        ]);
        r["contracts"] = serde_json::json!([{"name": "board", "namespace": "ferry", "requires": 1, "ensures": 0, "said": ["requires a < b"]}]);
    };
    let (good, said) = again(&better);
    assert!(good && said.contains("ferry 0.1.1 with blood 0.0.25: counted"), "{said}");
    let (good, said) = again(&|r| r["commit"] = "d".repeat(40).into());
    assert!(!good && said.contains("other files"), "{said}");
    w.ok(".", &["den", "site", "den"]);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    let page = front("den/blood/p/ferry.html");
    for text in [
        "Function by function",
        "an addition, <code>src/ferry.blood:3:4</code>",
        "requires a &lt; b",
        "with blood 0.0.25",
        "1 function skipped",
        "It skipped 1 function",
    ] {
        assert!(page.contains(text), "no `{text}` in\n{page}");
    }
    copy(&w.at("den"), &w.at("counted"));
    // Or it doesn't accept the package any more, which the page says without losing the count before.
    let (good, said) = again(
        &|r| *r = serde_json::json!({"name": "ferry", "version": "0.1.1", "commit": r["commit"], "hash": r["hash"], "compiler": "blood 0.0.26 (z)", "failed": "syntax <error>"}),
    );
    assert!(good && said.contains("0.0.26: syntax <error>"), "{said}");
    w.ok(".", &["den", "site", "den"]);
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "counted"]);
    // Programs get each count, and a person the last one.
    let (_, said) = w.told(".", &["info", "blood:ferry"]);
    assert_eq!(said["format"], "rat-info-blood-1");
    let counts = said["versions"].as_array().unwrap().last().unwrap()["counts"].as_array().unwrap().clone();
    let of = |n: usize| Value::from(["compiler", "proved", "checks", "skipped_functions"].map(|key| counts[n][key].clone()).to_vec());
    assert_eq!(counts.len(), 3, "{said}");
    assert_eq!(of(0), serde_json::json!(["blood 0.0.24", 4, 5, 0]));
    assert_eq!(of(1), serde_json::json!(["blood 0.0.25", 5, 6, 1]));
    assert!(counts[2]["why"] == "syntax <error>" && counts[2]["proved"].is_null(), "{said}");
    assert!(w.ok(".", &["info", "blood:ferry"]).contains("blood 0.0.26 doesn't accept it any more: syntax <error>"));
    let page = front("den/blood/p/ferry.html");
    assert!(page.contains("blood 0.0.26 doesn’t accept it") && page.contains("syntax &lt;error&gt;") && page.contains("5 of 6"), "{page}");
    // The record can't lose it again, and a report can't change.
    w.fails(".", &["den", "check", "counted", "--base", "den"], "");
    let reports = w.at("den/blood/reports");
    let last = std::fs::read_dir(&reports).unwrap().flatten().find(|f| std::fs::read_to_string(f.path()).unwrap().contains("0.0.25")).unwrap().path();
    let was = std::fs::read_to_string(&last).unwrap();
    std::fs::write(&last, was.replace("a < b", "a < c")).unwrap();
    w.fails(".", &["den", "check", "den"], "was changed");
    std::fs::write(&last, was).unwrap();

    // What another prover finds goes into the same record.
    std::fs::write(
        w.at("found.json"),
        r#"[{"name": "blood:ferry", "version": "0.1.1", "prover": {"name": "Blood", "version": "0.0.25"}, "result": "unfinished", "why": "5 of 6 safety checks proved", "at": 1800000000}]"#,
    )
    .unwrap();
    w.ok(".", &["den", "record", "den", "found.json"]);
    w.ok(".", &["den", "yank", "den", "blood:ferry", "0.1.1", "sinks"]);
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert!(front("den/blood/p/ferry.html").contains("5 of 6 safety checks proved"));
    assert!(w.ok(".", &["info", "blood:ferry"]).contains("--tag v0.1.0"));

    // Nothing on this shelf can go or change, and nothing strange is served.
    let path = "den/blood/git/ferry.git/hooks/post-checkout";
    std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
    std::fs::write(w.at(path), "x").unwrap();
    w.fails(".", &["den", "check", "den"], "doesn't belong there");
    std::fs::remove_dir_all(w.at(path).parent().unwrap()).unwrap();
    let index = w.at("den/blood/index/ferry.json");
    let text = std::fs::read_to_string(&index).unwrap();
    std::fs::write(&index, text.replace("Boats", "Ships")).unwrap();
    w.fails(".", &["den", "check", "den"], "says other things than its report");
    std::fs::remove_file(&index).unwrap();
    w.fails(".", &["den", "sign", "den", "--key", "den.key"], "there are checks of `blood:ferry`, which the den doesn't have");
}

/// A worker's output, with inert bytes in place of a JAR and its proof source. Rat only handles the registry here.
fn soundness_release(w: &World) -> Value {
    let dir = w.at("worker/files");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = serde_json::json!({});
    for (file, contents) in [("ferry.jar", "compiled fixture"), ("Model.lean", "model fixture")] {
        std::fs::write(dir.join(file), contents).unwrap();
        files[file] = sha2::Sha256::digest(contents).iter().map(|b| format!("{b:02x}")).collect::<String>().into();
    }
    serde_json::json!({
        "format": "rat-soundness-1", "name": "ferry", "module": "ferry/core", "version": "1.0.0",
        "description": "Last seat", "origin": "https://example.org/ferry", "license": "Apache-2.0",
        "compiler": "Proscala 1", "checker": "Lean 4", "files": files, "tests": 256,
        "claims": [{"name": "exact_fit", "statement": "No seats remain", "scope": "Model of a full boarding", "evidence": "Model.lean"}]
    })
}

#[test]
fn soundness_separate_name_signed_fetch_and_rechecks() {
    let w = World::new();
    w.publish("ferry", "1.0.0", F, "", 1);
    let save = |r: &Value| std::fs::write(w.at("worker/report.json"), r.to_string()).unwrap();
    let mut report = soundness_release(&w);
    save(&report);
    w.ok(".", &["den", "soundness", "den", "worker"]);
    assert!(!w.ok(".", &["search", "ferry"]).contains("soundness:"), "a reader still sees the previous signed list");
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    assert_eq!(w.ok(".", &["search", "ferry"]), "ferry 1.0.0  About ferry\nsoundness:ferry 1.0.0  Last seat\n");
    assert_eq!(w.ok(".", &["search", "soundness:ferry"]), "soundness:ferry 1.0.0  Last seat\n");
    let info = ["info", "soundness:ferry"];
    w.fails(".", &["info", "soundness:ferry", "--functions"], "model claims");
    let (status, first) = w.told(".", &info);
    assert_eq!(status, 0);
    assert_eq!(first["format"], "rat-info-soundness-1");
    assert_eq!(first["proof_scope"], "model");
    assert_eq!(first["latest_report"], report);
    assert_eq!(first["versions"][0]["counts"], serde_json::json!([]));

    // Change a file before it has ever been fetched. No partial module should be left for the caller.
    let jar = w.at("den/soundness/pkg/ferry/1.0.0/ferry.jar");
    let fetch = ["soundness", "fetch", "soundness:ferry", "--version", "1.0.0", "--out", "got"];
    std::fs::write(&jar, "changed").unwrap();
    w.fails(".", &fetch, "isn't what was signed");
    assert!(!w.at("got").exists());
    w.fails(".", &["den", "check", "den"], "differs from the Soundness report");
    std::fs::copy(w.at("worker/files/ferry.jar"), &jar).unwrap();
    w.ok(".", &fetch);
    w.fails(".", &fetch, "already exists");
    w.ok(".", &["soundness", "fetch", "soundness:ferry", "--out", "offline", "--offline"]);
    for path in ["report.json", "files/ferry.jar", "files/Model.lean"] {
        let original = std::fs::read(w.at("worker").join(path)).unwrap();
        for dir in ["got", "offline"] {
            assert_eq!(original, std::fs::read(w.at(dir).join(path)).unwrap());
        }
    }

    // Each observation is about the original files. A failed one doesn't erase the last good report.
    let recount = ["den", "recount", "den", "worker"];
    let mut unknown = report.clone();
    unknown["format"] = "rat-soundness-2".into();
    save(&unknown);
    w.fails(".", &recount, "expected rat-soundness-1");
    let mut changed = report.clone();
    changed["files"]["ferry.jar"] = "0".repeat(64).into();
    save(&changed);
    w.fails(".", &recount, "other files");
    report["checker"] = "Lean 5".into();
    save(&report);
    w.ok(".", &recount);
    w.ok(".", &recount);
    assert_eq!(w.told(".", &info).1, first);
    save(&serde_json::json!({
        "format": "rat-soundness-1", "name": "ferry", "module": "ferry/core", "version": "1.0.0",
        "origin": report["origin"], "files": report["files"], "compiler": "Lean 6",
        "with": {"proscala":"Proscala 2"}, "failed": "timeout"
    }));
    w.ok(".", &recount);
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    let (_, now) = w.told(".", &info);
    let counts = now["versions"][0]["counts"].as_array().unwrap();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts[0]["runs"], 2);
    assert_eq!(counts[0]["compiler"], "Lean 5");
    assert_eq!(counts[0]["on"], "Proscala 1");
    assert_eq!(counts[1]["why"], "timeout");
    assert!(counts[1]["report"].is_null());
    assert_eq!(now["versions"][0]["report"], first["versions"][0]["report"]);
    assert_eq!(now["latest_report"], report);
}

#[test]
fn soundness_intake_binds_evidence_and_holds_a_lost_claim() {
    let w = World::new();
    let take = ["den", "soundness", "den", "worker"];
    let save = |r: &Value| std::fs::write(w.at("worker/report.json"), r.to_string()).unwrap();
    let mut report = soundness_release(&w);
    let mut bad = report.clone();
    bad["claims"][0]["evidence"] = "missing.lean".into();
    save(&bad);
    w.fails(".", &take, "no evidence file");
    save(&report);
    let extra = w.at("worker/files/unlisted");
    std::fs::write(&extra, "extra").unwrap();
    w.fails(".", &take, "unlisted files");
    assert!(!w.at("den/soundness/pkg/ferry").exists());
    std::fs::remove_file(extra).unwrap();
    w.ok(".", &take);
    w.fails(".", &take, "isn't newer");
    report["version"] = "2.0.0".into();
    report["claims"] = serde_json::json!([]);
    save(&report);
    assert!(w.fails(".", &take, "--approve contracts").contains("exact_fit"));
    assert!(!w.at("den/soundness/pkg/ferry/2.0.0").exists());
    w.ok(".", &["den", "soundness", "den", "worker", "--approve", "contracts"]);
    w.sign();
    let (_, said) = w.told(".", &["info", "soundness:ferry"]);
    assert_eq!(said["latest_report"]["claims"], serde_json::json!([]));
    assert_eq!(said["versions"].as_array().unwrap().len(), 2);
    w.ok(".", &["den", "yank", "den", "soundness:ferry", "2.0.0", "missing claim"]);
    w.sign();
    w.fails(".", &["soundness", "fetch", "soundness:ferry", "--version", "2.0.0", "--out", "yanked"], "was yanked");
    let (_, reverted) = w.told(".", &["info", "soundness:ferry"]);
    assert_eq!(reverted["latest_report"]["version"], "1.0.0");
}

/// What the checks of an OCaml package leave: the report, and what the den serves to opam.
fn vox_release(w: &World, name: &str, version: &str, kind: &str, change: impl FnOnce(&mut Value)) -> String {
    let folder = format!("vox-{name}-{version}");
    let dir = w.at(&folder);
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    let archive = format!("the files of {name} {version}").into_bytes();
    let part = format!("{name}-{version}.tar.gz");
    std::fs::write(dir.join("parts").join(&part), &archive).unwrap();
    let hash = |bytes: &[u8]| sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let sha512: String = sha2::Sha512::digest(&archive).iter().map(|b| format!("{b:02x}")).collect();
    let mut report = serde_json::json!({
        "format": "voxie-1", "name": name, "version": version, "kind": kind, "description": "Bytes <and> counts", "license": "MIT",
        "repository": "https://example.com/bytes", "parts": [{"name": part, "sha256": hash(&archive), "sha512": sha512}],
        "tree": "a".repeat(64), "with": {"dune": "3.20.0", "ocaml-variants": "5.4.0+ox", "oxcaml-compiler": "5.4.0-ox9"}, "tests": true,
        "checked": {
            "tool": "vox", "version": "0.8.0", "kernels": ["new", "proved"], "programs": {"antt-core": "b".repeat(64)}, "library": "e".repeat(64), "compiler": "5.4.0+ox", "int": 63,
            "files": {"src/a.ml": "c".repeat(64)}
        },
        "verdicts": {"format": "verdicts-1", "tool": "vox", "unit": name, "functions": [
            {"file": "src/a.ml", "function": "limit", "line": 3, "verdict": "proved", "given": ["requires small"],
             "asked": [{"text": "safe", "verdict": "proved"}, {"text": "ensures correct", "verdict": "proved"}], "why": []},
            {"file": "src/a.ml", "function": "read", "line": 9, "verdict": "unknown", "given": [], "asked": [{"text": "safe", "verdict": "unknown"}],
             "why": [{"cause": "a functor", "message": "Vox can't read <functors>", "file": "src/a.ml", "line": 10}]}
        ]}
    });
    if kind != "as-published" {
        let at = format!("https://den.rattle.fast/vox/parts/{}/{part}", hash(&archive));
        let opam = format!(
            "opam-version: \"2.0\"\nsynopsis: \"Bytes\"\nbuild: [\"dune\" \"build\" \"-p\" name \"-j\" jobs]\nurl {{\n  src: \"{at}\"\n  checksum: [\"sha256={}\" \"sha512={sha512}\"]\n}}\n",
            hash(&archive)
        );
        report["opam"] = hash(opam.as_bytes()).into();
        std::fs::write(dir.join("opam"), opam).unwrap();
    }
    change(&mut report);
    std::fs::write(dir.join("report.json"), report.to_string()).unwrap();
    folder
}

/// The file that opam has for bytes_plus v0.9. A report has to be about the same archive and patches.
fn in_opams_repository(w: &World, sum: &str, more: &str) {
    opam_has(w, "bytes_plus.v0.9", sum, more);
}

fn opam_has(w: &World, title: &str, sum: &str, more: &str) {
    let folder = w.at("opam/packages").join(title.split_once('.').unwrap().0).join(title);
    std::fs::create_dir_all(&folder).unwrap();
    let text = format!("opam-version: \"2.0\"\n{more}\nurl {{\n  src: \"https://example.com/a.tar.gz\"\n  checksum: \"{sum}\"\n}}\n");
    std::fs::write(folder.join("opam"), text).unwrap();
    // The compilers tell the two repositories apart.
    for at in ["opam/packages/ocaml-base-compiler/ocaml-base-compiler.5.4.0", "ox/packages/ocaml-variants/ocaml-variants.5.4.0+ox"] {
        std::fs::create_dir_all(w.at(at)).unwrap();
    }
}

#[test]
fn ocaml_packages_in_the_den() {
    let w = World::new();
    w.publish("ferry", "0.1.0", F, "", 9);
    let ferry = blood_release(&w, "0.1.0", |_| ());
    w.ok(".", &["den", "blood", "den", &ferry]);
    // opam's repository has `bytes_plus`, and OxCaml's has its own changed `re`.
    for at in ["opam/packages/bytes_plus/bytes_plus.v0.9", "opam/packages/re/re.1.14.0", "ox/packages/re/re.1.14.0+ox1"] {
        std::fs::create_dir_all(w.at(at)).unwrap();
    }
    let published = |sum: &str, more: &str| in_opams_repository(&w, sum, more);
    published("sha256=00", "");
    let sha256 = sha2::Sha256::digest("the files of bytes_plus v0.9").iter().map(|b| format!("{b:02x}")).collect::<String>();
    let take = |folder: &str, more: &[&str]| {
        let args = ["den", "opam", "den", folder, "--repository", "opam", "--repository", "ox"];
        w.rat(".", &args.into_iter().chain(more.iter().copied()).collect::<Vec<_>>())
    };
    let refused = |folder: &str, why: &str| {
        let (good, said) = take(folder, &[]);
        assert!(!good && said.contains(why), "{folder}: {said}");
    };

    // One repository alone doesn't know all names.
    for only in ["opam", "ox"] {
        w.fails(".", &["den", "opam", "den", &vox_release(&w, "tally", "1.0", "new", |_| ()), "--repository", only], "and one of OxCaml's");
    }
    // Whose name it is decides what it can be.
    refused(&vox_release(&w, "bytes_plus", "v0.9.1", "new", |_| ()), "`bytes_plus` is taken");
    refused(&vox_release(&w, "tally", "1.0", "as-published", |_| ()), "neither opam's nor OxCaml's repository has `tally`");
    // A new name that looks like one of theirs is for a person to allow.
    let near = vox_release(&w, "bytes_plvs", "1.0", "new", |_| ());
    refused(&near, "`bytes_plvs` looks much like `bytes_plus`, which opam's or OxCaml's repository has. If that is all right, say --approve name");
    refused(
        &vox_release(&w, "re", "1.14.0+vox", "changed", |r| {
            (r["original"], r["changes"]) = ("1.14.0".into(), serde_json::json!([{"file": "re.ml", "why": "a rule"}]))
        }),
        "has its own changed re",
    );
    refused(
        &vox_release(&w, "bytes_plus", "v0.8+vox", "changed", |r| {
            (r["original"], r["changes"]) = ("v0.8".into(), serde_json::json!([{"file": "a.ml", "why": "a rule"}]))
        }),
        "neither opam's nor OxCaml's repository has bytes_plus v0.8, which this is a copy of",
    );
    for (why, change) in [
        ("isn't about OxCaml", &(|r: &mut Value| r["checked"]["compiler"] = "5.4.0".into()) as &dyn Fn(&mut Value)),
        ("ends with +vox", &|r| r["version"] = "1.0+vox".into()),
        ("which programs accepted", &|r| r["checked"]["programs"]["antt-core"] = "?".into()),
        ("which wasn't read", &|r| r["checked"]["files"] = serde_json::json!({"src/b.ml": "c".repeat(64)})),
        ("a test of tally 1.0 fails", &|r| r["tests"] = false.into()),
        ("asks for foreign", &|r| r["foreign"] = serde_json::json!(["src/stubs.c"])),
        ("isn't what the report is about", &|r| r["parts"][0]["sha256"] = "d".repeat(64).into()),
        ("the verdicts in the report", &|r| r["verdicts"]["functions"][0]["verdict"] = "fine".into()),
        ("which oxcaml-compiler it is about", &|r| drop(r["with"].as_object_mut().unwrap().remove("oxcaml-compiler"))),
        ("which oxcaml-compiler it is about", &|r| r["with"]["ocaml-variants"] = "5.2.0+ox".into()),
        ("patches where none belong", &|r| r["patches"] = "\"a.patch\"".into()),
        ("control characters", &|r| r["verdicts"]["functions"][0]["given"][0] = "requires \u{1b}[2J".into()),
        ("more than one line", &|r| r["description"] = "Bytes\n  all of it is proved".into()),
    ] {
        let said = take(&vox_release(&w, "tally", "1.0", "new", change), &[]).1;
        // A part with another hash has another address too, and the opam file is looked at first.
        assert!(said.contains(why) || (why.starts_with("isn't what") && said.contains("has to name the archive")), "{why}: {said}");
    }

    let commands = vox_release(&w, "tally", "1.0", "new", |r| r["commands"] = true.into());
    refused(&commands, "asks for commands");
    assert!(take(&commands, &["--approve", "commands"]).1.contains("don't agree on whether it runs other commands"));

    // Nothing is said about a package that opam builds from something else.
    let plain = "build: [\"dune\" \"build\" \"-p\" name \"-j\" jobs]";
    for (sum, more, why) in [
        ("sha256=00".to_string(), plain.to_string(), "isn't what opam builds from"),
        ("md5=00".into(), plain.into(), "by no hash that tells"),
        (format!("sha256={sha256}"), format!("{plain}\nextra-files: [\"a.patch\" \"md5=00\"]"), "from 2 files, and the report is about 1 file"),
        (format!("sha256={sha256}"), "build: [make]".into(), "whether it runs other commands"),
        (
            format!("sha256={sha256}"),
            format!("{plain}\nextra-sources: [\"https://e.example/dune\" \"sha256=00\"]"),
            "`extra-sources`, which rat doesn't know",
        ),
    ] {
        published(&sum, &more);
        refused(&vox_release(&w, "bytes_plus", "v0.9", "as-published", |_| ()), why);
    }
    refused(&vox_release(&w, "bytes_plus", "v0.8", "as-published", |_| ()), "neither opam's nor OxCaml's repository has bytes_plus v0.8");
    published(&format!("sha256={sha256}"), plain);
    // opam takes what lies in files/ too.
    std::fs::create_dir_all(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files")).unwrap();
    std::fs::write(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files/dune"), "(rule)").unwrap();
    refused(&vox_release(&w, "bytes_plus", "v0.9", "as-published", |_| ()), "has the file files/dune beside the opam file");
    std::fs::remove_dir_all(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files")).unwrap();
    // Which patches opam applies, and how the files beside the archive are called, is part of what was checked.
    let patch: String = sha2::Sha256::digest("a patch").iter().map(|b| format!("{b:02x}")).collect();
    let patched = format!("{plain}\npatches: [\"a.patch\" {{os != \"win32\"}}]\nextra-files: [\"a.patch\" \"sha256={patch}\"]");
    published(&format!("sha256={sha256}"), &patched);
    let with_patch = |name: &str, patches: &str| {
        vox_release(&w, "bytes_plus", "v0.9", "as-published", |r| {
            let sha512: String = sha2::Sha512::digest("a patch").iter().map(|b| format!("{b:02x}")).collect();
            r["parts"].as_array_mut().unwrap().push(serde_json::json!({"name": name, "sha256": patch, "sha512": sha512}));
            r["patches"] = patches.into();
            r["system"] = serde_json::json!({"os": "linux"});
        })
    };
    std::fs::create_dir_all(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files")).unwrap();
    std::fs::write(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files/a.patch"), "a patch").unwrap();
    refused(&with_patch("a.patch", ""), "opam applies other patches to bytes_plus v0.9");
    refused(&with_patch("b.patch", "\"a.patch\" {os != \"win32\"}"), "opam puts other files beside bytes_plus v0.9 than the report says: a.patch");
    let nowhere = vox_release(&w, "bytes_plus", "v0.9", "as-published", |r| r["patches"] = "\"a.patch\" {os != \"win32\"}".into());
    refused(&nowhere, "opam applies a.patch only under a condition, and the report about bytes_plus v0.9 doesn't say in `system` what decides it");
    copy(&w.at("den"), &w.at("trial"));
    w.ok(".", &["den", "opam", "trial", &with_patch("a.patch", "\"a.patch\" {os != \"win32\"}"), "--repository", "opam", "--repository", "ox"]);
    std::fs::remove_dir_all(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/files")).unwrap();
    published(&format!("sha256={sha256}"), plain);
    // What the den serves names its archive by hashes that hold, and nothing more.
    let own = |change: &dyn Fn(&str) -> String| {
        let folder = vox_release(&w, "tally", "1.0", "new", |_| ());
        let (opam, report) = (w.at(&folder).join("opam"), w.at(&folder).join("report.json"));
        let text = change(&std::fs::read_to_string(&opam).unwrap());
        std::fs::write(&opam, &text).unwrap();
        let mut said: Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        said["opam"] = sha2::Sha256::digest(&text).iter().map(|b| format!("{b:02x}")).collect::<String>().into();
        if let Some((_, sum)) = text.split_once("sha512=") {
            said["parts"][0]["sha512"] = sum[..128].into();
        }
        std::fs::write(&report, said.to_string()).unwrap();
        folder
    };
    refused(&own(&|t| t.replace("  checksum:", "  mirrors: [\"https://e.example/a.tar.gz\"]\n  checksum:")), "has to name the archive");
    refused(&own(&|t| t.replace("synopsis:", "build-test: [[\"sh\"]]\nsynopsis:")), "don't agree on whether it runs other commands");
    refused(&own(&|t| t.replace("\"-p\" name", "\"-p\" {false} name {false}")), "don't agree on whether it runs other commands");
    refused(&own(&|t| t.replace("  checksum:", "  src: \"https://e.example/a.tar.gz\"\n  checksum:")), "says `src` twice");
    refused(
        &own(&|t| {
            let at = t.find("sha512=").unwrap() + 7;
            format!("{}{}{}", &t[..at], "0".repeat(128), &t[at + 128..])
        }),
        "isn't what the report is about",
    );

    // One that opam has, one that the den had first, and a changed copy.
    for (name, version, kind) in [("bytes_plus", "v0.9", "as-published"), ("tally", "1.0", "new")] {
        let (good, said) = take(&vox_release(&w, name, version, kind, |_| ()), &[]);
        assert!(good && said.contains(&format!("Took in the OCaml package {name} {version}")), "{said}");
    }
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den"]);
    copy(&w.at("den"), &w.at("before"));
    let changed = |r: &mut Value| (r["original"], r["changes"]) = ("v0.9".into(), serde_json::json!([{"file": "src/a.ml", "why": "a <rule>"}]));
    let (good, said) = take(&vox_release(&w, "bytes_plus", "v0.9+vox", "changed", changed), &[]);
    assert!(good, "{said}");
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);

    // The strip of submitters has them too.
    let people = serde_json::json!({"format": 1, "people": [{"name": "me", "voxies": ["tally", "bytes_plus", "nothing"]}]});
    std::fs::create_dir_all(w.at("den/assets")).unwrap();
    std::fs::write(w.at("den/assets/people.json"), people.to_string()).unwrap();
    w.ok(".", &["den", "site", "den"]);
    let front = std::fs::read_to_string(w.at("den/index.html")).unwrap();
    assert!(front.contains("title=\"tally, a voxie\"") && front.contains("/vox/p/bytes_plus.html") && front.contains("voxie, an OCaml package"));
    assert!(!front.contains("nothing, a voxie"));

    // opam gets only what it has nowhere else, each kind from a repository of its own.
    let there = |path: &str| w.at("den").join(path).exists();
    assert!(there("opam/new/packages/tally/tally.1.0/opam") && there("opam/new/index.tar.gz") && there("opam/new/repo"));
    assert!(there("opam/vox/packages/bytes_plus/bytes_plus.v0.9+vox/opam") && !there("opam/new/packages/bytes_plus"));
    assert!(!there(&format!("vox/parts/{sha256}")), "opam's repository has the archive of an as-published package, and the den only the report");
    let page = std::fs::read_to_string(w.at("den/vox/p/bytes_plus.html")).unwrap();
    for text in [
        "1 of 2 functions proved",
        "Vox can&#39;t read &lt;functors&gt;",
        "a &lt;rule&gt;",
        "A copy of v0.9 with changes",
        "requires small",
        "for no other compiler",
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    assert!(std::fs::read_to_string(w.at("den/index.html")).unwrap().contains("Show the voxies"));

    // For people and for programs.
    assert!(w.ok(".", &["search", "bytes"]).contains("vox:bytes_plus v0.9+vox  Bytes <and> counts"));
    let said = w.ok(".", &["info", "vox:tally"]);
    assert!(
        said.contains("opam repository add den https://den.rattle.fast/opam/new --rank=-1\nopam install tally.1.0")
            && said.contains("1 of 2 functions proved")
    );
    assert_eq!(w.told(".", &["info", "vox:tally"]).1["format"], "rat-info-vox-1");
    let said = w.ok(".", &["info", "vox:bytes_plus@v0.9", "--functions"]);
    assert!(said.contains("proved   limit  src/a.ml:3") && said.contains("given: requires small"), "{said}");
    let (_, said) = w.told(".", &["info", "vox:tally", "--functions"]);
    assert_eq!((&said["format"], &said["functions"][1]["verdict"]), (&"verdicts-1".into(), &"unknown".into()));
    w.package("app", "0.1.0", "", "");
    w.fails("app", &["add", "vox:tally"], "is an OCaml package");

    // Weaker than before is for a person to allow, and opam's order says what is newer.
    refused(&vox_release(&w, "tally", "1.0~beta", "new", |_| ()), "isn't newer than 1.0");
    let weaken = |r: &mut Value| {
        let limit = &mut r["verdicts"]["functions"][0];
        (limit["verdict"], limit["given"], limit["asked"]) =
            ("open".into(), serde_json::json!([]), serde_json::json!([{"text": "safe", "verdict": "open"}]));
        limit["why"] = serde_json::json!([{"cause": "needs a proof", "message": "limit needs a proof", "file": "src/a.ml", "line": 5}]);
    };
    refused(
        &vox_release(&w, "tally", "1.1", "new", weaken),
        "limit: `safe` was proved\n  limit: ensures correct\n  limit: it was proved\n  limit: requires small\n",
    );
    let gone = vox_release(&w, "tally", "1.1", "new", |r| drop(r["verdicts"]["functions"].as_array_mut().unwrap().remove(0)));
    refused(&gone, "limit: `safe` was proved");
    // A proof that takes more for granted says less too.
    let more = vox_release(&w, "tally", "1.1", "new", |r| {
        r["verdicts"]["functions"][0]["given"] = serde_json::json!(["requires small", "requires false"]);
        r["rules"] = serde_json::json!([{"file": "src/a.ml", "function": "limit", "digest": "x9"}]);
    });
    refused(&more, "limit: now has a rule with the digest x9\n  limit: now takes for granted: requires false\n");
    // Nobody proved that `read` is right, and to take it for granted isn't a proof.
    let asked = |r: &mut Value| {
        let read = &mut r["verdicts"]["functions"][1];
        read["asked"].as_array_mut().unwrap().push(serde_json::json!({"text": "ensures fine", "verdict": "unknown"}));
    };
    let trial = |change: &dyn Fn(&mut Value), version: &str, more: &[&str]| {
        let args = ["den", "opam", "trial", &vox_release(&w, "tally", version, "new", change), "--repository", "opam", "--repository", "ox"];
        w.rat(".", &args.into_iter().chain(more.iter().copied()).collect::<Vec<_>>())
    };
    std::fs::remove_dir_all(w.at("trial")).unwrap();
    copy(&w.at("den"), &w.at("trial"));
    assert!(trial(&asked, "1.0.1", &[]).0);
    let (good, said) = trial(
        &|r| {
            let read = &mut r["verdicts"]["functions"][1];
            (read["verdict"], read["given"], read["why"]) = ("proved".into(), serde_json::json!(["ensures fine"]), serde_json::json!([]));
            read["asked"] = serde_json::json!([{"text": "safe", "verdict": "proved"}]);
        },
        "1.0.2",
        &[],
    );
    assert!(!good && said.contains("read: ensures fine\n  read: now takes for granted: ensures fine\n"), "{said}");
    // What was taken for granted and is proved now is no loss.
    let proved = |r: &mut Value| {
        asked(r);
        let limit = &mut r["verdicts"]["functions"][0];
        limit["given"] = serde_json::json!([]);
        limit["asked"].as_array_mut().unwrap().push(serde_json::json!({"text": "requires small", "verdict": "proved"}));
    };
    let (good, said) = trial(&proved, "1.0.2", &[]);
    assert!(good, "{said}");
    // Nobody is asked about a count, so whoever checks the den hears of one that says less.
    let again = vox_release(&w, "tally", "1.0", "new", |r| {
        r["checked"]["version"] = "0.9.0".into();
        r["verdicts"]["functions"][0]["given"] = serde_json::json!(["requires small", "requires false"]);
    });
    w.ok(".", &["den", "recount", "trial", &again]);
    w.ok(".", &["den", "sign", "trial", "--key", "den.key"]);
    w.ok(".", &["den", "site", "trial"]);
    let said = w.ok(".", &["den", "check", "trial", "--base", "den"]);
    assert!(
        said.contains("look at this: vox:tally 1.0, checked again with vox 0.9.0, says less: limit: now takes for granted: requires false"),
        "{said}"
    );
    // That also goes for an old report that somebody puts down once more, over a better one.
    let better = |r: &mut Value| {
        r["checked"]["version"] = "0.9.1".into();
        let read = &mut r["verdicts"]["functions"][1];
        (read["verdict"], read["asked"][0]["verdict"], read["why"]) = ("proved".into(), "proved".into(), serde_json::json!([]));
    };
    let check = |base: &str| {
        w.ok(".", &["den", "sign", "trial", "--key", "den.key"]);
        w.ok(".", &["den", "site", "trial"]);
        w.ok(".", &["den", "check", "trial", "--base", base])
    };
    let weak = std::fs::read_to_string(w.at(&again).join("report.json")).unwrap();
    w.ok(".", &["den", "recount", "trial", &vox_release(&w, "tally", "1.0", "new", better)]);
    check("den");
    copy(&w.at("trial"), &w.at("base"));
    std::fs::write(w.at(&again).join("report.json"), &weak).unwrap();
    w.ok(".", &["den", "recount", "trial", &again]);
    let said = check("base");
    assert!(said.contains("vox:tally 1.0, checked again with vox 0.9.0, says less: read: `safe` was proved; read: it was proved; limit: now takes for granted: requires false"), "{said}");
    assert!(!check("trial").contains("look at this"));
    // Of a count and a release in one second nobody knows which was first.
    std::fs::remove_dir_all(w.at("trial")).unwrap();
    copy(&w.at("den"), &w.at("trial"));
    w.ok(".", &["den", "recount", "trial", &vox_release(&w, "tally", "1.0", "new", better)]);
    let (good, said) = trial(&|_| (), "1.1", &["--approve", "contracts"]);
    assert!(good, "{said}");
    let read = |at: &str| serde_json::from_slice::<Value>(&std::fs::read(w.at(at)).unwrap()).unwrap();
    let mut index = read("trial/vox/index/tally.json");
    let counts = read("trial/assets/proofs.json");
    let first = counts["counts"]["vox:tally"].as_array().unwrap().iter().find(|c| c["compiler"] == "vox 0.9.1").unwrap()["first"].clone();
    index["versions"].as_array_mut().unwrap().last_mut().unwrap()["published"] = first;
    std::fs::write(w.at("trial/vox/index/tally.json"), index.to_string()).unwrap();
    let said = check("den");
    assert!(said.contains("look at this: vox:tally 1.1 asks for contracts: read: `safe` was proved"), "{said}");
    assert!(take(&vox_release(&w, "tally", "1.1", "new", weaken), &["--approve", "contracts"]).0);
    // Whoever checks a den that somebody changed sees what taking it in asks for.
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    let said = w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert!(said.contains("look at this: vox:tally 1.1 asks for contracts: limit: `safe` was proved; limit: ensures correct;"), "{said}");
    assert!(!w.ok(".", &["den", "check", "den", "--base", "den"]).contains("look at this"));

    // Checked again with a newer Vox, and then taken back. opam passes a release by that was taken back.
    let again = vox_release(&w, "tally", "1.0", "new", |r| {
        r["checked"]["version"] = "0.9.0".into();
        let read = &mut r["verdicts"]["functions"][1];
        (read["verdict"], read["asked"][0]["verdict"], read["why"]) = ("proved".into(), "proved".into(), serde_json::json!([]));
    });
    assert!(w.ok(".", &["den", "recount", "den", &again]).contains("tally 1.0 with vox 0.9.0: counted"));
    w.ok(".", &["den", "yank", "den", "vox:tally", "1.1", "too weak"]);
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    assert!(w.ok(".", &["info", "vox:tally"]).contains("1.0 with vox 0.9.0, for 5.4.0+ox (oxcaml-compiler 5.4.0-ox9) only: 2 of 2 functions proved"));
    let served = |version: &str| std::fs::read_to_string(w.at(&format!("den/opam/new/packages/tally/tally.{version}/opam"))).unwrap();
    assert!(served("1.1").contains("\nflags: [avoid-version]\n") && !served("1.0").contains("flags"));

    // Nothing on this shelf can change, and what opam reads has to follow from it.
    for (path, why) in [
        ("den/opam/new/index.tar.gz", "doesn't follow from the den's own list"),
        ("den/opam/new/packages/tally/tally.1.0/opam", "doesn't follow from the den's own list"),
        ("den/opam/vox/extra", "doesn't belong there"),
        ("den/vox/parts/extra", "doesn't belong there"),
        ("den/vox/index/tally.json", "says other things than its report"),
    ] {
        let had = std::fs::read(w.at(path)).ok();
        std::fs::write(
            w.at(path),
            if path.ends_with(".json") { String::from_utf8(had.clone().unwrap()).unwrap().replace("Bytes", "Bits") } else { "x".into() },
        )
        .unwrap();
        w.fails(".", &["den", "check", "den"], why);
        had.map_or_else(|| std::fs::remove_file(w.at(path)), |bytes| std::fs::write(w.at(path), bytes)).unwrap();
    }
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    // For opam `1.0` and `1.00` are one version, and here they aren't.
    let path = w.at("before/vox/index/tally.json");
    let had = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, had.replace("\"version\": \"1.0\"", "\"version\": \"1.00\"")).unwrap();
    assert_ne!(std::fs::read_to_string(&path).unwrap(), had);
    w.fails(".", &["den", "check", "den", "--base", "before"], "tally 1.00 is gone from the den");
    std::fs::write(&path, had).unwrap();
    // `den site` repairs what follows from the rest.
    std::fs::write(w.at("den/opam/new/index.tar.gz"), "x").unwrap();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);

    // opam's names are opam's business, and a new one here may not look like any of them.
    published(&format!("sha256={sha256}"), plain);
    let archive = sha2::Sha256::digest("the files of byte_plus v0.9").iter().map(|b| format!("{b:02x}")).collect::<String>();
    let near = w.at("opam/packages/byte_plus/byte_plus.v0.9");
    std::fs::create_dir_all(&near).unwrap();
    let text = std::fs::read_to_string(w.at("opam/packages/bytes_plus/bytes_plus.v0.9/opam")).unwrap();
    std::fs::write(near.join("opam"), text.replace(&sha256, &archive)).unwrap();
    let (good, said) = take(&vox_release(&w, "byte_plus", "v0.9", "as-published", |_| ()), &[]);
    assert!(good, "{said}");
    let (good, said) = take(&vox_release(&w, "byte5_plus", "v0.9", "new", |_| ()), &["--approve", "name"]);
    assert!(!good && said.contains("looks too much like `byte"), "{said}");
    // Such a neighbour from opam's repository doesn't stop a package that was here before.
    let archive = sha2::Sha256::digest("the files of tallyy 1").iter().map(|b| format!("{b:02x}")).collect::<String>();
    opam_has(&w, "tallyy.1", &format!("sha256={archive}"), plain);
    // 1.1 took nothing for granted, so 1.2 asks for that.
    for (name, version, kind, more) in [("tallyy", "1", "as-published", &[][..]), ("tally", "1.2", "new", &["--approve", "contracts"])] {
        let (good, said) = take(&vox_release(&w, name, version, kind, |_| ()), more);
        assert!(good, "{said}");
    }
    w.ok(".", &["den", "yank", "den", "vox:tally", "1.2", "only a trial"]);
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);

    // A later Vox that takes a release no longer is heard of first.
    let failed = w.at("failed");
    std::fs::create_dir_all(&failed).unwrap();
    let index: Value = serde_json::from_slice(&std::fs::read(w.at("den/vox/index/tally.json")).unwrap()).unwrap();
    let release = &index["versions"][0];
    let no = serde_json::json!({
        "format": "voxie-1", "name": "tally", "version": "1.0", "parts": release["parts"], "opam": release["opam"], "compiler": "vox 1.0.0", "failed": "it doesn't compile"
    });
    std::fs::write(failed.join("report.json"), no.to_string()).unwrap();
    w.fails(".", &["den", "recount", "den", "failed"], "which ocaml-variants it is about");
    let mut no = no;
    no["with"] = serde_json::json!({"ocaml-variants": "5.4.0+ox", "oxcaml-compiler": "5.4.0-ox9"});
    std::fs::write(failed.join("report.json"), no.to_string()).unwrap();
    w.ok(".", &["den", "recount", "den", "failed"]);
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    assert!(
        w.ok(".", &["info", "vox:tally"])
            .contains("vox 1.0.0 doesn't accept it any more for 5.4.0+ox (oxcaml-compiler 5.4.0-ox9): it doesn't compile")
    );
    assert!(std::fs::read_to_string(w.at("den/vox/p/tally.html")).unwrap().contains("<p class=\"no\">vox 1.0.0 doesn&#39;t accept it any more"));
    assert!(std::fs::read_to_string(w.at("den/vox/index.html")).unwrap().contains("not accepted by vox 1.0.0"));
    w.ok(".", &["den", "history"]);

    // Somebody else takes the name later.
    let check = |w: &World| w.ok(".", &["den", "check", "den", "--repository", "opam", "--repository", "ox"]);
    assert!(!check(&w).contains("tally"));
    std::fs::create_dir_all(w.at("opam/packages/tally/tally.3")).unwrap();
    let (good, said) = w.rat(".", &["den", "check", "den", "--repository", "opam"]);
    assert!(good && said.contains("has a package named `tally` too"), "{said}");
    // If it is the same package, it goes on there. Only a person can tell.
    refused(&vox_release(&w, "tally", "3", "new", |_| ()), "its releases come in as published there, with --approve name");
    let archive = sha2::Sha256::digest("the files of tally 3").iter().map(|b| format!("{b:02x}")).collect::<String>();
    opam_has(&w, "tally.3", &format!("sha256={archive}"), plain);
    let moved = vox_release(&w, "tally", "3", "as-published", |_| ());
    refused(&moved, "asks for name");
    assert!(take(&moved, &["--approve", "name"]).0);
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    w.ok(".", &["den", "check", "den", "--base", "before"]);
    // Whoever checks a changed den with opam's repositories hears of a new name that looks like one of theirs.
    assert!(take(&vox_release(&w, "rally5", "1", "new", |_| ()), &[]).0);
    std::fs::create_dir_all(w.at("opam/packages/rally6/rally6.1")).unwrap();
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    let said = w.ok(".", &["den", "check", "den", "--base", "before", "--repository", "opam", "--repository", "ox"]);
    assert!(said.contains("look at this: vox:rally5 is new and looks much like opam's `rally6`"), "{said}");
}

/// An `opam` that has one switch. It notes what it is told to do with its repositories.
#[cfg(unix)]
#[test]
fn a_switch_has_what_the_den_signed() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    w.publish("ferry", "0.1.0", F, "", 9);
    for at in ["bin", "prefix/.opam-switch/packages", "app"] {
        std::fs::create_dir_all(w.at(at)).unwrap();
    }
    let sha256 = sha2::Sha256::digest("the files of bytes_plus v0.9").iter().map(|b| format!("{b:02x}")).collect::<String>();
    in_opams_repository(&w, &format!("sha256={sha256}"), "build: [\"dune\" \"build\" \"-p\" name \"-j\" jobs]");
    for (name, version, kind) in [("bytes_plus", "v0.9", "as-published"), ("tally", "1.0", "new")] {
        w.ok(".", &["den", "opam", "den", &vox_release(&w, name, version, kind, |_| ()), "--repository", "opam", "--repository", "ox"]);
    }
    // One with two patches.
    let sums = |text: &str| -> [String; 2] {
        [
            sha2::Sha256::digest(text).iter().map(|b| format!("{b:02x}")).collect(),
            sha2::Sha512::digest(text).iter().map(|b| format!("{b:02x}")).collect(),
        ]
    };
    let ([one, _], [two, _], [cells, _]) = (sums("one"), sums("two"), sums("the files of cells 1"));
    let beside =
        format!("patches: [\"one.patch\" \"two.patch\"]\nextra-files: [[\"one.patch\" \"sha256={one}\"] [\"two.patch\" \"sha256={two}\"]]\n");
    opam_has(&w, "cells.1", &format!("sha256={cells}"), &format!("build: [\"dune\" \"build\" \"-p\" name]\n{beside}"));
    std::fs::create_dir_all(w.at("opam/packages/cells/cells.1/files")).unwrap();
    let report = vox_release(&w, "cells", "1", "as-published", |r| {
        for (name, text) in [("one.patch", "one"), ("two.patch", "two")] {
            std::fs::write(w.at("opam/packages/cells/cells.1/files").join(name), text).unwrap();
            let [sha256, sha512] = sums(text);
            r["parts"].as_array_mut().unwrap().push(serde_json::json!({"name": name, "sha256": sha256, "sha512": sha512}));
        }
        r["patches"] = "\"one.patch\" \"two.patch\"".into();
    });
    // One whose files opam sorts, and a patch for one system.
    let ([cards, _], _) = (sums("the files of cards 1"), ());
    let file =
        |name: &str, hash: &str| format!("extra-source \"{name}\" {{\n  src: \"https://example.com/{name}\"\n  checksum: \"sha256={hash}\"\n}}\n");
    let (first, second) = (file("two.patch", &two), file("one.patch", &one));
    let only = "patches: \"one.patch\" {os = \"macos\"}\n";
    opam_has(&w, "cards.1", &format!("sha256={cards}"), &format!("build: [\"dune\" \"build\" \"-p\" name]\n{only}{first}{second}"));
    let sorted = vox_release(&w, "cards", "1", "as-published", |r| {
        for (name, text) in [("two.patch", "two"), ("one.patch", "one")] {
            let [sha256, sha512] = sums(text);
            r["parts"].as_array_mut().unwrap().push(serde_json::json!({"name": name, "sha256": sha256, "sha512": sha512}));
        }
        (r["patches"], r["system"]) = ("\"one.patch\" {os = \"macos\"}".into(), serde_json::json!({"os": "linux"}));
    });
    w.ok(".", &["den", "opam", "den", &sorted, "--repository", "opam", "--repository", "ox"]);
    w.ok(".", &["den", "opam", "den", &report, "--repository", "opam", "--repository", "ox"]);
    w.sign();
    // Like the real one, it has a copy of each repository that it was told of.
    let script = r#"#!/bin/sh
case "$1 $2" in
"var prefix") echo "$HERE/prefix";;
"var root") echo "$HERE/root";;
"var os") cat "$HERE/os";;
"repository list") cut -d' ' -f3 "$HERE/added" 2>/dev/null; true;;
"repository add") echo "$@" >> "$HERE/added"; mkdir -p "$HERE/root/repo/$3"; cp -R "$HERE/den/${4#https://den.rattle.fast/}/packages" "$HERE/den/${4#https://den.rattle.fast/}/repo" "$HERE/root/repo/$3/"
  printf 'opam-version: "2.0"\nrepositories: [\n  "default" {"https://opam.ocaml.org"}\n  "%s" {"%s"}\n]\n' "$3" "$4" > "$HERE/root/repo/repos-config";;
"repository remove") rm -r "$HERE/added" "$HERE/root/repo/$3";;
*) exit 9;;
esac
"#;
    std::fs::write(w.at("bin/opam"), script).unwrap();
    std::fs::set_permissions(w.at("bin/opam"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", w.at("bin").display(), std::env::var("PATH").unwrap());
    let den = w.at("den").display().to_string();
    let run = |args: &[&str]| {
        let done = w.command(&den, "app", args).env("PATH", &path).env("HERE", w.dir.path()).output().unwrap();
        (done.status.code(), String::from_utf8(done.stdout).unwrap() + &String::from_utf8(done.stderr).unwrap())
    };
    let ox = "ocaml-variants.5.4.0+ox oxcaml-compiler.5.4.0-ox9";
    // What the switch has. The folder of a package can stay when it goes, so opam's record of the switch counts.
    let has = |compiler: &str, all: &[(&str, &str)]| {
        for (title, sources) in all {
            let folder = w.at("prefix/.opam-switch/packages").join(title);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("opam"), format!("opam-version: \"2.0\"\n{sources}")).unwrap();
        }
        let titles: Vec<String> = all.iter().map(|(t, _)| *t).chain(compiler.split(' ')).map(|t| format!("\"{t}\"")).collect();
        let state = format!("opam-version: \"2.0\"\nroots: [\"dune.3.20\"]\ninstalled: [{}]\n", titles.join(" "));
        std::fs::write(w.at("prefix/.opam-switch/switch-state"), state).unwrap();
    };
    let signed: Value = serde_json::from_slice(&std::fs::read(w.at("den/vox/index/bytes_plus.json")).unwrap()).unwrap();
    let url = |sum: &str| format!("url {{\n  src: \"https://example.com/a.tar.gz\"\n  checksum: \"{sum}\"\n}}\n");
    let sha512 = format!("sha512={}", signed["versions"][0]["parts"][0]["sha512"].as_str().unwrap());
    let bytes = ("bytes_plus.v0.9", &*url(&sha512));

    // A new switch has no record yet.
    std::fs::create_dir_all(w.at("prefix/.opam-switch")).unwrap();
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(0) && said.contains("The den knows none of the packages here"), "{said}");

    // It adds only the repository that has something, behind the others, and only once.
    has(ox, &[bytes, ("tally-tools.3", &url("md5=00"))]);
    let (code, said) = run(&["opam"]);
    assert!(code == Some(0) && said.contains("bytes_plus v0.9: 1 of 2 functions proved") && !said.contains("tally"), "{said}");
    run(&["opam", "--copies"]);
    let added = std::fs::read_to_string(w.at("added")).unwrap();
    assert_eq!(added, "repository add den https://den.rattle.fast/opam/new --this-switch --rank=-1\n");
    let (code, said) = run(&["opam", "--check"]);
    assert_eq!(code, Some(0), "{said}");

    // The same version from other files, one that only MD5 tells, something that rat doesn't know, another compiler, and
    // somebody else's package with a name from this den.
    for (compiler, title, sources, state) in [
        (ox, "bytes_plus.v0.9", url("sha256=00"), "other"),
        (ox, "bytes_plus.v0.9", url("md5=00"), "unsure"),
        (ox, "bytes_plus.v0.9", url(&sha512) + "patches: \"x\"\nextra-files: [\"x\" \"sha256=00\"]\n", "other"),
        (ox, "bytes_plus.v0.9", url(&sha512) + "extra-sources: [\"https://e.example/dune\" {\"dune\"} \"sha256=00\"]\n", "other"),
        ("ocaml-base-compiler.5.4.0", "bytes_plus.v0.9", url(&sha512), "compiler"),
        // The same name for another build of the compiler.
        ("ocaml-variants.5.4.0+ox oxcaml-compiler.5.4.0-ox7", "bytes_plus.v0.9", url(&sha512), "compiler"),
        // The same files, and opam makes another source of them.
        (ox, "cells.1", url(&format!("sha256={cells}")) + &beside.replace("patches: [\"one.patch\" ", "patches: ["), "other"),
        (ox, "cells.1", url(&format!("sha256={cells}")) + &beside.replace("[\"one.patch\" \"sha", "[\"x.patch\" \"sha"), "other"),
        (ox, "tally.2.0", url("sha256=00"), "other"),
    ] {
        has(compiler, &[(title, &sources)]);
        let (code, said) = run(&["opam", "--check", "--json"]);
        let state = format!("\"state\": \"{state}\"");
        assert!(code == Some(1) && said.contains(&state) && said.contains("aren't about 1 package here"), "{state}: {said}");
    }

    has(ox, &[("cells.1", &(url(&format!("sha256={cells}")) + &beside))]);
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(0) && said.contains("cells 1: 1 of 2 functions proved"), "{said}");

    // opam sorts the files beside an archive, and applies some patches on one system only.
    let sorted = format!("{}{only}{second}{first}", url(&format!("sha256={cards}")));
    has(ox, &[("cards.1", &sorted)]);
    for (os, code) in [("linux", 0), ("freebsd", 0), ("macos", 1)] {
        std::fs::write(w.at("os"), os).unwrap();
        let (found, said) = run(&["opam", "--check"]);
        assert!(found == Some(code) && said.contains("cards 1: "), "{os}: {said}");
        assert_eq!(said.contains("nothing is proved about it with the patches for this system\n    opam applies one.patch here, and didn't where the package was checked"), code == 1, "{said}");
    }

    // A newer report about another compiler is no report about this one, and an older one still is.
    let again = vox_release(&w, "bytes_plus", "v0.9", "as-published", |r| {
        (r["checked"]["compiler"], r["with"]["ocaml-variants"], r["with"]["oxcaml-compiler"]) =
            ("5.2.0+ox".into(), "5.2.0+ox".into(), "5.2.0minus40".into());
        let read = &mut r["verdicts"]["functions"][1];
        (read["verdict"], read["asked"][0]["verdict"], read["why"]) = ("proved".into(), "proved".into(), serde_json::json!([]));
        r["checked"]["version"] = "0.9.0".into();
    });
    w.ok(".", &["den", "recount", "den", &again]);
    w.sign();
    for (compiler, note) in [(ox, "1 of 2"), ("ocaml-variants.5.2.0+ox oxcaml-compiler.5.2.0minus40 dune.3.21.0", "2 of 2")] {
        has(compiler, &[bytes]);
        let (code, said) = run(&["opam", "--check"]);
        assert!(code == Some(0) && said.contains(&format!("bytes_plus v0.9: {note} functions proved")), "{said}");
        assert_eq!(said.contains("another version of a package here: dune 3.20.0"), note == "2 of 2", "{said}");
    }
    // The same goes for a Vox that takes it no longer.
    let failed = w.at("failed");
    std::fs::create_dir_all(&failed).unwrap();
    let no = serde_json::json!({
        "format": "voxie-1", "name": "bytes_plus", "version": "v0.9", "parts": signed["versions"][0]["parts"], "compiler": "vox 1.0.0",
        "with": {"ocaml-variants": "5.2.0+ox", "oxcaml-compiler": "5.2.0minus40"}, "failed": "no"
    });
    std::fs::write(failed.join("report.json"), no.to_string()).unwrap();
    w.ok(".", &["den", "recount", "den", "failed"]);
    w.sign();
    for (compiler, code) in [(ox, 0), ("ocaml-variants.5.2.0+ox oxcaml-compiler.5.2.0minus40", 1)] {
        has(compiler, &[bytes]);
        let (found, said) = run(&["opam", "--check"]);
        assert!(found == Some(code) && said.contains("vox 1.0.0 doesn't accept it any more for 5.2.0+ox") == (code == 1), "{said}");
    }

    // The den has the opam file of what it serves, so any other field is seen too. opam writes a file in its own form.
    let index: Value = serde_json::from_slice(&std::fs::read(w.at("den/vox/index/tally.json")).unwrap()).unwrap();
    let own = std::fs::read_to_string(w.at(&format!("den/vox/parts/{}/opam", index["versions"][0]["opam"].as_str().unwrap()))).unwrap();
    for (old, new, code) in [
        ("[\"dune\" \"build\" \"-p\" name \"-j\" jobs]", "[[\"dune\" \"build\" \"-p\" name \"-j\" jobs]]", 0),
        ("[\"dune\" \"build\" \"-p\" name \"-j\" jobs]", "[[\"dune\" \"build\" \"-p\" name] [\"rm\" \"x\"]]", 1),
        ("synopsis:", "depends: [\"evil\"]\nsynopsis:", 1),
        ("synopsis:", "setenv: [[PATH = \"x\"]]\nsynopsis:", 1),
        ("synopsis:", "flags: avoid-version\nsynopsis:", 0),
    ] {
        let file = own.replace(old, new);
        assert_ne!(file, own);
        has(ox, &[("tally.1.0", file.trim_start_matches("opam-version: \"2.0\"\n")), bytes]);
        let (found, said) = run(&["opam", "--check"]);
        assert!(
            found == Some(code) && said.contains("tally 1.0: ") && (code == 0) != said.contains("this isn't what the den signed"),
            "{new}: {said}"
        );
        assert_eq!(said.contains("its opam file has another `"), code == 1, "{new}: {said}");
    }

    // opam's own copy of the den's repository is what it builds from next, and nobody signed that.
    has(ox, &[bytes]);
    let kept = |path: &str| w.at("root/repo/den").join(path);
    let tally = std::fs::read_to_string(kept("packages/tally/tally.1.0/opam")).unwrap();
    std::fs::create_dir_all(kept("packages/evil/evil.1")).unwrap();
    for (path, text) in [
        ("packages/evil/evil.1/opam", tally.clone()),
        ("packages/tally/tally.1.0/opam", tally.replace("synopsis:", "depends: [\"evil\"]\nsynopsis:")),
        ("packages/tally/tally.1.0/url", "x".into()),
        ("repo", "opam-version: \"2.0\"\nredirect: \"https://e.example\"\n".into()),
    ] {
        let had = std::fs::read(kept(path)).ok();
        std::fs::write(kept(path), text).unwrap();
        let (code, said) = run(&["opam", "--check"]);
        assert!(code == Some(1) && said.contains(&format!("as {path} in")) && said.contains("1 repository from the den"), "{path}: {said}");
        had.map_or_else(|| std::fs::remove_file(kept(path)), |bytes| std::fs::write(kept(path), bytes)).unwrap();
    }
    assert_eq!(run(&["opam", "--check"]).0, Some(0));
    // It is the den's by its address, whatever somebody calls it, and `den` can be a name for something else.
    let config = w.at("root/repo/repos-config");
    let had = [&config, &w.at("added")].map(|file| std::fs::read_to_string(file).unwrap());
    std::fs::write(&config, had[0].replace("\"den\"", "\"rats\"")).unwrap();
    std::fs::write(w.at("added"), had[1].replace(" den ", " rats ")).unwrap();
    std::fs::rename(w.at("root/repo/den"), w.at("root/repo/rats")).unwrap();
    std::fs::write(w.at("root/repo/rats/repo"), "x").unwrap();
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(1) && said.contains("has as repo in the repository `rats`"), "{said}");
    for same in ["http://den.rattle.fast".to_string(), format!("file://{den}"), den.clone()] {
        std::fs::write(&config, had[0].replace("\"den\"", "\"rats\"").replace("https://den.rattle.fast", &same)).unwrap();
        assert_eq!(run(&["opam", "--check"]).0, Some(1), "{same}");
    }
    std::fs::rename(w.at("root/repo/rats"), w.at("root/repo/den")).unwrap();
    std::fs::write(&config, had[0].replace("https://den.rattle.fast/opam/new", "https://e.example/opam")).unwrap();
    std::fs::write(w.at("added"), &had[1]).unwrap();
    assert_eq!(run(&["opam", "--check"]).0, Some(0));
    let (code, said) = run(&["opam"]);
    assert!(code == Some(1) && said.contains("another repository called `den`, at https://e.example/opam"), "{said}");
    // One that rat can't look into isn't a good one.
    std::fs::write(&config, &had[0]).unwrap();
    std::fs::rename(w.at("root/repo/den"), w.at("root/repo/away")).unwrap();
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(2) && said.contains("rat can't check opam's copy of the repository `den`"), "{said}");
    std::fs::rename(w.at("root/repo/away"), w.at("root/repo/den")).unwrap();
    std::fs::write(w.at("root/repo/den/repo"), std::fs::read(w.at("den/opam/new/repo")).unwrap()).unwrap();

    // A project in OCaml names its den in a rat.toml that has nothing else. One with a mistake isn't passed over.
    let toml = format!("[den]\nurl = \"{den}\"\nkey = \"{}\"\n", w.key);
    let own_den = |text: &str| {
        std::fs::write(w.at("app/rat.toml"), text).unwrap();
        let mut command = w.command(&den, "app", &["opam", "--check"]);
        let done = command.env("PATH", &path).env("HERE", w.dir.path()).env_remove("RAT_DEN").env_remove("RAT_DEN_KEY").output().unwrap();
        (done.status.code(), String::from_utf8(done.stdout).unwrap() + &String::from_utf8(done.stderr).unwrap())
    };
    let (code, said) = own_den(&toml);
    assert!(code == Some(0) && said.contains("bytes_plus v0.9: 1 of 2"), "{said}");
    let (code, said) = own_den(&toml.replace("[den]", "[dens]"));
    assert!(code == Some(2) && said.contains("rat.toml has a mistake"), "{said}");
    std::fs::remove_file(w.at("app/rat.toml")).unwrap();

    // A lock names versions, and what is installed counts. What isn't installed isn't checked.
    let lock = "opam-version: \"2.0\"\ndepends: [\n  \"bytes_plus\" {= \"v0.9\"}\n  \"dune\" {= \"3.20\"}\n]\n";
    std::fs::write(w.at("app/app.opam.locked"), lock).unwrap();
    has(ox, &[("bytes_plus.v0.8", &url("sha256=00"))]);
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(0) && said.contains("bytes_plus v0.8: the den has reports only") && said.contains("lock says v0.9"), "{said}");
    has(ox, &[]);
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(0) && said.contains("bytes_plus v0.9: 1 of 2 functions proved. It isn't installed"), "{said}");

    // One that was taken back, before and after opam hears of it.
    has(ox, &[("tally.1.0", own.trim_start_matches("opam-version: \"2.0\"\n"))]);
    w.ok(".", &["den", "yank", "den", "vox:tally", "1.0", "too weak"]);
    w.sign();
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(1) && said.contains("yanked: too weak") && said.contains("Try: opam update den"), "{said}");
    std::fs::copy(w.at("den/opam/new/packages/tally/tally.1.0/opam"), kept("packages/tally/tally.1.0/opam")).unwrap();
    let (code, said) = run(&["opam", "--check"]);
    assert!(code == Some(1) && said.contains("yanked: too weak") && !said.contains("opam update"), "{said}");
    assert!(run(&["opam", "--remove"]).1.contains("Took the repository `den` out") && !w.at("added").exists());
}

#[test]
fn a_profile_is_for_release_builds_and_stays_at_home() {
    let w = World::new();
    let toml =
        |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\ndescription = \"d\"\nlicense = \"MIT\"\nprofile = \"it.profile\"\n");
    let put = |path: &str, text: &str| {
        std::fs::create_dir_all(w.at(path).parent().unwrap()).unwrap();
        std::fs::write(w.at(path), text).unwrap();
    };
    put("app/rat.toml", &toml("app"));
    put("app/src/main.rt", "fn main() {}\n");
    // Both are said before anything is compiled.
    w.fails("app", &["build", "--release"], "rat.toml has a `profile`");
    put("app/it.profile", "{\"functions\": []}\n");
    w.fails("app", &["build", "--release"], "it.profile isn't a profile");
    // Those who install a package have their own programs to measure.
    w.publish("base", "1.0.0", F, "", 30);
    w.package("base", "1.0.1", F, "");
    put("base/rat.toml", &toml("base").replace("1.0.0", "1.0.1"));
    put("base/it.profile", "f 1 2 3\n");
    w.ok("base", &["publish", "--to", "../den", "--unproved"]);
    let packed = std::fs::File::open(w.at("den/pkg/base/1.0.1.tar.gz")).unwrap();
    tar::Archive::new(flate2::read::GzDecoder::new(packed)).unpack(w.at("unpacked")).unwrap();
    assert!(!std::fs::read_to_string(w.at("unpacked/rat.toml")).unwrap().contains("profile") && !w.at("unpacked/it.profile").exists());
}

#[test]
fn a_script_comes_as_it_went_in() {
    let w = World::new();
    w.publish("base", "1.0.0", F, "", 30);
    let before = std::fs::read_to_string(w.at("den/den.json")).unwrap();
    assert!(!before.contains("scripts"), "a den without scripts says nothing about them");
    copy(&w.at("den"), &w.at("bare"));
    let text = "// caf\u{e9}\r\nfn main() { std::fs::write(\"ran\", \"\").unwrap(); }";
    std::fs::write(w.at("one.rs"), text).unwrap();
    let take = |name: &str, version: &str, dialect: &str| {
        let args = ["den", "script", "den", "one.rs", "--name", name, "--version", version, "--dialect", dialect];
        w.rat(".", &[&args[..], &["--license", "MIT", "--about", "Writes a file"]].concat())
    };
    for (name, version, dialect, why) in [
        ("order_check", "0.1.0", "lux", "doesn't know the dialect `lux`"),
        ("order_check", "0.1.0", "Rats", "doesn't know the dialect `Rats`"),
        ("../order", "0.1.0", "rats", "can't name a package"),
    ] {
        let (good, said) = take(name, version, dialect);
        assert!(!good && said.contains(why), "{said}");
    }
    for head in ["---\n[dependencies]\n---\n", "#!/usr/bin/env cargo\n\n--- cargo\n---\n"] {
        std::fs::write(w.at("one.rs"), format!("{head}{text}")).unwrap();
        let (good, said) = take("order_check", "0.1.0", "rats");
        assert!(!good && said.contains("a header for Cargo"), "{said}");
    }
    std::fs::write(w.at("one.rs"), text).unwrap();
    assert!(!w.at("den/scripts").exists(), "a refused script leaves nothing");
    assert!(take("order_check", "0.1.0", "rats").0);
    let (good, said) = take("order_check", "0.1.0", "rats");
    assert!(!good && said.contains("needs a higher number"), "{said}");
    let (good, said) = take("order_chekc", "0.1.0", "rats");
    assert!(!good && said.contains("looks too much like"), "{said}");
    w.fails(".", &["script", "order_check"], "has no script");
    w.sign();
    w.ok(".", &["den", "check", "den", "--base", "bare"]);

    // Script discovery works by name or dialect, separately from package resolution.
    assert!(w.ok(".", &["search", "rats"]).contains("script:order_check 0.1.0  rats"));
    let (_, only) = w.told(".", &["search", "--dialect", "rats"]);
    assert_eq!(only["packages"], serde_json::json!([]));
    assert_eq!(only["scripts"][0]["name"], "order_check");
    w.fails(".", &["search", "--dialect", "unknown"], "doesn't know the dialect");
    let (status, hits) = w.told(".", &["search", "script:order_check"]);
    assert_eq!(status, 0);
    assert_eq!(hits["packages"], serde_json::json!([]));
    assert_eq!(hits["scripts"][0]["name"], "order_check");
    assert_eq!(hits["scripts"][0]["dialect"], "rats");
    assert!(w.ok(".", &["info", "script:order_check"]).contains("rat script order_check@0.1.0 --dialect rats"));
    let (status, details) = w.told(".", &["info", "script:order_check"]);
    assert_eq!(status, 0);
    assert_eq!(details["format"], "rat-info-script-1");
    assert_eq!(details["versions"][0]["dialect"], "rats");
    assert!(details.get("source").is_none());
    w.ok(".", &["den", "site", "den"]);
    let home = std::fs::read_to_string(w.at("den/index.html")).unwrap();
    assert!(home.contains("<!--email_off--><code>rat script order_check@0.1.0 --dialect rats</code><!--/email_off-->"));
    assert!(!home.contains("std::fs::write"));

    // Exactly the bytes, nothing else on stdout, and nobody ran it.
    let done = w.command(w.at("den").to_str().unwrap(), ".", &["script", "order_check"]).output().unwrap();
    assert!(done.status.success() && done.stdout == text.as_bytes() && done.stderr.is_empty());
    w.ok(".", &["script", "order_check@0.1.0", "--dialect", "rats", "-o", "got.rs"]);
    assert_eq!(std::fs::read_to_string(w.at("got.rs")).unwrap(), text);
    w.fails(".", &["script", "order_check", "-o", "got.rs"], "as a new file");
    w.fails(".", &["script", "order_check", "--dialect", "lux"], "doesn't know the dialect");
    w.fails(".", &["script", "order_check@0.2.0"], "has no script order_check 0.2.0");
    let (status, about) = w.told(".", &["script", "order_check"]);
    assert_eq!((status, &about["format"], &about["dialect"], &about["source"]), (0, &"rat-script-1".into(), &"rats".into(), &text.into()));
    assert!(!w.at("ran").exists());
    // It is no package.
    w.fails(".", &["info", "order_check"], "order_check");
    // A new reader fetches the signed index and exact source over HTTP,
    // then can ask for the same version offline.
    let reader = World { dir: tempfile::tempdir().unwrap(), key: w.key.clone() };
    let url = serve(w.at("den"));
    let (ok, got) = reader.rat_at(&url, ".", &["script", "order_check@0.1.0", "--dialect", "rats"]);
    assert!(ok && got == text, "{got}");
    assert_eq!(reader.rat_at(&url, ".", &["--offline", "script", "order_check"]).1, text);
    assert!(!reader.at("ran").exists());

    // A second release, and the first stays.
    std::fs::write(w.at("one.rs"), "fn main() {}\n").unwrap();
    assert!(take("order_check", "0.2.0", "rats").0);
    w.sign();
    assert_eq!(w.ok(".", &["script", "order_check"]), "fn main() {}\n");
    assert_eq!(w.ok(".", &["script", "order_check@0.1.0"]), text);
    w.ok(".", &["den", "yank", "den", "script:order_check", "0.2.0", "it does nothing"]);
    w.sign();
    assert_eq!(w.ok(".", &["script", "order_check"]), text);
    w.ok(".", &["script", "order_check@0.2.0"]).contains("was yanked: it does nothing").then_some(()).unwrap();
    w.ok(".", &["den", "check", "den", "--base", "bare"]);
}

#[test]
fn a_den_cannot_change_a_script() {
    let w = World::new();
    std::fs::write(w.at("one.rs"), "fn main() {}\n").unwrap();
    let args = ["den", "script", "den", "one.rs", "--name", "order_check", "--version", "0.1.0", "--dialect", "rats"];
    w.ok(".", &[&args[..], &["--license", "MIT", "--about", "Does nothing"]].concat());
    w.sign();
    copy(&w.at("den"), &w.at("before"));
    let index = w.at("den/scripts/index/order_check.json");
    let good = std::fs::read_to_string(&index).unwrap();
    let source = std::fs::read_dir(w.at("den/scripts/source")).unwrap().next().unwrap().unwrap().path();

    // Another text at the same address.
    std::fs::write(&source, "fn main() {;}\n").unwrap();
    w.fails(".", &["den", "check", "den"], "isn't the one that the index names");
    w.fails(".", &["script", "order_check"], "isn't what was signed");
    std::fs::write(&source, "fn main() {}\n").unwrap();
    std::fs::write(w.at("den/scripts/source").join(format!("{}.rs", "0".repeat(64))), "x").unwrap();
    w.fails(".", &["den", "check", "den"], "belongs to no script");
    std::fs::remove_file(w.at("den/scripts/source").join(format!("{}.rs", "0".repeat(64)))).unwrap();

    // The dialect is under the signature, and rat signs none that it doesn't know.
    w.ok(".", &["script", "order_check"]);
    let odd = good.replace("\"rats\"", "\"lux\"");
    std::fs::write(&index, &odd).unwrap();
    w.fails(".", &["den", "check", "den"], "doesn't know the dialect `lux`");
    w.fails(".", &["den", "sign", "den", "--key", "den.key"], "doesn't know the dialect `lux`");
    // A keeper who signs it in some other way doesn't get it past a reader either.
    copy(&w.at("den"), &w.at("odd"));
    let hash = |bytes: &[u8]| sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    std::fs::write(w.at("odd/by-hash").join(hash(odd.as_bytes())), &odd).unwrap();
    let list = std::fs::read_to_string(w.at("odd/den.json")).unwrap().replace(&hash(good.as_bytes()), &hash(odd.as_bytes()));
    let seed = std::fs::read_to_string(w.at("den.key")).unwrap();
    let seed: Vec<u8> = (0..32).map(|n| u8::from_str_radix(&seed.trim()[2 * n..2 * n + 2], 16).unwrap()).collect();
    let signature = ed25519_dalek::Signer::sign(&ed25519_dalek::SigningKey::from_bytes(&seed.try_into().unwrap()), list.as_bytes());
    let signature: String = signature.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(w.at("odd/den.signed"), format!("{signature}\n{list}")).unwrap();
    let fresh = World { dir: tempfile::tempdir().unwrap(), key: w.key.clone() };
    let (done, said) = fresh.rat_at(w.at("odd").to_str().unwrap(), ".", &["script", "order_check"]);
    assert!(!done && said.contains("needs a newer rat") && said.contains("`lux`"), "{said}");
    std::fs::write(&index, &good).unwrap();

    // Nor can it take a script away.
    std::fs::remove_dir_all(w.at("den/scripts")).unwrap();
    w.sign();
    w.fails(".", &["den", "check", "den", "--base", "before"], "is gone");
    w.fails(".", &["script", "order_check"], "never forgets a script");
}

#[test]
fn units_check_waits_for_the_signature_on_pending_additions() {
    let w = World::new();
    w.publish("first", "1.0.0", F, "", 0);
    let site = ["den", "site", "den"];
    let check = ["den", "check", "den"];
    let path = w.at("den/assets/units.json");
    w.ok(".", &site);
    w.sign();
    let old = std::fs::read(&path).unwrap();
    assert!(!std::fs::read_to_string(w.at("den/index.html")).unwrap().contains("den.typesafe.io"));
    copy(&w.at("den"), &w.at("before"));
    assert!(!w.ok(".", &check).contains("Unsigned changes"));

    w.package("second", "1.0.0", F, "");
    w.ok("second", &["publish", "--to", "../den", "--unproved"]);
    assert!(w.ok(".", &check).contains("Unsigned changes"));
    assert!(w.ok(".", &["den", "check", "den", "--base", "before"]).contains("Unsigned changes"));
    w.ok(".", &site);
    let preview = std::fs::read(&path).unwrap();
    assert_ne!(old, preview);
    assert!(w.ok(".", &check).contains("Unsigned changes"));

    w.sign();
    assert!(!w.ok(".", &check).contains("Unsigned changes"));
    for stale in [old, preview, b"{}".to_vec()] {
        std::fs::write(&path, stale).unwrap();
        w.fails(".", &check, "signed digest");
    }
}

#[test]
fn units_signed_catalog_is_complete_and_stable() {
    let w = World::new();
    let read = |path| serde_json::from_slice::<Value>(&std::fs::read(w.at(path)).unwrap()).unwrap();
    let report = soundness_release(&w);
    let save = |r: &Value| std::fs::write(w.at("worker/report.json"), r.to_string()).unwrap();
    save(&report);
    w.ok(".", &["den", "soundness", "den", "worker"]);
    w.sign();
    assert!(read("den/den.json").get("units").is_none());
    std::fs::write(w.at("example.rs"), "fn main() {}").unwrap();
    w.ok(
        ".",
        &[
            "den",
            "script",
            "den",
            "example.rs",
            "--name",
            "check_rows",
            "--version",
            "1.0.0",
            "--dialect",
            "rats",
            "--license",
            "MIT",
            "--about",
            "Checks rows",
        ],
    );
    w.ok(
        ".",
        &[
            "den",
            "script",
            "den",
            "example.rs",
            "--name",
            "check_rows",
            "--version",
            "1.1.0",
            "--dialect",
            "rats",
            "--license",
            "MIT",
            "--about",
            "Withdrawn",
        ],
    );
    w.ok(".", &["den", "yank", "den", "script:check_rows", "1.1.0", "withdrawn"]);
    let site = ["den", "site", "den"];
    w.ok(".", &site);
    w.sign();
    let root = read("den/den.json");
    let units = read("den/assets/units.json");
    assert_eq!(units["format"], "den-units-1");
    assert_eq!(units["list"], root["serial"]);
    let bytes = std::fs::read(w.at("den/assets/units.json")).unwrap();
    let digest: String = sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(root["units"], digest);
    let rows = units["units"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "ferry");
    assert_eq!(rows[0]["note"], "1 model theorem · 256 test cases");
    assert_eq!(rows[0]["state"], "model");
    assert!(rows[0]["checked"].is_null());
    assert!(rows[0].get("dialect").is_none());
    assert_eq!(rows[1]["dialect"], "rats");
    assert_eq!(rows[1]["state"], "none");
    assert_eq!(rows[1]["note"], "rat script check_rows@1.0.0 --dialect rats");
    w.ok(".", &site);
    w.sign();
    assert_eq!(root, read("den/den.json"));
    std::fs::write(w.at("den/assets/units.json"), "{}").unwrap();
    w.fails(".", &["den", "check", "den"], "signed digest");
    w.sign();
    assert_eq!(root, read("den/den.json"));
    save(&serde_json::json!({
        "format":"rat-soundness-1", "name":"ferry", "module":"ferry/core", "version":"1.0.0",
        "origin":report["origin"], "files":report["files"], "compiler":"Lean 6", "with":{"proscala":"Proscala 2"}, "failed":"timeout"
    }));
    w.ok(".", &["den", "recount", "den", "worker"]);
    w.sign();
    let after = read("den/assets/units.json");
    assert_eq!(after["list"].as_u64(), Some(root["serial"].as_u64().unwrap() + 1));
    assert_eq!(after["units"][0]["state"], "part");
    assert!(after["units"][0]["checked"].is_number());
    assert_eq!(after["units"][0]["note"], "Latest check failed · timeout");
    w.ok(".", &["den", "yank", "den", "soundness:ferry", "1.0.0", "withdrawn"]);
    w.ok(".", &site);
    w.sign();
    let yanked = read("den/assets/units.json");
    assert_eq!(yanked["units"][0]["state"], "part");
    assert!(yanked["units"][0]["note"].as_str().unwrap().contains("yanked"));
}

#[test]
fn units_are_required_by_the_keeper_but_not_by_returning_clients() {
    let w = World::new();
    let add = |version: &str, contents: &str| {
        std::fs::write(w.at("example.rs"), contents).unwrap();
        w.ok(
            ".",
            &[
                "den",
                "script",
                "den",
                "example.rs",
                "--name",
                "check_rows",
                "--version",
                version,
                "--dialect",
                "rats",
                "--license",
                "MIT",
                "--about",
                "Checks rows",
            ],
        );
    };
    add("1.0.0", "fn main() {}");
    w.ok(".", &["den", "site", "den"]);
    w.sign();
    copy(&w.at("den"), &w.at("before"));
    assert_eq!(w.ok(".", &["script", "check_rows"]).trim(), "fn main() {}");

    // Model a later list signed by a keeper that doesn't know the display field.
    // Keep the previous signed list in the log and use the same client cache.
    add("1.1.0", "fn main() { /* new */ }");
    w.sign();
    let mut list: Value = serde_json::from_slice(&std::fs::read(w.at("den/den.json")).unwrap()).unwrap();
    assert!(list.as_object_mut().unwrap().remove("units").is_some());
    let bytes = serde_json::to_vec_pretty(&list).unwrap();
    let seed = std::fs::read_to_string(w.at("den.key")).unwrap();
    let seed = std::array::from_fn(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap());
    let signature = ed25519_dalek::Signer::sign(&ed25519_dalek::SigningKey::from_bytes(&seed), &bytes);
    let signature: String = signature.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(w.at("den/den.json"), &bytes).unwrap();
    std::fs::write(w.at("den/den.signed"), [format!("{signature}\n").as_bytes(), &bytes].concat()).unwrap();
    std::fs::remove_file(w.at("den/assets/units.json")).unwrap();
    w.fails(".", &["den", "check", "den", "--base", "before"], "lost its signed unit catalog");
    assert_eq!(w.ok(".", &["script", "check_rows"]).trim(), "fn main() { /* new */ }");
    w.ok(".", &["den", "history"]);
}
