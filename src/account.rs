//! Tokens, and sending a package to the den's publishing service. A token goes to that service alone, and never into a message.
use crate::den::{self, Folder, Release};
use crate::project::{Mode, Project};
use crate::{release, util};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::time::Duration;

/// Where the den takes uploads.
const SERVICE: &str = "https://publish.rattle.fast";

/// Said when the service doesn't answer, or when somebody has no token yet.
fn otherwise(service: &str) -> &'static str {
    if service == SERVICE { " You can also publish by pull request: https://github.com/querygraph/den" } else { "" }
}

fn service() -> Result<String> {
    let url = std::env::var("RAT_PUBLISH").ok().filter(|v| !v.is_empty()).unwrap_or(SERVICE.to_string());
    let url = url.trim_end_matches('/');
    let local = ["http://127.0.0.1:", "http://localhost:"]
        .iter()
        .any(|l| url.strip_prefix(l).is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())));
    if !url.starts_with("https://") && !local {
        bail!("{url} isn't https, and a token has to stay secret");
    }
    Ok(url.to_string())
}

fn place() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("RAT_CONFIG") {
        return Ok(PathBuf::from(dir).join("credentials.toml"));
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config/rat/credentials.toml"))
}

/// The tokens on this machine, each with the service that it's for.
fn kept() -> Result<BTreeMap<String, String>> {
    let path = place()?;
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    // The parser's own words could show the token.
    toml::from_str(std::str::from_utf8(&util::read(&path)?)?).map_err(|_| anyhow::anyhow!("{} has a mistake", path.display()))
}

fn keep(tokens: &BTreeMap<String, String>) -> Result<()> {
    let path = place()?;
    let dir = path.parent().context("no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    // Such a file is for its owner alone from the start, and it replaces the old one in one step.
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, toml::to_string(tokens)?.as_bytes())?;
    file.persist(&path).with_context(|| format!("can't write {}", path.display()))?;
    Ok(())
}

fn call(service: &str, token: &str, path: &str, body: Option<&[u8]>) -> Result<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(concat!("rat/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(300)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let (url, bearer) = (format!("{service}{path}"), format!("Bearer {token}"));
    let answer = match body {
        Some(body) => agent.put(&url).header("authorization", &bearer).send(body),
        None => agent.get(&url).header("authorization", &bearer).call(),
    };
    let mut answer = answer.with_context(|| format!("can't reach {service}.{}", otherwise(service)))?;
    let status = answer.status().as_u16();
    let said = answer.body_mut().with_config().limit(1 << 20).read_to_vec().unwrap_or_default();
    let said: Value = serde_json::from_slice(&said).unwrap_or_default();
    if !matches!(status, 200 | 201) {
        match said["errors"][0]["detail"].as_str() {
            Some(why) => bail!("{}", why.replace(|c: char| c.is_control() && c != '\n', "")),
            None => bail!("{service} answers {status}"),
        }
    }
    Ok(said)
}

fn token(service: &str) -> Result<String> {
    if let Some(token) = std::env::var("RAT_TOKEN").ok().filter(|t| !t.is_empty()) {
        return Ok(token);
    }
    kept()?.remove(service).with_context(|| format!("you aren't logged in. Get a token at {service}/me, and run `rat login`.{}", otherwise(service)))
}

/// A line from the terminal that it doesn't show, or all of a pipe.
fn ask(service: &str) -> Result<String> {
    let mut text = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().take(1000).read_to_string(&mut text)?;
        return Ok(text);
    }
    eprintln!("Paste a token from {service}/me. It won't show here.");
    let echo = |how: &str| std::process::Command::new("stty").arg(how).status().is_ok_and(|s| s.success());
    let hidden = echo("-echo");
    let read = std::io::stdin().read_line(&mut text);
    if hidden {
        echo("echo");
    }
    read?;
    Ok(text)
}

pub fn login() -> Result<()> {
    let service = service()?;
    let token = ask(&service)?.trim().to_string();
    if !token.starts_with("den_") || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        bail!("that isn't a token. One starts with `den_`.");
    }
    let said = call(&service, &token, "/api/v1/me", None)?;
    let mut tokens = kept()?;
    tokens.insert(service, token);
    keep(&tokens)?;
    let until = said["expires"].as_u64().map_or(String::new(), |at| format!(" The token is good until {}.", util::date(at)));
    println!("Logged in as {}.{until}", said["handle"].as_str().unwrap_or("somebody"));
    Ok(())
}

pub fn logout() -> Result<()> {
    let service = service()?;
    let mut tokens = kept()?;
    if tokens.remove(&service).is_none() {
        println!("There was no token here");
        return Ok(());
    }
    keep(&tokens)?;
    println!("This machine forgot the token. It still works elsewhere until you revoke it at {service}/me.");
    Ok(())
}

/// Cargo's form: the length of some JSON, that, the length of the archive, and that.
fn parcel(name: &str, release: &Release, archive: &[u8]) -> Result<Vec<u8>> {
    let meta = serde_json::to_vec(&json!({"name": name, "release": release}))?;
    let mut all = vec![];
    for part in [&meta[..], archive] {
        all.extend(u32::try_from(part.len())?.to_le_bytes());
        all.extend(part);
    }
    Ok(all)
}

pub fn publish(project: &Project) -> Result<()> {
    let service = service()?;
    let token = token(&service)?;
    // A proof takes a while, so a token that is no good should say so first.
    let who = call(&service, &token, "/api/v1/me", None)?;
    // The same checks as for a den in a folder, on as much of the den as they look at.
    let dir = tempfile::tempdir()?;
    let folder = Folder(dir.path().to_path_buf());
    std::fs::create_dir(dir.path().join("index"))?;
    let lock = project.settle(Mode::Usual, &[])?;
    let mut client = project.client()?;
    for unit in project.units(&lock, &project.some()?, false)? {
        let Some(index) = client.index(&unit.name)? else {
            if let Some(near) = client.names()?.into_iter().find(|n| release::lookalike(n, &unit.name)) {
                bail!("`{}` looks too much like `{near}`, which the den has", unit.name);
            }
            continue;
        };
        if let Some(last) = release::before(&index, &unit.manifest.package.version) {
            util::write(&dir.path().join(den::archive_path(&unit.name, &last.version)), &client.archive(&unit.name, last)?)?;
        }
        folder.save(&index)?;
    }
    let new = release::publish(project, &folder, false)?;
    for (name, release) in &new {
        if release.proof.is_none() {
            bail!("{name} leaves modules unproved, and the den takes only what is proved");
        }
    }
    for (sent, (name, release)) in new.iter().enumerate() {
        let said =
            call(&service, &token, "/api/v1/releases", Some(&parcel(name, release, &folder.archive(name, release)?)?)).with_context(
                || match sent {
                    0 => format!("{name} {} wasn't sent", release.version),
                    _ => format!("{} sent. {name} {} wasn't, and `rat publish` goes on from there", crate::count(sent, "package"), release.version),
                },
            )?;
        println!("Sent {name} {} as {}. {}", release.version, who["handle"].as_str().unwrap_or("you"), said["url"].as_str().unwrap_or_default());
    }
    if !new.is_empty() {
        println!("It waits until the den has proved it again and a keeper has read it.");
    }
    Ok(())
}
