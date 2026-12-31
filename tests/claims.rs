//! `rat claims` with engines that are shell scripts. They prove nothing. They read the files that they are given, and answer in
//! the agreed form, so that what rat does with an answer can be tested everywhere. The real engines run in Rox's joint test.
#![cfg(unix)]
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LOX: &str = r##"#!/bin/sh
sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
out=$4
mkdir -p "$out/src"
sed -n 's/.*<< \([0-9]*\).*/shift \1/p' bridge/under.cpp > "$out/src/Code.antt"
echo word > "$out/src/Word.antt"
echo '{"input":"bridge/under.cpp"}' > "$out/report.json"
echo "$2" >> "$LOG"
cat > "$out/result.json" <<END
{"format":"engine-claims-1","engine":"lox","version":"1","inputs":[{"path":"bridge/under.cpp","sha256":"$(sum bridge/under.cpp)"},
{"path":"bridge/near.h","absent":true},{"path":"toolchain:ftlc","sha256":"$(sum "$KIT/ftlc")"}],
"tools":[{"name":"libclang","sha256":"$(sum "$KIT/ftlc")","measured_by":"lox"}],"claims":[],
"model":{"unit":"under","report":"report.json","files":["src/Code.antt","src/Word.antt"]}}
END
echo '{"format":"engine-run-1","exit":0,"roots":{"toolchain:":"'"$KIT"'"},"changed":[]}'
"##;

const BOX: &str = r##"#!/bin/sh
sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
request=$2
out=$4
name=$(sed -n '/"claims"/,/\]/s/.*"name": "\(.*\)".*/\1/p' "$request" | head -1)
kind=$(sed -n 's/.*"kind": "\(.*\)".*/\1/p' "$request")
echo "$request" >> "$LOG"
[ -z "$SLOW" ] || sleep "$SLOW"
[ -z "$FAIL" ] || { echo "the kernel is gone" >&2; exit 2; }
mkdir -p "$out/$name"
names=$(find words -name '*.blood' | sed 's/^words.//' | LC_ALL=C sort)
listing=$(echo "$names" | shasum -a 256 | cut -d' ' -f1)
inputs='{"path":"words","listing":".blood","sha256":"'$listing'"},{"path":"toolchain:blood","sha256":"'$(sum "$KIT/blood")'"}'
paths='"words","toolchain:blood"'
for each in $names; do
  inputs="$inputs,{\"path\":\"words/$each\",\"sha256\":\"$(sum "words/$each")\"}"
  paths="$paths,\"words/$each\""
done
verdict=proved exit=0 units='"pair"' kernels='["antt-new","antt-proved"]' more='"theorem":"boxproof.checked_x",'
checkers=$kernels
case $kind in
  checks) more='"counts":{"proved":2,"remaining":0},' checkers='["blood"]' ;;
  equality)
    units='"pair","under"'
    for file in bridge/Spec.antt bridge/Proof.antt; do
      inputs="$inputs,{\"path\":\"$file\",\"sha256\":\"$(sum $file)\"}"
      paths="$paths,\"$file\""
    done
    for file in $(sed -n 's/.*"\(\/.*\/lox-under\/.*\)".*/\1/p' "$request"); do
      inputs="$inputs,{\"path\":\"supplied:under/$(basename $file)\",\"sha256\":\"$(sum $file)\"}"
      paths="$paths,\"supplied:under/$(basename $file)\""
      case $file in *Code.antt) code=$(cat $file) ;; esac
    done
    more='"theorem":"boxproof.checked_exact_pair","returns":"boxproof.checked_safe_pair",'
    if [ "$code" != "shift 32" ]; then
      verdict=refuted exit=1
      more='"theorem":"boxproof.checked_counter_exact_pair","witness":{"inputs":{"a":"1","b":"0"},"results":{"pair":"4294967296","specification":"2147483648"},"checked_by":'$kernels'},'
    fi ;;
