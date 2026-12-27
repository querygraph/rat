//! Bazel builds what rat chose. Rattle's own rules are for Bazel, and they alone give the verdict on a program.
//!
//! rat.bzl reads rat.lock, so a later `rat add` needs no change here, and there is no second list of dependencies.
use crate::den;
use crate::project::{Lock, Member, Project, krate};
use crate::prover::{self, RECIPE, told};
use crate::said::found;
use crate::util;
use anyhow::{Result, bail};
use std::path::Path;

const START: &str = "# rat writes from here";
const END: &str = "# to here. `rat bazel` brings it up to date.";
/// What Rattle pins. Its rules say to copy this.
const VERSION: &str = "9.3.1\n";

fn rules() -> String {
    let mut text = include_str!("../assets/rat.bzl").replace("%{parts}", &RECIPE["parts"].to_string());
    for key in ["rattle", "program", "sha256", "site"] {
        text = text.replace(&format!("%{{{key}}}"), told(key));
    }
    text
}

fn module(project: &Project, rattle: Option<&str>, own: &str) -> String {
    let given = std::env::var("RAT_DEN").ok().filter(|v| !v.is_empty());
    let mut den = given.or(project.den.as_ref().map(|d| d.url.clone())).unwrap_or(den::HOME.to_string());
    if !den.contains("://") {
        den = format!("file://{den}");
    }
    let mut text = format!("{START}\n");
    // A project that has Rattle already keeps its own.
    if !own.contains("name = \"rattle\"") {
        text += "bazel_dep(name = \"rattle\")\n";
        text += &match rattle {
            Some(path) => format!("local_path_override(\n    module_name = \"rattle\",\n    path = {path:?},\n)\n"),
            None => format!(
                "git_override(\n    module_name = \"rattle\",\n    commit = \"{}\",\n    remote = \"https://github.com/anthropics/rattle.git\",\n    strip_prefix = \"rattle\",\n)\n",
                prover::rattle()
            ),
        };
    }
    text + &format!(
        "\nrat = use_extension(\"//:rat.bzl\", \"rat\")\nrat.lock(dens = [{den:?}])\nuse_repo(rat, \"rat_compiler\", \"scutes\")\n{END}\n"
    )
}

/// The text with rat's part put in, or brought up to date.
fn with_part(old: &str, part: &str) -> Result<String> {
    match (old.find(START), old.find(END)) {
        (Some(start), Some(end)) if start < end => {
            let after = &old[end + END.len()..];
            Ok(format!("{}{part}{}", &old[..start], after.strip_prefix('\n').unwrap_or(after)))
        }
        (None, None) if old.is_empty() => Ok(part.to_string()),
        (None, None) => Ok(format!("{}\n\n{part}", old.trim_end())),
        _ => bail!("only one of the two lines around rat's part is left. Remove what is left of it, and try again."),
    }
}

fn without_part(old: &str) -> String {
    with_part(old, "").unwrap_or_default()
}

/// A package's BUILD.bazel, which is its own once it exists.
fn build_file(project: &Project, member: &Member, lock: &Lock) -> Result<String> {
    let own = member.own()?;
    let package = &own.manifest.package;
    let hub = if project.is_workspace { member.name() } else { "" };
    let rule = if own.is_program() { "rattle_binary" } else { "rattle_library" };
    let root = if package.root.is_some() { format!("    root = {:?},\n", own.root) } else { String::new() };
    let unproved = if package.unproved.is_empty() { String::new() } else { format!("    unproved = {:?},\n", package.unproved) };
    let environment = if package.env.is_empty() { String::new() } else { format!("    crate_env = {:?},\n", package.env) };
    let axioms = if package.axioms.is_empty() { "AXIOMS".to_string() } else { format!("AXIOMS + {:?}", package.axioms) };
    let has_tests = own.files.iter().any(|(p, b)| p.starts_with("src/") && String::from_utf8_lossy(b).contains("#[test]"));
    let (mut rules, mut test) = (format!("\"{rule}\""), String::new());
    if has_tests {
        rules += ", \"rattle_test\"";
        // The program that runs them gets a verdict, and a module that nobody proved can't have a good one.
        let whole = package.unproved.is_empty() && lock.packages.iter().all(|p| p.unproved.is_empty());
        let proved = if whole { "" } else { "    proved = False,\n" };
        test = format!("\nrattle_test(\n    name = \"{0}_test\",\n    axioms = {axioms},\n    crate = \":{0}\",\n{proved})\n", own.krate());
    }
    Ok(format!(
        "load(\"@rattle//bazel:rules.bzl\", {rules})\nload(\"@scutes//{hub}:defs.bzl\", \"AXIOMS\", \"DEPS\", \"TEST_DEPS\")\n\n{rule}(\n    name = {:?},\n    axioms = {axioms},\n    const_eval = True,\n{environment}{root}{unproved}    test_deps = TEST_DEPS,\n    deps = DEPS,\n)\n{test}",
        own.krate()
    ))
}

