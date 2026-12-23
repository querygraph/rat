//! An archive as crates.io has them, for a copy to name as its original.
use sha2::{Digest, Sha256};
use std::path::Path;

/// Gives its hash.
pub fn pack(to: &Path, crate_: &str, files: &[(&str, &str)]) -> String {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::fast()));
    for (path, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("{crate_}/{path}"), text.as_bytes()).unwrap();
    }
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    std::fs::write(to, &bytes).unwrap();
    hash(&bytes)
}

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
