//! What stops the crates that aren't proved, and what comes next. The data comes from `assets/backlog.json`, which Rox makes
//! from the den's reports. A den without that file has no such page.
use crate::den::Folder;
use crate::rox::Copy;
use crate::util;
use crate::{count, site::e};
use anyhow::{Context, Result, bail};
use serde::Deserialize;

pub const FILE: &str = "assets/backlog.json";
pub const PAGE: &str = "assets/backlog.html";

/// In the order in which the page has them: the state, its title and what it means.
const STATES: [(&str, &str, &str); 6] = [
    ("ready", "Ready", "A stronger copy or report is being checked for the den."),
    ("in work", "In work", "Somebody is changing a copy, or Rox."),
    ("next", "Next", "Its turn is close, and we know what to try."),
    ("queued", "Queued", "Nobody is on it yet."),
    ("needs a proof by hand", "Needs a proof by hand", "Rattle reads it, and can’t find a proof by itself."),
    ("waits for Rattle", "Waits for Rattle", "Only a change to Rattle would help."),
];

#[derive(Deserialize)]
pub struct Backlog {
    format: String,
    #[serde(default)]
    coming: Vec<Coming>,
    crates: Vec<Item>,
}

#[derive(Deserialize)]
struct Coming {
    name: String,
    state: String,
    next: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    name: String,
    version: String,
    revision: u32,
    state: String,
    next: Option<String>,
    now: Option<Counts>,
    #[serde(default)]
    history: Vec<Counts>,
    #[serde(default)]
    causes: Vec<Cause>,
}

#[derive(Deserialize)]
struct Counts {
    functions: u64,
    no_answer_or_not_proved: u64,
    #[serde(default)]
    withdrawn: bool,
}

#[derive(Deserialize)]
struct Cause {
    why: String,
    places: usize,
}

impl Counts {
    fn answered(&self) -> u64 {
        self.functions.saturating_sub(self.no_answer_or_not_proved)
    }
}

impl Backlog {
    /// It has to be about this den as it is now: each crate that isn't proved, once, and no other.
    pub fn read(folder: &Folder, unproved: &[&Copy]) -> Result<Option<Backlog>> {
        let path = folder.0.join(FILE);
        if !path.exists() {
            return Ok(None);
        }
        let mut all: Backlog = serde_json::from_slice(&util::read(&path)?).with_context(|| format!("in {FILE}"))?;
        if all.format != "backlog-1" {
            bail!("{FILE} has the format `{}`, and this rat knows `backlog-1`", all.format);
        }
        for state in all.crates.iter().map(|i| &i.state).chain(all.coming.iter().map(|c| &c.state)) {
            if !STATES.iter().any(|(s, ..)| s == state) {
                bail!("{FILE} has the state `{state}`, which nobody explained");
            }
        }
        let mut theirs: Vec<_> = all.crates.iter().map(|i| (i.name.clone(), i.version.clone(), i.revision)).collect();
        let mut ours: Vec<_> = unproved.iter().map(|c| (c.name.clone(), c.version.to_string(), c.revision)).collect();
        theirs.sort();
        ours.sort();
        if theirs != ours {
            let odd = theirs.iter().find(|t| !ours.contains(t)).or(ours.iter().find(|o| !theirs.contains(o)));
            bail!("{FILE} is about another den. Make it again{}", odd.map_or(String::new(), |o| format!(", since {} {} differs", o.0, o.1)));
        }
        all.crates.sort_by_key(|i| STATES.iter().position(|(s, ..)| *s == i.state));
        all.coming.sort_by_key(|c| STATES.iter().position(|(s, ..)| *s == c.state));
        Ok(Some(all))
    }

    /// For a crate's own page.
    pub fn line(&self, name: &str) -> String {
        let Some(item) = self.crates.iter().find(|i| i.name == name) else { return String::new() };
        let (_, title, means) = about(&item.state);
        format!(
            "<p><a href=\"/{PAGE}#{}\">In the backlog</a>: <strong>{title}</strong>. {}</p>\n",
            e(name),
            code(item.next.as_deref().unwrap_or(means))
        )
    }

