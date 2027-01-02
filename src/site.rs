//! The den's pages: plain HTML with no scripts, made from the same files that rat reads.
mod soundness;
pub(crate) mod units;

use crate::backlog::{self, Backlog};
use crate::blood;
use crate::count;
use crate::den::{Folder, Index, Proof, Prover, Release, archive_path, best};
use crate::people;
use crate::proofs::Proofs;
use crate::proving;
use crate::rattle_index;
use crate::rox::{self, Copy};
use crate::script;
use crate::util;
use crate::vox;
use anyhow::Result;
use semver::Version;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub fn e(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// A logo in color, and in black for paper and screens without color.
pub fn mark(name: &str, size: u32) -> String {
    let img = |file: &str, class: &str| format!("<img class=\"{class}\" src=\"/assets/{file}.svg\" alt=\"\" width=\"{size}\" height=\"{size}\">");
    img(name, "color") + &img(&format!("{name}-black"), "black")
}

/// A scute's button for its README and other pages: an image of what the den says now.
fn button(index: &Index, top: &Release, proofs: &Proofs) -> String {
    const WIDE: usize = 7;
    let text = format!("{} {}", index.name, top.version);
    let (word, color) = match &top.yanked {
        Some(_) => ("yanked", "#FF6933"),
        None if proving::holds(&index.name, top, proofs) => ("proved", "#66cebf"),
        None => ("not proved", "#fff0d1"),
    };
    let (first, second) = (text.chars().count() * WIDE, word.len() * WIDE);
    let scute = include_str!("../assets/site/scute.svg").split_once(" d=\"").and_then(|(_, rest)| rest.split_once('"')).map_or("", |(path, _)| path);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="32" viewBox="0 0 {width} 32" role="img" aria-label="{text}, {word}">
  <title>{text}, {word}</title>
  <rect width="{width}" height="32" rx="7" fill="#0b2130"/>
  <path fill="#FFC153" fill-rule="evenodd" transform="translate(8 6) scale(.078)" d="{scute}"/>
  <g font-family="ui-monospace,Menlo,Consolas,monospace" font-size="12">
    <text x="36" y="20" fill="#fff0d1" textLength="{first}">{text}</text>
    <text x="{at}" y="20" fill="{color}" textLength="{second}">{word}</text>
  </g>
</svg>
"##,
        text = e(&text),
        at = 36 + first + 12,
        width = 36 + first + 12 + second + 12,
    )
}

/// Whose den a page belongs to. Both are one den, and each language has its own front door.
#[derive(Clone, Copy)]
pub struct View {
    blood: bool,
    /// Whether there is anything in the other language to link to.
    both: bool,
    soundness: bool,
}

impl View {
    pub const BLOOD: View = View { blood: true, both: true, soundness: false };

    fn header(self) -> String {
        let rat = mark("rat", 40);
        if self.blood {
            return format!(
                "<a class=\"brand\" href=\"/blood/index.html\">{rat}<b>den<span>.blood.fast</span></b></a><nav><a href=\"/blood/index.html#packages\">Packages</a><a href=\"https://den.rattle.fast/\">{}Rattle packages</a><a href=\"https://blood.fast/\">{}Blood.fast</a></nav>",
                mark("rattle", 24),
                mark("blood", 24)
            );
        }
        let mut other = if self.both { format!("<a href=\"/blood/index.html\">{}Blood packages</a>", mark("blood", 24)) } else { String::new() };
        if self.soundness {
            other += "<a href=\"/soundness/index.html\">Moxies</a>";
        }
        format!(
            "<a class=\"brand\" href=\"/\">{rat}<b>den<span>.rattle.fast</span></b></a><nav><a href=\"/#publish\">Publish</a><a href=\"https://firstpair.org/books/rat/\">Guide</a><a href=\"/#scutes\">Scutes</a><a href=\"/#roxies\">Roxies</a><a href=\"/#rox\">Crates</a>{other}<a href=\"https://rattle.fast/\">{}Rattle.fast</a></nav>",
            mark("rattle", 24)
        )
    }
}

pub fn page(view: View, title: &str, about: &str, body: &str) -> String {
    page_with_head(view, title, about, body, "")
}

pub(crate) const BLOOD_HEAD: &str =
    concat!(include_str!("../assets/catalog.html"), "<script type=\"module\" src=\"https://den.typesafe.io/v1/list.js\"></script>\n");
const CATALOG_HEAD: &str = concat!(include_str!("../assets/catalog.html"), include_str!("../assets/catalog-nav.html"));

