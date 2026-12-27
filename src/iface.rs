//! What a package promises: its public items, their contracts, and the definitions that those contracts use.
//!
//! This reads source text, with no compiler. Where it can't tell whether a change is safe, it says that it breaks,
//! so a mistake here costs a larger version number and never a silent break. See DESIGN.md for what it can't see.
use crate::manifest::{Cap, Manifest};
use crate::pack::Files;
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Word,
    Mark,
    Literal,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: Kind,
    text: String,
    /// Whether it follows the one before with nothing between. `> =` isn't `>=`.
    joined: bool,
    line: usize,
    /// The `///` lines before it.
    doc: String,
}

impl Tok {
    fn is(&self, text: &str) -> bool {
        self.kind != Kind::Literal && self.text == text
    }
}

fn lex(source: &str) -> Result<Vec<Tok>> {
    let s: Vec<char> = source.chars().collect();
    let at = |i: usize| s.get(i).copied().unwrap_or('\0');
    let (mut out, mut i, mut end) = (Vec::new(), 0, 0);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let (mut doc, mut line, mut counted) = (String::new(), 1, 0);
    while i < s.len() {
        let (c, start) = (s[i], i);
        let mut kind = Kind::Mark;
        if c.is_whitespace() {
            i += 1;
            continue;
        } else if (c == '/' && at(i + 1) == '/') || (c == '-' && at(i + 1) == '-' && at(i + 2) == ' ') {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            let said: String = s[start..i].iter().collect();
            if let Some(said) = said.strip_prefix("///").filter(|s| !s.starts_with('/')) {
                doc += said.strip_prefix(' ').unwrap_or(said).trim_end();
                doc.push('\n');
            }
            continue;
        } else if (c == '/' && at(i + 1) == '*') || (c == '{' && at(i + 1) == '-') {
            let (open, close) = if c == '/' { (['/', '*'], ['*', '/']) } else { (['{', '-'], ['-', '}']) };
            let mut depth = 0;
            loop {
                if i + 1 >= s.len() {
                    bail!("a comment never ends");
                }
                if [s[i], s[i + 1]] == open {
                    depth += 1;
                    i += 2;
                } else if [s[i], s[i + 1]] == close {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // A raw string: r"..", r#".."#, br#".."#.
        let prefix = if c == 'r' {
            1
        } else if (c == 'b' || c == 'c') && at(i + 1) == 'r' {
            2
        } else {
            0
        };
        let hashes = if prefix > 0 { s[i + prefix..].iter().take_while(|c| **c == '#').count() } else { 0 };
        if prefix > 0 && at(i + prefix + hashes) == '"' {
            i += prefix + hashes + 1;
            while !(at(i) == '"' && (1..=hashes).all(|n| at(i + n) == '#')) {
                i += 1;
                if i >= s.len() {
                    bail!("a string never ends");
                }
            }
            i += 1 + hashes;
            kind = Kind::Literal;
        } else if c == '"' || ((c == 'b' || c == 'c') && at(i + 1) == '"') {
            i += if c == '"' { 1 } else { 2 };
            while at(i) != '"' {
                i += if at(i) == '\\' { 2 } else { 1 };
                if i >= s.len() {
                    bail!("a string never ends");
                }
            }
            i += 1;
            kind = Kind::Literal;
        } else if (c == '\'' || (c == 'b' && at(i + 1) == '\'')) && {
            let quote = if c == 'b' { i + 1 } else { i };
            at(quote + 1) == '\\' || at(quote + 2) == '\''
        } {
            i += if c == 'b' { 2 } else { 1 };
            i += if at(i) == '\\' { 2 } else { 1 };
            while i < s.len() && s[i] != '\'' {
                i += 1;
            }
            i += 1;
            kind = Kind::Literal;
        } else if word(c) {
            // `r#type` is a name.
            if c == 'r' && at(i + 1) == '#' && word(at(i + 2)) {
                i += 2;
            }
            while word(at(i)) && i < s.len() {
                i += 1;
            }
            // AnTT's names can end in primes.
            while at(i) == '\'' {
                i += 1;
            }
            kind = Kind::Word;
        } else {
            i += 1;
        }
        line += s[counted..start].iter().filter(|c| **c == '\n').count();
        counted = start;
        let text = s[start..i.min(s.len())].iter().collect();
        out.push(Tok { kind, text, joined: start > 0 && start == end, line, doc: std::mem::take(&mut doc) });
        end = i;
    }
    Ok(out)
}

/// Where the bracket that opens at `i` closes.
fn close(t: &[Tok], i: usize) -> Result<usize> {
    let mut open = vec![];
    for (at, tok) in t.iter().enumerate().skip(i) {
        if tok.kind != Kind::Mark {
            continue;
        }
        match tok.text.as_str() {
            "(" => open.push(")"),
            "[" => open.push("]"),
            "{" => open.push("}"),
            ")" | "]" | "}" => {
                if open.pop() != Some(tok.text.as_str()) {
                    bail!("the brackets don't match");
                }
                if open.is_empty() {
                    return Ok(at);
                }
            }
            _ => {}
        }
    }
    bail!("a bracket never closes")
}

/// Whether a generic list opens or closes here. `->`, `=>`, `>=` and `<=` do neither.
fn turn(t: &[Tok], i: usize) -> i32 {
    let before_equals = t.get(i + 1).is_some_and(|t| t.joined && t.is("="));
    let ends_arrow = i > 0 && t[i].joined && (t[i - 1].is("-") || t[i - 1].is("="));
    match t[i].text.as_str() {
        "<" if t[i].kind == Kind::Mark && !before_equals => 1,
        ">" if t[i].kind == Kind::Mark && !before_equals && !ends_arrow => -1,
        _ => 0,
    }
}

/// The first of these marks from `i` on, outside all brackets.
fn next(t: &[Tok], mut i: usize, wanted: &[&str]) -> Result<usize> {
    let start = i;
    let mut angle = 0;
    while i < t.len() {
        angle = (angle + turn(t, i)).max(0);
        // In `Door<{ 1 < 2 }>`, the braces hold a number.
        if wanted.iter().any(|w| t[i].is(w)) && !(t[i].is("{") && angle > 0) {
            return Ok(i);
        }
        i = if ["(", "[", "{"].iter().any(|b| t[i].is(b)) { close(t, i)? + 1 } else { i + 1 };
    }
    bail!("the item at `{}` never ends", text(&t[start..t.len().min(start + 16)]))
}

/// Where a macro call that starts here ends, if there is one: `name! { .. }`, or `a::b!(..);`.
fn call(t: &[Tok], i: usize) -> Result<Option<usize>> {
    let Some(n) = t[i..].iter().position(|t| t.is("!")) else { return Ok(None) };
    if n == 0 || !t[i..i + n].iter().all(|t| t.is(":") || t.kind == Kind::Word) || i + n + 1 >= t.len() {
        return Ok(None);
    }
    let end = close(t, i + n + 1)? + 1;
    Ok(Some(if t.get(end).is_some_and(|t| t.is(";")) { end + 1 } else { end }))
}

/// The folder `a` and `../c.rs` give `c.rs`.
fn from(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/').filter(|p| *p != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    parts.join("/")
}

fn text(t: &[Tok]) -> String {
    t.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")
}

/// The same as its author spaced it, on one line.
fn as_written(t: &[Tok]) -> String {
    let mut out = String::new();
    for (i, tok) in t.iter().enumerate() {
        // A list over several lines has a comma after its last part.
        let ends = |n: usize| t.get(n).is_some_and(|t| t.is(")") || t.is(">") || t.is("]"));
        if tok.is(",") && !tok.joined && ends(i + 1) || tok.is(",") && ends(i + 1) && t[i + 1].line > tok.line {
            continue;
        }
        let opened = i > 0 && t[i].line > t[i - 1].line && (t[i - 1].is("(") || t[i - 1].is("<") || t[i - 1].is("["));
        if i > 0 && !tok.joined && !opened && !(ends(i) && tok.line > t[i - 1].line) {
            out.push(' ');
        }
        out += &tok.text;
    }
    out
}

/// The same, on the lines that it had.
fn on_lines(t: &[Tok]) -> String {
    t.chunk_by(|a, b| a.line == b.line).map(as_written).collect::<Vec<_>>().join("\n")
}

/// An item as a reader wants to see it. `compare` looks at none of this.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub file: String,
    pub line: usize,
    pub doc: String,
    pub signature: String,
    /// In the author's order.
    pub clauses: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub kind: &'static str,
    pub shown: Shown,
    pub header: String,
    clauses: BTreeMap<String, String>,
    pub marks: BTreeSet<&'static str>,
    /// Others implement it, so a promise to its callers is a demand on them.
    implemented: bool,
    has_default: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Api {
    pub items: BTreeMap<String, Item>,
    /// The modules that others can't name.
    pub private: BTreeSet<String>,
    pub caps: BTreeSet<Cap>,
}

#[derive(Clone, Copy, Default)]
struct Defaults {
    total: bool,
    never_panics: bool,
    dialect: bool,
}

struct Reader<'a> {
    files: &'a Files,
    api: Api,
    /// The file that is being read, and where the item starts.
    path: String,
    now: (usize, String),
}

const CLAUSES: &[&str] = &["requires", "ensures", "total_if", "panics_only_if", "canceled", "always", "spec"];

impl Reader<'_> {
    /// The item from `start` on, whose attributes end at `head`, is the next to be added.
    fn at(&mut self, t: &[Tok], start: usize, head: usize) {
        let last = head.min(t.len().saturating_sub(1));
        self.now = (t.get(head).map_or(0, |t| t.line), t[start.min(last)..=last].iter().map(|t| t.doc.as_str()).collect());
    }

    fn add(&mut self, at: &str, name: &str, mut item: Item) {
        item.shown.file = self.path.clone();
        (item.shown.line, item.shown.doc) = self.now.clone();
        let base = if at.is_empty() { name.to_string() } else { format!("{at}::{name}") };
        let mut key = base.clone();
        let mut count = 2;
        while self.api.items.contains_key(&key) {
            key = format!("{base} #{count}");
            count += 1;
        }
        self.api.items.insert(key, item);
    }

    fn file(&mut self, path: &str, at: &str, below: &str, defaults: Defaults) -> Result<()> {
        let bytes = self.files.get(path).with_context(|| format!("there is no {path}"))?;
        let source = std::str::from_utf8(bytes).with_context(|| format!("{path} isn't UTF-8"))?;
        let source = if source.starts_with("#!") && !source.starts_with("#![") { source.split_once('\n').map_or("", |s| s.1) } else { source };
        let tokens = lex(source).with_context(|| format!("in {path}"))?;
        let folder = path.rsplit_once('/').map_or("", |p| p.0);
        let before = std::mem::replace(&mut self.path, path.to_string());
        self.items(&tokens, folder, at, below, defaults).with_context(|| format!("in {path}"))?;
        self.path = before;
        Ok(())
    }

    /// A `#[path]` here starts at `folder`, and modules without one are in `below`.
    fn items(&mut self, t: &[Tok], folder: &str, at: &str, below: &str, mut defaults: Defaults) -> Result<()> {
        let mut i = 0;
        while i < t.len() {
            let start = i;
            let mut attrs: Vec<String> = vec![];
            while i < t.len() && t[i].is("#") {
                let inner = t.get(i + 1).is_some_and(|t| t.is("!"));
                let open = i + 1 + usize::from(inner);
                if !t.get(open).is_some_and(|t| t.is("[")) {
                    bail!("`#` isn't followed by an attribute");
                }
                let end = close(t, open)?;
                let attr = text(&t[open + 1..end]);
                if inner {
                    match attr.as_str() {
                        "total" => defaults.total = true,
                        "never_panics" => defaults.never_panics = true,
                        "dialect ( Rust )" => {
                            defaults.dialect = true;
                            if at.is_empty() {
                                self.api.caps.insert(Cap::Io);
                            }
                        }
                        _ => {}
                    }
                } else {
                    attrs.push(attr);
                }
                i = end + 1;
            }
            if i >= t.len() {
                break;
            }
            if t[i].is(";") {
                i += 1;
                continue;
            }
            let in_tests = attrs.iter().any(|a| a == "test" || a == "cfg ( test )");
            let mut public = false;
            if t[i].is("pub") {
                public = true;
                i += 1;
                if t.get(i).is_some_and(|t| t.is("(")) {
                    public = false;
                    i = close(t, i)? + 1;
                }
            }
            let head = i;
            self.at(t, start, head);
            let peek = |n: usize| t.get(n).map_or("", |t| t.text.as_str());
            // The words before `fn`, `trait` and `impl`.
            loop {
                match peek(i) {
                    "const" if !["fn", "unsafe", "async", "extern"].contains(&peek(i + 1)) => break,
                    "const" | "unsafe" | "async" | "default" | "asm" | "safe" | "auto" | "final" => i += 1,
                    "extern" if t.get(i + 1).is_some_and(|t| t.kind == Kind::Literal) && peek(i + 2) == "fn" => i += 2,
                    "extern" if peek(i + 1) == "fn" => i += 1,
                    _ => break,
                }
            }
            let name = peek(i + 1).to_string();
            let given = attrs.iter().find_map(|a| a.strip_prefix("path = ")).map(|p| from(folder, p.trim_matches('"')));
            let plain = |kind: &'static str, t: &[Tok]| Item {
                kind,
                header: text(t),
                shown: Shown { signature: as_written(t), ..Shown::default() },
                ..Item::default()
            };
            match peek(i) {
                "mod" => {
                    if !public {
                        self.api.private.insert(join(at, &name));
                    }
                    if peek(i + 2) == ";" {
                        i += 3;
                        if let Some(path) = given.filter(|_| !in_tests) {
                            // Such a file's own modules are beside it.
                            if self.files.contains_key(&path) {
                                let folder = path.rsplit_once('/').map_or("", |p| p.0).to_string();
                                self.file(&path, &join(at, &name), &folder, defaults)?;
                            } else if attrs.iter().any(|a| a.starts_with("cfg")) {
                                self.add(at, &name, plain("mod", &t[head..i]));
                            } else {
                                bail!("there is no {path} for `mod {name}`");
                            }
                        } else if !in_tests {
                            let base = format!("{below}/{}", name.trim_start_matches("r#"));
                            let found = [format!("{base}.rt"), format!("{base}.rs"), format!("{base}/mod.rt"), format!("{base}/mod.rs")];
                            let Some(path) = found.into_iter().find(|p| self.files.contains_key(p)) else {
                                // A condition that never holds here can guard a file that isn't there.
                                if attrs.iter().any(|a| a.starts_with("cfg")) {
                                    self.add(at, &name, plain("mod", &t[head..i]));
                                    continue;
                                }
                                bail!("there is no file for `mod {name}`");
                            };
                            self.file(&path, &join(at, &name), &base, defaults)?;
                        }
                    } else {
                        let open = next(t, i, &["{"])?;
                        let end = close(t, open)?;
                        if !in_tests {
                            // Here a path names the folder of the modules inside.
                            let inside = given.unwrap_or_else(|| format!("{below}/{}", name.trim_start_matches("r#")));
                            self.items(&t[open + 1..end], &inside, &join(at, &name), &inside, defaults)?;
                        }
                        i = end + 1;
                    }
                }
                "fn" => {
                    let (item, end) = self.function(t, head, i, &attrs, defaults)?;
                    if public && !in_tests {
                        self.add(at, &name, item);
                    }
                    i = end;
                }
                "struct" | "union" | "enum" => {
                    let end = next(t, i, &["{", ";"])?;
                    let mut item = plain(if peek(i) == "enum" { "enum" } else { "struct" }, &t[head..end]);
                    if t[end].is("{") {
                        let shut = close(t, end)?;
                        let body = &t[end + 1..shut];
                        item.header += &if peek(i) == "enum" { format!(" {{ {} }}", text(body)) } else { fields(body, text)? };
                        let inside = if peek(i) == "enum" { format!(" {{ {} }}", as_written(body)) } else { fields(body, as_written)? };
                        item.shown.signature += &inside.replace("{  , ..", "{ ..").replace(", }", " }").replace(" , ", ", ");
                        i = shut + 1;
                    } else {
                        i = end + 1;
                    }
                    let mut derived: Vec<&String> =
                        attrs.iter().filter(|a| ["derive", "repr", "non_exhaustive"].iter().any(|w| a.starts_with(w))).collect();
                    derived.sort();
                    item.header = format!("{derived:?} {}", item.header);
                    if public && !in_tests {
                        self.add(at, &name, item);
                    }
                }
                "trait" => {
                    let open = next(t, i, &["{", ";"])?;
                    let mut end = open + 1;
                    if public && !in_tests {
                        self.add(at, &name, Item { implemented: true, ..plain("trait", &t[head..open]) });
                    }
                    if t[open].is("{") {
                        let shut = close(t, open)?;
                        end = shut + 1;
                        if public && !in_tests {
                            self.members(&t[open + 1..shut], &join(at, &name), true, defaults)?;
                        }
                    }
                    i = end;
                }
                "impl" => {
                    let open = next(t, i, &["{", ";"])?;
                    let header = &t[head..open];
                    let of_trait = header.iter().enumerate().any(|(n, t)| t.is("for") && !header.get(n + 1).is_some_and(|t| t.is("<")));
                    if of_trait && !in_tests {
                        self.add(at, &text(header), plain("impl", header));
                    }
                    if t[open].is("{") {
                        let shut = close(t, open)?;
                        if !in_tests {
                            self.implementation(&t[open + 1..shut], &join(at, &text(header)), of_trait, defaults)?;
                        }
                        i = shut + 1;
                    } else {
                        i = open + 1;
                    }
                }
                "type" | "const" | "static" | "use" => {
                    let kind = ["type", "const", "static", "use"].into_iter().find(|k| *k == peek(i)).unwrap_or("type");
                    let end = next(t, i, &[";"])?;
                    if public && !in_tests {
                        let name = if kind == "use" {
                            text(&t[i..end])
                        } else if name == "mut" {
                            peek(i + 2).to_string()
                        } else {
                            name
                        };
                        self.add(at, &name, plain(kind, &t[head..end]));
                    }
                    i = end + 1;
                }
                "extern" => {
                    let end = next(t, i, &["{", ";"])?;
                    i = if t[end].is("{") { close(t, end)? } else { end } + 1;
                    if !in_tests {
                        self.api.caps.insert(Cap::Foreign);
                    }
                }
                // What a contract's words mean.
                "ghost" => {
                    let end = next(t, i, &["{", ";"])?;
                    i = if t[end].is("{") { close(t, end)? } else { end } + 1;
                    if !in_tests {
                        self.add(at, "ghost", plain("ghost", &t[head..i]));
                    }
                }
                word if word == "macro"
                    || t[i..]
                        .iter()
                        .position(|t| t.is("!"))
                        .is_some_and(|n| n > 0 && t[i..i + n].iter().all(|t| t.is(":") || t.kind == Kind::Word)) =>
                {
                    let end = next(t, i, &["(", "[", "{"])?;
                    i = close(t, end)? + 1;
                    // One that others can't call may still write items that they can.
                    let label = format!("{word}! {}", if word == "macro_rules" { peek(head + 2) } else { "" });
                    if !in_tests {
                        self.add(at, label.trim(), plain("macro", &t[head..i]));
                    }
                }
                other => bail!("rat can't read the item at `{other}`"),
            }
            if i <= start {
                bail!("rat can't read this file");
            }
        }
        Ok(())
    }

    /// The members of a trait.
    fn members(&mut self, t: &[Tok], at: &str, implemented: bool, defaults: Defaults) -> Result<()> {
        let mut i = 0;
        while i < t.len() {
            let (attrs, head) = attributes(t, i)?;
            self.at(t, i, head);
            if let Some(end) = call(t, head)? {
                let header = text(&t[head..end]);
                self.add(at, &format!("{}!", t[head].text), Item { kind: "macro", header, implemented, ..Item::default() });
                i = end;
                continue;
            }
            let Some(word) = (head..t.len()).find(|n| {
                !["const", "unsafe", "async", "default", "final"].contains(&t[*n].text.as_str())
                    || (t[*n].is("const") && !["fn", "unsafe", "async"].iter().any(|w| t.get(n + 1).is_some_and(|t| t.is(w))))
            }) else {
                break;
            };
            let name = t.get(word + 1).map_or(String::new(), |t| t.text.clone());
            if t[word].is("fn") {
                let (mut item, end) = self.function(t, head, word, &attrs, defaults)?;
                item.implemented = implemented;
                self.add(at, &name, item);
                i = end;
            } else {
                let end = next(t, word, &[";"])?;
                let header = text(&t[head..end]);
                let has_default = t[head..end].iter().any(|t| t.is("="));
                let shown = Shown { signature: as_written(&t[head..end]), ..Shown::default() };
                self.add(at, &name, Item { kind: "member", header, shown, implemented, has_default, ..Item::default() });
                i = end + 1;
            }
        }
        Ok(())
    }

    fn implementation(&mut self, t: &[Tok], at: &str, of_trait: bool, defaults: Defaults) -> Result<()> {
        let mut i = 0;
        while i < t.len() {
            let (attrs, mut head) = attributes(t, i)?;
            self.at(t, i, head);
            if let Some(end) = call(t, head)? {
                if !of_trait {
                    self.add(at, &format!("{}!", t[head].text), Item { kind: "macro", header: text(&t[head..end]), ..Item::default() });
                }
                i = end;
                continue;
            }
            let mut public = of_trait;
            if t.get(head).is_some_and(|t| t.is("pub")) {
                head += 1;
                public = true;
                if t.get(head).is_some_and(|t| t.is("(")) {
                    public = false;
                    head = close(t, head)? + 1;
                }
            }
            let ends = next(t, head, &["fn", ";", "="])?;
            let is_fn = t[ends].is("fn");
            let name = t.get(if is_fn { ends } else { head } + 1).map_or(String::new(), |t| t.text.clone());
            if is_fn {
                let (item, end) = self.function(t, head, ends, &attrs, defaults)?;
                // The trait says what its methods promise.
                if public && !of_trait {
                    self.add(at, &name, item);
                }
                i = end;
            } else {
                let end = next(t, head, &[";"])?;
                if public {
                    self.add(at, &name, {
                        let shown = Shown { signature: as_written(&t[head..end]), ..Shown::default() };
                        Item { kind: "member", header: text(&t[head..end]), shown, ..Item::default() }
                    });
                }
                i = end + 1;
            }
        }
        Ok(())
    }

    /// Reads the function whose `fn` is at `word`, and returns where the next item starts.
    fn function(&mut self, t: &[Tok], head: usize, word: usize, attrs: &[String], defaults: Defaults) -> Result<(Item, usize)> {
        let mut item = Item { kind: "fn", ..Item::default() };
        let (mut header, mut i): (Vec<Tok>, usize) = (t[head..=word].to_vec(), word + 1);
        let (mut does_io, mut angle) = (false, 0);
        loop {
            let Some(tok) = t.get(i) else { bail!("a function never ends") };
            angle = (angle + turn(t, i)).max(0);
            if angle > 0 {
                let end = if ["(", "[", "{"].iter().any(|b| tok.is(b)) { close(t, i)? } else { i };
                header.extend_from_slice(&t[i..=end]);
                i = end + 1;
                continue;
            }
            // An `asm fn` can have code for one processor: `for "x86-64-v3" { .. }`.
            if tok.is("for") && t.get(i + 1).is_some_and(|t| t.kind == Kind::Literal) && t.get(i + 2).is_some_and(|t| t.is("{")) {
                let end = close(t, i + 2)?;
                let key = format!("ensures for {}", t[i + 1].text);
                item.shown.clauses.push((key.clone(), on_lines(&t[i + 3..end])));
                item.clauses.insert(key, text(&t[i + 3..end]));
                i = end + 1;
                continue;
            }
            if tok.is(";") {
                i += 1;
                break;
            }
            if tok.is("{") {
                item.has_default = true;
                i = close(t, i)? + 1;
                break;
            }
            // `requires { P }`, `ensures sum { Q }`, `always io { R }`, `requires* { S }`, `ghost limit: { T }`.
            if CLAUSES.contains(&tok.text.as_str()) || tok.is("ghost") {
                let mut open = i + 1;
                while open < i + 4 && t.get(open).is_some_and(|t| t.kind == Kind::Word || t.is("*") || t.is(":")) {
                    open += 1;
                }
                if t.get(open).is_some_and(|t| t.is("{")) {
                    let end = close(t, open)?;
                    let key = text(&t[i..open]);
                    does_io |= t[i..open].iter().any(|t| t.is("io"));
                    let mut unique = key.clone();
                    let mut count = 2;
                    while item.clauses.contains_key(&unique) {
                        unique = format!("{key} #{count}");
                        count += 1;
                    }
                    item.shown.clauses.push((as_written(&t[i..open]), on_lines(&t[open + 1..end])));
                    item.clauses.insert(unique, text(&t[open + 1..end]));
                    i = end + 1;
                    if t.get(i).is_some_and(|t| t.is(",")) {
                        i += 1;
                    }
                    continue;
                }
            }
            let end = if tok.is("(") || tok.is("[") { close(t, i)? } else { i };
            header.extend_from_slice(&t[i..=end]);
            i = end + 1;
        }
        // Trailing commas and a `where` left empty by its clauses say nothing.
        while header.last().is_some_and(|t| t.is(",") || t.is("where")) {
            header.pop();
        }
        item.header = text(&header);
        item.shown.signature = as_written(&header);
        let has = |name: &str| attrs.iter().any(|a| a == name);
        if (has("total") || defaults.total) && !has("partial") && !item.clauses.contains_key("total_if") {
            item.marks.insert("total");
        }
        let panics = item.clauses.contains_key("panics_only_if");
        if (has("never_panics") || defaults.never_panics || item.marks.contains("total")) && !panics {
            item.marks.insert("never_panics");
        }
        if has("unconfined") {
            item.marks.insert("unconfined");
            does_io = true;
        }
        if has("track_caller") {
            item.marks.insert("track_caller");
        }
        if does_io {
            self.api.caps.insert(Cap::Io);
        }
        let _ = defaults.dialect;
        Ok((item, i))
    }
}