    pub fn page(&self) -> String {
        let total = |of: fn(&Counts) -> u64| self.crates.iter().filter_map(|i| i.now.as_ref()).map(of).sum::<u64>();
        let mut body = format!(
            "<h1>Backlog</h1>\n<p class=\"lead\">{} in the den {} proved. Here is what stops each, and what comes next.</p>\n<p>{} of their {} functions have an answer from Rox: safe, safe if the parts that it set aside are, or never panics. An answer isn’t a proof of the crate. <a href=\"/{FILE}\">The same as JSON</a></p>\n",
            count(self.crates.len(), "crate"),
            if self.crates.len() == 1 { "isn’t" } else { "aren’t" },
            total(Counts::answered),
            total(|c| c.functions)
        );
        for (state, title, means) in STATES {
            let items: Vec<&Item> = self.crates.iter().filter(|i| i.state == state).collect();
            if !items.is_empty() {
                body += &format!("<section><h2>{title} <small>{}</small></h2>\n<p>{means}</p>\n<ul class=\"list\">\n", items.len());
                body += &items.into_iter().map(entry).collect::<String>();
                body += "</ul></section>\n";
            }
        }
        if !self.coming.is_empty() {
            body += "<section><h2>Not in the den yet</h2>\n<ul class=\"list\">\n";
            for c in &self.coming {
                body += &format!(
                    "<li><strong>{}</strong> <small>{}</small><p>{}</p></li>\n",
                    e(&c.name),
                    about(&c.state).1.to_lowercase(),
                    code(c.next.as_deref().unwrap_or_default())
                );
            }
            body += "</ul></section>\n";
        }
        body
    }

    /// The front page's words about it.
    pub fn link() -> String {
        format!(" <a href=\"/{PAGE}\">What stops them, and what comes next</a>")
    }
}

fn about(state: &str) -> (&'static str, &'static str, &'static str) {
    STATES.into_iter().find(|(s, ..)| *s == state).unwrap_or(STATES[3])
}

fn entry(item: &Item) -> String {
    let mut html = format!(
        "<li id=\"{name}\"><a href=\"/c/{name}.html\"><strong>{name}</strong> <small>{}{}</small></a>",
        e(&item.version),
        if item.revision > 1 { format!(", revision {}", item.revision) } else { String::new() },
        name = e(&item.name)
    );
    if let Some(next) = &item.next {
        html += &format!("<p>{}</p>", code(next));
    }
    if let Some(now) = &item.now {
        html += &format!("<p class=\"note\">{} of {} have an answer", now.answered(), count(now.functions as usize, "function"));
        // Only a report that still stands says how it was. A withdrawn one was wrong.
        let before = item.history.iter().filter(|h| !h.withdrawn).map(Counts::answered).next().filter(|b| *b != now.answered());
        if let Some(before) = before {
            html += &format!(", and {before} had one at first");
        }
        html += "</p>";
    }
    if !item.causes.is_empty() {
        html += "<details><summary>What stops it</summary><ul>";
        for cause in &item.causes {
            html += &format!("<li>{} <small>in {}</small></li>", code(&cause.why), count(cause.places, "place"));
        }
        html += "</ul></details>";
    }
    html + "</li>\n"
}

/// Rox's own words, with what is between backticks as code.
fn code(text: &str) -> String {
    let parts: Vec<&str> = text.split('`').collect();
    if parts.len().is_multiple_of(2) {
        return e(text);
    }
    parts.iter().enumerate().map(|(n, part)| if n % 2 == 1 { format!("<code>{}</code>", e(part)) } else { e(part) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_shows_what_the_data_says() {
        let data = serde_json::json!({"format": "backlog-1", "coming": [{"name": "libc", "state": "waits for Rattle", "next": "It needs `union`."}],
            "crates": [{"name": "bytes", "version": "1.0.0", "revision": 2, "state": "queued", "next": null,
                "now": {"functions": 10, "no_answer_or_not_proved": 4},
                "history": [{"functions": 10, "no_answer_or_not_proved": 1, "withdrawn": true}, {"functions": 10, "no_answer_or_not_proved": 7, "withdrawn": false}],
                "causes": [{"why": "no `<T>` here", "places": 2}]}]});
        let all: Backlog = serde_json::from_value(data).unwrap();
        let html = all.page();
        for part in [
            "1 crate in the den isn’t proved",
            "6 of their 10 functions",
            "6 of 10 functions have an answer, and 3 had one at first",
            "<code>&lt;T&gt;</code> here <small>in 2 places",
            "waits for rattle",
            "revision 2",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
        assert!(all.line("bytes").contains("Queued</strong>. Nobody is on it yet.") && all.line("serde").is_empty());
    }
}
