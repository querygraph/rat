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
    fn rat(&self, dir: &str, args: &[&str]) -> (bool, String) {
        let done = Command::new(env!("CARGO_BIN_EXE_rat"))
            .args(args)
            .current_dir(self.at(dir))
            .envs([
                ("RAT_DEN", self.2.clone().map_or(self.at("den"), PathBuf::from)),
                ("RAT_CACHE", self.at("cache")),
                ("RAT_DEN_KEY", PathBuf::from(&self.1)),
            ])
            .env_remove("CI")
            .output()
            .unwrap();
        (done.status.success(), String::from_utf8_lossy(&done.stdout).into_owned() + &String::from_utf8_lossy(&done.stderr))
    }
    #[track_caller]
    fn ok(&self, dir: &str, args: &[&str]) -> String {
        let (good, said) = self.rat(dir, args);
        assert!(good, "rat {args:?}\n{said}");
        said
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
    assert_eq!(w.ok("app", &["run"]), "7\n");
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
    assert_eq!(w.ok("spy", &["run"]), "true\n");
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
    w.ok(".", &["den", "rox", "den", "halves", "--original", "halves.crate"]);
    w.sign();
    w.ok(".", &["den", "check", "den"]);
    w.ok(".", &["new", "app", "--bin"]);
    let (good, said) = w.rat("app", &["add", "some-halves", "--rox"]);
    assert!(!good && said.contains("wants io"), "{said}");
    w.ok("app", &["add", "some-halves", "--rox", "--grant", "io"]);
    w.write("app/src/main.rt", "#![dialect(Rust)]\nfn main() { println!(\"{} {}\", some_halves::up(7), some_halves::down(7)); }\n");
    assert_eq!(w.ok("app", &["run"]), "4 3\n");
    assert!(w.ok("app", &["prove"]).contains("✓ rox:some-halves 1.2.0"));
    w.ok(".", &["den", "site", "den"]);
    let html = std::fs::read_to_string(w.at("den/c/some-halves.html")).unwrap();
    assert!(html.contains("1 item removed") && html.contains("&lt;b&gt;x") && !html.contains("<b>x"), "{html}");

    // A published copy never changes, and it can't pass for another crate.
    let source = std::fs::read_to_string(w.at("halves/src/lib.rs")).unwrap();
    w.write("halves/src/lib.rs", &(source + "pub fn more() {}\n"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--original", "halves.crate", "--unproved"]);
    assert!(!good && said.contains("a published copy never changes"), "{said}");
    let toml = std::fs::read_to_string(w.at("halves/Cargo.toml")).unwrap();
    w.write("halves/Cargo.toml", &toml.replace("1.2.0", "1.2.1"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--original", "halves.crate", "--unproved"]);
    assert!(!good && said.contains("same name and version"), "{said}");
    w.write("halves/Cargo.toml", &toml.replace("MIT", "GPL-3.0"));
    let (good, said) = w.rat(".", &["den", "rox", "den", "halves", "--original", "halves.crate", "--unproved"]);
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
    let said = w.ok(".", &["den", "rox", "den", "halves", "--original", "halves.crate", "--unproved"]);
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
    // From a member's folder, the workspace gets it.
    let said = w.ok("app/one", &["cargo"]);
    assert!(said.contains("slab 0.4.12: the den's copy, 1 change, not proved") && said.contains("turns on [default, std]"), "{said}");
    assert!(said.contains("1 crate from the den") && said.contains("1 crate not in it"), "{said}");
    let after = files(&w);
    assert!(after[0].starts_with("# mine\n[build]\njobs = 2\n") && after[1].contains(&url) && !after[1].contains(SLAB), "{after:?}");
    w.ok("app", &["cargo"]);
    w.ok("app", &["cargo", "--check"]);
    assert_eq!(files(&w), after);
    let built = Command::new("cargo").args(["check", "--locked"]).current_dir(w.at("app")).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    w.ok("app", &["cargo", "--remove"]);
    assert_eq!(files(&w), before);
    w.ok("app", &["cargo", "--except", "slab"]);
    assert_eq!(files(&w), before);

    // A den that serves another archive than it signed for.
    let entry = w.at("den/rox/sl/ab/slab");
    let honest = std::fs::read_to_string(&entry).unwrap();
    let place = w.at("den/rox/crates/slab/0.4.12");
    let archive = std::fs::read_dir(&place).unwrap().next().unwrap().unwrap().path();
    let bytes = original::pack(
        &w.at("evil.crate"),
        "slab-0.4.12",
        &[("Cargo.toml", "[package]\nname = \"slab\"\nversion = \"0.4.12\"\n[features]\ndefault = [\"std\"]\nstd = []\n"), ("src/lib.rs", "")],
    );
    std::fs::copy(w.at("evil.crate"), place.join(format!("{bytes}.crate"))).unwrap();
    let good_sum = archive.file_stem().unwrap().to_str().unwrap();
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
