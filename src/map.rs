//! What a project can call: the public items of its packages, with their contracts and what is proved about them.
//!
//! This is what `iface` reads in the source, so macros that write items hide those.
use crate::iface::{Api, Item};
use crate::project::{Mode, Project, Unit};
use crate::{den, prover};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeSet;

struct Package {
    unit: Unit,
    api: Api,
    source: String,
    /// Who says that it is proved.
    proof: Option<&'static str>,
}

/// An item as others name it.
struct Entry<'a> {
    path: String,
    package: &'a Package,
    item: &'a Item,
    /// Where it is, among the package's own modules.
    key: &'a str,
}

/// The path of an item, from `iface`'s name for it. A method there has its whole impl before it: `a::impl < T > List < T >::push`.
fn path_of(key: &str) -> String {
    let key = key.split(" #").next().unwrap_or(key);
    let part = |part: &str| {
        let Some(mut rest) = part.strip_prefix("impl ") else { return part.to_string() };
        if rest.starts_with('<') {
            let mut depth = 0;
            let end = rest.char_indices().find(|(_, c)| {
                depth += i32::from(*c == '<') - i32::from(*c == '>');
                depth == 0
            });
            rest = end.map_or(rest, |(i, _)| &rest[i + 1..]).trim_start();
        }
        let named = rest.split(['<', '{']).next().unwrap_or(rest).split(" where ").next().unwrap_or(rest);
        named.rsplit(' ').find(|w| !w.is_empty()).unwrap_or(named).to_string()
    };
    key.split("::").map(part).collect::<Vec<_>>().join("::")
}

/// What `pub use a::{b, c as d, e::*}` brings: a path, and its name here. No name means all that is in it.
fn uses(header: &str) -> Vec<(String, Option<String>)> {
    fn tree(words: &[&str], before: &str, found: &mut Vec<(String, Option<String>)>) {
        let (mut depth, mut from) = (0, 0);
        for i in 0..=words.len() {
            match words.get(i) {
                Some(&"{") => depth += 1,
                Some(&"}") => depth -= 1,
                Some(&",") | None if depth == 0 => {
                    let one = &words[from..i];
                    from = i + 1;
                    let join = |more: &[&str]| {
                        let parts = more.iter().filter(|w| **w != ":" && **w != "self");
                        before.split("::").filter(|p| !p.is_empty()).chain(parts.copied()).collect::<Vec<_>>().join("::")
                    };
                    if let Some(open) = one.iter().position(|w| *w == "{") {
                        tree(&one[open + 1..one.len() - 1], &join(&one[..open]), found);
                    } else if let Some(n) = one.iter().position(|w| *w == "as") {
                        found.push((join(&one[..n]), one.get(n + 1).map(|w| w.to_string())));
                    } else if one.last() == Some(&"*") {
                        found.push((join(&one[..one.len() - 1]), None));
                    } else if !one.is_empty() {
                        let path = join(one);
                        let name = path.rsplit("::").next().unwrap_or("").to_string();
                        found.push((path, Some(name)));
                    }
                }
                _ => {}
            }
        }
    }
    let words: Vec<&str> = header.split(' ').skip_while(|w| *w != "use").skip(1).collect();
    let mut found = vec![];
    tree(&words, "", &mut found);
    found
}