fn join(at: &str, name: &str) -> String {
    if at.is_empty() { name.to_string() } else { format!("{at}::{name}") }
}

fn attributes(t: &[Tok], mut i: usize) -> Result<(Vec<String>, usize)> {
    let mut found = vec![];
    while t.get(i).is_some_and(|t| t.is("#")) {
        let end = close(t, i + 1)?;
        found.push(text(&t[i + 2..end]));
        i = end + 1;
    }
    Ok((found, i))
}

/// The fields that others can name or rely on, and whether there are any more.
fn fields(t: &[Tok], text: impl Fn(&[Tok]) -> String) -> Result<String> {
    let (mut shown, mut hidden, mut i) = (vec![], false, 0);
    while i < t.len() {
        // A generic type's commas aren't in brackets that `next` knows.
        let (mut end, mut angle) = (i, 0i32);
        while end < t.len() && !(t[end].is(",") && angle == 0) {
            match t[end].text.as_str() {
                "<" => angle += 1,
                ">" if !t[end - 1].is("-") => angle -= 1,
                "(" | "[" | "{" => end = close(t, end)?,
                _ => {}
            }
            end += 1;
        }
        let (_, head) = attributes(t, i)?;
        let private = t.get(head).is_some_and(|f| !f.is("pub") && !f.is("ghost")) || t.get(head + 1).is_some_and(|f| f.is("("));
        if private {
            hidden = true
        } else if head < end {
            shown.push(text(&t[head..end]))
        }
        i = end + 1;
    }
    Ok(format!(" {{ {}{} }}", shown.join(" , "), if hidden { " , .." } else { "" }))
}

