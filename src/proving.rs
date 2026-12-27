//! Continuous proving on the den's pages: what was proved again since it came out, and how much more is known about the crates
//! that came in proved only in part. It all comes from the den's own files, so a page can't say more than they do.
use crate::count;
use crate::den::{Index, Release, best};
use crate::proofs::{Check, Outcome, Proofs, RATTLE};
use crate::rox::Copy;
use crate::site::e;
use crate::util;
use std::collections::BTreeMap;

pub const PAGE: &str = "assets/proving.html";
const PAPER: &str = "https://firstpair.org/books/continuous-proving/";

pub const MOTTO: &str = "<p class=\"motto\">CI tests it. CD ships it. <strong>CP keeps proving it.</strong></p>\n";
/// What it is, and why. The front page and its own page both begin with this.
const IDEA: &str = "<p>Few real packages are proved from end to end. And a proof can stop holding when the code, a package below it or the prover changes. So the den also takes Rust crates that are proved only in part, shows function by function what is still open, and keeps working on the rest. What is proved already gets proved again. We call this Continuous Proving.</p>\n";

/// `blood`: whether the den has packages for Blood too.
pub fn languages(blood: bool) -> String {
    let which = if blood { "packages for Rattle and Blood, and Rust crates" } else { "Rattle packages and Rust crates today, and Blood next" };
    format!(
        "<p>As far as we know, this is the first proving registry for more than one language: {which}. One package manager works with it, <a href=\"https://github.com/querygraph/rat\">rat</a>. The white paper <a href=\"{PAPER}\">Continuous Proving</a> on First Pair explains the idea.</p>\n"
    )
}

/// A crate that came in proved in part, or not at all, and about which more is known now.
pub struct Grown<'a> {
    copy: &'a Copy,
    /// How many functions had an answer in the first report that still stands, and how many there were.
    first: (usize, usize),
    now: (usize, usize),
    proved: bool,
}

/// By version. The copies of one crate are sorted with the newest first.
pub fn grown<'a>(crates: &BTreeMap<&str, Vec<&'a Copy>>) -> Vec<Grown<'a>> {
    let mut found = vec![];
    for same in crates.values().flat_map(|list| list.chunk_by(|a, b| a.version == b.version)) {
        let (Some(top), Some(oldest)) = (same.first(), same.last()) else { continue };
        let answers = |r: &crate::rox::Record| (r.safe + r.safe_if, r.functions);
        let Some(first) = same.iter().rev().find_map(|c| c.standing().next()).map(answers) else { continue };
        let now = top.standing().last().map_or(first, answers);
        let proved = top.best_proof().is_some_and(|p| p.covers_code != Some(false));
        if oldest.best_proof().is_none() && top.yanked.is_none() && (proved || now.0 > first.0) {
            found.push(Grown { copy: top, first, now, proved });
        }
    }
    found.sort_by_key(|g| (!g.proved, std::cmp::Reverse(g.now.0 - g.first.0.min(g.now.0)), g.copy.name.clone()));
    found
}

/// What the last runs of Rattle found, for the releases that the den still offers.
struct Runs<'a> {
    last: Vec<(&'a Index, &'a Release, &'a Check)>,
}

impl<'a> Runs<'a> {
    fn of(indexes: &'a [Index], proofs: &'a Proofs) -> Runs<'a> {
        let live = indexes.iter().flat_map(|i| i.versions.iter().filter(|r| r.yanked.is_none()).map(move |r| (i, r)));
        Runs { last: live.filter_map(|(i, r)| Some((i, r, proofs.last(&i.name, &r.version, RATTLE)?))).collect() }
    }

    fn many(&self, result: Outcome) -> usize {
        self.last.iter().filter(|(.., c)| c.result == result).count()
    }

    fn at(&self) -> u64 {
        self.last.iter().map(|(.., c)| c.last).max().unwrap_or(0)
    }

    /// The last run in a sentence.
    fn said(&self) -> String {
        let (all, proved) = (self.last.len(), self.many(Outcome::Proved));
        let rest = [(Outcome::Failed, "failed"), (Outcome::Unfinished, "gave no answer")];
        let rest: String = rest.iter().filter(|(o, _)| self.many(*o) > 0).map(|(o, word)| format!(", {} {word}", self.many(*o))).collect();
        format!(
            "Last proved again on {}, from nothing and with the newest versions below: {} of {} passed{rest}.",
            util::date(self.at()),
            proved,
            count(all, "scute release")
        )
    }
}

