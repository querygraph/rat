use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256, Sha512};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Result<Vec<u8>> {
    let text = text.trim();
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        bail!("not hexadecimal");
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).context("not hexadecimal")).collect()
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn sha512(bytes: &[u8]) -> String {
    hex(&Sha512::digest(bytes))
}

pub fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => format!("{} min", seconds / 60),
        3600..172_800 => format!("{} h", seconds / 3600),
        _ => format!("{} days", seconds / 86400),
    }
}

/// Days since 1970 as a date, by Howard Hinnant's algorithm.
pub fn date(seconds: u64) -> String {
    let z = (seconds / 86400) as i64 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{month:02}-{day:02}", yoe + era * 400 + i64::from(month <= 2))
}

/// Where rat keeps what it can fetch again.
pub fn cache() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("RAT_CACHE") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".cache/rat"))
}

/// Whether the way broke, and may hold the next time. A machine with no network hears so at once.
fn broke(error: &ureq::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, TimedOut, UnexpectedEof};
    match error {
        ureq::Error::Io(e) => matches!(e.kind(), ConnectionAborted | ConnectionReset | TimedOut | UnexpectedEof),
        ureq::Error::Timeout(_) | ureq::Error::Protocol(_) => true,
        _ => false,
    }
}

/// Get a file. A den allows an address so many requests a while, so rat waits when it is told to. The prover is a few
/// hundred megabytes, and over that a connection can break, so rat tries that again too.
pub fn download(from: &str, most: u64) -> Result<Vec<u8>> {
    static AGENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| {
        let config = ureq::Agent::config_builder()
            .user_agent(concat!("rat/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .http_status_as_error(false);
        config.build().into()
    });
    for turn in 1.. {
        let got = AGENT.get(from).call().and_then(|mut answer| match answer.status().as_u16() {
            200 => answer.body_mut().with_config().limit(most).read_to_vec().map(Ok),
            _ => Ok(Err(answer)),
        });
        let answer = match got {
            Ok(Ok(bytes)) => return Ok(bytes),
            Ok(Err(answer)) => answer,
            Err(error) if turn < 4 && broke(&error) => {
                eprintln!("note: the connection broke, so rat gets {from} again");
                std::thread::sleep(Duration::from_secs(turn));
                continue;
            }
            Err(error) => return Err(error).with_context(|| format!("can't get {from}")),
        };
        let status = answer.status().as_u16();
        if !matches!(status, 429 | 502 | 503 | 504) || turn == 5 {
            bail!("can't get {from}: the server answers {status}");
        }
        let asked = answer.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok());
        std::thread::sleep(Duration::from_secs(asked.unwrap_or(if status == 429 { 10 } else { turn }).clamp(1, 60)));
    }
    unreachable!()
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("can't read {}", path.display()))
}

/// The same for a file from somebody else, which can be of any size.
pub fn read_most(path: &Path, most: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    let file = std::fs::File::open(path).with_context(|| format!("can't read {}", path.display()))?;
    std::io::Read::read_to_end(&mut std::io::Read::take(file, most + 1), &mut bytes).with_context(|| format!("can't read {}", path.display()))?;
    if bytes.len() as u64 > most {
        bail!("{} is over {} KiB", path.display(), most >> 10);
    }
    Ok(bytes)
}

/// Write through a temporary file, so that a reader never sees half of it.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file().set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    file.persist(path).with_context(|| format!("can't write {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(951_782_400), "2000-02-29");
        assert_eq!(super::date(1_798_000_000), "2026-12-23");
    }
}