pub(crate) fn page_with_head(view: View, title: &str, about: &str, body: &str, head: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<meta name="description" content="{about}">
<link rel="icon" href="/assets/rat.svg">
<link rel="stylesheet" href="/assets/den.css">{style}
{head}</head>
<body>
<header>{header}</header>
<main>
{body}
</main>
<footer>The den is static files under one signature. <a href="/den.json">den.json</a> · <a href="/den.signed">den.signed</a></footer>
</body>
</html>
"#,
        style = if view.blood { "\n<link rel=\"stylesheet\" href=\"/assets/den-blood.css\">" } else { "" },
        header = view.header(),
        title = e(title),
        about = e(about)
    )
}

fn proof(proof: &Option<Proof>) -> String {
    match proof {
        Some(p) if p.covers_code == Some(false) => "<span>Nothing to prove on Linux</span>".to_string(),
        Some(p) => {
            let who = if p.by == Prover::Den { "the den" } else { "its publisher" };
            format!("<span class=\"yes\">Proved by {who}</span> with Rattle <code>{}</code>", e(&p.rattle.chars().take(9).collect::<String>()))
        }
        None => "<span class=\"no\">Not proved</span>".to_string(),
    }
}

fn caps(release: &Release) -> String {
    let words: Vec<String> = release.caps.iter().map(|c| format!("<code>{c}</code>")).collect();
    if words.is_empty() { "It asks for nothing.".into() } else { format!("Your project has to grant {}.", words.join(", ")) }
}

fn scripts(folder: &Folder) -> Result<String> {
    let entries = script::summaries(folder)?;
    if entries.is_empty() {
        return Ok(String::new());
    }
    let mut html = String::from(
        "\n<section id=\"scripts\"><h2>Scripts</h2>\n\
         <p>Each script is a single source file. The <code>rats</code> dialect is the subset of Rust used with Rattle. \
         The label says how a script is written, not that it is proved. Read a script before you run it.</p>\n\
         <p><code>rat script</code> prints the source without running it.</p><ul class=\"list\">\n",
    );
    for (name, entry) in entries {
        let (version, note) = match &entry.latest {
            // Cloudflare takes NAME@VERSION for an email address and hides it, unless these comments say not to.
            Some(v) => {
                (v.to_string(), format!("<!--email_off--><code>rat script {}@{v} --dialect {}</code><!--/email_off-->", e(&name), e(&entry.dialect)))
            }
            None => ("yanked".into(), "All versions were yanked".into()),
        };
        let label = format!("{} · {version}", entry.dialect);
        html += &row(&format!("/{}", script::index_path(&name)), "", &name, &label, &entry.description, &note);
    }
    html += "</ul></section>\n";
    Ok(html)
}

pub fn row(link: &str, icon: &str, name: &str, version: &str, about: &str, note: &str) -> String {
    format!(
        "<li><a href=\"{link}\">{icon}<strong>{}</strong> <small>{}</small></a><p>{}</p><p class=\"note\">{note}</p></li>\n",
        e(name),
        e(version),
        e(about)
    )
}

fn scute(index: &Index, users: &BTreeSet<String>, served: Option<(String, Version)>, proofs: &Proofs) -> String {
    let stands = |r: &Release| proving::standing(&index.name, r, proofs, proof(&r.proof));
    let Some(top) = best(index).or(index.versions.last()) else { return String::new() };
    let mut body = format!(
        "<div class=\"top\"><div><h1>{}</h1>\n<p class=\"lead\">{}</p></div>\n<a class=\"scute\" href=\"/{}\">{}<span>Get<br>{}</span></a></div>\n<pre>rat add {}</pre>\n<p>{}. {}</p>\n",
        e(&index.name),
        e(&top.description),
        archive_path(&index.name, &top.version),
        mark("scute", 124),
        e(&top.version.to_string()),
        e(&index.name),
        stands(top),
        caps(top)
    );
    if let Some((how, version)) = served {
        let which = if version == top.version { String::new() } else { format!(", which gets version {version}") };
        body += &format!("<p>With the Rattle Foundation’s <code>cargo rattle</code>{which}:</p>\n<pre>{}</pre>\n", e(&how));
    }
    body += &format!("<dl><dt>Licence</dt><dd>{}</dd>", e(&top.license));
    if top.repository.starts_with("https://") {
        body += &format!("<dt>Source</dt><dd><a rel=\"nofollow\" href=\"{0}\">{0}</a></dd>", e(&top.repository));
    }
    let uses: Vec<String> = top.dependencies.iter().map(|(n, r)| format!("<code>{} {}</code>", e(n), e(&r.to_string()))).collect();
    body += &format!("<dt>Uses</dt><dd>{}</dd>", if uses.is_empty() { "nothing".into() } else { uses.join(", ") });
    let used: Vec<String> = users.iter().map(|n| format!("<a href=\"/p/{0}.html\">{0}</a>", e(n))).collect();
    body += &format!(
        "<dt>Used by</dt><dd>{}</dd></dl>\n<h2>Releases</h2>\n<ul class=\"releases\">\n",
        if used.is_empty() { "nothing here yet".into() } else { used.join(", ") }
    );
    for r in index.versions.iter().rev() {
        let yanked = r.yanked.as_ref().map_or(String::new(), |why| format!("<p class=\"no\">Yanked: {}</p>", e(why)));
        body += &format!(
            "<li><a href=\"/{}\"><strong>{}</strong></a> <small>{}</small><p>{}</p>{yanked}{}<p class=\"hash\">sha256 {}</p></li>\n",
            archive_path(&index.name, &r.version),
            e(&r.version.to_string()),
            util::date(r.published),
            stands(r),
            proving::history(&index.name, r, proofs),
            e(&r.sha256)
        );
    }
    let link = format!("https://den.rattle.fast/p/{}", e(&index.name));
    body += &format!(
        "</ul>\n<h2>Its button</h2>\n<p>For a README. It always shows what the den says now.</p>\n<p><img src=\"/p/{0}.svg\" alt=\"{0} in the den\"></p>\n<pre>[![{0}]({link}.svg)]({link}.html)</pre>",
        e(&index.name)
    );
    body
}

