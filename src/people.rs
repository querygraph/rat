//! Who sent what, for the den's front page: the latest submitters, each with their newest packages.
use crate::blood::Blood;
use crate::den::{self, Folder, Index};
use crate::rox::Copy;
use crate::site::{e, mark};
use crate::vox::Vox;
use crate::{shelf, util};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub const FILE: &str = "assets/people.json";
const PEOPLE: usize = 6;
const PACKAGES: usize = 4;

/// Written by the den's keeper. It says only whose each name is: versions and dates come from the shelves.
#[derive(Deserialize)]
struct People {
    people: Vec<Person>,
}

#[derive(Deserialize)]
struct Person {
    name: String,
    /// A page of theirs. A name that somebody chose for the den has none, since it could be another person's elsewhere.
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    scutes: Vec<String>,
    #[serde(default)]
    drops: Vec<String>,
    #[serde(default)]
    voxies: Vec<String>,
    /// Whoever makes the den's roxies.
    #[serde(default)]
    roxies: bool,
}

struct Sent<'a> {
    published: u64,
    /// How many packages here use it. Of those that came together, the one that uses the others is the one to show.
    users: usize,
    name: &'a str,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Scute,
    Roxie,
    Drop,
    Voxie,
}

impl Kind {
    fn told(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Kind::Scute => ("scute", "/p", "a Rattle package"),
            Kind::Roxie => ("roxie", "/c", "a changed Rust crate"),
            Kind::Drop => ("drop", "/blood/p", "a Blood package"),
            Kind::Voxie => ("voxie", "/vox/p", "an OCaml package"),
        }
    }

    fn icon(self, size: u32) -> String {
        mark(["scute", "crate", "blood", "vox"][self as usize], size)
    }
}

/// The strip, or nothing for a den that doesn't say who its people are.
pub fn strip(folder: &Folder, indexes: &[Index], crates: &BTreeMap<&str, Vec<&Copy>>) -> Result<String> {
    let path = folder.0.join(FILE);
    if !path.exists() {
        return Ok(String::new());
    }
    let all: People = serde_json::from_slice(&util::read(&path)?).with_context(|| format!("can't read {}", path.display()))?;
    let scutes: BTreeMap<&str, u64> = indexes.iter().filter_map(|i| Some((i.name.as_str(), den::best(i)?.published))).collect();
    let users = |name: &str| indexes.iter().filter_map(den::best).filter(|r| r.dependencies.contains_key(name)).count();
    let mut cards = vec![];
    for person in &all.people {
        if person.link.as_ref().is_some_and(|l| !l.starts_with("https://")) {
            bail!("in {FILE}, the link of {} isn't https", person.name);
        }
        let mut sent = vec![];
        for name in &person.scutes {
            if let Some(&published) = scutes.get(name.as_str()) {
                sent.push(Sent { published, users: users(name), name, kind: Kind::Scute });
            }
        }
        for name in &person.drops {
            if let Some(top) = shelf::index::<Blood>(folder, name)?.as_ref().and_then(shelf::best) {
                sent.push(Sent { published: top.published, users: 0, name, kind: Kind::Drop });
            }
        }
        for name in &person.voxies {
            if let Some(top) = shelf::index::<Vox>(folder, name)?.as_ref().and_then(shelf::best) {
                sent.push(Sent { published: top.published, users: 0, name, kind: Kind::Voxie });
            }
        }
        if person.roxies {
            let changed = crates.iter().filter(|(_, list)| !list[0].as_published());
            sent.extend(changed.map(|(name, list)| Sent { published: list[0].published, users: 0, name, kind: Kind::Roxie }));
        }
        sent.sort_by_key(|s| (Reverse(s.published), s.users, s.name, s.kind));
        if !sent.is_empty() {
            cards.push((person, sent));
        }
    }
    cards.sort_by_key(|(person, sent)| (Reverse(sent[0].published), person.name.to_lowercase()));
    cards.truncate(PEOPLE);
    if cards.is_empty() {
        return Ok(String::new());
    }
    let mut kinds: Vec<Kind> = cards.iter().flat_map(|(_, sent)| sent.iter().take(PACKAGES).map(|s| s.kind)).collect();
    kinds.sort();
    kinds.dedup();
    let key: String = kinds.iter().map(|k| format!("<span>{}{}, {}</span>", k.icon(20), k.told().0, k.told().2)).collect();
    let cards: String = cards.iter().map(|(person, sent)| card(person, sent)).collect();
    Ok(format!(
        "<section id=\"people\"><h2>Latest submitters</h2>\n<p class=\"key\">{key}</p>\n<ul class=\"strip\" tabindex=\"0\" aria-label=\"Latest submitters\">\n{cards}</ul>\n<p class=\"note\">Whoever sent a package isn’t always its author. Its page says where it comes from.</p></section>\n"
    ))
}

fn card(person: &Person, sent: &[Sent]) -> String {
    let name = match &person.link {
        Some(link) => format!("<a href=\"{}\">{}</a>", e(link), e(&person.name)),
        None => e(&person.name),
    };
    let packages: String = sent
        .iter()
        .take(PACKAGES)
        .map(|s| {
            let (kind, at, _) = s.kind.told();
            format!("<a href=\"{at}/{name}.html\" title=\"{name}, a {kind}\">{}{name}</a>", s.kind.icon(20), name = e(s.name))
        })
        .collect();
    let more = if sent.len() > PACKAGES { format!("<small>and {} more</small>", sent.len() - PACKAGES) } else { String::new() };
    format!("<li><strong>{name}</strong><small>{}</small>{packages}{more}</li>\n", util::date(sent[0].published))
}