pub fn write(project: &Project, lock: &Lock, rattle: Option<&str>, check: bool) -> Result<()> {
    let read = |name: &str| std::fs::read_to_string(project.home.join(name)).unwrap_or_default();
    let module_now = read("MODULE.bazel");
    // The way to Rattle that was chosen before stays.
    let before = module_now.split_once(START).and_then(|(_, rest)| rest.split_once("local_path_override(")?.1.split('"').nth(3));
    let module_new = with_part(&module_now, &module(project, rattle.or(before), &without_part(&module_now)))?;
    let flags = format!(
        "{START}\nbuild --incompatible_strict_action_env\nbuild --sandbox_default_allow_network=false\nbuild --@rattle//bazel:rattle=@rat_compiler//:rattle\n{END}\n"
    );
    let mut files = vec![
        ("rat.bzl".to_string(), rules()),
        ("MODULE.bazel".to_string(), module_new),
        (".bazelrc".to_string(), with_part(&read(".bazelrc"), &flags)?),
    ];
    // These are the project's own once they exist.
    if !project.home.join(".bazelversion").exists() {
        files.push((".bazelversion".to_string(), VERSION.to_string()));
    }
    let (mut hints, mut targets) = (vec![], vec![]);
    let built = |folder: &Path| ["BUILD.bazel", "BUILD"].iter().find(|n| folder.join(n).exists()).copied();
    if project.is_workspace && built(&project.home).is_none() && !project.members.iter().any(|m| m.inside.is_empty()) {
        files.push(("BUILD.bazel".to_string(), "# Bazel wants this file beside rat.bzl. Each package has its own.\n".to_string()));
    }
    for member in &project.members {
        let place = |name: &str| if member.inside.is_empty() { name.to_string() } else { format!("{}/{name}", member.inside) };
        targets.push(format!("//{}:{}", member.inside, krate(member.name())));
        match built(&member.dir) {
            None => files.push((place("BUILD.bazel"), build_file(project, member, lock)?)),
            Some(name) if !read(&place(name)).contains("@scutes") => {
                let hub = if project.is_workspace { member.name() } else { "" };
                hints.push(format!(
                    "Your {} stays as it is. For what rat.toml lists, add:\n  load(\"@scutes//{hub}:defs.bzl\", \"DEPS\")   and   deps = DEPS",
                    place(name)
                ));
            }
            Some(_) => {}
        }
    }
    let stale: Vec<&(String, String)> = files.iter().filter(|(name, text)| read(name) != *text).collect();
    if check {
        if let Some((name, _)) = stale.first() {
            found!("{name} isn't up to date. Run `rat bazel`, and commit what it writes.");
        }
        println!("Bazel's files are up to date");
        return Ok(());
    }
    for (name, text) in &stale {
        util::write(&project.home.join(name), text.as_bytes())?;
        println!("Wrote {name}");
    }
    hints.iter().for_each(|hint| println!("{hint}"));
    println!("Try: bazel build {}", targets.join(" "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rats_part_and_the_rest() {
        let part = format!("{START}\nnew\n{END}\n");
        assert_eq!(with_part("", &part).unwrap(), part);
        let first = with_part("module(name = \"a\")\n", &part).unwrap();
        assert_eq!(first, format!("module(name = \"a\")\n\n{part}"));
        assert_eq!(with_part(&first, &part).unwrap(), first, "a second run changes nothing");
        let around = format!("before\n{START}\nold\n{END}\nafter\n");
        assert_eq!(with_part(&around, &part).unwrap(), format!("before\n{part}after\n"));
        assert!(with_part(&format!("{START}\n"), &part).is_err());
    }

    #[test]
    fn rules_are_whole() {
        let text = rules();
        assert!(!text.contains("%{") && text.contains(prover::rattle()) && text.contains(told("sha256")));
    }
}
