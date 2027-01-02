# 8. Your own den

A den is a folder of files. Any web server can hold one, and so can a shared folder or a Git repository. A company can have one for its own packages.

## Start one

```console
$ mkdir -p den/index
$ export RAT_DEN=$PWD/den
$ export RAT_DEN_KEY=$(rat den keygen den.key)
```

`den.key` signs everything. Keep it off the server, out of the den's folder and out of Git. If somebody has it, they can sign a den of theirs as yours. If you lose it, you have to give everybody a new public key.

## Put something in

```console
$ rat new counter
Made counter. Try: cd counter && rat prove
$ cd counter
```

```toml rat.toml
[package]
name = "counter"
version = "0.1.0"
description = "Counts up"
license = "MIT"

[dependencies]
```

```console
$ echo "MIT License, Copyright 2026 A. Reader (the whole text goes here)" > LICENSE
$ rat publish --to ../den
Proving counter 0.1.0 and what it uses
counter 0.1.0 is in the den at ../den, proved
sha256 0f894d123c22a27305a9bb3aee650a9923570727d5923ad68ad31945e715d5d1
Commit it there and open a pull request. The den's keeper checks it again and signs.
$ cd ..
```

## The keeper's work

Somebody sends you a package. Before you sign:

```console
$ rat den check den
The den is sound, with 1 release
$ rat den prove den counter 0.1.0
Proved counter 0.1.0 here. Sign the den to say so.
```

`check` reads every file and sees that it is what the den says. With `--base OLD` it also sees that nothing changed or went since then, where `OLD` is a copy of what you published last. `prove` does the proof again on your machine, so you don't have to trust the author's word. The den then says “proved by the den”.

```console
$ rat den site den
Wrote 2 pages
$ rat den sign den --key den.key
Signed list 1 with 1 package and 0 Rust crates, by c11fc9de88a60bfff5545493658f79603f5fea5f844e4a6ffa498ca16d3b33c9
$ ls den
assets
by-hash
den.json
den.signed
index
index.html
p
pkg
```

`site` writes the pages for people. Upload the folder, and `den.signed` last: until that arrives, readers see the old den, whole.

### Reading the catalog

`rat den site` also writes `assets/units.json`. Signing assigns it the final list number and puts its SHA-256 in `den.json` as `units`. Upload the catalog and its copy under `by-hash/` before the signed list. Older lists may have no catalog.
When the shelf has unsigned changes, `rat den check` reports them and defers only the catalog check. Run it again after signing to verify both the digest and the contents of the catalog before uploading.

Read and verify `den.signed` first. Hash the exact catalog bytes before parsing, require format `den-units-1` and compare `list` with the signed serial. On a mismatch keep the previous verified catalog. Each row names the newest usable release of a scute, crate, roxie, drop, moxie or script. A copy above revision 1 has a numeric `revision` field separate from `version`. A fully yanked unit remains visible as `part`. Times are Unix seconds. A null `checked` means there is no dated check for that version. Treat descriptions and notes as plain text and resolve page paths against the Den origin.

## Keep proving

A proof is about exact versions. When a package below gets a new release, new projects get that one, and nobody has proved the pair yet. So prove the den again from time to time, and after every new release:

```console
$ rat den reprove den
Proving 1 release from nothing
✓ counter 0.1.0 with Rattle 3237c1496
1 release checked: 1 proved, 0 failed, 0 without an answer. Sign the den to say so.
```

It proves each release from nothing, with the newest versions that it accepts, and writes the result down in `assets/proofs.json`. Then run `site` and `sign` as before. The package's page now has the date, and your front page a part about Continuous Proving.

If a release fails, its page says so, and `rat audit` tells the projects that use it. That stays in the record even after a later run passes. A failure means that there is no proof with those versions, and not that the code is wrong. The author can publish a release that is proved again, or one that no longer accepts the new version.

## For `cargo rattle` too

The Rattle Foundation has a package command of its own, `cargo rattle`, with another format. A den can serve that as well:

```console
$ rat den index den counter --url https://den.example.com --owner 1000001=you
Listed counter 0.1.0
Now `rat den site`, which tells how to use the index, and `rat den check`
$ rat den site den
Wrote 3 pages
$ rat den check den
The den is sound, with 1 release
```

This makes the folder `rattle-index`, with an archive for each release that you list. `--owner` is the number and name of your GitHub account, which that format asks for. List only what `cargo rattle prove` accepts. It proves a package's tests too, so try `rat test --prove` first. Then anybody can write `cargo rattle add counter --index https://den.example.com/rattle-index/`. If a package needs others, `cargo rattle update` with the same `--index` adds those.

Two things don't come along. `cargo rattle` doesn't check the den's signature, only the hash of each archive in the index. And it doesn't ask before a package may do IO.

## Use it

A project says which den it trusts in its `rat.toml`:

```toml
[den]
url = "https://den.example.com"
key = "..."                       # the public key
```

Or set `RAT_DEN` and `RAT_DEN_KEY`, as this chapter does.

```console
$ rat new app --bin
Made app. Try: cd app && rat run
$ cd app
$ rat add counter
+ counter 0.1.0
$ rat audit
counter 0.1.0  proved by the den with Rattle 3237c1496
```

## Why nobody has to trust the server

The signature is over one list, and that has the hash of everything else. So whoever runs the server, or a mirror, can't change a release without rat noticing.

A server could still show an old den, or show two people two different ones. Each list therefore has a number and names the one before it. rat remembers the last one that it saw, and `rat.lock` has it too. When you work with somebody else's `rat.lock`, the two of you compare notes without knowing it. If the den told you different stories, it can't get them back together.

```console
$ rat den history
1  2026-12-23  6abb681b4c9246f622ba9c38679d47c9b6dca76079026e3ff8472bccdc42a567  1 package, 0 Rust crates

Each list keeps all that the one before it had. If somebody sees another hash for one of these numbers, the den lied to one of you.
```

That reads every list that the den ever signed, and sees that nothing in them went away.

Next: [a real example](9-zlib.md).