/// What Rox couldn't confirm, by name, with its remarks. A count alone would hide which ones matter.
fn unconfirmed(report: &Value) -> String {
    let list = |key: &str| report[key].as_array().cloned().unwrap_or_default();
    let word = |v: &Value, key: &str| e(v[key].as_str().unwrap_or_default());
    let notes: String = list("notes").iter().filter_map(|n| n.as_str()).map(|n| format!("<li>{}</li>\n", e(n))).collect();
    let open: Vec<Value> = list("functions").into_iter().filter(|f| f["safe"] != "yes" && f["safe"] != "yes, if").collect();
    let names: String = open
        .iter()
        .map(|f| {
            let line = f["line"].as_u64().map_or(String::new(), |l| format!(":{l}"));
            format!("<li><code>{}</code>, {}{line}</li>\n", word(f, "id"), word(f, "file"))
        })
        .collect();
    let mut body = String::new();
    let set: Vec<String> = list("cfgs").iter().filter_map(|c| c.as_str()).map(|c| format!("<code>{}</code>", e(c))).collect();
    if !set.is_empty() {
        body += &format!(
            "<p>Rox ran the crate’s build script, and read the code with what that set: {}. Where the script sets something else, this doesn’t cover the code. Nobody checked the script itself.</p>\n",
            set.join(", ")
        );
    }
    if !notes.is_empty() {
        body += &format!("<p>Rox adds:</p>\n<ul>\n{notes}</ul>\n");
    }
    if !open.is_empty() {
        body += &format!("<details><summary>{} that Rox couldn’t confirm</summary>\n<ul>\n{names}</ul>\n</details>\n", count(open.len(), "function"));
    }
    body
}

