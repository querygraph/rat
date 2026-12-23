<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo/rat-on-dark.svg">
  <img src="assets/logo/rat-on-light.svg" alt="A rat that holds a scute" width="140" height="140">
</picture>

# rat

A package manager for [Rattle](https://github.com/anthropics/rattle), and the tools to run its registry, the den.

```
rat new hello --bin && cd hello
rat run                 # compile and run
rat prove               # check the proofs of this project and of all that it uses
rat add NAME            # use a package from the den
rat add NAME --rox      # use a Rust crate that Rox changed so that Rattle can check it
```

It needs Docker and Git. The first build downloads a pinned prover of 158 MB, which unpacks to 1.4 GB. Rattle compiles
for x86-64 Linux only, so programs run in rat's container, on a Mac too.

A Rattle package is called a *scute*. [DESIGN.md](DESIGN.md) says why rat works as it does, and what it can't do.

## What is different

- **Contracts decide version numbers.** `rat publish` compares what a package requires and ensures with its last release,
  and refuses a number that is too small. `rat bump` sets the right one, and `rat diff` shows why.
- **You grant what a package may do.** A package that can do IO, call foreign code, assume axioms or skip proofs is
  refused until rat.toml says so, however deep in the tree it is.
- **One signature covers the den.** It is static files, so any host or folder can hold it. A mirror can't change a
  release, and rat notices if a den goes back in time or rewrites a release that this machine has seen.
- **Proofs are checked against the exact versions in rat.lock**, not against the ones the author had.

`rat prove` means that Rattle accepts every theorem of these packages. For a verified executable, use Bazel.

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

[grants]
counter = ["io"]
"rox:slab" = ["io", "unproved"]
```

Commit rat.lock. Use `rat lock --check` in CI.

## Publish

A den is a folder, usually a Git repository. `rat publish --to ../den` checks and proves a package and adds it there. Open
a pull request with the result. The keeper runs:

```
rat den check den --base OLD    # every file is sound, and nothing published has changed
rat den prove den NAME VERSION  # prove it again, in the den's name
rat den site den                # the pages
rat den sign den --key KEY      # KEY stays out of the folder
```

Then upload the folder, with `den.signed` last.

## Roxified crates

[Rox](https://github.com/querygraph/rox) rewrites a Rust crate that Rattle can't check. `rat den rox DEN COPY --report REPORT`
puts such a copy in the den, with the original's checksum and a list of what changed. rat gets the original and refuses a copy
that lacks a public item, impl or macro call without saying so. If Rox finds nothing to change, `rat den rox DEN NAME@VERSION
--report REPORT` takes the author's own archive, and the den says "as published". Some crates are for Cargo only, because Rattle
can't compile all of Rust yet. The den says which.

In an ordinary Cargo project or workspace, one command puts them to use:

```
rat cargo              # and `rat cargo --remove` goes back
cargo build
```

It finds the exact versions in Cargo.lock that the den has, and says for each what changed, what is proved and what isn't. It
writes .cargo/config.toml and no Cargo.toml. Then it holds the checksums in Cargo.lock against the list that the den signed,
which Cargo can't do. In CI, `rat cargo --check` does that again. By hand, the same is:

```toml
# .cargo/config.toml
[registries.den]
index = "sparse+https://den.rattle.fast/rox/"

# Cargo.toml
[patch.crates-io]
slab = { registry = "den", version = "=0.4.12" }
```

## Test

```
cargo test
tests/bazel.sh target/release/rat /tmp/try                       # needs Linux and Bazel
cargo test --test prover -- --ignored                            # needs Docker, crates.io and ROXIFIED_SLAB
RATTLE_HOME=../rattle/rattle cargo test upstream -- --ignored    # reads every crate in a Rattle checkout
```

Apache-2.0. rat uses den.rattle.fast. For another den, set `RAT_DEN` and `RAT_DEN_KEY`.
