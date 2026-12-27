# The design of rat and the den

## The recommendation

One tool, one manifest, one lock file, one version of each package in a build, and a registry of static files under one
signature. Then two things that only a verified language allows: contracts decide version numbers, and proofs are
checked again for the exact versions that you use.

## What others teach

| From | Keep | Avoid |
| --- | --- | --- |
| opam | An index in Git with changes by pull request; a real solver; checks of what depends on a package | Upper bounds fixed by hand after the fact; switches with hidden state; archiving, which broke old pins |
| cabal and Stack | Stackage's idea that versions should be known to work together | A global package store that broke projects; two tools and two manifests for one job |
| sbt | Nothing in the package model | A build file that is a program: it is slow to load, and tools can't read or edit it |
| Maven | A declarative manifest that any tool can read; releases that never change; names that mean one thing | "Nearest wins", which can pick an older version than a package needs; plugins with phases; verbose files |
| Cargo | One command for everything; lock files by default; a sparse index over plain HTTP; yanking in place of deleting | Build scripts and macros that run anything on your machine; authors who guess at semver |
| uv | Speed; PubGrub and its readable errors; a date limit on new releases | |
| Go | Checksums that everyone can compare; few features | Major versions in import paths |
| Elm | The tool computes the version number from the API | Types alone, since Elm has no contracts |
| npm and pnpm | A cooldown before new releases; pnpm's strictness about undeclared packages | Install scripts; many copies of one package |
| Nix | Builds from exact inputs, with no network | A language to learn before the first build |
| TUF and Debian | Signed metadata with a serial number; files named by hash, so caches can't mix ages | TUF's many roles, for a registry with one keeper |

Haskell's trouble wasn't the solver. It was that the project's state lived outside the project, and that two tools
disagreed about what the project was. sbt's was that the description of a project was code. Maven lasted because a POM
is data. So `rat.toml` is data, unknown keys are errors, everything is in the project, and there is no plugin.

## The choices

**One version of each package.** Rattle holds each crate name once in a build, so rat resolves to one version of each.
PubGrub does this and explains a conflict in words.

**Contracts decide the number.** For each public item, rat compares the signature, `requires`, `ensures`, marks such as
`#[total]`, and the specs they use. A stronger `requires`, or any change to an `ensures` that rat can't show to be harmless, is
breaking. An addition is minor. Proofs and private code are a patch. There is no way to override it: a wrong
"breaking" costs a number, and a wrong "compatible" breaks other people's proofs.

**Grants.** rat reads what a package may do from its source: `io`, `foreign`, `axioms`, and `unproved` if no proof is
recorded. The project has to grant each, for indirect packages too. This is a report about source code. It isn't a sandbox.

**The den is static.** `den.signed` holds a list and its Ed25519 signature. The list has the hash of each index, and an
index has the hash of each archive. A client checks the signature, that the serial number never falls, that one number never
has two lists, and that no release it knows has changed or gone. Everything that changes is read from `by-hash/`, so a
cache with files of different ages shows an older den and never a broken one. Hosting costs a bucket.

**Lock files name no address.** They hold hashes, and the start of the den's key with the list that they came from. So a mirror
works with no change to the lock, and has to stand by that list.

**A cooldown.** `rat update` skips releases younger than 72 hours, because most hijacked releases are found soon. An
exact version, or a package with nothing older, doesn't wait.

**Proof in a container.** Sources stream in and results stream out. It has no network, no mounts and no capabilities. So
it doesn't matter which folders Docker shares, or whether Docker is on this machine. At most four proofs run at once, whoever asked
for them, and one that two people want is done once. A step that takes over half an hour is stopped. If you stop rat, its proofs
stop too.

**Tests in processes of their own.** `rat test` uses Rattle's harness programs and its rules for what passes, so a test means the
same here and in Bazel. Each test runs alone, so one that aborts or never ends fails only itself. `[dev-dependencies]` are resolved
and locked with the rest, and they are left out of what is published. They need grants like any other package.

**A workspace has one lock file.** A build holds one version of each package, so packages that are built together have to agree, and
one lock is where they do. Grants, the cooldown and the den are choices for the whole, so only the rat.toml at the top has them. A
member uses another by its version, and gets the one beside it. So nothing has to be rewritten to publish it.

**Bazel builds what rat chose.** Rattle's build is in Bazel, so rat works with it and doesn't compete. rat picks versions, checks
contracts and grants, and writes the lock. One generated file, `rat.bzl`, lets Bazel read that lock. The other way is
to put each package in a Bazel registry and to list it again in MODULE.bazel. Then two resolvers choose versions, with
different rules, and they can disagree: that was the trouble with cabal and Stack.

**No scripts.** Rattle has none for packages, and rat adds none.

## Roxified crates

Rattle can't check every Rust crate. Rox rewrites one, and the den holds the copy. This is a core use of the den, and not
an import feature:

