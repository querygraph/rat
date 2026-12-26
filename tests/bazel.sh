#!/bin/sh
# From nothing to Rattle's verdict on a program, with Bazel, on x86-64 Linux.
#   tests/bazel.sh RAT FOLDER
# It needs bazel (or Bazelisk), cargo, git and 10 GB, and it takes a while. FOLDER must not exist.
set -eu
rat="$(realpath "$1")"; mkdir "$2"; cd "$2"; here="$PWD"; mkdir -p den/index
RAT_CACHE="$here/cache"; RAT_DEN="$here/den"; RAT_DEN_KEY="$("$rat" den keygen k.key)"; export RAT_CACHE RAT_DEN RAT_DEN_KEY

# One package from a den, that nobody proved yet.
"$rat" new counter; echo MIT > counter/LICENSE
sed -i 's/description = ""/description = "Counts"/; s/license = ""/license = "MIT"/' counter/rat.toml
sed -i 's/^\[package\]$/[package]\nenv = { SAID = "yes" }/' counter/rat.toml
echo 'pub fn said() -> &'"'"'static str { env!("SAID") }' >> counter/src/lib.rt
(cd counter && "$rat" publish --to ../den --unproved)

# One that Rox changed.
mkdir -p halves/src; echo MIT > halves/LICENSE; echo "# A changed copy" > halves/ROXIFIED.md
printf '[package]\nname = "some-halves"\nversion = "1.2.0"\nedition = "2021"\nlicense = "MIT"\n\n[features]\ndefault = ["up"]\nup = []\n' > halves/Cargo.toml
printf '#[cfg(feature = "up")]\npub fn up(n: u32) -> u32 { n / 2 + n %% 2 }\n' > halves/src/lib.rs
mkdir -p orig/some-halves-1.2.0/src; cp halves/src/lib.rs orig/some-halves-1.2.0/src/
tar czf halves.crate -C orig some-halves-1.2.0/src/lib.rs
printf '{"format":"roxified-1","original":{"name":"some-halves","version":"1.2.0","source":"registry+https://github.com/rust-lang/crates.io-index","checksum":"%s"},"rox":"0","rattle":"0","prover":"0","features":["default","up"],"target":"x86_64-unknown-linux-gnu","changes":[{"file":"src/lib.rs","line":1,"kind":"checked","item":null,"why":"a test"}]}' "$(sha256sum halves.crate | cut -d' ' -f1)" > halves/roxified.json
"$rat" den rox den halves --original halves.crate --unproved --untried
"$rat" den sign den --key k.key

# And one beside the program.
"$rat" new near; "$rat" new extra
"$rat" new app --bin; cd app
"$rat" add counter --grant unproved
"$rat" add near --path ../near
"$rat" add some-halves --rox --grant io,unproved
cat > src/main.rt <<'RT'
#[total]
fn seven() -> u8 ensures { result ≡ 7 } { counter::next(6) }

#[unconfined]
fn main() { println!("{} {} {}", seven(), near::next(1), some_halves::up(7)); }

#[cfg(test)]
mod tests {
    #[test]
    fn after_six() { assert!(extra::next(6) == super::seven()); }
}
RT
"$rat" add --dev extra --path ../extra
"$rat" bazel
"$rat" bazel --check

# Bazel has the lock file and no rat from here on.
bazel build //:app
said="$(bazel-bin/app)"; [ "$said" = "7 2 4" ] || { echo "the program said: $said"; exit 1; }
echo "Bazel's verdict is good, and the program runs"
bazel test //:app_test --test_output=all
echo "Bazel runs the tests"

sed -i 's/result ≡ 7/result ≡ 8/' src/main.rt
if bazel build //:app > ../false.log 2>&1; then echo "Bazel took a false claim"; exit 1; fi
grep -q "seven" ../false.log || { tail -40 ../false.log; exit 1; }
echo "Bazel refuses a false claim"
sed -i 's/result ≡ 8/result ≡ 7/' src/main.rt

# An archive that isn't the one in the lock file.
sed -i 's/^sha256 = "[0-9a-f]\{8\}/sha256 = "00000000/' rat.lock
if bazel build --nobuild //:app > ../hash.log 2>&1; then echo "Bazel took another archive"; exit 1; fi
grep -qi "checksum" ../hash.log || { tail -40 ../hash.log; exit 1; }
echo "Bazel refuses another archive"

# A workspace. Bazel only has to find everything, since the rest is as above.
cd ..; "$rat" new work --workspace; cd work
for name in base top; do "$rat" new $name; done
"$rat" add -p top base; "$rat" add -p top --dev extra --path ../extra
"$rat" bazel; "$rat" bazel --check
bazel build --nobuild //top //top:top.tests
bazel query 'deps(//top:top.tests, 1)' | tee ../deps
grep -q '^//base:base$' ../deps; grep -q 'rat_extra//:extra$' ../deps
echo "Bazel reads a workspace"

# The folder at the top can be a package too, and others in it can use that one.
cd ..; "$rat" new whole; cd whole; printf '\n[workspace]\nmembers = []\n' >> rat.toml
"$rat" new part; "$rat" add -p part whole
"$rat" bazel; "$rat" bazel --check
bazel build --nobuild //:whole //part
bazel query 'deps(//part, 1)' | tee ../deps
grep -q '^//:whole$' ../deps
echo "Bazel reads a workspace with a package at the top"
