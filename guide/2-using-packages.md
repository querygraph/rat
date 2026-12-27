# 2. Using other people's code

In this chapter you use a package from a folder and one from the den, decide what each may do, and see what rat writes down about them.

You need the `counter` of [chapter 1](1-first-package.md). This makes it again, with a program beside it:

```console
$ rat new counter
Made counter. Try: cd counter && rat prove
$ rat new app --bin
Made app. Try: cd app && rat run
$ cd app
```

## A package from a folder

```console
$ rat add counter --path ../counter
+ counter 0.1.0
$ rat tree
app 0.1.0
└─ counter 0.1.0
```

In source code a package has the name that you added it by.

```rattle src/main.rt
#[unconfined]
fn main() {
    println!("After 41 comes {}", counter::next(41));
}
```

```console
$ rat run
After 41 comes 42
```

`next` wants a number below 255, and 41 is. Rattle checks that when it proves `app`, for each call. So a caller that forgets fails to prove, and doesn't fail on the day that somebody sends a 255.

## A package from the den

The [den](https://den.rattle.fast) is the registry. It has Rattle packages, called scutes, and Rust crates. The name of a crate starts with `rox:` there, so that nobody takes one for a scute.

```console
$ rat search adler
zlib_checksum 0.1.0  The Adler-32 checksum, for zlib. From Rattle's examples, repackaged for rat
rox:adler 1.0.2  A simple clean-room implementation of the Adler-32 checksum
rox:adler2 2.0.1  A simple clean-room implementation of the Adler-32 checksum
rox:adler32 1.2.0  Minimal Adler32 implementation for Rust.
rox:simd-adler32 0.3.10  A SIMD-accelerated Adler-32 hash algorithm implementation.
$ rat info rox:adler2
adler2 2.0.1, as published on crates.io
  A simple clean-room implementation of the Adler-32 checksum
  original on crates.io: sha256 320119579fcad9c21884f5c4861d16174d0e06250625266f50fe6898340abefa
  with features [default, std] or [], and proved
```

“As published” means that this is the author's own archive from crates.io, byte for byte. Others are copies that [Rox](https://github.com/querygraph/rox) changed so that Rattle can read them, and `rat info` lists each change.

“Proved” means that Rattle proved the crate's code free of undefined behavior, with the features that it lists. It doesn't mean that the checksum is the right one: a Rust crate has no contracts that would say so. And it is about the code as Rattle compiles it, which is what you get here. Cargo compiles it with other settings, and [chapter 6](6-rust-crates.md) says when that matters.

`rat info rox:NAME --functions` goes through the functions of a crate that Rox read, and says of each what is proved, what isn't and why. It takes `rox:NAME@VERSION` too. With `--json` it prints the form `verdicts-1`, for an editor or another program.

## See what it offers

`rat map` lists what a package offers to others, with a pattern for the names. `rat show` has the details of one function:

```console
$ rat map 'counter.*'
counter 0.1.0, path:../counter, no proof here yet
  fn counter::next(n: u8) -> u8  [total, requires, ensures]
$ rat show counter::next
fn counter::next(n: u8) -> u8
    requires { n < 255 }
    ensures { result ≡ n + 1 }

  The next number, if there is one.

Marked: total
From: counter 0.1.0, path:../counter, src/lib.rt:3
Proof: no proof here yet
```

Both read the sources of the packages that your project uses, so you see the contracts of the very versions that you have. With `--json` they say it for programs. They read the source as it stands, so they can't see what a macro would write.

## Say what it may do

```console
$ rat add rox:adler2
error: rat.toml is unchanged: some packages want more than this project grants.
  rox:adler2 2.0.1 wants io: rat grant rox:adler2 io

  io: it may do any IO. foreign: it calls code that no proof covers. axioms: its proofs assume something.
  unproved: nobody has shown that its proofs check.
```

rat changed nothing, because `adler2` wants something that you didn't allow. There are four such things:

| | What it means |
|---|---|
| `io` | It may read and write files, use the network, or do any other IO |
| `foreign` | It calls code that no proof covers, such as C |
| `axioms` | Its proofs assume something without proof |
| `unproved` | Nobody has shown that its proofs check |

A Rust crate has no way to say that it does no IO, so nearly every one asks for `io`. For a crate that computes a checksum you might look at its source before you say yes. This one is short. Its only IO is one function that reads from a reader that you hand it.

```console
$ rat add rox:adler2 --grant io
+ rox:adler2 2.0.1
$ rat tree
app 0.1.0
├─ rox:adler2 2.0.1  [io]
└─ counter 0.1.0
```

The grant is now in your `rat.toml`, where a reviewer sees it:

```console
$ cat rat.toml
[package]
name = "app"
version = "0.1.0"
description = ""
license = ""

[dependencies]
counter = { path = "../counter" }
adler2 = { rox = "=2.0.1" }

[grants]
"rox:adler2" = ["io"]
```

If a later version of `adler2` wants more, `rat update` stops and asks again.

```rattle src/main.rt
#[unconfined]
fn main() {
    println!("After 41 comes {}", counter::next(41));
    println!("The checksum is {}", adler2::adler32_slice(b"Wikipedia"));
}
```

```console
$ rat run
After 41 comes 42
The checksum is 300286872
$ rat prove
✓ rox:adler2 2.0.1
✓ counter 0.1.0
✓ app 0.1.0
Every proof checks, against these exact versions, in 17.8 s
```

## What rat writes down

`rat.lock` has the exact version of each package and the hash of its files. Commit it. Then everybody who builds your program builds the same one, and in CI this fails if it is out of date:

```console
$ rat lock --check
rat.lock is up to date, with 2 packages
```

It also has the number of the den's list that you last saw. If somebody showed you an older den later, or another one, rat would notice.

```console
$ rat audit
counter 0.1.0  no proof on record, from path:../counter
rox:adler2 2.0.1  proved by the publisher with Rattle 3237c1496  may use: io
```

That is each package that you use, with who proved it and what it may do. If its author has withdrawn a release, it says so here.

## Newer versions

```console
$ rat outdated
The 1 package from the den is the newest
$ rat update
No version changed
```

rat waits until a release is 72 hours old before it picks it. Most stolen accounts and bad releases are found within that time. An exact version, as in `rat add NAME@=1.2.3`, doesn't wait, and neither does a package with no older release.

rat uses one version of each package. If two of your packages can't agree on one, it says which, and why, and changes nothing.

## Take one out

```console
$ rat remove rox:adler2
- rox:adler2 2.0.1
$ rat tree
app 0.1.0
└─ counter 0.1.0
```

The grant goes too, so nothing in `rat.toml` allows more than the project uses.

Next: [tests and proofs](3-tests-and-proofs.md).
