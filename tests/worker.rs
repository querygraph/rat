//! Check the worker name before Docker runs, and the limits of a container it finds.
use serde_json::Value;
use std::process::Command;

fn setup() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rat"));
    cmd.env_remove("RAT_WORKER").env_remove("RAT_WORKER_CPUS").env("PATH", "").arg("setup");
    cmd
}

fn show(cmd: &mut Command) -> Value {
    let output = cmd.args(["--show", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn a_name_without_starting_docker() {
    let old = show(&mut setup());
    let expected = format!("rat-{}", grotto_prover::told("id"));
    assert_eq!(old["format"], "rat-setup-1");
    assert_eq!(old["container"], expected);
    assert!(old["worker"].is_null() && old["requested_cpus"].is_null() && old["ready"].is_null());
    for name in ["0", "night-2", "a23456789012345678901234"] {
        let doc = show(setup().env("RAT_WORKER", name).env("RAT_WORKER_CPUS", "2"));
        assert_eq!(doc["container"], format!("{expected}-{name}"));
        assert_eq!(doc["worker"], name);
        assert_eq!(doc["requested_cpus"], 2);
        assert!(doc["ready"].is_null());
    }
}

fn refused(cmd: &mut Command, why: &str) {
    let output = cmd.output().unwrap();
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && output.stdout.is_empty() && message.contains(why), "{message}");
}

#[test]
fn a_bad_setting_never_falls_back_to_the_shared_prover() {
    for name in ["", "Upper", "a/b", "a.b", "two words", "a_", "á", "a234567890123456789012345"] {
        refused(setup().env("RAT_WORKER", name).args(["--show", "--json"]), "RAT_WORKER");
    }
    for count in ["", "0", "-1", "1.5", " 2", "+1", "999999999999999"] {
        refused(setup().env("RAT_WORKER", "ok").env("RAT_WORKER_CPUS", count).arg("--show"), "RAT_WORKER_CPUS");
    }
    refused(setup().env("RAT_WORKER_CPUS", "2"), "RAT_WORKER");
}

#[cfg(unix)]
#[test]
fn invalid_bytes_do_not_select_the_default() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    for var in ["RAT_WORKER", "RAT_WORKER_CPUS"] {
        refused(setup().env("RAT_WORKER", "cp").env(var, OsString::from_vec(vec![0xff])).arg("--show"), var);
    }
}

#[cfg(unix)]
#[test]
fn an_existing_prover_keeps_its_cpu_limit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let docker = dir.path().join("docker");
    let log = dir.path().join("commands");
    std::fs::write(
        &docker,
        r#"#!/bin/sh
echo "$*" >> "$LOG"
case "$1" in
    exec) echo "$LIBRARY";;
    info) echo "16";;
    inspect) echo "$LIMIT";;
    *) exit 3;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mock = || {
        let mut c = setup();
        c.env("PATH", dir.path()).env("LOG", &log).env("LIBRARY", include_str!("../assets/library.sha256").trim());
        c
    };
    let default = mock().output().unwrap();
    let id = grotto_prover::told("id");
    assert!(default.status.success());
    assert_eq!(String::from_utf8(default.stdout).unwrap(), format!("Rattle {} is ready in the container rat-{id}\n", &grotto_prover::rattle()[..9]));
    assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("exec rat-{id} cat /rat/library.sha256\n"));
    std::fs::write(&log, "").unwrap();
    let limited = |n| {
        let mut c = mock();
        c.env("RAT_WORKER", "den").env("RAT_WORKER_CPUS", "2").env("LIMIT", n).arg("--json");
        c
    };
    refused(&mut limited("4000000000"), "rat-");
    refused(&mut limited("0"), "rat-");
    let ok = limited("2000000000").output().unwrap();
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    let doc: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(doc["ready"], true);
    assert_eq!(doc["container"], format!("rat-{id}-den"));
    let saved = std::fs::read_to_string(&log).unwrap();
    for line in saved.lines() {
        assert!(
            line.starts_with("info ") || ((line.starts_with("inspect ") || line.starts_with("exec ")) && line.contains(&format!("rat-{id}-den"))),
            "{line}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_map_must_not_show_a_worker_with_the_wrong_limit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let docker = dir.path().join("docker");
    std::fs::write(&docker, "#!/bin/sh\nif [ \"$1\" = inspect ]; then echo 1000000000; fi\n").unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rat = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rat"));
        c.env("RAT_WORKER", "map").env("RAT_WORKER_CPUS", "2").env("PATH", dir.path()).env_remove("CI").current_dir(dir.path());
        c
    };
    assert!(rat().args(["new", "mymap"]).output().unwrap().status.success());
    refused(rat().current_dir(dir.path().join("mymap")).args(["map", "--json"]), "expected 2 CPUs");
}