- A copy keeps the original's name and version, since Cargo's `[patch]` takes nothing else. So it is on a shelf of its own,
  says `rox:` in every Rattle project, and its page says first that it isn't the author's crate.
- The den keeps the original's checksum, each change with its reason, and Rox's report about these very files.
- The shelf is a sparse Cargo registry. Rust projects use it with no rat at all. `rat cargo` sets one up, and holds
  Cargo.lock against the signed list. Without it, a project trusts the den's server the first time that it locks.
- The den refuses a copy that lost part of the original's public interface without a word in its list of changes. A copy
  can build alone and still fail its users. This compares names, not types or what a macro writes, so a test with a real
  project is still worth its time.
- A crate that needs no change isn't a copy. The den takes the archive that crates.io has, by the hash in its index, and only
  with Rox's report about those files or a proof that rat made. The page says which features and system the proof is for. A
  proof covers exactly the features that it was made with, since code can be there because one is off. So `rat den rox` can prove
  several sets (`--features std --features -`), and `rat cargo` says when a project has none of them.
  rat proves no crate that has a build script, which could turn on code that the prover never saw.
- Rattle compiles each crate when it is shelved. If it can't, the den gives the reason, and rat doesn't offer the crate to a
  Rattle project. rustc may still build it.
- "Rox checked it" and "rat proved it" are separate statements, and a copy with neither says "Not proved".
- A copy never changes. Cargo has room for one archive of each version in a registry, so a better copy goes on a registry of its
  own: `rox/r2/`, then `rox/r3/`. The den says what is better about it. A lock file names a copy by its hash, so a project moves only
  when it says so. `rat cargo --check` accepts an older copy and mentions the newer one, unless the older one was yanked.
- Only copies with a permissive licence and the original's licence files are accepted.

## Continuous proving

A proof is about exact versions of the code, the packages below it and the prover, and all of them move on after a release. And
few real packages are proved from end to end. So a den takes Rust crates that are proved in part, says what is open, and keeps at it. den.rattle.fast
still asks a scute to be proved whole.

- `rat den reprove` takes the newest versions that fit, since that is what a new project gets. The proof that a release came
  with is about older ones, and stays in the index as it was.
- It proves from nothing. The prover's cache is left alone and doesn't count.
- The record has an entry for each change: of the prover, a version below or the result. A run that finds the same only counts up
  the last one. So a night costs a few hundred bytes, and the record reads as a history.
- Entries never go and never change, and `den.signed` covers the record. `den check --base`, a client that saw the den before and
  `rat den history` all look. A keeper can't take a failure back without a trace.
- Failed, and no answer, are two things. Running out of time is no answer. A prover that doesn't start is no result at all, and
  leaves the record alone.
- A failure says that there is no proof with those versions, and not that the code is wrong. So nothing is yanked by itself.
- Another prover's results come in with `rat den record`, each under its own name. The den's pages go by Rattle's.

What it can't do yet: prove only what a change can affect, run for the crates, or improve a proof. Better copies of crates come from
Rox and from people, and the den shows how far each has got.

The idea has older relatives. Isabelle's Archive of Formal Proofs is kept working with each Isabelle release, and Lean's Reservoir
builds its packages with new versions of Lean. The Archive takes only entries with every proof done. For Rattle, rattlebell's
platform checks each version for each Rattle version and for the combinations of versions below it, and an install takes only a
combination that passed, which rat doesn't do. rattlery takes packages that it marks as partly proved, and logs its own check of
them. All of these hold packages of one language. We know of no other registry that also takes ordinary Rust crates, proved whole
or in part, and says function by function what is open.

## Who sent what

`assets/people.json` says whose each name is, and the front page shows the latest submitters from it. The file has no dates and no
versions, since those come from the shelves. The keeper writes it. It isn't under the signature: it proves nothing, and no client
reads it. A name that somebody chose for the den has no link, because the same name elsewhere can be another person's. The page
says submitter, since whoever sends a package didn't always write it.

## A second language

One den, one key and one signed list hold packages for Rattle and for Blood. Each language has its own names, so both can have a
`ferry`, and its own front page, which links to the other. `den.json` lists the Blood packages in `blood`, a key that an older
rat skips. So a den gives both or neither: whoever keeps it can't sign one half and forget the other, and `den check` has to
pass for all of it.

What is proved differs. Rattle proves a package's contracts, or it isn't proved. Blood proves some overflow and bounds checks
before the program runs and leaves the others to run time, where its `requires` and `ensures` are checked too. A package's page
says how many of each, function by function, and never calls that proved. We call a Blood package that the den has checked a drop.
The word says that it was checked, and not that all of it is proved.

**The checks run apart from the key.** Checking a Blood package runs its tests, which is somebody else's code. That happens in a
container with no network, which leaves `report.json` and `source.bundle`. rat takes in only those two. It works out again what
needs no compiler: the commit, plain files only, a license, the name and version, a number that fits a changed interface, and no
new permission that nobody approved. The rest of the report, such as how many tests passed, it has to believe. So a package that
broke out of its test run could lie about its own results. It couldn't change another package or sign anything.

