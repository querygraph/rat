//! What rat knows of opam: how it orders versions, and what an `opam` file says.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::ops::Range;

/// A version as opam writes and orders it: `v0.17.0`, `20230101`, `1.14.0+ox1`. The order is Debian's, without its epochs. Two
/// versions are the same if opam can't tell them apart, as `1.0` and `1.00`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(String);

impl TryFrom<String> for Version {
    type Error = anyhow::Error;

    fn try_from(text: String) -> Result<Version> {
        let fits = |b: u8| b.is_ascii_alphanumeric() || b"-_+.~".contains(&b);
        // A file or a folder will have it in its name.
        if text.is_empty() || text.len() > 64 || !text.bytes().all(fits) || text.starts_with(['.', '-', '~']) {
            bail!("`{text}` is no version for opam");
        }
        Ok(Version(text))
    }
}

impl From<Version> for String {
    fn from(version: Version) -> String {
        version.0
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Version) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        // What comes after the last hyphen only counts if all before it is the same.
        let ((a, x), (b, y)) = (halves(&self.0), halves(&other.0));
        order(a.as_bytes(), b.as_bytes()).then_with(|| order(x.as_bytes(), y.as_bytes()))
    }
}

fn halves(version: &str) -> (&str, &str) {
    version.rsplit_once('-').unwrap_or((version, ""))
}

/// Text and numbers take turns. A number counts by its value, and none is 0. In a text a letter comes before any other sign, and
/// `~` even before the end.
fn order(mut a: &[u8], mut b: &[u8]) -> Ordering {
    let weight = |c: Option<&u8>| match c {
        Some(b'~') => 0,
        None => 1,
        Some(c) if c.is_ascii_digit() => 1,
        Some(c) if c.is_ascii_alphabetic() => 2 + u16::from(*c),
        Some(c) => 256 + u16::from(*c),
    };
    while !a.is_empty() || !b.is_empty() {
        let at_text = |s: &[u8]| s.first().is_some_and(|c| !c.is_ascii_digit());
        while at_text(a) || at_text(b) {
            let found = weight(a.first()).cmp(&weight(b.first()));
            if found != Ordering::Equal {
                return found;
            }
            (a, b) = (&a[1..], &b[1..]);
        }
        let number = |s: &mut &[u8]| {
            let end = s.iter().position(|c| !c.is_ascii_digit()).unwrap_or(s.len());
            let (digits, rest) = s.split_at(end);
            *s = rest;
            digits.iter().position(|c| *c != b'0').map_or(vec![], |n| digits[n..].to_vec())
        };
        let (x, y) = (number(&mut a), number(&mut b));
        let found = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
        if found != Ordering::Equal {
            return found;
        }
    }
    Ordering::Equal
}

/// Whether opam takes this as the name of a package. The den also wants lower case, so that no two differ only in that.
pub fn is_name(name: &str) -> bool {
    let fits = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_+".contains(&b);
    name.len() <= 64 && name.bytes().all(fits) && name.starts_with(|c: char| c.is_ascii_lowercase())
}

/// A value in an `opam` file. Operators are words too, so that a formula is a row of values: rat has to find things in it, and
/// never works it out.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Word(String),
    List(Vec<Value>),
    Group(Vec<Value>),
    Filter(Vec<Value>),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub value: Vec<Value>,
    /// Where the value is in the text.
    at: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub kind: String,
    pub name: Option<String>,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug)]
pub struct File {
    text: String,
    pub fields: Vec<Field>,
    pub sections: Vec<Section>,
}

/// One file that opam builds from: the archive, or a patch or another file beside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// None for the archive.
    pub name: Option<String>,
    /// Where opam gets it. A file that lies beside the `opam` file has no address.
    pub src: Option<String>,
    /// As `sha256=…`.
    pub checksums: Vec<String>,
}