esac
echo "$verdict" > "$out/$name/report.json"
cat > "$out/result.json" <<END
{"format":"engine-claims-1","engine":"box","version":"1","inputs":[$inputs],
"tools":[{"name":"antt","sha256":"$(sum "$KIT/blood")","measured_by":"box"}],
"claims":[{"name":"$name","kind":"$kind","units":[$units],"statement":"words.pair: $kind","given":["a: u32","b: u32"],
"source":{"file":"words/words.blood","line":4},"verdict":"$verdict","inputs":[$paths],"artifacts":["$name/report.json"],"why":[],$more"checkers":$checkers}]}
END
[ -z "$EDIT" ] || sh -c "$EDIT"
changed='[]'
saved=$(sed -n 's/.*"saved": "\(.*\)",*$/\1/p' "$request")
if [ -n "$saved" ] && ! diff -r "$saved" "$out" > /dev/null; then changed='["result.json"]' exit=2; fi
echo '{"format":"engine-run-1","exit":'$exit',"roots":{"toolchain:":"'"$KIT"'"},"changed":'$changed'}'
exit $exit
"##;

struct Place {
    dir: tempfile::TempDir,
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn add(root: &Path, dir: &Path, all: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                add(root, &path, all);
            } else {
                all.insert(path.strip_prefix(root).unwrap().into(), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut all = BTreeMap::new();
    add(root, root, &mut all);
    all
}

impl Place {
    fn new() -> Place {
        let place = Place { dir: tempfile::tempdir().unwrap() };
        for (name, bytes) in files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/claims/project")) {
            put(&place.at("project").join(name), std::str::from_utf8(&bytes).unwrap());
        }
        for (name, text) in [("bin/lox", LOX), ("bin/box", BOX)] {
            put(&place.at(name), text);
            std::fs::set_permissions(place.at(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        put(&place.at("kit/blood"), "blood");
        put(&place.at("kit/ftlc"), "ftlc");
        place.engines("");
        place
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn engines(&self, more: &str) {
        let (lox, boxed, kit, log) = (self.at("bin/lox"), self.at("bin/box"), self.at("kit"), self.at("log"));
        put(
            &self.at("engines.toml"),
            &format!(
                "[lox]\nprogram = {lox:?}\n[lox.env]\nKIT = {kit:?}\nLOG = {log:?}\n[box]\nprogram = {boxed:?}\n[box.env]\nKIT = {kit:?}\nLOG = {log:?}\n{more}\n"
            ),
        );
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rat"));
        command.arg("claims").args(words).arg("--json").current_dir(self.dir.path());
        command.env("RAT_ENGINES", self.at("engines.toml")).env("RAT_CACHE", self.at("cache"));
        command
    }

    fn ask(&self, words: &[&str], exit: i32) -> Value {
        let out = self.command(words).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(exit), "{words:?}\n{said}\n{}", String::from_utf8_lossy(&out.stderr));
        let report: Value = serde_json::from_str(&said).unwrap();
        assert_eq!((report["format"].as_str(), report["exit"].as_i64()), (Some("rat-claims-1"), Some(exit.into())));
        report
    }

    /// The usual request: this operation on the project, with the evidence in `proofs`.
    fn go(&self, operation: &str, overlay: bool, exit: i32) -> Value {
        let mut words = vec![operation, "project", "--out", "proofs"];
        if overlay {
            words.extend(["--overlay", "over"]);
        }
        self.ask(&words, exit)
    }

    fn over(&self, file: &str, text: &str) {
        let _ = std::fs::remove_dir_all(self.at("over"));
        put(&self.at("over").join(file), text);
    }

    fn record(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.at("proofs/evidence.json")).unwrap()).unwrap()
    }

    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let mut record = self.record();
        change(&mut record);
        put(&self.at("proofs/evidence.json"), &format!("{record:#}\n"));
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.at("log")).unwrap_or_default().lines().count()
    }
}

fn runs(report: &Value) -> Vec<&str> {
    report["claims"].as_array().unwrap().iter().map(|c| c["run"].as_str().unwrap()).collect()
}

fn verdicts(record: &Value) -> Vec<&str> {
    record["claims"].as_array().unwrap().iter().map(|c| c["verdict"].as_str().unwrap()).collect()
}