/// Every item that code outside the package can name.
fn entries(package: &Package) -> Vec<Entry<'_>> {
    let krate = package.unit.krate();
    let kinds = ["fn", "struct", "enum", "trait", "type", "const", "static", "member", "macro"];
    let all: Vec<(String, &str, &Item)> =
        package.api.items.iter().filter(|(_, i)| kinds.contains(&i.kind)).map(|(k, i)| (path_of(k), k.as_str(), i)).collect();
    let hidden = |path: &str| package.api.private.iter().any(|m| path.strip_prefix(m.as_str()).is_some_and(|r| r.starts_with("::")));
    let mut found: Vec<(String, &str, &Item)> = all.iter().filter(|(p, ..)| !hidden(p)).cloned().collect();
    // A name can come through several `pub use`, so go on until nothing is new.
    let given: Vec<(String, String, Option<String>)> = package
        .api
        .items
        .iter()
        .filter(|(_, i)| i.kind == "use")
        .flat_map(|(key, item)| {
            // `iface` names it by its words, after its module.
            let module = key.strip_suffix(item.header.as_str()).or(key.rsplit_once("::").map(|k| k.0)).unwrap_or("");
            let module = module.trim_end_matches("::").to_string();
            uses(&item.header).into_iter().map(move |(path, name)| (module.clone(), path, name))
        })
        .collect();
    let mut known = all.clone();
    for _ in 0..4 {
        let mut more = vec![];
        for (module, path, name) in &given {
            let mut up = module.clone();
            let mut path = path.as_str();
            while let Some(rest) = path.strip_prefix("super::") {
                up = up.rsplit_once("::").map_or(String::new(), |u| u.0.to_string());
                path = rest;
            }
            let near = if up.is_empty() { path.to_string() } else { format!("{up}::{path}") };
            let roots = match path.strip_prefix("crate::") {
                Some(rest) => vec![rest.to_string()],
                None => vec![near],
            };
            for (at, key, item) in &known {
                for root in &roots {
                    let Some(rest) = at.strip_prefix(root.as_str()).filter(|r| r.is_empty() || r.starts_with("::")) else { continue };
                    let here = match name {
                        Some(name) => format!("{name}{rest}"),
                        None if rest.is_empty() => continue,
                        None => rest[2..].to_string(),
                    };
                    let path = if module.is_empty() { here } else { format!("{module}::{here}") };
                    if !known.iter().chain(&more).any(|(p, k, _)| *p == path && k == key) {
                        more.push((path, *key, *item));
                    }
                }
            }
        }
        if more.is_empty() {
            break;
        }
        found.extend(more.iter().filter(|(p, ..)| !hidden(p)).cloned());
        known.extend(more);
    }
    found.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    found.into_iter().map(|(path, key, item)| Entry { path: format!("{krate}::{path}"), package, item, key }).collect()
}

/// Whether a path fits a pattern. `*` is any text, and a pattern without one is the start of a path.
fn fits(pattern: &str, path: &str) -> bool {
    let pattern = pattern.replace('-', "_").replace("::", ".");
    let path = path.replace("::", ".");
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = path.strip_prefix(first) else { return false };
    let more: Vec<&str> = parts.collect();
    let Some((last, middle)) = more.split_last() else { return rest.is_empty() || first.ends_with('.') || rest.starts_with('.') };
    for part in middle {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

impl Entry<'_> {
    /// `fn next(n: u8)` with its path in place of its name.
    fn signature(&self) -> String {
        let name = self.path.rsplit("::").next().unwrap_or("");
        let said = &self.item.shown.signature;
        let marks = |c: char| c.is_alphanumeric() || c == '_';
        let place = said.match_indices(name).find(|(i, _)| !said[..*i].ends_with(marks) && !said[i + name.len()..].starts_with(marks));
        place.map_or(format!("{}: {said}", self.path), |(i, _)| format!("{}{}{}", &said[..i], self.path, &said[i + name.len()..]))
    }

    fn marks(&self) -> Vec<&'static str> {
        let marks = &self.item.marks;
        let mut said = vec![];
        if marks.contains("total") {
            said.push("total");
        } else if marks.contains("never_panics") {
            said.push("never panics");
        }
        if marks.contains("unconfined") {
            said.push("may do any IO");
        }
        said
    }

    /// Whether the proofs leave its module out.
    fn left_out(&self) -> bool {
        let unproved = &self.package.unit.manifest.package.unproved;
        unproved.iter().any(|m| self.key.strip_prefix(m.as_str()).is_some_and(|r| r.is_empty() || r.starts_with("::")))
    }

    fn proof(&self) -> Option<&'static str> {
        self.package.proof.filter(|_| !self.left_out())
    }

    fn json(&self) -> Value {
        let (shown, about) = (&self.item.shown, &self.package.unit.manifest.package);
        let clauses: Vec<Value> = shown.clauses.iter().map(|(clause, text)| json!({"clause": clause, "text": text})).collect();
        json!({
            "path": self.path, "kind": self.item.kind, "package": self.package.unit.name, "version": about.version, "source": self.package.source,
            "signature": shown.signature, "doc": shown.doc.trim(), "file": shown.file, "line": shown.line, "clauses": clauses,
            "marks": self.item.marks, "proved": self.proof(), "axioms": about.axioms, "package_may": self.package.api.caps,
        })
    }
}

