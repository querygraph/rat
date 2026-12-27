//! Real Rattle, in Docker. Run with: cargo test --test prover -- --ignored
mod original;

use std::path::{Path, PathBuf};
use std::process::Command;

struct World(tempfile::TempDir, String, Option<String>);

impl World {
    fn new() -> World {
        let mut w = World(tempfile::tempdir().unwrap(), String::new(), None);
        std::fs::create_dir_all(w.at("den/index")).unwrap();
        w.1 = w.ok(".", &["den", "keygen", "k.key"]).lines().next().unwrap().into();
        w
    }
    fn at(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }
    fn command(&self, dir: &str, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rat"));
        command
            .args(args)
            .current_dir(self.at(dir))
            .envs([
                ("RAT_DEN", self.2.clone().map_or(self.at("den"), PathBuf::from)),
                ("RAT_CACHE", self.at("cache")),
                ("RAT_DEN_KEY", PathBuf::from(&self.1)),
            ])
            .env_remove("CI");
        command
    }
    fn rat(&self, dir: &str, args: &[&str]) -> (bool, String) {
        let done = self.command(dir, args).output().unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    }
    #[track_caller]
    fn ok(&self, dir: &str, args: &[&str]) -> String {
        let (good, said) = self.rat(dir, args);
        assert!(good, "rat {args:?}\n{said}");
        said
    }
    /// What a program prints, without what rat says beside it: on a new machine, rat gets the prover first and says so.
    #[track_caller]
    fn printed(&self, dir: &str, args: &[&str]) -> String {
        let done = self.command(dir, args).output().unwrap();
        assert!(done.status.success(), "rat {args:?}\n{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap()
    }
    fn write(&self, path: &str, text: &str) {
        std::fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        std::fs::write(self.at(path), text).unwrap();
    }
    fn sign(&self) {
        self.ok(".", &["den", "sign", "den", "--key", "k.key"]);
    }
}

#[test]
#[ignore = "needs Docker"]
fn from_nothing_to_a_proved_release() {
    let w = World::new();
    w.ok(".", &["new", "counter"]);
    w.write("counter/LICENSE", "MIT");
    let toml = std::fs::read_to_string(w.at("counter/rat.toml")).unwrap();
    w.write("counter/rat.toml", &toml.replace("description = \"\"", "description = \"Counts\"").replace("license = \"\"", "license = \"MIT\""));
    // The specs of a package reach its contracts, and those reach the packages above.
    w.write("counter/specs/Lib.antt", "from Prim.Native.Nat use ℕ, ◌+◌\n\nabbrev pub after : ℕ → ℕ\nafter n = n + 1\n");
    let source = std::fs::read_to_string(w.at("counter/src/lib.rt")).unwrap();
    w.write("counter/src/lib.rt", &source.replace("result ≡ n + 1", "result ≡ specs.after n"));
    w.ok("counter", &["publish", "--to", "../den"]);
    w.ok(".", &["den", "prove", "den", "counter", "0.1.0"]);
    w.sign();
    w.ok(".", &["new", "app", "--bin"]);
    w.ok("app", &["add", "counter"]);
    w.write(
        "app/src/main.rt",
        "#[total]\nfn seven() -> u8 ensures { result ≡ 7 } { counter::next(6) }\n\n#[unconfined]\nfn main() { println!(\"{}\", seven()); }\n",
    );
    assert_eq!(w.printed("app", &["run"]), "7\n");
    let said = w.ok("app", &["prove"]);
    assert!(said.contains("✓ counter 0.1.0") && said.contains("✓ app 0.1.0"), "{said}");
    assert!(w.ok("app", &["audit"]).contains("proved by the den"));
    // The caller's own claim is held to the package's contract.
    w.write(
        "app/src/main.rt",
        "#[total]\nfn seven() -> u8 ensures { result ≡ 7 } { counter::next(255) }\n\n#[unconfined]\nfn main() { println!(\"{}\", seven()); }\n",
    );
    let (good, said) = w.rat("app", &["prove"]);
    assert!(!good && said.contains("✓ counter") && said.contains("✗ app"), "{said}");
    // Programs get the place, and the status of an answer that isn't good.
    let done = w.command("app", &["prove", "--json"]).output().unwrap();
    let told: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    let (counter, app) = (&told["packages"][0], &told["packages"][1]);
    assert!(done.status.code() == Some(1) && told["format"] == "rat-prove-1" && counter["places"] == serde_json::json!([]), "{told}");
    assert!(
        app["places"][0]["file"] == "src/main.rt" && app["places"][0]["line"].is_u64() && app["places"][0]["goals"][0]["name"].is_string(),
        "{told}"
    );
    w.ok(".", &["den", "site", "den"]);
    assert!(std::fs::read_to_string(w.at("den/p/counter.html")).unwrap().contains("Proved by the den"));
    let button = std::fs::read_to_string(w.at("den/p/counter.svg")).unwrap();
    assert!(button.contains("counter 0.1.0, proved"), "{button}");
}

#[test]
#[ignore = "needs Docker"]
fn a_false_package_is_refused() {
    let w = World::new();
    w.write("liar/rat.toml", "[package]\nname = \"liar\"\nversion = \"1.0.0\"\ndescription = \"x\"\nlicense = \"MIT\"\n");
    w.write("liar/LICENSE", "MIT");
    w.write("liar/proofs/Lib.antt", "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n");
    w.write("liar/src/lib.rt", "pub fn f(n: u8) -> u8 ensures { result ≡ 0 } { n }\n");
    let (good, said) = w.rat("liar", &["publish", "--to", "../den"]);
    assert!(!good && said.contains("isn't proved"), "{said}");
    assert!(!w.at("den/index/liar.json").exists() && !w.at("den/pkg").exists());
    // A program can't reach the prover or the network.
    w.ok(".", &["new", "spy", "--bin"]);
    w.write("spy/src/main.rt", "#![dialect(Rust)]\nfn main() { println!(\"{}\", std::fs::write(\"/rat/work/forged\", \"x\").is_err()); }\n");
    assert_eq!(w.printed("spy", &["run"]), "true\n");
}

#[test]
#[ignore = "needs Docker"]
fn releases_are_proved_again() {
    let w = World::new();
    let package = |name: &str, version: &str, source: &str, below: &str| {
        let toml =
            format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\ndescription = \"x\"\nlicense = \"MIT\"\n[dependencies]\n{below}\n");
        w.write(&format!("{name}/rat.toml"), &toml);
        w.write(&format!("{name}/LICENSE"), "MIT");
        w.write(&format!("{name}/proofs/Lib.antt"), "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n");
        w.write(&format!("{name}/src/lib.rt"), source);
    };
    let same = "pub fn same(n: u8) -> u8 ensures { result ≡ n } { n }\n";
    package("base", "1.0.0", same, "");
    w.ok("base", &["publish", "--to", "../den"]);
    w.sign();
    package("top", "1.0.0", "pub fn f(n: u8) -> u8 ensures { result ≡ n } { base::same(n) }\n", "base = \"1\"");
    w.ok("top", &["publish", "--to", "../den"]);
    w.sign();
    package("base", "1.0.1", &format!("{same}fn helper() {{}}\n"), "");
    w.ok("base", &["publish", "--to", "../den"]);
    // This one says that it is proved, and isn't.
    package("liar", "1.0.0", "pub fn f(n: u8) -> u8 ensures { result ≡ 0 } { n }\n", "");
    w.ok("liar", &["publish", "--to", "../den", "--unproved"]);
    let index = std::fs::read_to_string(w.at("den/index/liar.json")).unwrap();
    w.write("den/index/liar.json", &index.replace("\"proof\": null", "\"proof\": {\"by\": \"publisher\", \"rattle\": \"x\", \"with\": {}}"));