fn copies(name: &str, list: &[&Copy], reports: &Path) -> Result<String> {
    let changed = list.iter().any(|c| !c.as_published());
    let warn = if changed { "<p class=\"warn\">A changed copy. This isn’t the author’s crate.</p>\n" } else { "" };
    let mut body = format!("{warn}<h1>{}</h1>\n", e(name));
    for copy in list {
        let o = &copy.origin;
        let version = e(&copy.version.to_string());
        let shelf = rox::shelf_of(copy.revision);
        let registry = if copy.revision == 1 { "den".into() } else { format!("den-r{}", copy.revision) };
        let from_rattle = match &copy.unfit {
            Some(_) if copy.is_macro => "<p class=\"no\">It is a procedural macro, so it is for Cargo only.</p>".into(),
            Some(why) => format!("<p class=\"no\">Not yet: Rattle can’t compile it, so it is for Cargo only. It says: {}</p>", e(why)),
            None => format!("<pre>rat add {} --rox</pre>", e(name)),
        };
        body += &format!(
            "<h2>{}</h2>\n<p class=\"lead\">{}</p>\n<p>{}{} with the features {}.</p>\n",
            e(&copy.shown()),
            e(&copy.description),
            if copy.is_macro { "<span class=\"no\">Runs while building, not proved</span>".into() } else { proof(&copy.best_proof().cloned()) },
            if copy.as_published() { ",".into() } else { format!(", for {}", e(&o.target)) },
            {
                let mut sets: Vec<&Vec<String>> = copy.proved_with().collect();
                if sets.is_empty() {
                    sets.push(&o.features);
                }
                let words = sets.iter().map(|s| if s.is_empty() { "off".into() } else { e(&s.join(", ")) });
                words.collect::<Vec<String>>().join("; or with ")
            }
        );
        if copy.is_macro {
            body += "<p class=\"no\">This is a procedural macro. The compiler runs it on your machine while it builds, with all that you may do yourself. Nothing is proved or checked about it, or about the code that it writes.</p>\n";
        }
        if copy.best_proof().is_some_and(|p| p.covers_code == Some(false)) {
            body += "<p>Rattle accepts it, but with these features it has no code of its own on x86-64 Linux: it is only for other systems, or it only passes on other crates’ code or macros. So this says nothing about the rest of its code.</p>\n";
        } else if copy.best_proof().is_some() {
            body += "<p>The proof is about this code on x86-64 Linux with those features, as Rattle compiles it: it has no undefined behavior, for callers that keep to its types and to what its unsafe functions ask. It doesn’t say that the code does what its author meant. Code that is only for other systems isn’t covered, and what its macros write is checked where they are used. A type parameter with <code>?Sized</code> is covered only for types with a size, so not for <code>str</code>, a slice or a <code>dyn</code>.</p>\n";
        }
        if copy.proved_apart.is_some() {
            let own = if o.features.is_empty() { "off".into() } else { e(&o.features.join(", ")) };
            let what = if copy.proof.is_some() { "there is nothing to prove about it" } else { "it isn’t proved" };
            body += &format!("<p class=\"no\">A Rattle project compiles it with the features {own}, and with those {what}.</p>\n");
        }
        if copy.best_proof().is_some() || copy.standing().next().is_some() {
            let what = if copy.best_proof().is_some() { "proof" } else { "report" };
            body += &match copy.unsafe_code {
                Some(false) => format!(
                    "<p>In a Cargo build it can behave otherwise where an overflow or a panic happens. It has no <code>unsafe</code> code of its own, so rustc itself keeps it from undefined behavior in any build, whatever the {what} covers. The crates that it uses have pages of their own.</p>\n"
                ),
                _ => format!(
                    "<p class=\"no\">It has <code>unsafe</code> code, and the {what} says nothing about a usual Cargo build. In Rattle an overflow panics, <code>debug_assert!</code> runs, and a panic ends the program. Unsafe code can rely on that. A Cargo release does none of these, and a debug build unwinds. The {what} counts only for a profile that has:</p>\n<pre>{}</pre>\n",
                    e(rox::LIKE_RATTLE)
                ),
            };
        }
        if let Some(why) = &copy.revised {
            body += &format!("<p>Better than the copy before it: {}</p>\n", e(why));
        }
        if copy.removed() > 0 {
            body += &format!("<p class=\"no\">Its API is smaller than the original’s: {} removed.</p>\n", count(copy.removed(), "item"));
        }
        if copy.has_build_script {
            body += "<p class=\"no\">It has a build script, which Cargo runs and no proof covers.</p>\n";
        }
        if let Some(why) = &copy.yanked {
            body += &format!("<p class=\"no\">Yanked: {}</p>\n", e(why));
        }
        for r in &copy.records {
            if let Some(why) = &r.withdrawn {
                body += &format!("<p class=\"no\">Withdrawn: <a href=\"/rox/reports/{}.json\">a report of Rox</a>. {}</p>\n", e(&r.report), e(why));
                continue;
            }
            body += &format!(
                "<p>Rox read {} functions{}: {} are safe, {} are safe if the parts that it set aside are, and {} never panic.{} Nobody checked the parts that it set aside, and Rattle may not even compile them. <a href=\"/rox/reports/{}.json\">Its report</a></p>\n",
                r.functions,
                match r.features.as_ref().filter(|f| **f != o.features) {
                    Some(f) if f.is_empty() => " with the features off".into(),
                    Some(f) => format!(" with the features {}", e(&f.join(", "))),
                    None => String::new(),
                },
                r.safe,
                r.safe_if,
                r.never_panics,
                r.on_callers(),
                e(&r.report)
            );
            body += "<p>Its answers are about types with a size, also where a type parameter has <code>?Sized</code>. Functions that the crate’s own macros write aren’t listed, and it says nothing about them.</p>\n";
            if !r.rests_on.is_empty() {
                let these = r.rests_on.iter().map(|b| format!("<a href=\"/c/{}\">{}</a>", e(&b.name), e(&b.shown())));
                body += &format!(
                    "<p class=\"no\">These answers hold only with the changed {} from here. With the author’s own they can be wrong. <code>rat cargo</code> sets that up.</p>\n",
                    these.collect::<Vec<_>>().join(", ")
                );
            }
            let report = util::read(&reports.join(format!("{}.json", r.report)))?;
            body += &unconfirmed(&serde_json::from_slice(&report)?);
        }
        if copy.as_published() {
            body += &format!(
                "<h3>As published</h3>\n<p>This is <a href=\"https://crates.io/crates/{}/{version}\">the author’s own archive</a>, byte for byte{}, so Cargo needs {} from here.</p>\n<h3>From Rattle</h3>\n{from_rattle}\n<p class=\"hash\">sha256 {}</p>\n",
                e(name),
                if copy.standing().next().is_none() { "" } else { ". Rox checked it and didn’t change it" },
                if copy.standing().any(|r| !r.rests_on.is_empty()) { "only what the answers above rest on" } else { "nothing" },
                e(&copy.sha256)
            );
            continue;
        }
        body += &format!(
            "<h3>With Cargo</h3>\n<p>Run <code>rat cargo</code> in the project, or write this:</p>\n<pre># .cargo/config.toml\n[registries.{registry}]\nindex = \"sparse+https://den.rattle.fast/rox/{shelf}\"\n\n# Cargo.toml\n[patch.crates-io]\n{} = {{ registry = \"{registry}\", version = \"={version}\" }}</pre>\n<h3>From Rattle</h3>\n{from_rattle}\n",
            e(name)
        );
        body += &format!(
            "<h3>What changed</h3>\n<p>Made by Rox {} from <a href=\"https://crates.io/crates/{}/{version}\">the original</a>.</p>\n<ul class=\"releases\">\n",
            e(&o.rox),
            e(name)
        );
        for change in &o.changes {
            let what = match change.kind.as_str() {
                "checked" => "Panics where the original has undefined behavior",
                "default" => "Uses the trait’s own method",
                "removed" => "Removed from the API",
                _ => "Changed",
            };
            body += &format!("<li><strong>{what}</strong><p><code>{}</code></p><p class=\"note\">{}</p></li>\n", e(&change.place()), e(&change.why));
        }
        body += &format!("</ul>\n<p class=\"hash\">sha256 {}<br>original {}</p>\n", e(&copy.sha256), e(&o.original.checksum));
    }
    Ok(body)
}

