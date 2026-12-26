# 5. Publishing a scute

A published release can't be changed or taken back, because other people's proofs stand on it. So try it in a den of your own first. This chapter does that.

```console
$ mkdir -p den/index
$ export RAT_DEN=$PWD/den
$ export RAT_DEN_KEY=$(rat den keygen den.key)
$ rat new counter
Made counter. Try: cd counter && rat prove
$ cd counter
```

## What a package needs

Try it as it is:

```console
$ rat publish --to ../den
error: `description` and `license` in rat.toml have to say something
```

rat wants to know what the package is and under which license. Say so in `rat.toml`:

```toml rat.toml
[package]
name = "counter"
version = "0.1.0"
description = "Counts up"
license = "MIT"

[dependencies]
```

```console
$ rat publish --to ../den
error: there is no LICENSE file
```

The license has to be there in full too, so that everybody who gets the package gets it:

```console
$ echo "MIT License, Copyright 2026 A. Reader (the whole text goes here)" > LICENSE
$ rat publish --to ../den
Proving counter 0.1.0 and what it uses
counter 0.1.0 is in the den at ../den, proved
sha256 0f894d123c22a27305a9bb3aee650a9923570727d5923ad68ad31945e715d5d1
Commit it there and open a pull request. The den's keeper checks it again and signs.
```

rat proved the package before it took it. What it put in the den is an archive with your sources, specs and proofs, and an entry that says what the package may do.

```console
$ rat pack
counter/.rat/counter-0.1.0.tar.gz
sha256 0f894d123c22a27305a9bb3aee650a9923570727d5923ad68ad31945e715d5d1
```

`rat pack` makes the same archive without publishing it, if you want to look inside.

## Names

A name has small letters, digits and `_`. It is the name of a Rattle crate too, so it can't be a word that Rattle keeps for itself, such as `std`, `native` or `lemmas`. The first to publish a name keeps it.

## If something was wrong

A release stays. Publish a better one, and have the keeper of the den *yank* the old one:

```console
$ rat den yank ../den counter 0.1.0 "Counts wrong on Mondays"
Yanked counter 0.1.0. Sign the den to say so.
$ rat den sign ../den --key ../den.key
Signed list 1 with 1 package and 0 Rust crates, by 572924c10f79623466424479dd60e2e76f69eed8c9ad0992c3761c861a3678b6
```

New projects no longer get it. A project that has it in `rat.lock` can still build, and `rat audit` tells it why it should move.

## The public den

Log in at [publish.rattle.fast](https://publish.rattle.fast) with GitHub or Google and make a token. Then:

```sh
rat login
rat publish
```

`rat login` asks for the token and keeps it on this machine, in a file that only you can read. `rat logout` forgets it. A token can be limited to some packages, and it expires. If one gets lost, revoke it on your account's page.

`rat publish` proves the package and sends it. In a [workspace](7-bazel-and-ci.md), it does that for each library that the den doesn't have yet. If the den takes no more from you that day, `rat publish` goes on from there the next day. A new name belongs to your account from then on, and goes back if its first release is refused.

You need rat 0.2.0 or newer, and Docker. If your package has only Bazel files, start with `rat init`, which writes a `rat.toml`.

The den proves the package again. A keeper reads your first one, and there is one keeper, so that can take some days. What you publish after that goes in by itself if it passes every check, normally within the hour. Some releases still [wait for the keeper](https://github.com/querygraph/den#what-a-keeper-reads), such as one that does IO for the first time. Your account's page says how far it is, and why if it was refused.

[den.rattle.fast](https://den.rattle.fast) also takes packages by pull request. Fork [querygraph/den](https://github.com/querygraph/den) and clone it beside your package. Then publish to it as you did here:

```sh
rat publish --to ../den
```

For a new name, add a file that says which GitHub account owns it. rat prints the command for that, and the [den's README](https://github.com/querygraph/den#readme) has the rules. GitHub then checks the pull request and proves the package again. The rest is the same.

Next: [Rust crates in Rattle projects](6-rust-crates.md).