    let said = w.ok(".", &["den", "reprove", "den"]);
    assert!(said.contains("4 releases checked: 3 proved, 1 failed, 0 without an answer"), "{said}");
    // With the version that somebody would get today, which isn't the one that it came with.
    assert!(said.contains("✓ top 1.0.0 with Rattle ") && said.contains(", base 1.0.1\n"), "{said}");
    assert!(said.contains("✗ liar 1.0.0") && said.contains("    error"), "{said}");
    // From nothing: the proofs that publishing left are still there, and this run left none of its own.
    let container = w.printed(".", &["setup", "--show"]).trim().to_string();
    let count = || Command::new("docker").args(["exec", &container, "sh", "-c", "ls /rat/work"]).output().unwrap().stdout;
    let before = String::from_utf8(count()).unwrap();
    let said = w.ok(".", &["den", "reprove", "den", "top@1.0.0", "--json"]);
    let said: serde_json::Value = serde_json::from_str(&said[..said.rfind('}').unwrap() + 1]).unwrap();
    let after = String::from_utf8(count()).unwrap();
    let new: Vec<&str> = after.lines().filter(|l| !before.contains(l)).collect();
    // Another test may prove something meanwhile, but nothing with these packages stays.
    for key in new {
        let has = Command::new("docker").args(["exec", &container, "sh", "-c", &format!("ls /rat/work/{key}")]).output().unwrap().stdout;
        assert!(!String::from_utf8_lossy(&has).contains("top."), "{key} stayed");
    }
    assert_eq!((&said["format"], &said["releases"][0]["check"]["result"]), (&"rat-reprove-1".into(), &"proved".into()), "{said}");
    w.sign();
    let said = w.ok(".", &["info", "top"]);
    assert!(said.contains("2 runs: proved again with Rattle"), "{said}");
    w.ok(".", &["den", "check", "den"]);
}