fn crate_row(top: &Copy) -> (usize, String) {
    let as_is = top.as_published();
    let changes = if as_is { "as published".into() } else { count(top.origin.changes.len(), "change") };
    let (at, known) = match top.best_proof() {
        Some(p) if p.covers_code == Some(false) => (2, String::new()),
        Some(_) => (0, String::new()),
        None if top.is_macro => (3, String::new()),
        None => (1, top.standing().last().map(checked).unwrap_or_default()),
    };
    (at, format!("{changes}{known}"))
}

/// What Rox could say about the functions of a crate that isn't proved.
fn checked(record: &rox::Record) -> String {
    let callers = if record.for_callers > 0 { ", some only for careful callers" } else { "" };
    format!(" · {}: {} safe, {} safe if{callers}", count(record.functions, "function"), record.safe, record.safe_if)
}

/// The crates of one section by what is known about them, with links to each group. The groups' anchors begin with `of`.
fn groups(of: &str, shelves: &[(usize, String); 4], more: &str) -> String {
    let about = [
        (
            "proved",
            "Proved",
            "Rattle proved all the code that they have on Linux with the features on their page. If a crate has unsafe code, that counts for a Cargo build only with the settings that its page names.",
        ),
        (
            "unproved",
            "Not proved",
            "Rattle can’t prove these yet. Rox checked their functions one by one. “Safe if” means only if the parts that Rox set aside are safe too, and nobody checked those. The settings for unsafe code count here as well.",
        ),
        ("nothing", "Nothing to prove", "These have no code of their own on Linux: only macros, or code for other systems."),
        (
            "macros",
            "Runs while building, not proved",
            "Procedural macros that Rox changed, or that were changed by hand. The compiler runs them on your machine while it builds, and they write code for it. Nothing is proved or checked about them, and no count of proved crates has them. Each page lists what was changed.",
        ),
    ];
    let (mut links, mut lists) = (vec![], String::new());
    for ((id, title, text), (many, rows)) in about.into_iter().zip(shelves).filter(|(_, (many, _))| *many > 0) {
        links.push(format!("<a href=\"#{of}{id}\">{title}</a> <small>{many}</small>"));
        lists += &format!(
            "<section id=\"{of}{id}\"><h3>{title} <small>{many}</small></h3>\n<p>{text}{}</p>\n<ul class=\"list\">\n{rows}</ul></section>\n",
            if id == "unproved" { more } else { "" }
        );
    }
    format!("<p class=\"jump\">{}</p>\n{lists}", links.join(" "))
}