**Blood needs no new client.** `blood pkg add` reads any Git repository and checks a hash. So the den keeps one repository for
each package, as plain files that any web server can hand out. A release is one commit with no parent. A new one adds its
objects, each a file of its own, and leaves the old ones as they are. Git then finds whatever it asks for. That matters because
Apple's Git can hang on a "not found" that comes compressed over HTTP/2.

**Counting again.** A newer Blood can prove more, or refuse a package. `rat den recount` puts what the same checks find in the
record of proofs: another report about the same files, or why there is none. The report that a release came with stays, and the
page shows the newest. What another prover finds goes in the same record with `rat den record`, under `blood:NAME`.

**A contract that goes away.** Blood checks `requires` and `ensures` while the program runs, so whoever takes one out takes out a
check, and no version number says so. A release that drops or changes one waits for `--approve contracts`, and its page names it.
More `ensures` is no breaking change. Another `requires` is one, because callers then have more to do.

Not built yet: running the new count by itself. The nightly job says when a newer Blood is out, and a person fetches it and starts
the count.

## The other two

Both came first and both work. This is what their public clients and documents said on 23 December 2026. "None found" means
that we searched them and found nothing; their servers may do more.

| | rat | rattlebell (`f0d855f`) | rattlery (`5ff1a09`) |
| --- | --- | --- | --- |
| Contracts decide the version | enforced | none found | shown, not enforced |
| Grants for each package | yes | none found | none found |
| Signatures | one key for the den, and a log of all its lists with every rat.lock as a witness | its docs: "a version carries no signature" | transparency log with witnesses |
| Theorems checked again after publishing | by the den's keeper, by you, and again later with the newest versions below | by the platform, for each Rattle version and each combination of versions below | yes, and logged |
| An install takes only versions that passed together | no, `rat audit` tells you | yes | none found |
| Packages proved only in part | Rust crates, with the functions that are open | with `--unsafe` | yes, marked so |
| Final verdict on a program | with Bazel, from the same lock | yes | not checked by us |
| On a Mac | builds and proves, tested on an Intel Mac | its docs: no run of `bell check` shown yet | "Intel Macs are not supported" |
| Registry | static files | a service | a service |
| Rust crates changed for Rattle | yes | none found | none found |
| Cargo can read it | the roxified shelf | it has an index in Cargo's form for its own packages | none found |
| Accounts and publishing with no pull request | yes | yes | yes |

rattlebell is ahead on the final verdict: `bell check` runs Rattle's whole verified build. `rat prove` stops at the theorems, and leaves the verdict to Bazel. rattlery works with Bazel too, through a
registry of Bazel modules.

rattlery's witnesses look at each new entry of its log before anybody uses it. rat's look afterwards: each signed list names the
hash of a log of all lists before it, and each rat.lock keeps the number and the hash of the list that its versions came from. A
den that shows two people two lists has to keep the two histories apart for ever, and the first person to run `rat update`,
`rat outdated` or `rat audit` with the other's lock file finds out. A build alone doesn't ask the den, and takes only files with the
hashes in the lock. That costs no server and nobody has to volunteer, but it catches a lie later than a witness who signs first.
`rat den history` reads every list again, and sees that nothing ever went.

## What it can't do

- A proof of a Rust crate is about the code as Rattle compiles it, where an overflow panics, `debug_assert!` runs and a panic ends
  the program. This crate is proved, and an ordinary release of it reads out of bounds, since `i + 1` wraps to 0:
  `pub fn get(s: &[u8], i: usize) -> u8 { if i + 1 > s.len() { return 0; } unsafe { *s.get_unchecked(i) } }`. The den said "proved"
  with no such limit until 23 December 2026. Now each record says whether the crate has unsafe code, and rat says what follows.
- `rat prove` checks theorems. Rattle's final verdict on an executable takes Bazel on Linux, because the prover image lacks
  the theorems of `std`.
- Bazel builds what the lock says. It doesn't look at `[grants]`, so CI has to run `rat lock --check`.
- The compiler that Bazel gets is a download, checked by its hash. Whoever wants to trust only its source can build
  Rattle and leave out the flag in `.bazelrc`.
- The comparison of contracts reads text. It doesn't prove that one contract implies another, so it calls some harmless
  changes breaking, such as a renamed parameter.
- Of the crates in Rattle's own repository, it can't read 11 of 1813, `core` among them. It refuses such a package.
- A stale mirror looks like a quiet den, unless this machine or rat.lock has seen a later list.
- A proof is trusted to whoever is named: the publisher, the den, or you. Rattle isn't hardened against hostile source.
- `rat test` proves nothing by itself, and a test in a package with unproved parts can pass with undefined behavior.
- A workspace's packages can't use two versions of one package, even if they are never built together.
- One Rattle version: the prover that rat was built with.