/// The project's packages. With `all`, also those that they use.
fn packages(project: &Project, all: bool) -> Result<Vec<Package>> {
    let lock = project.settle(Mode::Usual, &[])?;
    let units = project.units(&lock, &project.some()?, false)?;
    let done = prover::done(&units.iter().collect::<Vec<_>>());
    let own: BTreeSet<&str> = project.members.iter().map(|m| m.name()).collect();
    let mut client = None;
    let mut found = vec![];
    for unit in units {
        let is_own = own.contains(unit.name.as_str());
        if !is_own && !all {
            continue;
        }
        let from = lock.packages.iter().find(|p| p.name == unit.name).filter(|_| !is_own).map_or("this project", |p| p.source.as_str());
        let mut proof = done.contains(&unit.name).then_some("here");
        if proof.is_none() && (from == "den" || from == "rox") {
            if client.is_none() {
                client = Some(project.client()?);
            }
            let of = client.as_mut().and_then(|c| if from == "den" { c.index(&unit.name).ok()? } else { c.copies(&unit.krate()).ok()? });
            let release = of.and_then(|i| i.versions.into_iter().find(|r| r.version == unit.manifest.package.version));
            proof = release.and_then(|r| r.proof).filter(|p| p.covers_code != Some(false)).map(|p| match p.by {
                den::Prover::Den => "by the den",
                den::Prover::Publisher => "by its publisher",
            });
        }
        found.push(Package { api: unit.api()?, source: from.to_string(), unit, proof });
    }
    Ok(found)
}

fn proved(package: &Package) -> String {
    package.proof.map_or("no proof here yet".to_string(), |by| format!("proved {by}"))
}

pub fn list(project: &Project, patterns: &[String], as_json: bool) -> Result<()> {
    let packages = packages(project, !patterns.is_empty())?;
    let mut listed = vec![];
    for package in &packages {
        let about = &package.unit.manifest.package;
        let entries: Vec<Entry> = entries(package).into_iter().filter(|e| patterns.is_empty() || patterns.iter().any(|p| fits(p, &e.path))).collect();
        if entries.is_empty() {
            continue;
        }
        if as_json {
            listed.extend(entries.iter().map(Entry::json));
            continue;
        }
        println!("{} {}, {}, {}", package.unit.name, about.version, package.source, proved(package));
        for entry in &entries {
            listed.push(Value::Null);
            let mut notes: Vec<String> = entry.marks().iter().map(|m| m.to_string()).collect();
            let clauses = |start: &str| entry.item.shown.clauses.iter().any(|c| c.0.starts_with(start));
            notes.extend(["requires", "ensures"].into_iter().filter(|c| clauses(c)).map(String::from));
            if entry.left_out() {
                notes.push("NOT PROVED".into());
            }
            println!("  {}{}", entry.signature(), if notes.is_empty() { String::new() } else { format!("  [{}]", notes.join(", ")) });
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
    } else if listed.is_empty() {
        println!(
            "{}",
            if patterns.is_empty() { "This project offers nothing to others" } else { "Nothing that this project can use has such a name" }
        );
    }
    Ok(())
}

/// The definitions that these words name, in the package's own specs or else in those of the packages that it uses.
fn definitions<'a>(packages: &'a [Package], own: &Package, words: &BTreeSet<&str>) -> Vec<(&'a Package, &'a str, &'a Item)> {
    let mut found: Vec<(&Package, &str, &Item)> = vec![];
    let (mine, others): (Vec<&Package>, Vec<&Package>) = packages.iter().partition(|p| p.unit.name == own.unit.name);
    for package in mine.into_iter().chain(others) {
        let is_near = package.unit.name == own.unit.name || own.unit.uses.contains(&package.unit.name);
        let all = package.api.items.iter().filter(|(_, i)| is_near && i.kind == "definition");
        let named = all.filter_map(|(key, item)| Some((package, key.split_once(' ')?.1, item)));
        let new: Vec<_> = named.filter(|(_, name, _)| words.contains(name) && !found.iter().any(|(_, known, _)| known == name)).collect();
        found.extend(new);
    }
    found
}