/// The front page's part. A den that never proved anything again has none.
pub fn section(indexes: &[Index], proofs: &Proofs, grown: &[Grown], blood: bool) -> String {
    let runs = Runs::of(indexes, proofs);
    if runs.last.is_empty() {
        return String::new();
    }
    let more =
        if grown.is_empty() { String::new() } else { format!(" For {}, more is known now than when they came in.", count(grown.len(), "crate")) };
    format!(
        "<section id=\"proving\" class=\"proving\"><h2>Continuous Proving</h2>\n{MOTTO}{IDEA}{}<p>{}{more} <a href=\"/{PAGE}\">The whole record</a></p></section>\n",
        languages(blood),
        runs.said()
    )
}

/// The page with the whole record.
pub fn page(indexes: &[Index], proofs: &Proofs, grown: &[Grown], blood: bool) -> Option<String> {
    let runs = Runs::of(indexes, proofs);
    if runs.last.is_empty() {
        return None;
    }
    let mut body = format!("<h1>Continuous Proving</h1>\n{MOTTO}{IDEA}{}", languages(blood));
    if !grown.is_empty() {
        body += "<section><h2>Further than at first</h2>\n<p>These crates came in without a proof of the whole, and Rox or somebody by hand got further. An answer is that a function is safe, or that it is if the parts that Rox set aside are. That isn’t a proof of the whole crate, and nobody checked those parts.</p>\n<ul class=\"list\">\n";
        for g in grown {
            let now = if g.proved { "<span class=\"yes\">Proved now</span>".to_string() } else { format!("{} of {} now", g.now.0, g.now.1) };
            body += &format!(
                "<li><a href=\"/c/{name}.html\"><strong>{name}</strong> <small>{}</small></a><p class=\"note\">{} of {} functions had an answer at first. {now}.</p></li>\n",
                e(&g.copy.shown()),
                g.first.0,
                g.first.1,
                name = e(&g.copy.name)
            );
        }
        body += "</ul></section>\n";
    }
    body += &format!(
        "<section><h2>Proved again</h2>\n<p>{} The crates get their turn later. Until then each has the proof or the reports that it came with.</p>\n<ul class=\"list\">\n",
        runs.said()
    );
    for (index, release, check) in &runs.last {
        let old = if best(index).is_some_and(|b| b.version == release.version) { "" } else { ", an older release" };
        body += &format!(
            "<li><a href=\"/p/{name}.html\"><strong>{name}</strong> <small>{}{old}</small></a><p class=\"note\">{}</p></li>\n",
            e(&release.version.to_string()),
            line(check),
            name = e(&index.name)
        );
    }
    body += "</ul></section>\n";
    body += "<section><h2>What this says</h2>\n<p>A pass means that Rattle accepted the package’s proofs again, on the den’s own machine, starting from the published archives. It doesn’t say that the program does what its author meant. A failure means that there is no proof with those versions now, and not that the code is wrong. Nothing leaves the record, a failure least of all: <a href=\"/assets/proofs.json\">proofs.json</a> is under the den’s signature, and rat refuses a den whose record lost something.</p></section>\n";
    Some(body)
}

/// One check in words.
pub fn line(check: &Check) -> String {
    let (class, word) = match check.result {
        Outcome::Proved => ("yes", "Proved"),
        Outcome::Failed => ("no", "Not proved"),
        Outcome::Unfinished => ("no", "No answer"),
    };
    let why = if check.why.is_empty() { String::new() } else { format!(". It said: <code>{}</code>", e(&check.why)) };
    format!("<span class=\"{class}\">{word}</span> {}, with {}{why}", e(&check.when()), e(&check.using()))
}

