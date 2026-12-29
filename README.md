![A rat flies over Basel with a parcel for Bazel, while a rattlesnake, a robot, a man and an alien look on](cover/rat-headboard.png)

# rat

A package manager for [Rattle](https://github.com/anthropics/rattle), and the tools to run its registry, the den.

To install it, you need Rust, Git and Docker:

```sh
cargo install --git https://github.com/querygraph/rat
```

Without Rust, take a ready-built program from the [releases](https://github.com/querygraph/rat/releases) after 0.3.0. There is one for
Macs with an Apple chip, one for Macs with an Intel processor, and one for Linux on x64:

```sh
shasum -a 256 --ignore-missing -c SHA256SUMS                     # is it whole?
gh attestation verify rat-*.tar.gz --repo querygraph/rat         # did GitHub build it from this repository?
tar -xzf rat-*.tar.gz && mv rat-*/rat ~/.local/bin/              # or another folder in your PATH
```

On a Mac, a browser marks what it downloads, and macOS then refuses a program that Apple doesn't know. `curl -LO` leaves no mark.

```
rat new hello --bin && cd hello
rat run                 # compile and run
rat run --with FILE     # the same, with a copy of a file beside the program
rat test                # run its tests
rat prove               # check the proofs of this project and of all that it uses
rat prove --only NAME   # while you work: check just some functions, which is no proof
rat add NAME            # use a package from the den
rat map 'NAME.*'        # what it offers, with contracts; `rat show` has the details
rat add NAME --rox      # use a Rust crate that the den has proved or checked, or that Rox changed for Rattle
rat outdated            # what is newer, and who or what holds each release back
rat clean               # free the disk that old proofs take
```

`rat completions zsh` writes completions for zsh, and for other shells by their names.

[The Rat Guide](guide/README.md) takes you through all of it, one short chapter at a time.

The first build downloads a pinned prover of 158 MB, which unpacks to 1.4 GB. Rattle compiles
for x86-64 Linux only, so programs run in rat's container, on a Mac too. A program there sees only the files that you copy in.

A Rattle package is called a *scute*. [DESIGN.md](DESIGN.md) says why rat works as it does, and what it can't do.

## What is different

- **Contracts decide version numbers.** `rat publish` compares what a package requires and ensures with its last release,
  and refuses a number that is too small. `rat bump` sets the right one, and `rat diff` shows why.
- **You grant what a package may do.** A package that can do IO, call foreign code, assume axioms or skip proofs is
  refused until rat.toml says so, however deep in the tree it is.
- **One signature covers the den.** It is static files, so any host or folder can hold it. A mirror can't change a
  release, and rat notices if a den goes back in time or rewrites a release. Every rat.lock is a witness: it names the den's list
  that it came from, and a den can't show its readers two histories without some lock file giving it away.
- **Proofs are checked against the exact versions in rat.lock**, not against the ones the author had.

`rat prove` means that Rattle accepts every theorem of these packages. For a verified executable, use Bazel.

## Scripts in the den

A script is a single source file with its own name, version and dialect.
The first dialect, `rats`, is the subset of Rust used with Rattle.
Look up a script and read its source like this:

```sh
rat search --dialect rats
rat info script:lean_checks
rat script lean_checks@0.1.0 --dialect rats
rat script lean_checks@0.1.0 --json
```

`rat script` writes the exact bytes to stdout. Use `-o FILE` to create a new
file. Neither form executes the script. The signed index covers the dialect
label and the source digest. The label by itself makes no proof claim.
An unknown dialect fails the request.

The keeper can add a self-contained UTF-8 `.rs` file of up to 1 MiB.
The file must work without a Cargo dependency header.

```sh
rat den script den proof_set.rs --name proof_set --version 0.1.0 \
  --dialect rats --license Apache-2.0 --about "Match requested and proved names"
rat den sign den --key KEY
rat den check den
```

Use `rat den yank den script:proof_set 0.1.0 "reason"` to retire a release.
The name alone selects a live version. An exact version still identifies
the original bytes, with a warning if it was yanked.

## Tests

`rat test` compiles a package with its `#[test]` functions and runs each in a process of its own, in the container, as a user who
can't touch the prover. `rat test WORD` runs those with WORD in their names. `#[should_panic]`, `#[ignore]` and tests with `io`
clauses work as in Rattle's own runner, whose harness this is. A test takes 60 seconds at most, or what `--timeout` says.

Tests are code with contracts too. `rat test --prove` also proves them, as Rattle's build does. `rat prove` leaves them out.

A package that only tests need goes under `[dev-dependencies]`: `rat add --dev NAME`. Those who use your package never get it.

## Workspaces

Packages that belong together can share one rat.lock and one set of grants:

```
rat new work --workspace && cd work
rat new shapes && rat new app --bin
rat add -p app shapes   # a package here needs no path
rat test                # all of them, or one with -p NAME, or the one whose folder you are in
rat publish --to ../den # each library that the den doesn't have yet, in order
```

The rat.toml at the top lists the packages, and holds `[grants]`, `[policy]` and `[den]` for all:

```toml
[workspace]
members = ["shapes", "app", "tools/*"]
```

If the folder at the top is a package too, put `[workspace]` in its `rat.toml` beside `[package]`. Then `rat publish` there sends the whole repository.

## For programs

Most commands have `--json`. It prints one document, and its `format` names the form: `rat-prove-1`, `rat-test-1`, `rat-audit-1` and so on.
Within a form, keys may be added, and none goes or changes its meaning.

```
rat prove --json   # each package, whether it is proved, and the places where a proof fails: file, line and open goals
rat audit --json   # each release in rat.lock: yanked or not, what it may do, and a hash that is wrong
```

`prove`, `test`, `audit` and `--check` end with 0 if all is good, with 1 if the answer is that something isn't, and with 2 if there is no answer,
such as when Docker isn't running or a proof ran out of time. A yanked release doesn't make `audit` fail, only a wrong hash does.

## Bazel

Rattle's own rules are for Bazel. `rat bazel` sets a project up for them once:

```
rat bazel
bazel build //:app      # x86-64 Linux with AVX2, 16 GB of memory
```

Bazel then reads `rat.lock` by itself. It downloads the archives that the lock names, checks their hashes, and builds
every package with `rattle_library`. So `rat add` is all that a new dependency takes, there is no second list to keep, and
a build machine doesn't need rat. In your own rules, use

```starlark
load("@scutes//:defs.bzl", "DEPS")      # all that rat.toml lists, with std
deps = ["@scutes//:counter"]            # or one of them
```

A new package that has tests gets a `rattle_test` too, so `bazel test //:app_test` runs them. In a workspace each package has its own
BUILD.bazel, and loads `@scutes//NAME:defs.bzl`.

It also gets Rattle's compiler, which takes hours to build from source: the same one that `rat prove` uses. The first build checks
Rattle's logic and library: 13 minutes on a GitHub runner with 4 cores. A project that has Rattle in its MODULE.bazel keeps its own, and
`--rattle PATH` uses a checkout. In CI, run `rat lock --check` and `rat bazel --check` too: Bazel doesn't read `[grants]`.

## rat.toml

```toml
[package]
name = "app"
version = "0.1.0"
description = "What it is"
license = "Apache-2.0"

[dependencies]
counter = "1.2"
near = { path = "../near" }
other = { git = "https://example.com/other", rev = "<a whole commit id>" }
slab = { rox = "=0.4.12" }

[dev-dependencies]
sample = "0.3"

[grants]
counter = ["io"]
"rox:slab" = ["io", "unproved"]
```

`[package]` can also have `root`, `axioms`, `unproved`, and `env = { KEY = "value" }` for what `env!` finds.
With `profile = "app.profile"`, release builds follow a file that says what ran most when the program was last measured. No proof depends on it.

Commit rat.lock. Use `rat lock --check` in CI.

## Publish

Log in at [publish.rattle.fast](https://publish.rattle.fast) with GitHub or Google and make a token. Then:

```sh
rat login     # once, and paste the token
rat publish   # prove the package and send it
```

It gets into den.rattle.fast once it's proved again and a keeper has read it. [querygraph/den](https://github.com/querygraph/den) has the
rules, and takes pull requests too.

A den is a folder, usually a Git repository. `rat publish --to ../den` checks and proves a package and adds it there. Open
a pull request with the result. The keeper of a den runs:

```
rat den check den --base OLD    # every file is sound, and nothing published has changed
rat den prove den NAME VERSION  # prove it again, in the den's name
rat den site den                # the pages
rat den sign den --key KEY      # KEY stays out of the folder
```

Then upload the folder, with `den.signed` last.

### Continuous Proving

CI tests it. CD ships it. CP keeps proving it. A den also takes Rust crates that are proved only in part, and says what is still
open. And it proves again what is proved, since a new prover or a new version below can end a proof:

```
rat den reprove den             # every release that says it's proved, from nothing, with the newest versions below it
rat den record den RESULTS      # what another prover found, as JSON
```

The results go in the den's signed record, with their dates. A failure stays there and shows on the package's page. `rat audit`
tells a project if a release that it uses isn't proved any more. den.rattle.fast does this for its scutes. Its crates have the
proof or the reports that they came with.

The Rattle Foundation's `cargo rattle` can use a den's packages too. `rat den index den NAME` lists one in `rattle-index/`, in the
[format](https://github.com/rattle-foundation/rattle/blob/main/rfcs/0000-package-index.md) that it reads:

```sh
cargo rattle add zlib --index https://den.rattle.fast/rattle-index/
cargo rattle update --index https://den.rattle.fast/rattle-index/     # adds what zlib needs
```

`cargo rattle prove` asks for more than rat does: the package's own tests have to be proved too, and no axioms or unproved modules
are let in. List only what it accepts. It checks each archive against the hash in the index, but no den's signature, and it
knows nothing of grants.

### Projects in several languages

`rat claims check PROJECT --out DIR` answers the claims that a `rox.toml` lists about functions in Rust, Blood, C++ and OxCaml, and keeps the evidence. After a change it asks again only about what the change touches. `rat claims replay` makes the evidence again and compares. [How to set it up](tests/claims/ENGINES.md).

### Blood

A den can keep packages for [Blood](https://blood.fast/) beside those for Rattle, under the same signature. `den blood` takes in a
release that a container checked, and then `site`, `sign` and `check` work as for the rest:

```console
$ rat den blood den checked/ferry
$ rat search ferry
ferry 0.1.0  Who gets a seat, proved
blood:ferry 0.1.0  Who gets a seat
$ rat info blood:ferry
```

`info` has the line for `blood pkg add`, which installs it. Most Blood packages are proved only in part, and their pages say how
many safety checks Blood proved and how many are left to run time. The public den opens with its Blood packages at
[den.blood.fast](https://den.blood.fast/).

### OCaml

A den can also keep what [Vox](https://querygraph.github.io/vox/) proved about OCaml packages, for the OxCaml compiler. We call such a
package a voxie, and it may be proved only in part. Vox checks it in a container, and `den opam` takes in what comes out:

```console
$ rat den opam den checked/tally --repository opam-repository --repository oxcaml-repository
$ rat info vox:tally --functions
tally 1.0 with vox 0.8.0, for 5.4.0+ox (oxcaml-compiler 5.4.0-ox9): 2 functions, 1 proved, 1 unknown
  proved   limit  src/a.ml:3
           given: requires small
  unknown  read  src/a.ml:9
           Vox can't read functors
```

The two repositories tell rat whose name `tally` is. It needs both, and refuses to go on with one. A new name that looks much like
one of theirs needs `--approve name`, and one that looks much like a package in the den is refused.

- **A package that opam or OxCaml's repository has** stays there. The den adds only the report, under the hashes of all that opam
  builds from, patches included.
- **One that was first published in the den** comes from `https://den.rattle.fast/opam/new`, an ordinary repository for opam.
- **A copy with changes** comes from `https://den.rattle.fast/opam/vox`, and its version says so: `1.2.3+vox`. A project gets
  one only if it added that repository.

In a project, `rat opam` adds the den to the opam switch in use and says what is proved about the packages that it has, and
`--copies` adds the changed copies. `rat opam --remove` goes back. opam checks no den's signature. `rat opam --check` does, for CI.
It fails if

- a package was built from other files than the den's report is about, or only has the name of one,
- the den has no report about the compiler that the switch has. `ocaml-variants.5.4.0+ox` goes with several builds of
  `oxcaml-compiler`, and both have to be the same. rat goes by their versions, so it doesn't see a compiler that somebody pinned to
  sources of their own,
- opam applies other patches on this system than it did where the package was checked,
- the den took the release back, or a later Vox doesn't accept it for this compiler,
- opam's copy of the den's repository has a file that the den didn't sign.

For a package that the den serves itself, it compares the whole `opam` file: dependencies, commands and all. For one from opam's own
repository it can compare only what the package is built from: the archive, the files beside it and which of them are patches.
Nobody signs the rest there. It says so too, without failing, if a package below has another version than the report is about.

A project in OCaml can name its own den in a `rat.toml` that has only a `[den]` table. If that is a folder, rat takes it for a copy of
the public den, to try something out, and holds a switch's repositories of the public den against it.

The verdicts hold for OxCaml and not for stock OCaml. The public den has no OCaml packages yet.

## Roxies

A roxie is a copy of a Rust crate, changed by [Rox](https://github.com/querygraph/rox) or by hand so that Rattle can read more of it. That alone doesn't make it proved.
`rat den rox DEN COPY --report REPORT`
puts such a copy in the den, with the original's checksum and a list of what changed. rat gets the original and refuses a copy
that lacks a public item, impl or macro call without saying so, and one that says so until you have read what is gone and give `--smaller`. If Rox finds nothing to change, `rat den rox DEN NAME@VERSION
--report REPORT` takes the author's own archive, and the den says "as published". Some crates are for Cargo only, because Rattle
can't compile all of Rust yet. The den says which.

In an ordinary Cargo project or workspace, one command puts them to use:

```
rat cargo              # and `rat cargo --remove` goes back
cargo build
```

It finds the exact versions in Cargo.lock that the den has, and says for each what changed, what is proved and what isn't. It
writes .cargo/config.toml and no Cargo.toml. Then it holds the checksums in Cargo.lock against the list that the den signed,
which Cargo can't do. In CI, `rat cargo --check` does that again. `--json` says all this for programs. By hand, the same is:

```toml
# .cargo/config.toml
[registries.den]
index = "sparse+https://den.rattle.fast/rox/"

# Cargo.toml
[patch.crates-io]
slab = { registry = "den", version = "=0.4.12" }
```

A published copy never changes. `rat den rox DEN COPY --revise WHY` puts a better copy of the same version beside it, as revision 2,
on a registry of its own at `rox/r2/`. `rat cargo` takes the newest. A Rattle project keeps the copy in its rat.lock until
`rat update rox:NAME`.

`rat cargo --prove` does the den's proofs again on your own machine, for the crates that your project uses, with its features. Then you
don't have to trust the den about them.

**What a proof means for Cargo.** Rattle proves code in which an overflow panics, `debug_assert!` runs, and a panic ends the program.
A Cargo release does none of these, and a debug build unwinds. A crate with no `unsafe` code is kept from undefined behavior by
rustc in any build. For one that has some, the proof counts only for a profile with `overflow-checks = true`,
`debug-assertions = true` and `panic = "abort"`. `rat cargo` and the den's pages say which crates those are.

## Test

```
cargo test
tests/mac.sh                                                     # all of rat's own checks on a Mac, with no Docker
tests/bazel.sh target/release/rat /tmp/try                       # needs Linux and Bazel
cargo test --test prover -- --ignored                            # needs Docker, crates.io and ROXIFIED_SLAB
RATTLE_HOME=../rattle/rattle cargo test upstream -- --ignored    # reads every crate in a Rattle checkout
```

Apache-2.0. rat uses den.rattle.fast. For another den, set `RAT_DEN` and `RAT_DEN_KEY`.
