#!/bin/sh
# rat's own checks on a Mac, with no container in reach. Rattle's proofs run only on x86-64 Linux: see prover.rs.
set -eu
cd "$(dirname "$0")/.."
bin="$(mktemp -d)"; trap 'rm -r "$bin"' EXIT
for tool in cargo rustc rustup git cc; do ln -s "$(command -v "$tool")" "$bin/$tool"; done
PATH="$bin:/usr/bin:/bin:/usr/sbin:/sbin"; export PATH
if command -v docker > /dev/null; then echo "docker is still in reach"; exit 1; fi
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --locked --release
target/release/rat --version
echo "rat's checks pass on $(sw_vers -productName) $(sw_vers -productVersion), $(uname -m)"