fn under(shift: u32) -> String {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/claims/project/bridge/under.cpp")).unwrap();
    text.replace("<< 32", &format!("<< {shift}"))
}

#[test]
fn an_edit_in_one_language_makes_only_the_shared_claim_stale() {
    let p = Place::new();
    let project = files(&p.at("project"));
    let first = p.go("check", false, 0);
    assert_eq!(first["selection"], json!(["pair_checks", "pair_safe", "pair_post", "pair_is_under"]));
    assert_eq!(runs(&first), ["fresh"; 4]);
    let saved = files(&p.at("proofs"));
    let text = &saved[Path::new("evidence.json")];
    assert_eq!(first["evidence"]["sha256"], Sha256::digest(text).iter().map(|b| format!("{b:02x}")).collect::<String>());
    assert!(!String::from_utf8_lossy(text).contains(p.dir.path().to_str().unwrap()));
    // One call for each claim, and one for the model.
    assert_eq!(p.runs(), 5);
    let record = p.record();
    let equality = &record["claims"][3];
    for file in [
        "bridge/under.cpp",
        "bridge/near.h",
        "bridge/Spec.antt",
        "bridge/Proof.antt",
        "rox.toml",
        "words",
        "supplied:under/Word.antt",
        "toolchain:ftlc",
    ] {
        assert!(equality["inputs"].as_array().unwrap().contains(&json!(file)), "{file}");
    }
    assert!(equality["artifacts"].as_array().unwrap().contains(&json!("lox/under/src/Word.antt")));
    assert_eq!(equality["tools"], json!(["antt", "box", "libclang", "lox"]));
    assert!(!record["claims"][1]["inputs"].as_array().unwrap().contains(&json!("bridge/under.cpp")));

    assert_eq!(runs(&p.go("replay", false, 0)), ["replayed"; 4]);
    assert_eq!(p.runs(), 10);
    assert_eq!(runs(&p.go("check", false, 0)), ["reused"; 4]);
    assert_eq!(p.runs(), 10);
    assert_eq!(files(&p.at("proofs")), saved);

    p.over("bridge/under.cpp", &under(31));
    let before = p.runs();
    let stale = p.go("replay", true, 2);
    assert_eq!(p.runs(), before, "no engine starts for evidence that is stale already");
    assert_eq!(runs(&stale), ["not_run", "not_run", "not_run", "stale"]);
    assert_eq!(stale["problems"], json!([{"what": "stale", "path": "bridge/under.cpp", "claims": ["pair_is_under"]}]));
    assert_eq!(files(&p.at("proofs")), saved);

    let bad = p.go("check", true, 1);
    assert_eq!(runs(&bad), ["reused", "reused", "reused", "fresh"]);
    assert_eq!(verdicts(&p.record()), ["proved", "proved", "proved", "refuted"]);
    assert_eq!(p.record()["claims"][3]["witness"]["inputs"], json!({"a": "1", "b": "0"}));
    // A refutation replays too, and is still one.
    assert_eq!(p.go("replay", true, 1)["problems"], json!([]));

    assert_eq!(runs(&p.go("prove", false, 0)), ["fresh"; 4]);
    assert_eq!(files(&p.at("proofs")), saved, "the same files give the same evidence, however it came about");
    assert_eq!(files(&p.at("project")), project);
}

#[test]
fn files_that_appear_or_change_make_evidence_stale() {
    let p = Place::new();
    p.go("check", false, 0);
    let words = std::fs::read_to_string(p.at("project/words/words.blood")).unwrap();
    for (file, text, claims) in [
        ("words/words.blood", format!("{words}\n"), 4),
        ("bridge/Spec.antt", "other".into(), 1),
        ("bridge/Proof.antt", "other".into(), 1),
        ("bridge/near.h", "nearer than the one that was read".into(), 1),
    ] {
        p.over(file, &text);
        let report = p.go("replay", true, 2);
        assert_eq!(report["problems"][0]["path"], file);
        assert_eq!(report["problems"][0]["claims"].as_array().unwrap().len(), claims, "{file}");
    }
    p.over("words/other.blood", "");
    assert_eq!(p.go("replay", true, 2)["problems"][0]["path"], "words");
    p.over("notes.txt", "nobody reads this");
    p.go("replay", true, 0);
    let manifest = std::fs::read_to_string(p.at("project/rox.toml")).unwrap();
    p.over("rox.toml", &format!("{manifest}\n# a remark\n"));
    assert_eq!(p.go("replay", true, 2)["problems"][0]["path"], "rox.toml");
}