/// The definitions of an AnTT file, by name. A definition is its signature and its equations.
fn definitions(source: &str) -> Vec<(String, String, String)> {
    let (mut plain, mut depth, mut chars) = (String::new(), 0, source.chars().peekable());
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('{', Some('-')) => {
                chars.next();
                depth += 1;
            }
            ('-', Some('}')) if depth > 0 => {
                chars.next();
                depth -= 1;
            }
            _ if depth == 0 || c == '\n' => plain.push(c),
            _ => {}
        }
    }
    let mut found: Vec<(String, String, String)> = vec![];
    for line in plain.lines() {
        // A comment starts at a `--` that begins a word, outside a quoted text.
        let mut cut = line.len();
        let (mut quoted, mut before) = (false, ' ');
        for (n, c) in line.char_indices() {
            if c == '"' && before != '\\' {
                quoted = !quoted;
            }
            if !quoted && line[n..].starts_with("--") && (before.is_whitespace() || "(){}".contains(before)) {
                cut = n;
                break;
            }
            before = c;
        }
        let line = &line[..cut];
        if line.trim().is_empty() {
            continue;
        }
        let words = line.split_whitespace().collect::<Vec<_>>();
        if line.starts_with(char::is_whitespace) && !found.is_empty() {
            let last = found.len() - 1;
            found[last].2 += &format!(" {}", words.join(" "));
            continue;
        }
        let marks = ["pub", "abbrev", "unfoldable", "data", "record", "axiom", "pattern", "instance", "private"];
        let kind = words.iter().copied().take_while(|w| marks.contains(w)).collect::<Vec<_>>().join(" ");
        let first = words.iter().find(|w| !marks.contains(w)).copied().unwrap_or("");
        let name = if ["from", "use", "mod", "infix", "infixl", "infixr", "open"].contains(&first) { words.join(" ") } else { first.to_string() };
        match found.iter_mut().find(|d| d.0 == name) {
            Some(known) => known.2 += &format!(" ; {}", words.join(" ")),
            None => found.push((name, kind, words.join(" "))),
        }
    }
    found
}