impl File {
    pub fn parse(text: &str) -> Result<File> {
        let mut reader = Reader { text, at: 0 };
        let mut file = File { text: text.to_string(), fields: vec![], sections: vec![] };
        reader.items(&mut file.fields, Some(&mut file.sections)).with_context(|| {
            let line = text.as_bytes()[..reader.at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1;
            format!("can't read the opam file at line {line}")
        })?;
        for (n, field) in file.fields.iter().enumerate() {
            // opam keeps the last of a tool's own fields, whose names begin with x-.
            if !field.name.starts_with("x-") && file.fields[n + 1..].iter().any(|f| f.name == field.name) {
                bail!("the opam file says `{}` twice", field.name);
            }
        }
        if file.text("opam-version") != Some("2.0") {
            bail!("the opam file doesn't say `opam-version: \"2.0\"`");
        }
        Ok(file)
    }

    pub fn field(&self, name: &str) -> Option<&[Value]> {
        find(&self.fields, name)
    }

    /// A field that is one text.
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.field(name)? {
            [Value::Text(text)] => Some(text),
            _ => None,
        }
    }

    /// The commands that opam runs for it, and what changes the files before that. opam writes a list of one thing without
    /// the list.
    pub fn runs(&self) -> Vec<(&'static str, Vec<Value>)> {
        fn bare(value: &[Value]) -> &[Value] {
            match value {
                [Value::List(inner)] if inner.len() == 1 => bare(inner),
                other => other,
            }
        }
        let fields = ["build", "install", "remove", "patches", "substs", "build-env"];
        fields.into_iter().filter_map(|f| self.field(f).filter(|v| *v != [Value::List(vec![])]).map(|v| (f, bare(v).to_vec()))).collect()
    }

    /// All that opam builds from, in order: the archive, and then what is added to it.
    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut all = vec![];
        for section in &self.sections {
            let src = || match find(&section.fields, "src").or_else(|| find(&section.fields, "archive")) {
                Some([Value::Text(src)]) => Ok(Some(src.clone())),
                _ => bail!("a `{}` in the opam file has no address", section.kind),
            };
            let checksums = texts(find(&section.fields, "checksum").unwrap_or_default());
            match (section.kind.as_str(), &section.name) {
                ("url", None) => all.insert(0, Source { name: None, src: src()?, checksums }),
                ("extra-source", Some(name)) => all.push(Source { name: Some(name.clone()), src: src()?, checksums }),
                _ => bail!("the opam file has a `{}` that rat doesn't know", section.kind),
            }
        }
        for one in lists(self.field("extra-files").unwrap_or_default()) {
            let Value::List(pair) = one else { bail!("rat can't read `extra-files` in the opam file") };
            let mut pair = texts(pair).into_iter();
            let name = pair.next().context("rat can't read `extra-files` in the opam file")?;
            all.push(Source { name: Some(name), src: None, checksums: pair.collect() });
        }
        Ok(all)
    }

    /// What it depends on at one version and no other, as `opam lock` writes it.
    pub fn exact_dependencies(&self) -> Vec<(String, String)> {
        let Some([Value::List(all)]) = self.field("depends") else { return vec![] };
        let exact = |pair: &[Value]| match pair {
            [Value::Text(name), Value::Filter(filter)] => match filter.as_slice() {
                [Value::Word(sign), Value::Text(version), ..] if sign == "=" => Some((name.clone(), version.clone())),
                _ => None,
            },
            _ => None,
        };
        all.windows(2).filter_map(exact).collect()
    }

    /// Whether opam runs only dune's usual commands to build and install it. Everything else is for a person to read. What the
    /// package's own dune files run isn't in here.
    pub fn is_plain(&self) -> bool {
        let usual = |command: &Value| {
            let Value::List(words) = command else { return false };
            let said: Vec<&str> = words
                .iter()
                .filter_map(|w| match w {
                    Value::Text(t) | Value::Word(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            let known = |w: &&str| {
                matches!(*w, "-p" | "name" | "-j" | "jobs" | "--profile" | "release" | "--promote-install-files=false" | "--root" | ".")
                    || w.starts_with('@')
            };
            match said.as_slice() {
                ["dune", "subst", rest @ ..] => rest.iter().all(|w| matches!(*w, "--root" | ".")),
                ["dune", "build", rest @ ..] => rest.contains(&"-p") && rest.iter().all(known),
                ["dune", "install", rest @ ..] => rest.contains(&"-p") && rest.iter().all(|w| known(w) || *w == "--create-install-files"),
                _ => false,
            }
        };
        let commands = |field: &str| lists(self.field(field).unwrap_or_default()).all(usual);
        let others = ["remove", "setenv", "build-env", "depexts", "pin-depends", "substs", "messages", "post-messages", "run-test"];
        commands("build") && commands("install") && others.iter().all(|f| self.field(f).is_none())
    }

    /// The same file for a release that was taken back. opam passes it by, and still installs it for whoever names it.
    pub fn avoided(&self) -> String {
        const FLAG: &str = "avoid-version";
        let (before, now, after) = match self.fields.iter().find(|f| f.name == "flags") {
            Some(flags) => {
                let mut words = words(&flags.value);
                if !words.contains(&FLAG) {
                    words.push(FLAG);
                }
                (&self.text[..flags.at.start], format!("[{}]", words.join(" ")), &self.text[flags.at.end..])
            }
            None => {
                let end = self.fields.iter().find(|f| f.name == "opam-version").map_or(0, |f| f.at.end);
                (&self.text[..end], format!("\nflags: [{FLAG}]"), &self.text[end..])
            }
        };
        format!("{before}{now}{after}")
    }
}

fn find<'a>(fields: &'a [Field], name: &str) -> Option<&'a [Value]> {
    fields.iter().find(|f| f.name == name).map(|f| f.value.as_slice())
}