/// What a release's page says about its proof. The last run counts for more than what the release came with.
pub fn standing(name: &str, release: &Release, proofs: &Proofs, before: String) -> String {
    let with = |c: &Check| format!("with {}", e(&c.prover.to_string()));
    match proofs.last(name, &release.version, RATTLE) {
        None => before,
        Some(c) if c.result == Outcome::Proved => {
            format!("<span class=\"yes\">Proved by the den</span> {}, last on {}", with(c), util::date(c.last))
        }
        Some(c) if c.result == Outcome::Failed => {
            format!("<span class=\"no\">Not proved any more</span>: it failed on {} {}", util::date(c.last), with(c))
        }
        Some(c) => format!("{before}. The run of {} gave no answer", util::date(c.last)),
    }
}

/// Every check of a release, the newest first.
pub fn history(name: &str, release: &Release, proofs: &Proofs) -> String {
    lines(proofs.of(name, &release.version))
}

pub fn lines<'a>(checks: impl DoubleEndedIterator<Item = &'a Check>) -> String {
    let lines: String = checks.rev().map(|c| format!("<li>{}</li>\n", line(c))).collect();
    if lines.is_empty() { lines } else { format!("<ul class=\"checks\">\n{lines}</ul>\n") }
}

/// Whether the den stands by its proof today.
pub fn holds(name: &str, release: &Release, proofs: &Proofs) -> bool {
    release.proof.as_ref().is_some_and(|p| p.covers_code != Some(false))
        && proofs.last(name, &release.version, RATTLE).is_none_or(|c| c.result != Outcome::Failed)
}

/// For assets/status.json, which other sites show.
pub fn status(indexes: &[Index], proofs: &Proofs) -> serde_json::Value {
    let runs = Runs::of(indexes, proofs);
    serde_json::json!({
        "last": runs.at(),
        "releases": runs.last.len(),
        "proved": runs.many(Outcome::Proved),
        "failed": runs.many(Outcome::Failed),
        "unfinished": runs.many(Outcome::Unfinished),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn copy(revision: u32, reports: &[(usize, usize, bool)], proof: Value) -> Copy {
        let records: Vec<Value> = reports
            .iter()
            .map(|(safe, functions, stands)| {
                let withdrawn = if *stands { Value::Null } else { "wrong".into() };
                json!({"report": "", "functions": functions, "safe": 0, "safe_if": safe, "never_panics": 0, "withdrawn": withdrawn})
            })
            .collect();
        serde_json::from_value(json!({
            "name": "x", "version": "1.0.0", "revision": revision, "sha256": "", "published": 0, "description": "", "license": "", "edition": "2021",
            "root": "src/lib.rs", "has_build_script": false, "dependencies": {}, "format": "", "original": {"name": "x", "version": "1.0.0", "source": "", "checksum": ""},
            "rox": "", "rattle": "", "prover": "", "features": [], "target": "", "changes": [], "proof": proof, "records": records, "yanked": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_crate_grows_when_more_is_known() {
        let proof = json!({"by": "den", "rattle": "", "with": {}});
        let seen = |copies: &[Copy]| {
            // The newest first, as the pages have them.
            let by_name = BTreeMap::from([("x", copies.iter().rev().collect())]);
            grown(&by_name).first().map(|g| (g.first, g.now, g.proved))
        };
        let none = Value::Null;
        assert_eq!(seen(&[copy(1, &[(2, 9, true)], none.clone()), copy(2, &[(7, 9, true)], none.clone())]), Some(((2, 9), (7, 9), false)));
        assert_eq!(seen(&[copy(1, &[(2, 9, true), (5, 9, true)], none.clone())]), Some(((2, 9), (5, 9), false)), "a better report of the same copy");
        assert_eq!(seen(&[copy(1, &[(2, 9, true)], none.clone()), copy(2, &[], proof.clone())]), Some(((2, 9), (2, 9), true)));
        // What came in proved didn't grow, and neither did what lost answers. A report that was wrong is no beginning.
        assert_eq!(seen(&[copy(1, &[(2, 9, true)], proof.clone()), copy(2, &[(9, 9, true)], proof)]), None);
        assert_eq!(seen(&[copy(1, &[(7, 9, true), (2, 9, true)], none.clone())]), None);
        assert_eq!(seen(&[copy(1, &[(2, 9, false), (7, 9, true)], none)]), None);
    }
}