pub fn show(project: &Project, name: &str, as_json: bool) -> Result<()> {
    let packages = packages(project, true)?;
    let all: Vec<Entry> = packages.iter().flat_map(entries).collect();
    let wanted = name.replace('.', "::");
    let mut found: Vec<&Entry> = all.iter().filter(|e| e.path == wanted).collect();
    if found.is_empty() {
        found = all.iter().filter(|e| e.path.strip_suffix(wanted.as_str()).is_some_and(|r| r.ends_with("::"))).collect();
    }
    // One item can have several names.
    let mut seen = BTreeSet::new();
    found.retain(|e| seen.insert((e.package.unit.name.as_str(), e.key)));
    if found.is_empty() {
        bail!("nothing that this project can use is called `{name}`. `rat map '*{name}*'` looks for it in longer names.");
    }
    let mut listed = vec![];
    for (n, entry) in found.iter().enumerate() {
        let (shown, about) = (&entry.item.shown, &entry.package.unit.manifest.package);
        let said: Vec<&str> = shown.clauses.iter().map(|c| c.1.as_str()).collect();
        let words = said.iter().flat_map(|s| s.split(|c: char| c.is_whitespace() || "(){}[],.⦃⦄".contains(c))).collect();
        let specs = definitions(&packages, entry.package, &words);
        // What a type or a trait has.
        let inside: Vec<&Entry> = all.iter().filter(|e| e.path.strip_prefix(entry.path.as_str()).is_some_and(|r| r.starts_with("::"))).collect();
        if as_json {
            let mut value = entry.json();
            value["definitions"] = specs
                .iter()
                .map(|(p, name, i)| json!({"name": name, "package": p.unit.name, "file": i.shown.file, "text": i.shown.signature}))
                .collect();
            value["members"] = inside.iter().map(|e| json!(e.path)).collect();
            listed.push(value);
            continue;
        }
        if n > 0 {
            println!();
        }
        println!("{}", entry.signature());
        for (clause, text) in &shown.clauses {
            let lines: Vec<&str> = text.lines().collect();
            match lines[..] {
                [] => println!("    {clause} {{ }}"),
                [one] => println!("    {clause} {{ {one} }}"),
                _ => println!("    {clause} {{\n        {}\n    }}", lines.join("\n        ")),
            }
        }
        if !shown.doc.is_empty() {
            println!();
            shown.doc.lines().for_each(|l| println!("  {l}"));
        }
        if !inside.is_empty() {
            println!();
            inside.iter().for_each(|e| println!("  {}", e.signature()));
        }
        if !specs.is_empty() {
            println!("\nIts contract uses:");
            for (package, _, item) in &specs {
                println!("  {}/{}", package.unit.name, item.shown.file);
                println!("    {}", item.shown.signature.replace(" ; ", "\n    "));
            }
        }
        println!();
        if !entry.marks().is_empty() {
            println!("Marked: {}", entry.marks().join(", "));
        }
        println!("From: {} {}, {}, {}:{}", entry.package.unit.name, about.version, entry.package.source, shown.file, shown.line);
        println!(
            "Proof: {}",
            if entry.left_out() { "none, since rat.toml leaves its module out of the proofs".to_string() } else { proved(entry.package) }
        );
        if !about.axioms.is_empty() {
            println!("The package's proofs assume: {}", about.axioms.join(", "));
        }
        let caps: Vec<String> = entry.package.api.caps.iter().map(|c| c.to_string()).collect();
        if !caps.is_empty() {
            println!("The package wants: {}", caps.join(", "));
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let all = [
            ("next", "next"),
            ("a::impl < X : Into < u8 > > G < X >::g", "a::G::g"),
            ("impl super : : P::get #2", "P::get"),
            ("impl G < X > where X : Copy::g", "G::g"),
            ("T::t", "T::t"),
        ];
        for (key, path) in all {
            assert_eq!(path_of(key), path);
        }
    }

    #[test]
    fn re_exports() {
        let some = |p: &str, n: &str| (p.to_string(), Some(n.to_string()));
        assert_eq!(uses("use crate : : a : : b"), [some("crate::a::b", "b")]);
        assert_eq!(
            uses("use a : : { b , c as d , e : : { self , * } , }"),
            [some("a::b", "b"), some("a::c", "d"), some("a::e", "e"), ("a::e".into(), None)]
        );
    }

    #[test]
    fn patterns() {
        for (pattern, path, want) in [
            ("json", "json::parse", true),
            ("json.*", "json::parse", true),
            ("json::parse", "json::parse", true),
            ("json::par", "json::parse", false),
            ("jso", "json::parse", false),
            ("*parse*", "json::a::parse_it", true),
            ("*parse", "json::a::parse_it", false),
            ("a*b*c", "a::c::b", false),
            ("my-json", "my_json::parse", true),
        ] {
            assert_eq!(fits(pattern, path), want, "{pattern} {path}");
        }
    }
}