/// The lists in a list. opam lets a list with one go without the outer brackets.
fn lists(value: &[Value]) -> impl Iterator<Item = &Value> {
    let inside = match value {
        [Value::List(all)] if all.is_empty() || all.iter().any(|v| matches!(v, Value::List(_))) => all,
        all => all,
    };
    inside.iter().filter(|v| !matches!(v, Value::Filter(_)))
}

fn words(value: &[Value]) -> Vec<&str> {
    let all = if let [Value::List(all)] = value { all } else { value };
    all.iter().filter_map(|v| if let Value::Word(w) = v { Some(w.as_str()) } else { None }).collect()
}

/// Every text in a value, in order, without those in filters.
pub fn texts(value: &[Value]) -> Vec<String> {
    let mut found = vec![];
    for one in value {
        match one {
            Value::Text(text) => found.push(text.clone()),
            Value::List(all) | Value::Group(all) => found.extend(texts(all)),
            Value::Word(_) | Value::Filter(_) => {}
        }
    }
    found
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    /// Go to the next thing that isn't a blank or a comment.
    fn skip(&mut self) -> Result<()> {
        loop {
            let rest = self.rest();
            let bare = rest.trim_start();
            self.at += rest.len() - bare.len();
            if bare.starts_with('#') {
                self.at += bare.find('\n').unwrap_or(bare.len());
            } else if bare.starts_with("(*") {
                let (mut deep, mut n) = (0, 0);
                loop {
                    let Some(left) = bare.as_bytes().get(n..).filter(|l| !l.is_empty()) else { bail!("a comment has no end") };
                    match left {
                        [b'(', b'*', ..] => (deep, n) = (deep + 1, n + 2),
                        [b'*', b')', ..] => (deep, n) = (deep - 1, n + 2),
                        _ => n += 1,
                    }
                    if deep == 0 {
                        break;
                    }
                }
                self.at += n;
            } else {
                return Ok(());
            }
        }
    }

    fn eat(&mut self, sign: &str) -> bool {
        let there = self.rest().starts_with(sign);
        if there {
            self.at += sign.len();
        }
        there
    }

    /// A name, a number or a variable such as `ocaml:version`.
    fn word(&mut self) -> Option<String> {
        let bytes = self.rest().as_bytes();
        let part = |b: &u8| b.is_ascii_alphanumeric() || b"_-+".contains(b);
        let mut end = 0;
        while let Some(b) = bytes.get(end) {
            if !part(b) && !(*b == b':' && end > 0 && bytes.get(end + 1).is_some_and(part)) {
                break;
            }
            end += 1;
        }
        let word = self.rest()[..end].to_string();
        self.at += end;
        (end > 0).then_some(word)
    }

    fn sign(&mut self) -> Option<&'static str> {
        ["=+=", "!=", "<=", ">=", "+=", "=+", ":=", "=:", "=", "<", ">", "&", "|", "!", "?", "~"].into_iter().find(|s| self.eat(s))
    }

    /// The fields of a file or a section, up to its end.
    fn items(&mut self, fields: &mut Vec<Field>, mut sections: Option<&mut Vec<Section>>) -> Result<()> {
        loop {
            self.skip()?;
            if self.rest().is_empty() || self.rest().starts_with('}') {
                if sections.is_some() != self.rest().is_empty() {
                    bail!("there is a brace too many or too few");
                }
                return Ok(());
            }
            let name = self.word().context("there is no name of a field here")?;
            self.skip()?;
            if self.eat(":") {
                self.skip()?;
                let start = self.at;
                let value = self.value(0)?;
                fields.push(Field { name, value: value.0, at: start..value.1 });
                continue;
            }
            let Some(sections) = &mut sections else { bail!("a section can't be in another one") };
            let title = if self.rest().starts_with('"') { Some(self.string()?) } else { self.word() };
            self.skip()?;
            if !self.eat("{") {
                bail!("`{name}` has no value");
            }
            let mut inside = vec![];
            self.items(&mut inside, None)?;
            self.at += 1;
            sections.push(Section { kind: name, name: title, fields: inside });
        }
    }

    /// One value with its filters, and what operators join to it. It also gives where that ends.
    fn value(&mut self, deep: usize) -> Result<(Vec<Value>, usize)> {
        let mut all = vec![];
        loop {
            while let Some(sign) = self.sign() {
                all.push(Value::Word(sign.into()));
                self.skip()?;
            }
            all.push(self.one(deep)?);
            let mut end = self.at;
            self.skip()?;
            while self.rest().starts_with('{') {
                all.push(self.one(deep)?);
                end = self.at;
                self.skip()?;
            }
            let goes_on =
                self.rest().starts_with(['=', '!', '<', '>', '&', '|', '?', '~']) || self.rest().starts_with("+=") || self.rest().starts_with(":=");
            if !goes_on {
                return Ok((all, end));
            }
        }
    }

    fn one(&mut self, deep: usize) -> Result<Value> {
        if deep > 40 {
            bail!("it goes too deep");
        }
        for (open, close, make) in [("[", "]", Value::List as fn(Vec<Value>) -> Value), ("(", ")", Value::Group), ("{", "}", Value::Filter)] {
            if !self.eat(open) {
                continue;
            }
            let mut all = vec![];
            loop {
                self.skip()?;
                if self.eat(close) {
                    return Ok(make(all));
                }
                if let Some(sign) = self.sign() {
                    all.push(Value::Word(sign.into()));
                } else {
                    all.push(self.one(deep + 1)?);
                }
            }
        }
        if self.rest().starts_with('"') {
            return Ok(Value::Text(self.string()?));
        }
        self.word().map(Value::Word).context("there is no value here")
    }

    fn string(&mut self) -> Result<String> {
        let long = self.eat("\"\"\"");
        if !long {
            self.eat("\"");
        }
        let mut said = String::new();
        loop {
            if self.eat(if long { "\"\"\"" } else { "\"" }) {
                return Ok(said);
            }
            let Some(c) = self.rest().chars().next() else { bail!("a text has no end") };
            self.at += c.len_utf8();
            if c != '\\' {
                said.push(c);
                continue;
            }
            let Some(c) = self.rest().chars().next() else { bail!("a text has no end") };
            self.at += c.len_utf8();
            let code = |digits: &str, base| u8::from_str_radix(digits, base).ok().filter(u8::is_ascii).map(char::from);
            match c {
                'n' => said.push('\n'),
                't' => said.push('\t'),
                'r' => said.push('\r'),
                'b' => said.push('\u{8}'),
                // The line goes on, and the blanks before it don't count.
                '\n' => self.at += self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len(),
                'x' if self.rest().get(..2).and_then(|d| code(d, 16)).is_some() => {
                    said.extend(code(&self.rest()[..2], 16));
                    self.at += 2;
                }
                c if c.is_ascii_digit() && self.text.get(self.at - 1..self.at + 2).and_then(|d| code(d, 10)).is_some() => {
                    said.extend(code(&self.text[self.at - 1..self.at + 2], 10));
                    self.at += 2;
                }
                c => said.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::try_from(text.to_string()).unwrap()
    }

    /// The order in which opam 2.2.1 lists these, with one of those that it can't tell apart.
    #[test]
    fn versions_are_in_opams_order() {
        let listed = include_str!("../tests/opam-order.txt");
        let all: Vec<Version> = listed.split_whitespace().map(|v| Version(v.to_string())).collect();
        assert!(all.len() > 600);
        for pair in all.windows(2) {
            assert!(pair[0] < pair[1] && pair[1] > pair[0], "{} {}", pair[0], pair[1]);
        }
        for (a, b) in [("1.0", "1.00"), ("1.0-0", "1.0"), ("1.01", "1.1"), ("1.0", "1.0-00")] {
            assert!(version(a) == version(b), "{a} {b}");
        }
        for odd in ["", "1/2", "../1", "1:2", ".1", "-1", "1 2", "é"] {
            assert!(Version::try_from(odd.to_string()).is_err(), "{odd}");
        }
    }

    const PLAIN: &str = r#"# made by dune
opam-version: "2.0"
synopsis: "A \"small\" one"
description: """
Two "quotes" (* and no comment *) # nor this
"""
depends: [
  "dune" {>= "3.17"}
  ("a" | "b" {with-test & >= "v0.17.0"}) (* a comment (* in one *) *)
]
available: arch = "x86_64" & !(os = "win32")
build: [
  ["dune" "subst"] {dev}
  ["dune" "build" "-p" name "-j" jobs "@install" "@runtest" {with-test}]
]
url {
  src: "https://example.com/a.tar.gz"
  checksum: ["md5=00" "sha256=11"]
}
extra-source "one.patch" {
  src: "https://example.com/one.patch"
  checksum: "sha256=22"
}
patches: ["one.patch" "two.patch"]
extra-files: [["two.patch" "sha256=33"]]
"#;

    #[test]
    fn an_opam_file_says_what_it_builds_from() {
        let file = File::parse(PLAIN).unwrap();
        assert_eq!(file.text("synopsis"), Some("A \"small\" one"));
        assert_eq!(file.text("description").unwrap().trim(), "Two \"quotes\" (* and no comment *) # nor this");
        assert_eq!(texts(file.field("depends").unwrap()), ["dune", "a", "b"]);
        assert_eq!(texts(file.field("patches").unwrap()), ["one.patch", "two.patch"]);
        let sources = file.sources().unwrap();
        let names: Vec<_> = sources.iter().map(|s| (s.name.as_deref(), s.src.is_some(), s.checksums.last().unwrap().as_str())).collect();
        assert_eq!(names, [(None, true, "sha256=11"), (Some("one.patch"), true, "sha256=22"), (Some("two.patch"), false, "sha256=33")]);
        assert!(file.is_plain());
        for (old, new) in [
            ("\"subst\"", "\"exec\" \"x\""),
            ("[\"dune\" \"subst\"]", "[\"sh\" \"-c\" \"x\"]"),
            ("patches:", "setenv: [[A += \"b\"] [C := \"d\"]]\npatches:"),
        ] {
            assert!(!File::parse(&PLAIN.replace(old, new)).unwrap().is_plain(), "{new}");
        }
        for (old, new) in [("\"2.0\"", "\"1.2\""), ("available:", "synopsis:"), ("]]", "]"), ("(* a comment", "(* (*"), ("url {", "url { url {")] {
            assert!(File::parse(&PLAIN.replacen(old, new, 1)).is_err(), "{new}");
        }
    }

    #[test]
    fn a_release_that_was_taken_back_says_so_to_opam() {
        let flags = |text: &str| File::parse(text).unwrap().field("flags").unwrap().to_vec();
        let word = |w: &str| Value::Word(w.into());
        let taken = File::parse(PLAIN).unwrap().avoided();
        assert_eq!(flags(&taken), [Value::List(vec![word("avoid-version")])]);
        assert_eq!(taken.replace("\nflags: [avoid-version]", ""), PLAIN);
        assert_eq!(File::parse(&taken).unwrap().avoided(), taken);
        for had in ["flags: plugin", "flags: [plugin]"] {
            let taken = File::parse(&PLAIN.replace("patches:", &format!("{had}\npatches:"))).unwrap().avoided();
            assert_eq!(flags(&taken), [Value::List(vec![word("plugin"), word("avoid-version")])]);
            assert!(taken.contains("flags: [plugin avoid-version]\npatches:"));
        }
    }

    /// opam writes its own form of a file into a switch. That one runs the same: OPAM_REPO=~/.opam/repo OPAM_SWITCH=~/.opam/default
    #[test]
    #[ignore]
    fn an_installed_file_runs_what_the_published_one_does() {
        let at = |name: &str| std::path::PathBuf::from(std::env::var(name).unwrap());
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path.join("opam")).ok().and_then(|t| File::parse(&t).ok());
        let (mut same, mut other) = (0, vec![]);
        for entry in std::fs::read_dir(at("OPAM_SWITCH").join(".opam-switch/packages")).unwrap().flatten() {
            let title = entry.file_name().into_string().unwrap();
            let Some((name, _)) = title.split_once('.') else { continue };
            let published: Vec<File> =
                ["ox", "default"].iter().filter_map(|r| read(at("OPAM_REPO").join(r).join("packages").join(name).join(&title))).collect();
            let Some(has) = read(entry.path()).filter(|_| !published.is_empty()) else { continue };
            if published.iter().any(|p| p.runs() == has.runs()) { same += 1 } else { other.push(title) }
        }
        println!("{same} run the same, {} don't: {other:?}", other.len());
        assert!(same > 10);
    }

    /// Every file in a copy of opam's repository: OPAM_REPO=~/.opam/repo/default
    #[test]
    #[ignore]
    fn all_of_opams_files_can_be_read() {
        let (mut many, mut plain, mut bad) = (0, 0, vec![]);
        for name in std::fs::read_dir(std::path::Path::new(&std::env::var("OPAM_REPO").unwrap()).join("packages")).unwrap().flatten() {
            for release in std::fs::read_dir(name.path()).into_iter().flatten().flatten() {
                let Ok(text) = std::fs::read_to_string(release.path().join("opam")) else { continue };
                many += 1;
                match File::parse(&text).and_then(|f| f.sources().map(|_| f.is_plain()).and_then(|p| File::parse(&f.avoided()).map(|_| p))) {
                    Ok(is_plain) => plain += usize::from(is_plain),
                    Err(error) => bad.push(format!("{}: {error:#}", release.path().display())),
                }
            }
        }
        println!("{many} files, {plain} with only dune's usual commands, {} not read", bad.len());
        bad.iter().take(40).for_each(|b| println!("{b}"));
        assert!(many > 100 && bad.is_empty());
    }
}