/// What other sites show of the den, in one small file: how much it has, its latest scutes and its most used.
/// Nothing in it is signed, so it's for people to look at.
pub fn status(folder: &Folder) -> Result<()> {
    let mut indexes = vec![];
    for name in folder.names()? {
        indexes.extend(folder.index(&name)?);
    }
    let live: Vec<(&Index, &Release)> = indexes.iter().filter_map(|i| Some((i, best(i)?))).collect();
    let proofs = Proofs::read(folder)?;
    let holds = |index: &Index, r: &Release| proving::holds(&index.name, r, &proofs);
    let users = |name: &str| live.iter().filter(|(_, r)| r.dependencies.contains_key(name)).count();
    let shown = |(index, top): &(&Index, &Release)| {
        json!({
            "name": index.name,
            "version": top.version,
            "description": top.description,
            "proved": holds(index, top),
            "published": top.published,
            "used_by": users(&index.name),
        })
    };
    // Packages often come out together. The one that uses the others is the one to show.
    let mut latest = live.clone();
    latest.sort_by_key(|(i, r)| (std::cmp::Reverse(r.published / 86400), users(&i.name), i.name.clone()));
    let mut most: Vec<_> = live.iter().filter(|(i, _)| users(&i.name) > 0).copied().collect();
    most.sort_by_key(|(i, _)| (std::cmp::Reverse(users(&i.name)), i.name.clone()));
    let copies = rox::copies(&folder.0)?;
    // Each crate once, by its newest version, as the front page counts them.
    let mut newest: BTreeMap<&str, &Copy> = BTreeMap::new();
    for copy in &copies {
        let one = newest.entry(&copy.name).or_insert(copy);
        if (&copy.version, copy.revision) > (&one.version, one.revision) {
            *one = copy;
        }
    }
    let root = folder.root()?;
    let said = json!({
        "format": 1,
        "list": root.as_ref().map_or(0, |r| r.serial),
        "updated": root.as_ref().map_or(0, |r| r.time),
        "scutes": live.len(),
        "scutes_proved": live.iter().filter(|(i, r)| holds(i, r)).count(),
        "proving": proving::status(&indexes, &proofs),
        "crates": newest.values().filter(|c| !c.is_macro).count(),
        "macros": newest.values().filter(|c| c.is_macro).count(),
        "crates_proved": newest.values().filter(|c| c.best_proof().is_some_and(|p| p.covers_code != Some(false))).count(),
        "latest": latest.iter().take(6).map(shown).collect::<Vec<_>>(),
        "most_used": most.iter().take(6).map(shown).collect::<Vec<_>>(),
    });
    util::write(&folder.0.join("assets/status.json"), &crate::den::pretty(&said)?)
}

