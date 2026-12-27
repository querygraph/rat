# 4. Version numbers from contracts

A version number is a promise about change. With most package managers the author decides whether a change breaks anybody, and is sometimes wrong. A Rattle package says what it promises, so rat can compare two releases and work the number out.

You need a release to compare with. This makes a den of your own in a folder, to practice in. [Chapter 8](8-your-own-den.md) explains it.

```console
$ mkdir -p den/index
$ export RAT_DEN=$PWD/den
$ export RAT_DEN_KEY=$(rat den keygen den.key)
```

`keygen` puts a secret key in `den.key`, and prints the public one that goes with it. rat needs that to believe this den.

## A first release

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
$ rat den sign ../den --key ../den.key
Signed list 1 with 1 package and 0 Rust crates, by fc9a07853b8663fe468667f29a47546e58a04f1c434d5782aef52e84213689fa
```

## Something new

Add a function, and leave the old one alone:

```rattle src/lib.rt
/// The next number, if there is one.
#[total]
pub fn next(n: u8) -> u8
    requires { n < 255 }
    ensures { result ≡ n + 1 }
{
    n + 1
}

/// The number after that.
#[total]
pub fn after_next(n: u8) -> u8
    requires { n < 254 }
    ensures { result ≡ n + 2 }
{
    n + 2
}
```

```console
$ rat diff
adds    after_next: a new fn
Since 0.1.0, these need at least 0.1.1
$ rat bump
adds    after_next: a new fn
0.1.0 → 0.1.1
```

Nobody who used `next` notices, so that is a small step.

## A promise that changed

Now let `next` accept 255 as well, and start again from 0:

```rattle src/lib.rt
/// The next number, and 0 after 255.
#[total]
pub fn next(n: u8) -> u8
    ensures { result ≡ (n + 1) % 256 }
{
    n.wrapping_add(1)
}

/// The number after that.
#[total]
pub fn after_next(n: u8) -> u8
    requires { n < 254 }
    ensures { result ≡ n + 2 }
{
    n + 2
}
```

```console
$ rat diff
breaks  next: `ensures` changed: { result ≡ n + 1 } became { result ≡ ( n + 1 ) % 256 }
adds    after_next: a new fn
adds    next: `requires` is gone, so more callers fit
Since 0.1.0, these need at least 0.2.0
$ rat bump
breaks  next: `ensures` changed: { result ≡ n + 1 } became { result ≡ ( n + 1 ) % 256 }
adds    after_next: a new fn
adds    next: `requires` is gone, so more callers fit
0.1.0 → 0.2.0
$ rat prove
✓ counter 0.2.0
Every proof checks, against these exact versions, in 6.3 s
```

It does the same as before for every number that was allowed. But somebody's proof may use the words `result ≡ n + 1`, and that proof could stop checking. So this is a breaking change.

rat compares the text of contracts. It doesn't prove that one implies another. When it can't tell, it says that a change breaks something, so sometimes a harmless change costs you a bigger number. The other mistake would cost somebody else a broken proof.

## What counts as what

| Change | Step | From 1.4.2 | From 0.1.0 |
|---|---|---|---|
| A stronger `requires`, a changed `ensures`, something public gone | breaking | 2.0.0 | 0.2.0 |
| Something new | feature | 1.5.0 | 0.1.1 |
| Proofs, private code, comments | patch | 1.4.3 | 0.1.1 |

`rat bump` looks at how far you have come since the last release, and not since the last bump. So a second one changes nothing until the changes ask for more.

`rat publish` does the same comparison and refuses a number that is too small. You can always choose a larger one.

`rat diff NAME OLD NEW` compares two releases of any package in the den. Read it before you update something that matters.

For a change under review, use `rat pack` on the version the reviewer approved. Keep the archive outside the project,
since a second pack of the same version replaces it. In the proposed checkout, run
`rat diff --against /path/to/reviewed.tar.gz`. The two packages must have the same name. Their versions can be the same.
This compares the interface and the requirements on other packages without asking the den.
Also read `git diff` for changes to capabilities in `rat.toml`, proof files and function bodies.
A successful command
can still report changes. With `--json`, read the findings before accepting the change.

Next: [publishing a scute](5-publishing.md).