pub fn read(manifest: &Manifest, root: &str, files: &Files) -> Result<Api> {
    let mut reader = Reader { files, api: Api::default(), path: String::new(), now: (0, String::new()) };
    let below = root.rsplit_once('/').map_or("", |r| r.0);
    reader.file(root, "", below, Defaults::default())?;
    if root.ends_with(".rs") {
        reader.api.caps.insert(Cap::Io);
    }
    if !manifest.package.axioms.is_empty() {
        reader.api.caps.insert(Cap::Axioms);
    }
    for (path, bytes) in files.iter().filter(|(p, _)| p.ends_with(".antt")) {
        let source = std::str::from_utf8(bytes).with_context(|| format!("{path} isn't UTF-8"))?;
        let lemmas = path.starts_with("lemmas/") || path.starts_with("specs/Lemmas/");
        for (name, kind, content) in definitions(source) {
            if kind.split(' ').any(|w| w == "axiom") {
                reader.api.caps.insert(Cap::Axioms);
            }
            // Impls.antt gives the ghost members of impls, so contracts read it too.
            if path.starts_with("proofs/") && !path.starts_with("proofs/Impls") {
                continue;
            }
            // A lemma's proof isn't part of what it says.
            let theorem = lemmas && kind.split(' ').all(|w| w == "pub" || w.is_empty()) && content.contains(" : ");
            let header = if theorem { content.split(" ; ").next().unwrap_or("").to_string() } else { content };
            let shown = Shown { file: path.clone(), signature: header.clone(), ..Shown::default() };
            reader.api.items.insert(format!("{path} {name}"), Item { kind: "definition", header, shown, ..Item::default() });
        }
    }
    Ok(reader.api)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Change {
    Patch,
    Adds,
    Breaks,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub change: Change,
    pub item: String,
    pub why: String,
    /// The item in the newer version, in the author's words and with its clauses. Two versions can differ from a third in the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
}

impl Item {
    fn text(&self) -> String {
        let first = if self.shown.signature.is_empty() { &self.header } else { &self.shown.signature };
        self.shown.clauses.iter().fold(first.clone(), |all, (key, text)| format!("{all} {key} {{ {text} }}"))
    }
}

pub fn compare(old: &Api, new: &Api) -> Vec<Finding> {
    let mut found = vec![];
    let mut say =
        |change, item: &str, why: String| found.push(Finding { change, item: item.to_string(), why, now: new.items.get(item).map(Item::text) });
    for (name, was) in &old.items {
        let Some(is) = new.items.get(name) else {
            say(Change::Breaks, name, format!("the {} is gone", was.kind));
            continue;
        };
        if was.header != is.header || was.kind != is.kind {
            say(Change::Breaks, name, format!("its {} changed", if was.kind == "fn" { "signature" } else { "definition" }));
        }
        let mut clause = |change: Change, why: String| {
            // An implementor has to meet whatever a caller may rely on.
            say(if is.implemented { Change::Breaks } else { change }, name, why);
        };
        for (key, text) in &was.clauses {
            let demands = key.starts_with("requires");
            match is.clauses.get(key) {
                None if demands => clause(Change::Adds, format!("`{key}` is gone, so more callers fit")),
                None => clause(Change::Breaks, format!("`{key}` is gone, and callers may rely on it")),
                Some(now) if now != text => clause(Change::Breaks, format!("`{key}` changed: {{ {text} }} became {{ {now} }}")),
                _ => {}
            }
        }
        for (key, text) in is.clauses.iter().filter(|(k, _)| !was.clauses.contains_key(*k)) {
            if key.starts_with("requires") || key.starts_with("ghost") {
                clause(Change::Breaks, format!("callers now have to show `{key}` {{ {text} }}"));
            } else {
                clause(Change::Adds, format!("it now promises `{key}`"));
            }
        }
        for mark in was.marks.symmetric_difference(&is.marks) {
            let gained = is.marks.contains(mark);
            match *mark {
                "unconfined" if gained => clause(Change::Breaks, "it may now do any IO".into()),
                "unconfined" => clause(Change::Adds, "it no longer does IO freely".into()),
                "track_caller" => clause(Change::Patch, "`track_caller` changed".into()),
                mark if gained => clause(Change::Adds, format!("it is now `{mark}`")),
                mark => clause(Change::Breaks, format!("it is no longer `{mark}`")),
            }
        }
    }
    for (name, is) in new.items.iter().filter(|(name, _)| !old.items.contains_key(*name)) {
        let parent = name.rsplit_once("::").map_or("", |n| n.0);
        let demands = is.implemented && !is.has_default && is.kind != "trait" && old.items.contains_key(parent);
        let why = if demands { format!("a new {} that every impl has to give", is.kind) } else { format!("a new {}", is.kind) };
        say(if demands { Change::Breaks } else { Change::Adds }, name, why);
    }
    for cap in new.caps.difference(&old.caps) {
        say(Change::Breaks, &cap.to_string(), "a new capability, which every project has to grant".into());
    }
    found.sort_by(|a, b| b.change.cmp(&a.change).then_with(|| a.item.cmp(&b.item)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(source: &str) -> Api {
        with(&[("src/lib.rt", source)])
    }

    fn with(files: &[(&str, &str)]) -> Api {
        let manifest = crate::manifest::parse("[package]\nname = \"a\"\nversion = \"1.0.0\"\n").unwrap();
        let files: Files = files.iter().map(|(p, t)| (p.to_string(), t.as_bytes().to_vec())).collect();
        read(&manifest, "src/lib.rt", &files).unwrap()
    }

    #[test]
    fn as_its_author_wrote_it() {
        let source = "/// One.\n/// Two.\n#[total]\npub fn f<T: Into<u8>>(\n    a: &mut T,\n    b: [u8; 2],\n) -> Option<u8>\n    requires { a.now < 9 }\n    ensures {\n        result ≡ x\n        → y\n    }\n{ g() }\n\npub struct S { a: u8 }\nmod m { pub fn h() {} }\nimpl S { /// Three.\npub fn i(&self) {} }\n";
        let api = api(source);
        let f = &api.items["f"].shown;
        assert_eq!((f.signature.as_str(), f.doc.as_str(), f.line), ("fn f<T: Into<u8>>(a: &mut T, b: [u8; 2]) -> Option<u8>", "One.\nTwo.\n", 4));
        assert_eq!(f.clauses, [("requires".to_string(), "a.now < 9".to_string()), ("ensures".to_string(), "result ≡ x\n→ y".to_string())]);
        assert_eq!((api.items["S"].shown.signature.as_str(), api.items["S"].shown.doc.as_str()), ("struct S { .. }", ""));
        assert_eq!(api.items["impl S::i"].shown.doc, "Three.\n");
        assert!(api.private.contains("m"));
    }

    fn change(old: &str, new: &str) -> Change {
        compare(&api(old), &api(new)).first().map_or(Change::Patch, |f| f.change)
    }

    #[test]
    fn contracts_decide() {
        use Change::*;
        let base = "pub fn f(n: u8) -> u8 { n }";
        for (old, new, want) in [
            (base, "pub fn f(n: u8) -> u8 { /* faster */ n + 0 }", Patch),
            (base, "/// Docs.\npub  fn f( n:u8 )->u8 { n }", Patch),
            (base, "pub fn f(n: u8) -> u8 { n } fn g() {}", Patch),
            (base, "pub fn f(n: u8) -> u8 { n } pub fn g() {}", Adds),
            (base, "pub fn f(n: u8) -> u8 requires { n < 9 } { n }", Breaks),
            ("pub fn f(n: u8) -> u8 requires { n < 9 } { n }", base, Adds),
            (base, "pub fn f(n: u8) -> u8 ensures { result ≡ n } { n }", Adds),
            ("pub fn f(n: u8) -> u8 ensures { result ≡ n } { n }", base, Breaks),
            ("pub fn f(n: u8) -> u8 ensures { result ≡ n } { n }", "pub fn f(n: u8) -> u8 ensures { result ≤ n } { n }", Breaks),
            (base, "#[total] pub fn f(n: u8) -> u8 { n }", Adds),
            ("#[total] pub fn f(n: u8) -> u8 { n }", base, Breaks),
            ("#[total] pub fn f(n: u8) -> u8 { n }", "#![total] pub fn f(n: u8) -> u8 { n }", Patch),
            ("#![total] pub fn f(n: u8) -> u8 { n }", "#![total] #[partial] pub fn f(n: u8) -> u8 { n }", Breaks),
            (base, "#[unconfined] pub fn f(n: u8) -> u8 { n }", Breaks),
            (base, "pub(crate) fn f(n: u8) -> u8 { n }", Breaks),
            (base, "pub fn f(n: u16) -> u8 { 0 }", Breaks),
            ("pub trait T { fn a(&self); }", "pub trait T { fn a(&self); fn b(&self); }", Breaks),
            ("pub trait T { fn a(&self); }", "pub trait T { fn a(&self); fn b(&self) {} }", Adds),
            ("pub trait T { fn a(&self); }", "pub trait T { fn a(&self) ensures { ⊤ }; }", Breaks),
            ("pub struct S { a: u8 }", "pub struct S { b: Map<u8, u8>, c: u8 }", Patch),
            ("pub struct S { a: u8 }", "pub struct S { a: u8, ghost ok: { a < 9 } }", Breaks),
            ("pub struct S { pub a: u8 }", "pub struct S { pub a: u8, b: u8 }", Breaks),
            ("pub enum E { A }", "pub enum E { A, B }", Breaks),
            ("impl S { pub fn a(&self) {} fn b() {} }", "impl S { pub fn a(&self) {} }", Patch),
            ("impl S { pub fn a(&self) {} }", "impl S { }", Breaks),
            ("impl Model for S { ghost V = { ℕ }; }", "impl Model for S { ghost V = { ℤ }; }", Breaks),
            ("ghost { from A use f }; pub fn g() {}", "ghost { from B use f }; pub fn g() {}", Breaks),
            ("pub fn f() -> Door<{ 1 < 2 }> ensures { 1 < 2 } { a }", "pub fn f() -> Door<{ 1 < 3 }> ensures { 1 < 2 } { a }", Breaks),
            ("pub fn f<T: Into<Vec<u8>>>(t: T) {}", "pub fn f<T: Into<Vec<u8>>>(t: T) requires { ⊥ } {}", Breaks),
            ("pub trait T { final fn a(&self) {} }", "pub trait T { final fn a(&self) requires { ⊥ } {} }", Breaks),
            ("impl A { make! { fn f() {} } pub fn g() {} }", "impl A { make! { fn f(a: u8) {} } pub fn g() {} }", Breaks),
            ("impl B for A { make! { fn f() {} } }", "impl B for A { make! { fn f() { a } } }", Patch),
            ("pub trait B { make!(a); fn f(); }", "pub trait B { make!(b); fn f(); }", Breaks),
            ("std::thread_local! { static A: u8 = 0; }", "std::thread_local! { static A: u8 = 1; }", Breaks),
            ("#[cfg(test)] mod tests { pub fn t() {} } pub fn g() {}", "pub fn g() {}", Patch),
        ] {
            assert_eq!(change(old, new), want, "\n{old}\n{new}\n{:?}", compare(&api(old), &api(new)));
        }
    }

    /// Two candidates that differ from the last release in the same way are told apart by what they say now.
    #[test]
    fn a_change_says_what_there_is_now() {
        let was = api("pub fn f(n: u8) -> u8 { n }");
        let now = |new: &str| compare(&was, &api(new)).into_iter().map(|f| (f.why, f.now)).collect::<Vec<_>>();
        let (one, two) = (now("ghost { from A use f } pub fn f(n: u8) -> u8 { n }"), now("ghost { from A use f, g } pub fn f(n: u8) -> u8 { n }"));
        assert!(one.len() == 1 && one[0].0 == two[0].0 && one[0].1 != two[0].1, "{one:?} {two:?}");
        assert!(two[0].1.as_ref().is_some_and(|t| t.contains("use f") && t.contains('g')), "{two:?}");
        let clause = now("pub fn f(n: u8) -> u8 requires { n < 9 } { n }");
        assert_eq!(clause[0].1.as_deref(), Some("fn f(n: u8) -> u8 requires { n < 9 }"));
        assert_eq!(now("")[0].1, None);
    }

    /// rustc finds the same files.
    #[test]
    fn paths_of_modules() {
        let a = with(&[
            ("src/lib.rt", "pub mod big; pub mod flat { pub mod deep; #[path = \"other.rs\"] pub mod named; }"),
            ("src/big.rs", "#[path = \"big\"] pub mod one { pub mod traits; } pub mod two { #[path = \"../traits.rs\"] pub mod again; }"),
            ("src/big/traits.rs", "pub fn f() {}"),
            ("src/flat/deep.rs", "pub fn g() {}"),
            ("src/flat/other.rs", "pub fn h() {}"),
        ]);
        let fns: Vec<&str> = a.items.iter().filter(|i| i.1.kind == "fn").map(|i| i.0.as_str()).collect();
        assert_eq!(fns, ["big::one::traits::f", "big::two::again::f", "flat::deep::g", "flat::named::h"]);
    }

    #[test]
    fn odd_text() {
        let a = api("pub fn a<'x>(s: &'x str) -> char ensures it' { s' ≡ \"}\" } { let _ = ('}', b'{', '\\'', r#\"}\"}\"#); /* } /* */ */ 'x' }\n\
             pub fn b<F>(f: F) where F: Fn(u8), requires { 0 < 1 } ensures* { x -- a } b\n } panics_only_if { ⊥ } {}");
        assert_eq!(a.items.len(), 2);
        let b = &a.items["b"];
        assert_eq!(b.clauses.len(), 3, "{b:?}");
        assert!(b.header.ends_with("Fn ( u8 )"), "{}", b.header);
        assert!(
            read(
                &crate::manifest::parse("[package]\nname=\"a\"\nversion=\"1.0.0\"").unwrap(),
                "src/lib.rt",
                &[("src/lib.rt".into(), b"pub fn a( {".to_vec())].into()
            )
            .is_err()
        );
    }

    #[test]
    fn a_default_after_a_generic_bound() {
        let a =
            api("pub struct Scan<M: Model, K: Key<M> = Column<M, Id>> { query: M }\npub fn f<T: Into<u8>>(t: T) -> bool { 1 >= 2 }\npub fn g() {}");
        assert_eq!(a.items.keys().collect::<Vec<_>>(), ["Scan", "f", "g"]);
    }

    #[test]
    fn specs_count_and_proofs_do_not() {
        let lib = ("src/lib.rt", "mod inner; pub use inner::*;");
        let inner = ("src/inner.rt", "pub fn f() {}");
        let spec = "abbrev pub small : ℕ → Type\nsmall n = n < 9\n";
        let old = with(&[lib, inner, ("specs/Lib.antt", spec), ("proofs/Lib.antt", "a = b"), ("lemmas/L.antt", "pub l : A\nl = x")]);
        let same =
            with(&[lib, inner, ("specs/Lib.antt", &format!("-- why\n{spec}")), ("proofs/Lib.antt", "a = c"), ("lemmas/L.antt", "pub l : A\nl = y")]);
        assert!(compare(&old, &same).is_empty(), "{:?}", compare(&old, &same));
        let moved = with(&[lib, inner, ("specs/Lib.antt", "abbrev pub small : ℕ → Type\nsmall n = n < 10\n"), ("lemmas/L.antt", "pub l : B\nl = x")]);
        assert_eq!(compare(&old, &moved).iter().filter(|f| f.change == Change::Breaks).count(), 2);
    }

    /// Reads every crate of a Rattle checkout: RATTLE_HOME=.. cargo test -- --ignored upstream
    #[test]
    #[ignore = "needs a Rattle checkout"]
    fn upstream() {
        fn crates(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_type().unwrap().is_dir()) {
                let path = entry.path();
                if path.join("src").is_dir() {
                    found.push(path.clone());
                }
                if !["src", "build", "node_modules"].iter().any(|n| path.ends_with(n)) {
                    crates(&path, found);
                }
            }
        }
        fn files(dir: &std::path::Path, inside: &str, all: &mut Files) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = format!("{inside}/{}", entry.file_name().to_string_lossy());
                if entry.file_type().unwrap().is_dir() {
                    files(&entry.path(), &path, all)
                } else {
                    all.insert(path, std::fs::read(entry.path()).unwrap());
                }
            }
        }
        let home = std::path::PathBuf::from(std::env::var("RATTLE_HOME").unwrap());
        let mut found = vec![];
        for part in ["library", "examples", "tests", "compiler"] {
            crates(&home.join(part), &mut found);
        }
        let manifest = crate::manifest::parse("[package]\nname = \"a\"\nversion = \"1.0.0\"\n").unwrap();
        let one = |dir: &std::path::PathBuf| {
            let mut all = Files::new();
            for part in ["src", "specs", "lemmas", "proofs"] {
                files(&dir.join(part), part, &mut all);
            }
            let root = ["src/lib.rt", "src/main.rt", "src/lib.rs", "src/main.rs"].into_iter().find(|r| all.contains_key(*r))?;
            Some(match read(&manifest, root, &all) {
                Ok(api) => {
                    assert!(compare(&api, &api).is_empty());
                    let functions = api.items.values().filter(|i| i.kind == "fn").count();
                    Ok([1, api.items.len(), functions, api.items.values().map(|i| i.clauses.len()).sum()])
                }
                Err(error) => Err(format!("{}: {error:#}", dir.strip_prefix(&home).unwrap().display())),
            })
        };
        let (mut sums, mut bad) = ([0; 4], vec![]);
        std::thread::scope(|scope| {
            let one = &one;
            let parts: Vec<Vec<_>> = (0..6).map(|n| found.iter().skip(n).step_by(6).collect()).collect();
            let runs: Vec<_> = parts.into_iter().map(|part| scope.spawn(move || part.into_iter().filter_map(one).collect::<Vec<_>>())).collect();
            for result in runs.into_iter().flat_map(|r| r.join().unwrap()) {
                match result {
                    Ok(counts) => (0..4).for_each(|n| sums[n] += counts[n]),
                    Err(error) => bad.push(error),
                }
            }
        });
        let [good, items, functions, clauses] = sums;
        println!("read {good} crates with {items} items, {functions} functions and {clauses} clauses; {} unread\n{}", bad.len(), bad.join("\n"));
        assert!(good > 100 && bad.len() * 50 <= good);
    }

    #[test]
    fn capabilities() {
        assert!(api("pub fn f() {}").caps.is_empty());
        assert!(api("#[unconfined] fn f() {}").caps.contains(&Cap::Io));
        assert!(api("unsafe extern \"C\" { fn puts(s: *const u8); }").caps.contains(&Cap::Foreign));
        assert!(!api("pub type F = extern \"C\" fn(u8) -> u8;").caps.contains(&Cap::Foreign));
        assert!(with(&[("src/lib.rt", ""), ("proofs/A.antt", "axiom pub x : ⊥")]).caps.contains(&Cap::Axioms));
    }
}