#[test]
fn a_damaged_record_is_no_evidence() {
    let p = Place::new();
    p.go("check", false, 0);
    let saved = files(&p.at("proofs"));
    let restore = || {
        std::fs::remove_dir_all(p.at("proofs")).unwrap();
        for (name, bytes) in &saved {
            put(&p.at("proofs").join(name), std::str::from_utf8(bytes).unwrap());
        }
    };
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 14] = [
        ("a claim is missing", |r| drop(r["claims"].as_array_mut().unwrap().pop())),
        ("a claim and its selection are missing", |r| {
            r["claims"].as_array_mut().unwrap().pop();
            r["selection"].as_array_mut().unwrap().pop();
        }),
        ("a claim is there twice", |r| {
            let row = r["claims"][0].clone();
            r["claims"].as_array_mut().unwrap().push(row);
        }),
        ("the order is another", |r| r["claims"].as_array_mut().unwrap().swap(0, 1)),
        ("the statement says more", |r| r["claims"][1]["statement"] = json!("words.pair is wonderful")),
        ("an assumption is gone", |r| r["claims"][2]["given"] = json!([])),
        ("the verdict is another", |r| r["claims"][3]["verdict"] = json!("open")),
        ("the second theorem is gone", |r| drop(r["claims"][3].as_object_mut().unwrap().remove("returns"))),
        ("an input isn't named", |r| drop(r["claims"][0]["inputs"].as_array_mut().unwrap().pop())),
        ("an input is listed twice", |r| {
            let input = r["inputs"][0].clone();
            r["inputs"].as_array_mut().unwrap().push(input);
        }),
        ("a tool is another", |r| r["tools"][0]["sha256"] = json!("a".repeat(64))),
        ("the target is another", |r| r["calls"][0]["target"] = json!("vax-vms")),
        ("it is an example", |r| r["example"] = json!("written by hand")),
        ("something was added", |r| r["claims"][0]["approved"] = json!(true)),
    ];
    for (why, change) in changes {
        p.edit(change);
        let report = p.go("replay", false, 2);
        assert!(!report["problems"].as_array().unwrap().is_empty(), "{why}");
        restore();
    }
    // The files beside the record.
    let artifact = p.record()["claims"][3]["artifacts"][0].as_str().unwrap().to_string();
    put(&p.at("proofs").join(&artifact), "other");
    assert_eq!(p.go("replay", false, 2)["problems"][0]["what"], "damaged");
    std::fs::remove_file(p.at("proofs").join(&artifact)).unwrap();
    assert_eq!(p.go("replay", false, 2)["problems"][0]["what"], "missing");
    // A check repairs it, and repeats only what was hurt.
    assert_eq!(runs(&p.go("check", false, 0)), ["reused", "reused", "reused", "fresh"]);
    assert_eq!(files(&p.at("proofs")), saved);
}

#[test]
fn a_selection_counts_only_for_itself() {
    let p = Place::new();
    let some = ["check", "project", "--claim", "pair_post", "--claim", "pair_safe", "--out", "some"];
    assert_eq!(p.ask(&some, 0)["selection"], json!(["pair_safe", "pair_post"]));
    assert_eq!(p.runs(), 2);
    p.ask(&["replay", "project", "--claim", "pair_safe", "--claim", "pair_post", "--out", "some"], 0);
    p.ask(&["replay", "project", "--out", "some"], 2);
    p.ask(&["replay", "project", "--claim", "pair_safe", "--out", "some"], 2);
    for names in [vec!["--claim", "none"], vec!["--claim", "pair_safe", "--claim", "pair_safe"]] {
        p.ask(&[vec!["check", "project", "--out", "none"], names].concat(), 2);
        assert!(!p.at("none").exists());
    }
}