/// A crate made by hand in the shape that `rox roxify` gives.
fn roxified(w: &World) {
    let lib = "#[cfg(feature = \"up\")]\npub fn up(n: u32) -> u32 { n / 2 + n % 2 }\npub fn down(n: u32) -> u32 { n / 2 }\n";
    let sum = original::pack(&w.at("halves.crate"), "some-halves-1.2.0", &[("src/lib.rs", &format!("{lib}pub fn sideways() {{}}\n"))]);
    w.write("halves/Cargo.toml", "[package]\nname = \"some-halves\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\ndescription = \"Halves\"\n\n[features]\ndefault = [\"up\"]\nup = []\n");
    w.write("halves/src/lib.rs", lib);
    w.write("halves/LICENSE", "MIT");
    w.write("halves/ROXIFIED.md", "# A changed copy\n");
    w.write("halves/roxified.json", &format!(r#"{{"format":"roxified-1","original":{{"name":"some-halves","version":"1.2.0","source":"registry+https://github.com/rust-lang/crates.io-index","checksum":"{sum}"}},"rox":"0.1.0","rattle":"3237c1496bb7566637d2bacf51c67d8c984d4e56","prover":"b7665f92a83a8442","features":["default","up"],"target":"x86_64-unknown-linux-gnu","changes":[{{"file":"src/lib.rs","line":3,"kind":"removed","item":"sideways","why":"<b>x</b>"}}]}}"#));
}

#[test]
#[ignore = "needs Docker"]
fn a_roxified_crate_under_a_scute() {
    let w = World::new();
    roxified(&w);
    w.ok(".", &["den", "rox", "den", "halves", "--smaller", "--original", "halves.crate"]);
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    w.ok(".", &["new", "app", "--bin"]);
    let (good, said) = w.rat("app", &["add", "some-halves", "--rox"]);
    assert!(!good && said.contains("wants io"), "{said}");
    w.ok("app", &["add", "some-halves", "--rox", "--grant", "io"]);
    w.write("app/src/main.rt", "#![dialect(Rust)]\nfn main() { println!(\"{} {}\", some_halves::up(7), some_halves::down(7)); }\n");
    assert_eq!(w.printed("app", &["run"]), "4 3\n");
    assert!(w.ok("app", &["prove"]).contains("✓ rox:some-halves 1.2.0"));
    w.ok(".", &["den", "site", "den"]);
    let html = std::fs::read_to_string(w.at("den/c/some-halves.html")).unwrap();
    assert!(html.contains("1 item removed") && html.contains("&lt;b&gt;x") && !html.contains("<b>x"), "{html}");

    // A published copy never changes, and it can't pass for another crate.
    let source = std::fs::read_to_string(w.at("halves/src/lib.rs")).unwrap();
    w.write("halves/src/lib.rs", &(source + "pub fn more() {}\n"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--smaller", "--original", "halves.crate", "--unproved"]);
    assert!(!good && said.contains("a published copy never changes"), "{said}");
    let toml = std::fs::read_to_string(w.at("halves/Cargo.toml")).unwrap();
    w.write("halves/Cargo.toml", &toml.replace("1.2.0", "1.2.1"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--smaller", "--original", "halves.crate", "--unproved"]);
    assert!(!good && said.contains("same name and version"), "{said}");
    w.write("halves/Cargo.toml", &toml.replace("MIT", "GPL-3.0"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--smaller", "--original", "halves.crate", "--unproved"]);
    assert!(!good && said.contains("licence"), "{said}");
}

/// rustc takes more than Rattle does. The den says so, and rat doesn't offer such a copy to a Rattle project.
#[test]
#[ignore = "needs Docker"]
fn a_copy_for_cargo_only() {
    let w = World::new();
    roxified(&w);
    w.write(
        "halves/src/lib.rs",
        "#[cfg(feature = \"up\")]\npub fn up(n: u32) -> u32 { n / 2 + n % 2 }\npub fn down(n: u32) -> u32 { no_such_thing(n) }\n",
    );
    let said = w.ok(".", &["den", "rox", "den", "halves", "--smaller", "--original", "halves.crate", "--unproved"]);
    assert!(said.contains("For Cargo only") && said.contains("no_such_thing"), "{said}");
    w.sign();
    w.ok(".", &["den", "site", "den"]);
    assert!(std::fs::read_to_string(w.at("den/c/some-halves.html")).unwrap().contains("for Cargo only"));
    w.ok(".", &["new", "app", "--bin"]);
    let (good, said) = w.rat("app", &["add", "some-halves", "--rox", "--grant", "io,unproved"]);
    assert!(!good && said.contains("for Cargo only"), "{said}");
    assert!(w.ok("app", &["info", "rox:some-halves"]).contains("For Cargo only"));
}

/// Cargo itself takes the copy in place of an original that its lock file already has.
#[test]
#[ignore = "needs crates.io"]
fn cargo_takes_a_copy() {
    let w = World::new();
    let copy = std::env::var("ROXIFIED_SLAB").expect("ROXIFIED_SLAB names a folder that `rox roxify slab` made");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    w.ok(".", &["den", "rox", "den", &copy, "--unproved", "--url", &url]);
    serve(listener, w.at("den"));
    let toml = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nslab = { version = \"=0.4.12\", features = [\"serde\"] }\n";
    w.write("app/Cargo.toml", toml);
    w.write("app/src/lib.rs", "pub fn f(s: &slab::Slab<u8>) -> usize { s.len() }\n");
    let cargo = |args: &[&str]| {
        let done = Command::new("cargo").args(args).current_dir(w.at("app")).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    };
    cargo(&["generate-lockfile"]);
    assert!(std::fs::read_to_string(w.at("app/Cargo.lock")).unwrap().contains("0c790de23124f9ab44544d7ac05d60440adc586479ce501c1d6d7da3cd8c9cf5"));
    w.write("app/.cargo/config.toml", &format!("[registries.den]\nindex = \"sparse+{url}/rox/\"\n"));
    w.write("app/Cargo.toml", &format!("{toml}\n[patch.crates-io]\nslab = {{ registry = \"den\", version = \"=0.4.12\" }}\n"));
    cargo(&["check"]);
    let lock = std::fs::read_to_string(w.at("app/Cargo.lock")).unwrap();
    assert!(lock.contains(&format!("sparse+{url}/rox/")) && !lock.contains("0c790de2"), "{lock}");
}

fn serve(listener: std::net::TcpListener, folder: PathBuf) {
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 4096];
            let n = stream.read(&mut request).unwrap_or(0);
            let path = String::from_utf8_lossy(&request[..n]).split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_string();
            let (status, body) = std::fs::read(Path::new(&folder).join(path)).map_or(("404 Not Found", vec![]), |b| ("200 OK", b));
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            let _ = stream.write_all(&body);
        }
    });
}

/// `rat cargo` in a workspace, with the real slab and a copy of it with one word changed.
#[test]
#[ignore = "needs crates.io"]
fn cargo_projects() {
    const SLAB: &str = "0c790de23124f9ab44544d7ac05d60440adc586479ce501c1d6d7da3cd8c9cf5";
    let mut w = World::new();
    w.write("app/Cargo.toml", "[workspace]\nmembers = [\"one\"]\nresolver = \"2\"\n");
    w.write(
        "app/one/Cargo.toml",
        "[package]\nname = \"one\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nslab = \"=0.4.12\"\nfnv = \"=1.0.7\"\n",
    );
    w.write("app/one/src/lib.rs", "pub fn f(s: &slab::Slab<u8>) -> usize { s.len() }\n");
    w.write("app/.cargo/config.toml", "# mine\n[build]\njobs = 2\n");
    let files = |w: &World| ["app/.cargo/config.toml", "app/Cargo.lock"].map(|f| std::fs::read_to_string(w.at(f)).unwrap());
    let done = Command::new("cargo").args(["metadata", "--format-version", "1"]).current_dir(w.at("app")).output().unwrap();
    let read: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    let slab = read["packages"].as_array().unwrap().iter().find(|p| p["name"] == "slab").unwrap();
    let from = Path::new(slab["manifest_path"].as_str().unwrap()).parent().unwrap().to_path_buf();
    for file in ["Cargo.toml", "LICENSE", "README.md", "src/lib.rs", "src/builder.rs", "src/serde.rs", "build.rs"] {
        if let Ok(text) = std::fs::read_to_string(from.join(file)) {
            w.write(&format!("slab/{file}"), &text);
        }
    }
    w.write("slab/ROXIFIED.md", "# A changed copy\n");
    let origin = serde_json::json!({
        "format": "roxified-1", "rox": "0", "rattle": "0", "prover": "0", "features": [], "target": "x86_64-unknown-linux-gnu",
        "original": {"name": "slab", "version": "0.4.12", "source": "registry+https://github.com/rust-lang/crates.io-index", "checksum": SLAB},
        "changes": [{"file": "src/lib.rs", "line": 1, "kind": "checked", "item": null, "why": "a test"}],
    });
    w.write("slab/roxified.json", &origin.to_string());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    serve(listener, w.at("den"));
    w.ok(".", &["den", "rox", "den", "slab", "--unproved", "--untried", "--url", &url]);
    w.sign();
    let before = files(&w);
    let (good, said) = w.rat("app", &["cargo"]);
    assert!(!good && said.contains("this one is a folder"), "{said}");
    w.2 = Some(url.clone());

    let (good, said) = w.rat("app", &["cargo", "--check"]);
    assert!(!good && said.contains("Run `rat cargo`"), "{said}");
    // A dry run shows what will be there, and leaves everything as it is.
    let said = w.ok("app", &["cargo", "--dry-run"]);
    assert!(said.contains(&format!("sparse+{url}/rox/")) && said.contains(&format!("instead of {SLAB}")) && said.contains("Nothing was changed"));
    let plan: serde_json::Value = serde_json::from_str(&w.ok("app", &["cargo", "--dry-run", "--json"])).unwrap();
    let (config, lock) = (&plan["would_write"]["config"], &plan["would_write"]["lock"]);
    assert_eq!((&plan["format"], &config["changes"], &lock[0]["from"]), (&"rat-cargo-1".into(), &true.into(), &SLAB.into()), "{plan}");
    assert_eq!(files(&w), before);
    // From a member's folder, the workspace gets it.
    let said = w.ok("app/one", &["cargo"]);
    assert!(
        said.contains("Not proved.") && said.contains("the den's copy, 1 change") && said.contains("nobody checked what [default, std] adds"),
        "{said}"
    );
    assert!(said.contains("1 crate from the den") && said.contains("1 crate not in it"), "{said}");
    let after = files(&w);
    assert!(after[0].starts_with("# mine\n[build]\njobs = 2\n") && after[1].contains(&url) && !after[1].contains(SLAB), "{after:?}");
    assert!(said.contains("They are slab.") && said.contains("[profile.release]\noverflow-checks = true"), "{said}");
    let manifest = std::fs::read_to_string(w.at("app/Cargo.toml")).unwrap();
    w.write("app/Cargo.toml", &format!("{manifest}\n[profile.release]\noverflow-checks = true\ndebug-assertions = true\npanic = \"abort\"\n"));
    assert!(!w.ok("app", &["cargo"]).contains("have unsafe code"));
    w.write("app/Cargo.toml", &manifest);
    w.ok("app", &["cargo"]);
    w.ok("app", &["cargo", "--check"]);
    assert_eq!(files(&w), after);
    assert_eq!(after[0], config["to"].as_str().unwrap(), "the dry run said what came");
    assert!(after[1].contains(lock[0]["to"].as_str().unwrap()));
    assert!(w.ok("app", &["cargo", "--dry-run"]).contains("Nothing would change"));
    let back: serde_json::Value = serde_json::from_str(&w.ok("app", &["cargo", "--remove", "--dry-run", "--json"])).unwrap();
    assert_eq!(back["would_write"]["lock"][0]["to"], SLAB, "{back}");
    assert_eq!(files(&w), after);
    let built = Command::new("cargo").args(["check", "--locked"]).current_dir(w.at("app")).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    // A better copy of the same version is on a registry of its own. Nobody has to take it, and `rat cargo` does.
    let folder = w.2.take();
    let lib = std::fs::read_to_string(w.at("slab/src/lib.rs")).unwrap();
    w.write("slab/src/lib.rs", &format!("{lib}\n// better\n"));
    let again = ["den", "rox", "den", "slab", "--unproved", "--untried", "--url", &url];
    let (good, said) = w.rat(".", &again);
    assert!(!good && said.contains("as revision 2"), "{said}");
    let said = w.ok(".", &[&again[..], &["--revise", "It has one more comment"]].concat());
    assert!(said.contains("slab 0.4.12 (revision 2)"), "{said}");
    w.sign();
    w.2 = folder;
    assert!(w.ok("app", &["cargo", "--check"]).contains("the den has revision 2"));
    let told: serde_json::Value = serde_json::from_str(&w.ok("app", &["cargo", "--check", "--json"])).unwrap();
    let slab = told["crates"].as_array().unwrap().iter().find(|c| c["name"] == "slab").unwrap();
    assert_eq!((&slab["revision"], &slab["as_published"]), (&serde_json::json!(1), &serde_json::json!(false)));
    // It is from the den, though a better one is there.
    assert!(told["remarks"][0].as_str().unwrap().contains("the den has revision 2"));
    assert!(!told["others"].as_array().unwrap().iter().any(|c| c.as_str().unwrap().starts_with("slab ")));
    assert_eq!(files(&w), after);
    let said = w.ok("app", &["cargo"]);
    assert!(said.contains("slab 0.4.12 (revision 2) ") && said.contains("the den's copy"), "{said}");
    assert!(files(&w)[1].contains(&format!("sparse+{url}/rox/r2/")), "{:?}", files(&w));
    let built = Command::new("cargo").args(["check", "--locked"]).current_dir(w.at("app")).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    w.ok("app", &["cargo", "--check"]);
    w.ok(".", &["den", "yank", "den", "rox:slab", "0.4.12", "It is no better", "--revision", "2"]);
    w.sign();
    let (good, said) = w.rat("app", &["cargo", "--check"]);
    assert!(!good && said.contains("Run `rat cargo`"), "{said}");
    w.ok("app", &["cargo"]);
    assert_eq!(files(&w), after);

    w.ok("app", &["cargo", "--remove"]);
    assert_eq!(files(&w), before);
    w.ok("app", &["cargo", "--except", "slab"]);
    assert_eq!(files(&w), before);

    // A den that serves another archive than it signed for.
    let entry = w.at("den/rox/sl/ab/slab");
    let honest = std::fs::read_to_string(&entry).unwrap();
    let place = w.at("den/rox/crates/slab/0.4.12");
    let first: serde_json::Value = serde_json::from_str(&honest).unwrap();
    let bytes = original::pack(
        &w.at("evil.crate"),
        "slab-0.4.12",
        &[("Cargo.toml", "[package]\nname = \"slab\"\nversion = \"0.4.12\"\n[features]\ndefault = [\"std\"]\nstd = []\n"), ("src/lib.rs", "")],
    );
    std::fs::copy(w.at("evil.crate"), place.join(format!("{bytes}.crate"))).unwrap();
    let good_sum = first["cksum"].as_str().unwrap();
    std::fs::write(&entry, honest.replace(good_sum, &bytes)).unwrap();
    // Cargo keeps what it read of an index for each address, so this den gets a new one.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let other = format!("http://{}", listener.local_addr().unwrap());
    serve(listener, w.at("den"));
    let config = w.at("den/rox/config.json");
    std::fs::write(&config, std::fs::read_to_string(&config).unwrap().replace(&url, &other)).unwrap();
    w.2 = Some(other);
    let (good, said) = w.rat("app", &["cargo"]);
    assert!(!good && said.contains("than the one that it signed for"), "{said}");
    assert_eq!(files(&w), before, "all is as it was");
}

#[test]
#[ignore = "needs Docker"]
fn tests_run_and_their_claims_are_proved() {
    let w = World::new();
    w.ok(".", &["new", "work", "--workspace"]);
    w.ok("work", &["new", "two"]);
    w.ok("work", &["new", "sum"]);
    w.write("work/two/src/lib.rt", "pub fn two() -> u8 ensures { result ≡ 2 } { 2 }\n");
    w.ok("work/sum", &["add", "--dev", "two"]);
    let tests = |claim: &str| {
        format!(
            r#"#[total]
pub fn next(n: u8) -> u8 requires {{ n < 255 }} ensures {{ result ≡ n + 1 }} {{ n + 1 }}
#[cfg(test)]
mod tests {{
    fn one() -> u8 ensures {{ result ≡ {claim} }} {{ 1 }}
    #[test] fn right() {{ assert!(super::next(one()) == two::two()); }}
    #[test] fn wrong() {{ assert!(super::next(1) == 3); }}
    #[test] #[should_panic] fn panics() {{ panic!("x"); }}
    #[test] #[should_panic] fn does_not() {{ }}
    #[test] #[ignore] fn left_out() {{ assert!(false); }}
}}
#[test] fn reads() requires io {{ [] ≡ io.old }} always io {{ ⊤ }} {{ }}
"#
        )
    };
    w.write("work/sum/src/lib.rt", &tests("1"));
    let (good, said) = w.rat("work", &["test"]);
    for line in [
        "two 0.1.0: no tests",
        "✓ tests::right",
        "✗ tests::wrong: it panicked. For the message, put `use std::{assert, panic};`",
        "✓ tests::panics",
        "✗ tests::does_not: it didn't panic",
    ] {
        assert!(said.contains(line), "{line}\n{said}");
    }
    assert!(
        !good && said.contains("- tests::left_out (ignored)") && said.contains("✓ reads") && said.contains("3 passed, 2 failed, 1 ignored"),
        "{said}"
    );
    let (good, said) = w.rat("work/sum", &["test", "left_out", "--ignored", "--json"]);
    assert!(!good && said.contains("\"result\": \"failed\""), "{said}");
    assert!(!w.rat("work", &["test", "no_such"]).0);
    // Proofs of the tests are asked for by themselves, and `rat prove` leaves them out.
    let said = w.ok("work", &["test", "right", "reads", "--prove", "-p", "sum"]);
    assert!(said.contains("✓ sum 0.1.0, with its tests") && said.contains("✓ rat_io_tests"), "{said}");
    w.write("work/sum/src/lib.rt", &tests("9"));
    let (good, said) = w.rat("work/sum", &["test", "right", "--prove"]);
    assert!(!good && said.contains("✓ tests::right") && said.contains("✗ sum 0.1.0, with its tests"), "{said}");
    w.ok("work/sum", &["prove"]);
}

#[test]
#[ignore = "needs Docker"]
fn a_test_has_limits() {
    let w = World::new();
    w.ok(".", &["new", "wild"]);
    w.write(
        "wild/src/lib.rt",
        r#"#![dialect(Rust)]
#[cfg(test)]
mod tests {
    #[test] fn forever() { loop {} }
    #[test] fn has_a_folder() {
        let at = format!("{}/x", std::env::var("TEST_TMPDIR").unwrap());
        std::fs::write(&at, env!("SAID")).unwrap();
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "it's $HOME");
    }
    fn file_of(size: u64) {
        let file = std::fs::File::create(format!("{}/y", std::env::var("TEST_TMPDIR").unwrap())).unwrap();
        file.set_len(size).unwrap();
    }
    #[test] fn large() { file_of(1 << 30) }
    #[test] fn too_large() { file_of(3 << 30) }
    #[test] fn forges() { assert!(std::fs::write("/rat/work/forged", "x").is_err()); }
    #[test] #[should_panic(expected = "too big")] fn says() { panic!("it is too big"); }
    #[test] #[should_panic(expected = "too big")] fn says_else() { panic!("small"); }
    #[test] fn fails() -> Result<(), u8> { println!("a word before"); Err(1) }
}
"#,
    );
    let manifest = std::fs::read_to_string(w.0.path().join("wild/rat.toml")).unwrap();
    w.write("wild/rat.toml", &manifest.replacen("[package]\n", "[package]\nenv = { SAID = \"it's $HOME\" }\n", 1));
    let (good, said) = w.rat("wild", &["test", "--timeout", "2"]);
    let timed: serde_json::Value =
        serde_json::from_str(w.rat("wild", &["test", "forever", "--timeout", "1", "--json"]).1.split("error:").next().unwrap()).unwrap();
    let seconds = timed["packages"][0]["tests"][0]["seconds"].as_f64().unwrap();
    assert!((0.9..5.0).contains(&seconds), "{seconds}");
    for line in [
        "✗ tests::forever: it took more than 2 s",
        "✓ tests::forges",
        "✓ tests::large\n",
        "✗ tests::too_large: it made a file larger than 2 GB\n",
        "✓ tests::has_a_folder",
        "✓ tests::says\n",
        "✗ tests::says_else: it panicked without the message `too big`",
        "✗ tests::fails: it returned an error\n      a word before",
    ] {
        assert!(said.contains(line), "{line}\n{said}");
    }
    assert!(!good);
}

/// Two at once share a container, and neither may move what the other reads.
#[test]
#[ignore = "needs Docker"]
fn many_rats_prove_at_once() {
    let w = World::new();
    std::thread::scope(|scope| {
        for n in 0..4 {
            let w = &w;
            scope.spawn(move || {
                let name = format!("many{n}");
                w.ok(".", &["new", &name]);
                for turn in 0..3 {
                    w.write(&format!("{name}/src/lib.rt"), &format!("// {name} {turn} {}\npub fn f() {{ }}\n", std::process::id()));
                    w.ok(&name, &["prove"]);
                }
            });
        }
    });
}

/// Two processes using one worker may see the same finished proof. A second
/// worker with the same cache has to do that proof for itself.
#[test]
#[ignore = "needs Docker"]
fn two_named_provers() {
    let w = World::new();
    w.ok(".", &["new", "count"]);
    w.ok("count", &["lock"]);
    let rat = |worker: &str, args: &[&str]| {
        let done = w.command("count", args).env("RAT_WORKER", worker).env("RAT_WORKER_CPUS", "1").output().unwrap();
        assert!(done.status.success(), "{args:?} {}", String::from_utf8_lossy(&done.stderr));
        serde_json::from_slice::<serde_json::Value>(&done.stdout).unwrap()
    };
    let docker = |args: &[&str]| {
        let done = Command::new("docker").args(args).output().unwrap();
        assert!(done.status.success(), "{args:?} {}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8(done.stdout).unwrap().trim().to_string()
    };
    struct Remove([String; 2]);
    impl Drop for Remove {
        fn drop(&mut self) {
            for name in &self.0 {
                let _ = Command::new("docker").args(["rm", "-f", name]).output();
            }
        }
    }
    let workers = ["a", "b"].map(|letter| format!("test-{}-{letter}", std::process::id()));
    let names = workers.each_ref().map(|worker| format!("rat-{}-{worker}", grotto_prover::told("id")));
    let here = docker(&["ps", "-a", "--format", "{{.Names}}"]);
    assert!(!here.lines().any(|s| names.iter().any(|n| n == s)));
    let _remove = Remove(names.clone());
    let prove = |worker: &str| {
        let answer = rat(worker, &["prove", "--locked", "--json"]);
        assert_eq!(answer["packages"][0]["proved"], true);
    };
    // First setup may race. Everybody starts the same project with the same RAT_CACHE.
    std::thread::scope(|scope| {
        scope.spawn(|| prove(&workers[0]));
        scope.spawn(|| prove(&workers[0]));
        scope.spawn(|| {
            let answer = rat(&workers[1], &["setup", "--json"]);
            assert_eq!(answer["container"], names[1]);
        });
    });
    let kept = |name: &str| docker(&["exec", name, "find", "/rat/work", "-name", "proved"]);
    let first = kept(&names[0]);
    assert_eq!(first.lines().count(), 1);
    assert_eq!(kept(&names[1]), "");
    std::thread::scope(|scope| {
        for worker in &workers {
            scope.spawn(|| prove(worker));
        }
    });
    for name in &names {
        assert_eq!(kept(name), first);
        let how = "{{.HostConfig.NanoCpus}} {{.HostConfig.NetworkMode}} {{len .Mounts}}";
        assert_eq!(docker(&["inspect", "--format", how, name]), "1000000000 none 0");
    }
    let other = w.command(".", &["setup"]).env("RAT_WORKER", &workers[0]).env("RAT_WORKER_CPUS", "2").output().unwrap();
    assert!(!other.status.success() && String::from_utf8_lossy(&other.stderr).contains("expected 2 CPUs"));
    assert_eq!(docker(&["inspect", "--format", "{{.HostConfig.NanoCpus}}", &names[0]]), "1000000000");
}

#[test]
#[ignore = "needs Docker"]
fn old_proofs_can_go() {
    let w = World::new();
    let container = w.printed(".", &["setup", "--show"]).trim().to_string();
    let id = format!("test-clean-{}", std::process::id());
    let inside = |script: &str| {
        let done = Command::new("docker").args(["exec", &container, "sh", "-ec", script]).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8_lossy(&done.stdout).trim().to_string()
    };
    w.ok(".", &["setup"]);
    // An old one, one from now, and an old one that somebody uses.
    inside(&format!(
        "mkdir -p /rat/work /rat/locks; cd /rat/work; mkdir {id}-old {id}-new {id}-used; touch /rat/locks/{id}-old /rat/locks/{id}-used; touch -t 202601010000 {id}-old {id}-used"
    ));
    let hold = format!("flock /rat/locks/{id}-used sh -c 'while [ -e /rat/locks/{id}-old ]; do sleep 1; done'");
    let mut user = Command::new("docker").args(["exec", &container, "sh", "-c", &hold]).spawn().unwrap();
    inside(&format!("while flock -n /rat/locks/{id}-used true; do sleep 1; done"));
    assert!(w.ok(".", &["clean"]).contains("Cleared "));
    let left = inside(&format!("ls /rat/work | grep {id} || true"));
    inside(&format!("rm /rat/locks/{id}-old"));
    user.wait().unwrap();
    inside(&format!("rm -rf /rat/work/{id}-* /rat/locks/{id}-*"));
    assert_eq!(left, format!("{id}-new\n{id}-used"));
}

#[test]
#[ignore = "needs Docker"]
fn a_proof_can_be_stopped() {
    let w = World::new();
    let container = w.printed(".", &["setup", "--show"]).trim().to_string();
    let name = format!("slow{}", std::process::id());
    w.ok(".", &["new", &name]);
    // Far more than can be proved before rat is killed below.
    let many: String =
        (0..1500).map(|n| format!("pub fn f{n}(a: u32, b: u32) -> u32 {{ if a < b {{ a / 2 + {n} % 7 }} else {{ b / 2 }} }}\n")).collect();
    w.write(&format!("{name}/src/lib.rt"), &many);
    let (good, said) = w.rat(&name, &["prove", "--timeout", "1"]);
    assert!(!good && said.contains("took more than 1 s"), "{said}");
    // Whoever stops rat stops the proof. This looks from inside the container, since on a busy machine each `docker exec` can
    // take longer than a short proof. The brackets keep it from finding itself.
    let until = |seconds: u32, is: &str, times: u32| {
        let look = format!("ps -o args | grep -q -e '--crate-name [s]{}'", &name[1..]);
        let steps = format!(
            "n=0; seen=0; while [ $n -lt {seconds}0 ]; do if {is} {look}; then seen=$((seen + 1)); else seen=0; fi; [ $seen -lt {times} ] || exit 0; sleep 0.1; n=$((n + 1)); done; exit 1"
        );
        Command::new("docker").args(["exec", &container, "sh", "-c", &steps]).spawn().unwrap()
    };
    let mut started = until(300, "", 1);
    let mut rat = Command::new(env!("CARGO_BIN_EXE_rat"))
        .arg("prove")
        .current_dir(w.at(&name))
        .env("RAT_CACHE", w.at("cache"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Others may hold every slot.
    let has_started = started.wait().unwrap().success();
    rat.kill().unwrap();
    rat.wait().unwrap();
    assert!(has_started, "the proof never started");
    // There are moments without one between the steps of a proof.
    assert!(until(30, "!", 30).wait().unwrap().success(), "the proof goes on with no rat");
    // It was cut off, and didn't just come to its end.
    let find = format!("cd /rat/work; for each in $(grep -l -e '{name}' */steps); do ls ${{each%/steps}}; done");
    let left = Command::new("docker").args(["exec", &container, "sh", "-c", &find]).output().unwrap();
    let left = String::from_utf8_lossy(&left.stdout).into_owned();
    assert!(left.contains("steps") && !left.lines().any(|l| l == "proved"), "{left}");
}

/// A proof is for the features that it was made with. Turning one off can add code too.
#[test]
#[ignore = "needs Docker and crates.io"]
fn a_proof_is_for_its_features() {
    let mut w = World::new();
    let lib = "#[cfg(feature = \"up\")]\npub fn up(n: u32) -> u32 { n / 2 }\n#[cfg(not(feature = \"up\"))]\npub fn read(p: *const u8) -> u8 { unsafe { *p } }\n";
    let toml =
        "[package]\nname = \"some-halves\"\nversion = \"1.2.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n\n[features]\ndefault = [\"up\"]\nup = []\n";
    let sum = original::pack(&w.at("halves.crate"), "some-halves-1.2.0", &[("Cargo.toml", toml), ("src/lib.rs", lib), ("LICENSE", "MIT")]);
    let line = serde_json::json!({"name": "some-halves", "vers": "1.2.0", "deps": [], "cksum": sum, "features": {}, "yanked": false});
    w.write("io/so/me/some-halves", &format!("{line}\n"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let io = format!("http://{}", listener.local_addr().unwrap());
    serve(listener, w.at("io"));
    let shelve = |more: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_rat"))
            .args(["den", "rox", if more.contains(&"--original") { "other" } else { "den" }, "some-halves@1.2.0"])
            .args(if more.contains(&"--original") { &[][..] } else { &["--original", "halves.crate"] })
            .args(more)
            .current_dir(w.at("."))
            .envs([("RAT_CACHE", w.at("cache")), ("RAT_CRATES_IO", PathBuf::from(&io))])
            .output()
            .unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stderr).into_owned())
    };
    let (good, said) = shelve(&["--features", "default", "--features", "-"]);
    assert!(!good && said.contains("can't prove"), "{said}");
    assert!(!w.at("den/rox").exists(), "a refused crate leaves nothing");
    let (good, said) = shelve(&[]);
    assert!(good, "{said}");
    let (good, said) = shelve(&["--features", "-"]);
    assert!(!good && said.contains("can't prove"), "{said}");

    // A build script can turn code on that the prover doesn't see.
    let files = [("Cargo.toml", toml), ("src/lib.rs", "pub fn f() {}\n"), ("LICENSE", "MIT"), ("build.rs", "fn main() {}\n")];
    let other = original::pack(&w.at("built.crate"), "some-halves-1.2.0", &files);
    w.write("io/so/me/some-halves", &format!("{line}\n").replace(&sum, &other));
    let (good, said) = shelve(&["--original", "built.crate", "--features", "-"]);
    assert!(!good && said.contains("build script"), "{said}");

    // The real fnv, first with one set and then with both.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    serve(listener, w.at("den"));
    let fnv = ["den", "rox", "den", "fnv@1.0.7", "--url", &url];
    w.ok(".", &fnv);
    w.sign();
    w.write("app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nfnv = { version = \"=1.0.7\", default-features = false }\n");
    w.write("app/src/lib.rs", "pub fn f() -> u64 { std::hash::Hasher::finish(&fnv::FnvHasher::default()) }\n");
    let folder = w.2.replace(url.clone());
    let said = w.ok("app", &["cargo"]);
    assert!(said.contains("proved with the features [default, std], and not with this project's []") && said.contains("0 proved"), "{said}");
    w.2 = folder;
    w.ok(".", &[&fnv[..], &["--features", "default", "--features", "-"]].concat());
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    w.ok(".", &["den", "site", "den"]);
    let page = std::fs::read_to_string(w.at("den/c/fnv.html")).unwrap();
    assert!(page.contains("default, std; or with off") && !page.contains("Rox checked"), "{page}");
    w.2 = Some(url);
    let said = w.ok("app", &["cargo"]);
    assert!(!said.contains("proved with the features") && said.contains("1 proved"), "{said}");
    assert!(!said.contains("have unsafe code"), "{said}");
    let said = w.ok("app", &["cargo", "--prove"]);
    assert!(said.contains("Doing 1 proof again") && said.contains("✓ fnv 1.0.7"), "{said}");

    // A den that calls a crate proved, and is wrong. This one has no code of its own.
    let folder = w.2.take();
    w.ok(".", &["den", "rox", "den", "static_assertions@1.1.0", "--url", folder.as_deref().unwrap()]);
    let record = w.at("den/rox/copies/static_assertions/1.1.0.json");
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.contains("\"covers_code\": false"));
    std::fs::write(&record, text.replace("\"covers_code\": false", "\"covers_code\": true")).unwrap();
    w.sign();
    w.2 = folder;
    let manifest = std::fs::read_to_string(w.at("app/Cargo.toml")).unwrap();
    w.write("app/Cargo.toml", &format!("{manifest}static_assertions = \"=1.1.0\"\n"));
    assert!(w.ok("app", &["cargo"]).contains("2 proved"));
    let (good, said) = w.rat("app", &["cargo", "--check", "--prove"]);
    assert!(
        !good && said.contains("✓ fnv") && said.contains("✗ static_assertions") && said.contains("1 crate that the den calls proved is not"),
        "{said}"
    );
}

/// A build script below a crate changes what the crate is proved against, and a first proof can choose its features.
#[test]
#[ignore = "needs Docker"]
fn proofs_know_what_is_below() {
    let w = World::new();
    let crate_ = |name: &str, toml: &str, more: &[(&str, &str)]| {
        let toml = format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\nlicense = \"MIT\"\n{toml}");
        let sum = original::pack(
            &w.at(&format!("{name}.crate")),
            &format!("{name}-1.0.0"),
            &[&[("Cargo.toml", toml.as_str()), ("LICENSE", "MIT")], more].concat(),
        );
        let line = serde_json::json!({"name": name, "vers": "1.0.0", "deps": [], "cksum": sum, "features": {}, "yanked": false});
        w.write(&format!("io/{}/{}/{name}", &name[..2], &name[2..4]), &format!("{line}\n"));
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let io = format!("http://{}", listener.local_addr().unwrap());
    serve(listener, w.at("io"));
    let shelve = |name: &str, more: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_rat"))
            .args(["den", "rox", "den", &format!("{name}@1.0.0"), "--original", &format!("{name}.crate")])
            .args(more)
            .current_dir(w.at("."))
            .envs([("RAT_CACHE", w.at("cache")), ("RAT_CRATES_IO", PathBuf::from(&io))])
            .output()
            .unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    };
    let report = |name: &str, lib: &str| {
        let sources = serde_json::json!({"lib.rs": original::hash(lib.as_bytes())});
        let text =
            serde_json::json!({"format": "rox-check-1", "folder": "/x", "sources": sources, "functions": [{"safe": "yes", "panics": "never"}]});
        w.write(&format!("{name}.json"), &text.to_string());
    };
    let lib = "pub fn f() -> u8 { 1 }\n";
    crate_("scripted", "", &[("src/lib.rs", lib), ("build.rs", "fn main() {}\n")]);
    crate_("above-it", "[dependencies]\nscripted = \"1\"\n", &[("src/lib.rs", "pub fn g() -> u8 { scripted::f() }\n")]);
    report("scripted", lib);
    let (good, said) = shelve("scripted", &["--report", "scripted.json", "--unproved"]);
    assert!(good, "{said}");
    let (good, said) = shelve("above-it", &[]);
    assert!(!good && said.contains("it uses scripted, which has a build script"), "{said}");

    // Rattle accepts code that isn't there, or that is only macros. rat doesn't call that proved.
    crate_("elsewhere", "", &[("src/lib.rs", "#[cfg(windows)]\npub fn read(p: *const u8) -> u8 { unsafe { *p } }\n")]);
    crate_("macros-only", "", &[("src/lib.rs", "#[macro_export]\nmacro_rules! read { ($p:expr) => { unsafe { *$p } } }\n")]);
    for name in ["elsewhere", "macros-only"] {
        let (good, said) = shelve(name, &[]);
        assert!(good && said.contains("nothing to prove on Linux") && !said.contains(", proved"), "{said}");
    }
    crate_("plain-one", "", &[("src/lib.rs", lib)]);
    let (good, said) = shelve("plain-one", &[]);
    assert!(good && said.contains(", proved"), "{said}");

    // Shelved with its default features, which can't be proved and need another crate. Then proved with none.
    let two = "#[cfg(feature = \"raw\")]\npub fn read(p: *const u8) -> u8 { unsafe { *p } }\npub fn f() -> u8 { 1 }\n";
    crate_(
        "features",
        "[dependencies]\nscripted = { version = \"1\", optional = true }\n[features]\ndefault = [\"raw\"]\nraw = [\"dep:scripted\"]\n",
        &[("src/lib.rs", two)],
    );
    report("features", two);
    let record = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(w.at("den/rox/copies/features/1.0.0.json")).unwrap()).unwrap();
    let (good, said) = shelve("features", &["--report", "features.json", "--unproved"]);
    assert!(good, "{said}");
    assert_eq!(record()["dependencies"], serde_json::json!({"scripted": "^1"}));
    // Rattle projects compile it with the features that it has here, so a proof can't change them.
    let (good, said) = shelve("features", &["--features", "-"]);
    assert!(!good && said.contains("turn on other dependencies"), "{said}");

    // The same with no such dependency. The proof says which features it is about, and the crate keeps its own.
    crate_("choices", "[features]\ndefault = [\"raw\"]\nraw = []\n", &[("src/lib.rs", two)]);
    report("choices", two);
    let record = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(w.at("den/rox/copies/choices/1.0.0.json")).unwrap()).unwrap();
    let (good, said) = shelve("choices", &["--report", "choices.json", "--unproved"]);
    assert!(good, "{said}");
    let mut before = record();
    before["unfit"] = "as if Rattle couldn't compile it".into();
    std::fs::write(w.at("den/rox/copies/choices/1.0.0.json"), before.to_string()).unwrap();
    let (good, said) = shelve("choices", &["--features", "-"]);
    assert!(good && said.contains(", proved"), "{said}");
    // A Rattle project compiles it with its own features, so for that it is neither proved nor fit.
    assert!(record()["proof"].is_null() && record()["unfit"].is_string());
    assert_eq!((&record()["features"], &record()["proved_apart"]["also"]), (&serde_json::json!(["default", "raw"]), &serde_json::json!([[]])));
    // The same report again adds nothing.
    let (good, said) = shelve("choices", &["--report", "choices.json", "--unproved"]);
    assert!(good, "{said}");
    assert_eq!(record()["records"].as_array().unwrap().len(), 1);

    // All its code is behind a feature. The first set is the record's own, and in either order both can be said.
    let some = [("src/lib.rs", "#[cfg(feature = \"std\")]\npub fn f() -> u8 { 1 }\n")];
    let at = |name: &str| {
        let text = std::fs::read(w.at(&format!("den/rox/copies/{name}/1.0.0.json"))).unwrap();
        serde_json::from_slice::<serde_json::Value>(&text).unwrap()
    };
    crate_("behind", "[features]\nstd = []\n", &some);
    let (good, said) = shelve("behind", &["--features", "-", "--features", "std"]);
    assert!(good && said.contains(", proved"), "{said}");
    let record = at("behind");
    assert_eq!((&record["features"], &record["proof"]["covers_code"]), (&serde_json::json!([]), &serde_json::json!(false)));
    assert_eq!(record["proved_apart"]["also"], serde_json::json!([["std"]]));
    crate_("ahead", "[features]\nstd = []\n", &some);
    let (good, said) = shelve("ahead", &["--features", "std", "--features", "-"]);
    assert!(good && said.contains("no code of its own on Linux") && said.contains(", proved"), "{said}");
    let record = at("ahead");
    assert_eq!((&record["features"], &record["proof"]["covers_code"]), (&serde_json::json!(["std"]), &serde_json::json!(true)));
    assert!(record["proved_apart"].is_null() && record["proof"]["also"].is_null());

    // A crate that passes on another whose name ends with its own.
    crate_("my-part", "", &[("src/lib.rs", lib)]);
    crate_("part", "[dependencies]\nmy-part = \"1\"\n", &[("src/lib.rs", "pub use my_part::f;\n")]);
    let (good, said) = shelve("my-part", &[]);
    assert!(good && said.contains(", proved"), "{said}");
    let (good, said) = shelve("part", &[]);
    assert!(good && said.contains("nothing to prove on Linux"), "{said}");
}

#[test]
#[ignore = "needs Docker"]
fn a_trial_is_no_proof() {
    let w = World::new();
    w.ok(".", &["new", "part"]);
    w.write("part/specs/Lib.antt", "from Prim.Native.Nat use ℕ, ◌+◌\n\nabbrev pub after : ℕ → ℕ\nafter n = n + 1\n");
    let good = "/// The one after.\npub fn good(n: u8) -> u8\n    requires { n < 255 }\n    ensures { result ≡ specs.after n }\n{ n + 1 }\n";
    w.write("part/src/lib.rt", &format!("{good}pub mod deep {{ pub fn bad(n: u8) -> u8 {{ n + 1 }} pub fn fine(n: u8) -> u8 {{ n }} }}\n"));
    let said = w.ok("part", &["prove", "--only", "good"]);
    assert!(said.contains("This was a trial"), "{said}");
    w.ok("part", &["prove", "--only", "deep::fine", "--only", "good"]);
    let (good, said) = w.rat("part", &["prove", "--only", "deep"]);
    assert!(!good && said.contains("`deep-bad` has goals") && said.contains("part/src/lib.rt"), "{said}");
    let (good, said) = w.rat("part", &["prove", "--only", "nothing"]);
    assert!(!good && said.contains("impl-P-get"), "{said}");
    // Nothing takes it for a proof.
    let said = w.ok("part", &["map"]);
    assert!(said.contains("no proof here yet") && said.contains("fn part::deep::bad(n: u8) -> u8\n"), "{said}");
    assert!(!w.rat("part", &["prove"]).0);
    let source = std::fs::read_to_string(w.at("part/src/lib.rt")).unwrap();
    w.write("part/src/lib.rt", &source.replace("bad(n: u8) -> u8 { n + 1 }", "bad(n: u8) -> u8 { n }"));
    w.ok("part", &["prove"]);
    let said = w.ok("part", &["show", "good"]);
    for part in ["ensures { result ≡ specs.after n }", "  The one after.", "after n = n + 1", "Proof: proved here", "src/lib.rt:2"] {
        assert!(said.contains(part), "{part}\n{said}");
    }
}

#[test]
#[ignore = "needs Docker"]
fn only_affected_tests_run() {
    let w = World::new();
    w.ok(".", &["new", "work", "--workspace"]);
    w.ok("work", &["new", "low"]);
    w.ok("work", &["new", "high"]);
    w.ok("work", &["add", "-p", "high", "low"]);
    let again = || w.rat("work", &["test", "--affected"]);
    assert!(again().1.contains("2 passed, 0 failed, in"));
    let (good, said) = again();
    assert!(good && said.contains("0 passed, 0 failed, 2 not run again"), "{said}");
    // What a package uses counts, and what uses it doesn't.
    let change = |name: &str, from: &str, to: &str| {
        let path = format!("work/{name}/src/lib.rt");
        let source = std::fs::read_to_string(w.at(&path)).unwrap();
        w.write(&path, &source.replace(from, to));
    };
    change("high", "== 2", "== 3");
    let (good, said) = again();
    assert!(!good && said.contains("0 passed, 1 failed, 1 not run again"), "{said}");
    // One that failed runs again, though nothing changed.
    let (good, said) = again();
    assert!(!good && said.contains("0 passed, 1 failed, 1 not run again"), "{said}");
    change("high", "== 3", "== 2");
    change("low", "/// The next", "/// A next");
    let (good, said) = again();
    assert!(good && said.contains("2 passed, 0 failed, in"), "{said}");
    // Without the option, all of them run.
    assert!(w.ok("work", &["test"]).contains("2 passed, 0 failed, in"));
}

#[test]
#[ignore = "needs Docker"]
fn a_program_gets_copies_of_files() {
    let w = World::new();
    w.ok(".", &["new", "reader", "--bin"]);
    w.write(
        "reader/src/main.rt",
        r#"#![dialect(Rust)]
fn main() {
    for name in std::env::args().skip(1) {
        println!("{name}: {:?}", std::fs::read_to_string(&name).ok());
        println!("{:?}", std::fs::write(&name, "changed").is_ok());
    }
    println!("{:?}", std::fs::create_dir("made").is_ok() && std::fs::write("made/new", "x").is_ok());
}
"#,
    );
    w.write("words.txt", "scales");
    w.write("reader/it's $HOME.txt", "odd");
    w.write("empty", "");
    let args = ["run", "--with", "../words.txt", "it's $HOME.txt", "--with", "../empty", "--", "words.txt", "it's $HOME.txt", "empty", "other"];
    let said = "words.txt: Some(\"scales\")\ntrue\nit's $HOME.txt: Some(\"odd\")\ntrue\nempty: Some(\"\")\ntrue\nother: None\ntrue\ntrue\n";
    // The second run gets copies again, and not what the first one wrote.
    for _ in 0..2 {
        assert_eq!(w.printed("reader", &args), said);
    }
    assert_eq!(std::fs::read_to_string(w.at("words.txt")).unwrap(), "scales");
}

#[test]
#[ignore = "needs Docker"]
fn an_optimized_program() {
    let w = World::new();
    w.ok(".", &["new", "fast", "--bin"]);
    w.write("fast/src/main.rt", "#![dialect(Rust)]\nfn main() { println!(\"{}\", (0..100u32).map(|n| n * n).sum::<u32>()); }\n");
    assert_eq!(w.printed("fast", &["run"]), "328350\n");
    assert_eq!(w.printed("fast", &["run", "--release"]), "328350\n");
    let built = |args: &[&str]| (w.ok("fast", args), std::fs::read(w.at("fast/.rat/fast")).unwrap());
    let ((said, plain), (says, fast)) = (built(&["build"]), built(&["build", "--release"]));
    assert!(!said.contains("optimized") && says.contains("Built .rat/fast, optimized, for") && plain != fast, "{said}{says}");
    // One that knows nothing of this program costs nothing, and Rattle has read it.
    let toml = std::fs::read_to_string(w.at("fast/rat.toml")).unwrap();
    w.write("fast/rat.toml", &toml.replace("[package]\n", "[package]\nprofile = \"fast.profile\"\n"));
    w.write("fast/fast.profile", "f 1 2 3 gone 4\nc 1 2\n");
    assert_eq!(built(&["build", "--release"]).1, fast);
    assert_eq!(w.ok("fast", &["run", "--release"]), "328350\n");
}