pub fn write(folder: &Folder) -> Result<usize> {
    rattle_index::refresh(folder)?;
    let mut indexes = vec![];
    for name in folder.names()? {
        indexes.extend(folder.index(&name)?);
    }
    let mut users: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for index in &indexes {
        for name in best(index).into_iter().flat_map(|r| r.dependencies.keys()) {
            users.entry(name.clone()).or_default().insert(index.name.clone());
        }
    }
    let all = rox::copies(&folder.0)?;
    let reports = folder.0.join("rox/reports");
    let mut by_name: BTreeMap<&str, Vec<&Copy>> = BTreeMap::new();
    for copy in &all {
        by_name.entry(&copy.name).or_default().push(copy);
    }
    for list in by_name.values_mut() {
        list.sort_by(|a, b| (&b.version, b.revision).cmp(&(&a.version, a.revision)));
    }
    let unproved: Vec<&Copy> = by_name.values().map(|list| list[0]).filter(|top| top.best_proof().is_none()).collect();
    let backlog = Backlog::read(folder, &unproved)?;
    let proofs = Proofs::read(folder)?;
    let grown = proving::grown(&by_name);
    let blood = blood::pages(folder, &proofs)?;
    let names = crate::shelf::names::<crate::soundness::Soundness>(folder)?;
    let view = View { blood: false, both: blood > 0, soundness: !names.is_empty() };
    let (modules, module_pages) = soundness::pages(folder, &proofs, view, &names)?;
    let voxies = vox::pages(folder, &proofs, view)?;
    let mut pages = 1 + blood + voxies + module_pages;
    let mut scutes = String::new();
    // Proved, not proved, with nothing to prove, and macros: first the crates as published, then the roxies.
    let mut shelves: [[(usize, String); 4]; 2] = Default::default();
    for index in &indexes {
        if let Some(top) = best(index).or(index.versions.last()) {
            scutes += &row(
                &format!("/p/{}.html", e(&index.name)),
                &mark("scute", 44),
                &index.name,
                &top.version.to_string(),
                &top.description,
                &proving::standing(&index.name, top, &proofs, proof(&top.proof)),
            );
            let html = page(
                view,
                &format!("{} · den.rattle.fast", index.name),
                &top.description,
                &scute(index, users.get(&index.name).unwrap_or(&BTreeSet::new()), rattle_index::serves(folder, &index.name)?, &proofs),
            );
            util::write(&folder.0.join(format!("p/{}.html", index.name)), html.as_bytes())?;
            util::write(&folder.0.join(format!("p/{}.svg", index.name)), button(index, top, &proofs).as_bytes())?;
            pages += 1;
        }
    }
    for (name, list) in &by_name {
        let as_is = list[0].as_published();
        let (at, note) = crate_row(list[0]);
        let shelf = &mut shelves[usize::from(!as_is)][at];
        shelf.0 += 1;
        shelf.1 += &row(&format!("/c/{}.html", e(name)), &mark("crate", 44), name, &list[0].shown(), &list[0].description, &note);
        let body = copies(name, list, &reports)? + &backlog.as_ref().map_or(String::new(), |b| b.line(name));
        let html = if as_is {
            page(view, &format!("{name} · den.rattle.fast"), &format!("{name} as published, with what was proved or checked about it"), &body)
        } else {
            page(view, &format!("{name}, a roxie · den.rattle.fast"), &format!("A changed copy of {name} that Rattle can check"), &body)
        };
        util::write(&folder.0.join(format!("c/{name}.html")), html.as_bytes())?;
        pages += 1;
    }
    let empty = "<li><p>Nothing yet.</p></li>";
    let more = if backlog.is_some() { Backlog::link() } else { String::new() };
    let section = |of: &str, shelves: &[(usize, String); 4]| {
        if shelves.iter().all(|(many, _)| *many == 0) { format!("<ul class=\"list\">\n{empty}</ul>") } else { groups(of, shelves, &more) }
    };
    let catalog = folder.serves_home_catalog()?;
    let intro = if view.soundness {
        "Packages for Rattle, Rust crates checked by Rox and moxies from Soundness."
    } else {
        "Packages for Rattle, and Rust crates that Rattle proved or Rox checked, some of them changed for that."
    };
    let (early_modules, start, end) = if catalog {
        ("", "<div data-den-list data-by-hand data-kinds=\"scute crate roxie moxie script\">", format!("{modules}</div>"))
    } else {
        (modules.as_str(), "", String::new())
    };
    let body = format!(
        r#"<h1>The den</h1>
<p class="lead">{intro} A release here can’t change, and its number has to fit what its contracts say.</p>
<pre>cargo install --git https://github.com/querygraph/rat
rat new hello --bin && cd hello && rat run</pre>{early_modules}
{}{}<section id="publish"><h2>Publish</h2>
<p>Log in at <a href="https://publish.rattle.fast/">publish.rattle.fast</a> with GitHub or Google and make a token. Then, in your package:</p>
<pre>rat login
rat publish</pre>
<p><a class="guide" href="https://github.com/querygraph/rat/blob/main/guide/5-publishing.md#the-public-den">How to publish, step by step</a> · <a href="https://firstpair.org/books/rat/">The whole Rat Guide</a> · <a href="https://github.com/querygraph/den#rules">The rules</a></p>
<p>rat proves it and sends it, and the den proves it again. A keeper reads an author’s first package, which can take some days. What you publish after that goes in by itself if it passes every check, unless it <a href="https://github.com/querygraph/den#what-a-keeper-reads">needs a keeper too</a>. <a href="https://github.com/querygraph/den">A pull request</a> works as well.</p></section>
{start}<section id="scutes"><h2>{}Scutes</h2>
<p>A scute is a Rattle package, named for the plates of a snake’s armor.</p>
<ul class="list">
{}</ul></section>{}
<section id="roxies"><h2>{}Roxies</h2>
<p>A roxie is a Rust crate, changed by <a href="https://github.com/querygraph/rox">Rox</a> or by hand so that Rattle can read more of it. That alone doesn’t make it proved. It keeps its name and version, so that Cargo can put it in place of the original. Its page lists what was changed.</p>
{}</section>
<section id="rox"><h2>{}Rust crates</h2>
<p>These are as their authors published them, byte for byte. rat proved them or Rox checked them. The changed ones are the <a href="/#roxies">roxies</a>.</p>
{}</section>{end}{}{}"#,
        people::strip(folder, &indexes, &by_name)?,
        proving::section(&indexes, &proofs, &grown, view.both),
        mark("scutes", 44),
        if scutes.is_empty() { empty } else { &scutes },
        scripts(folder)?,
        mark("crate", 44),
        section("roxies-", &shelves[1]),
        mark("crate", 44),
        section("", &shelves[0]),
        if voxies > 0 {
            format!(
                "\n<section id=\"voxies\"><h2>{}Voxies</h2>\n<p>A voxie is an OCaml package that <a href=\"https://querygraph.github.io/vox/\">Vox</a> verified, in part or in full. <a href=\"/vox/index.html\">Show the voxies</a>.</p></section>",
                mark("vox", 44)
            )
        } else {
            String::new()
        },
        if view.both {
            format!(
                "\n<section id=\"blood\"><h2>{}Blood packages</h2>\n<p>This den keeps another language too. <a href=\"/blood/index.html\">Show the Blood packages</a>. One signed list covers both, and a change in either has to pass the checks of the whole den.</p></section>",
                mark("blood", 44)
            )
        } else {
            String::new()
        },
    );
    let head = if catalog { CATALOG_HEAD } else { "" };
    let html = page_with_head(view, "den.rattle.fast", "The package registry for Rattle", &body, head);
    util::write(&folder.0.join("index.html"), html.as_bytes())?;
    let assets: [(&str, &[u8]); 19] = [
        ("den.css", include_bytes!("../assets/den.css")),
        ("den-blood.css", include_bytes!("../assets/den-blood.css")),
        ("blood.svg", include_bytes!("../assets/site/blood.svg")),
        ("blood-black.svg", include_bytes!("../assets/site/blood-black.svg")),
        ("vox.svg", include_bytes!("../assets/site/vox.svg")),
        ("vox-black.svg", include_bytes!("../assets/site/vox-black.svg")),
        ("crate.svg", include_bytes!("../assets/site/crate.svg")),
        ("crate-black.svg", include_bytes!("../assets/site/crate-black.svg")),
        ("rat.svg", include_bytes!("../assets/site/rat.svg")),
        ("rat-black.svg", include_bytes!("../assets/site/rat-black.svg")),
        ("rattle.svg", include_bytes!("../assets/site/rattle.svg")),
        ("rattle-black.svg", include_bytes!("../assets/site/rattle-black.svg")),
        ("scute.svg", include_bytes!("../assets/site/scute.svg")),
        ("scute-black.svg", include_bytes!("../assets/site/scute-black.svg")),
        ("scutes.svg", include_bytes!("../assets/site/scutes.svg")),
        ("scutes-black.svg", include_bytes!("../assets/site/scutes-black.svg")),
        ("fraunces.woff2", include_bytes!("../assets/site/fraunces.woff2")),
        ("dm-sans.woff2", include_bytes!("../assets/site/dm-sans.woff2")),
        ("plex-mono.woff2", include_bytes!("../assets/site/plex-mono.woff2")),
    ];
    for (name, bytes) in assets {
        util::write(&folder.0.join("assets").join(name), bytes)?;
    }
    match &backlog {
        Some(all) => {
            let html = page(view, "Backlog · den.rattle.fast", "The crates in the den that aren’t proved yet, and what comes next", &all.page());
            util::write(&folder.0.join(backlog::PAGE), html.as_bytes())?;
            pages += 1;
        }
        None if folder.0.join(backlog::PAGE).exists() => std::fs::remove_file(folder.0.join(backlog::PAGE))?,
        None => {}
    }
    if let Some(body) = proving::page(&indexes, &proofs, &grown, view.both) {
        let about = "How the den proves its packages again and again, and what it found";
        util::write(&folder.0.join(proving::PAGE), page(view, "Continuous Proving · den.rattle.fast", about, &body).as_bytes())?;
        pages += 1;
    }
    units::Catalog::collect(folder)?.write(folder, folder.root()?.map_or(0, |root| root.serial))?;
    status(folder)?;
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_report_tells_what_a_build_script_set() {
        let said = unconfirmed(&serde_json::json!({"cfgs": ["no_core_error", "a=\"<b>\""], "functions": []}));
        assert!(said.contains("<code>no_core_error</code>, <code>a=&quot;&lt;b&gt;&quot;</code>"));
        assert!(unconfirmed(&serde_json::json!({"cfgs": [], "functions": []})).is_empty());
    }

    #[test]
    fn crates_are_grouped_by_what_is_known() {
        let shelves = [(2, "<li>a</li><li>b</li>".to_string()), (0, String::new()), (1, "<li>c</li>".to_string()), (0, String::new())];
        let html = groups("", &shelves, "");
        assert!(html.contains("<a href=\"#proved\">Proved</a> <small>2</small>") && html.contains("id=\"nothing\""));
        assert!(!html.contains("Not proved"));
        let html = groups("roxies-", &shelves, "");
        assert!(html.contains("<a href=\"#roxies-proved\">") && html.contains("<section id=\"roxies-proved\">"));
        let record: rox::Record =
            serde_json::from_value(serde_json::json!({"report": "", "functions": 9, "safe": 1, "safe_if": 5, "for_callers": 2, "never_panics": 0}))
                .unwrap();
        assert_eq!(checked(&record), " · 9 functions: 1 safe, 5 safe if, some only for careful callers");
    }
}