#[test]
fn evidence_never_takes_the_place_of_something_else() {
    let p = Place::new();
    put(&p.at("mine/notes.txt"), "mine");
    p.ask(&["check", "project", "--out", "mine"], 2);
    assert_eq!(p.runs(), 0, "rat looks before the work");
    p.go("check", false, 0);
    put(&p.at("proofs/notes.txt"), "mine");
    p.go("prove", false, 2);
    assert_eq!(std::fs::read_to_string(p.at("proofs/notes.txt")).unwrap(), "mine");
    for out in ["project", "project/proofs", "."] {
        p.ask(&["check", "project", "--out", out], 2);
    }
}

#[test]
fn an_engine_that_fails_or_cheats_gives_no_answer() {
    let p = Place::new();
    p.engines("FAIL = \"1\"");
    let report = p.go("check", false, 2);
    assert!(report["evidence"].is_null() && report["problems"][0]["message"].as_str().unwrap().contains("the kernel is gone"));
    assert!(!p.at("proofs").exists());
    for edit in ["echo x >> words/words.blood", "echo x > words/new.blood", "echo x > \"$KIT/blood\""] {
        p.engines(&format!("EDIT = {edit:?}"));
        p.go("check", false, 2);
        assert!(!p.at("proofs").exists(), "{edit}");
        put(&p.at("kit/blood"), "blood");
    }
}

#[test]
fn an_engine_finds_the_same_docker_and_little_else() {
    let p = Place::new();
    let ask = |engines: &str| {
        p.engines(&format!("EDIT = {:?}\n{engines}", "echo \"$DOCKER_HOST $DOCKER_CONTEXT $MY_SECRET.\" > \"$KIT/../seen\""));
        let mut command = p.command(&["check", "project", "--out", "proofs"]);
        command.env("DOCKER_HOST", "unix:///tmp/a.sock").env("DOCKER_CONTEXT", "mine").env("MY_SECRET", "hidden");
        assert_eq!(command.output().unwrap().status.code(), Some(0));
        std::fs::read_to_string(p.at("seen")).unwrap()
    };
    assert_eq!(ask(""), "unix:///tmp/a.sock mine .\n");
    assert_eq!(ask("DOCKER_HOST = \"unix:///tmp/b.sock\""), "unix:///tmp/b.sock mine .\n");
}

#[test]
fn another_tool_answers_anew() {
    let p = Place::new();
    p.go("check", false, 0);
    put(&p.at("kit/ftlc"), "newer");
    assert_eq!(p.go("replay", false, 2)["problems"][0]["path"], "toolchain:ftlc");
    assert_eq!(runs(&p.go("check", false, 0)), ["reused", "reused", "reused", "fresh"]);
    put(&p.at("bin/box"), &format!("{BOX}# newer\n"));
    let report = p.go("replay", false, 2);
    assert_eq!((report["problems"][0]["what"].as_str(), report["problems"][0]["path"].as_str()), (Some("tool"), Some("box")));
    assert_eq!(runs(&p.go("check", false, 0)), ["fresh"; 4]);
    p.engines("OTHER = \"1\"");
    assert_eq!(runs(&p.go("check", false, 0)), ["fresh"; 4], "a tool that is set up in another way");
}

#[test]
fn a_newer_request_ends_the_older_one() {
    let p = Place::new();
    p.engines("SLOW = \"20\"");
    let older = p.command(&["check", "project", "--out", "older"]).stdout(Stdio::piped()).spawn().unwrap();
    while p.runs() == 0 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    p.engines("");
    let start = std::time::Instant::now();
    p.go("check", false, 0);
    let older = older.wait_with_output().unwrap();
    assert!(start.elapsed().as_secs() < 15);
    let report: Value = serde_json::from_slice(&older.stdout).unwrap();
    assert_eq!((older.status.code(), report["problems"][0]["what"].as_str()), (Some(2), Some("superseded")));
    assert!(report["evidence"].is_null() && !p.at("older").exists());
}
