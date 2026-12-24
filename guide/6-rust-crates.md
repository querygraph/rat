# 6. Rust crates

The den has Rust crates as well as scutes. [Chapter 2](2-using-packages.md) used one from Rattle. This one uses them from an ordinary Cargo project, with rustc and Cargo as you know them.

## What the den knows about a crate

Each is in one of these groups:

- **Proved.** Rattle proved that all its code on Linux is free of undefined behavior, with the features on its page.
- **Not proved.** [Rox](https://github.com/querygraph/rox) read it function by function, and says which it found safe.
- **Nothing to prove.** It has no code of its own on Linux, only macros or code for other systems.

And each is either *as published*, the author's own archive, or a *roxie*: a copy, changed by Rox or by hand so that Rattle can check more of it. That alone doesn't make it proved. The page of a roxie lists every change with its reason, and says what was left out.

## In a Cargo project

```console
$ cargo new -q demo
$ cd demo
$ cargo add -q adler2@=2.0.1 hex@=0.4.3 bytes@=1.12.2
$ cargo generate-lockfile -q
$ rat cargo
Proved as published, with this project's features:
  adler2 2.0.1, hex 0.4.3

Not proved. Rox found this many of their functions safe (* if the parts that it set aside are, which nobody checked):
  bytes 1.12.2 (revision 2)   273 of 457*    the den's copy, 2 changes

3 crates from the den: 2 as published and 1 changed copy. 2 proved. 0 crates not in it, or left alone.

1 of these have unsafe code, and then no proof or report counts for a usual build. In Rattle an overflow panics,
`debug_assert!` runs, and a panic ends the program. Unsafe code can rely on that. This in Cargo.toml makes it so:

[profile.release]
overflow-checks = true
debug-assertions = true
panic = "abort"

They are bytes.

The proofs are for x86-64 Linux, and this machine is another.
Cargo.lock has the checksums that the den signed. Build with cargo, as always.
```

rat looked at the exact versions in `Cargo.lock`, and with which features they are used. It changes no `Cargo.toml`. For `bytes` the den has a roxie, so rat points Cargo at that copy in `.cargo/config.toml` and puts its checksum in `Cargo.lock`. `rat cargo --remove` undoes that.

In CI, this fails when something no longer fits:

```sh
rat cargo --check
```

## The setting that a proof needs

This is the part to remember. Rattle proves a program in which

- an overflow panics,
- `debug_assert!` runs, and
- a panic ends the program.

An ordinary Cargo release does none of these. For a crate without `unsafe` code that doesn't matter here, since rustc keeps it from undefined behavior in any build. For one with `unsafe` code, the proof counts only if your profile has all three:

```toml
[profile.release]
overflow-checks = true
debug-assertions = true
panic = "abort"
```

Here is why. This function is proved, and in an ordinary release it reads memory that isn't its own:

```rust
pub fn get(s: &[u8], i: usize) -> u8 {
    if i + 1 > s.len() { return 0; }
    unsafe { *s.get_unchecked(i) }
}
```

With `i` at its largest, `i + 1` panics in Rattle. In a release it becomes 0, the check passes, and the read goes wrong.

`rat cargo` reads your profile, and says when it lacks these.

## Don't take the den's word for it

```sh
rat cargo --prove
```

This does the den's proofs again on your own machine, for your versions and features. It takes a while the first time.

## What the counts of Rox mean

For a crate that isn't proved you see a count such as `273 of 457*`. The star means: safe if the parts that Rox set aside are safe too, and nobody checked those. It is a reading aid for somebody who reviews the crate, and not a verdict.

A report can turn out to be wrong. On 23 December 2026 the den withdrew 34 of them, because a build of Rox had a fault. The old ones are still there, marked as withdrawn and with the reason, beside the new ones.

Next: [Bazel, workspaces and CI](7-bazel-and-ci.md).
