# 3. Tests and proofs

A test runs your code on a few inputs. A proof covers all of them, but only for what the contract says. This chapter shows how each can miss something, and how to use the two together.

```console
$ rat new pick
Made pick. Try: cd pick && rat prove
$ cd pick
```

## A contract that says too little

`larger` should give the larger of two numbers. Here is a first try at saying so: the result is at least as large as both.

```rattle src/lib.rt
/// The larger of the two.
#[total]
pub fn larger(x: u8, y: u8) -> u8
    ensures { (x < result + 1) × (y < result + 1) }
{
    255
}

#[cfg(test)]
mod tests {
    #[test]
    fn of_two() {
        assert!(super::larger(41, 43) == 43);
    }
}
```

`×` means “and”. The code is plainly wrong. Ask both:

```console
$ rat prove
✓ pick 0.1.0
Every proof checks, against these exact versions, in 6.5 s
$ rat test
pick 0.1.0
  ✗ tests::of_two: it panicked. For the message, put `use std::{assert, panic};` in the test module
0 passed, 1 failed, in 2.6 s
error: 1 test failed
```

The proof is right: 255 is at least as large as any `u8`. The contract forgot to say that the answer has to be one of the two numbers. The test noticed, because its author wrote down an answer.

So write the test first, or at least before you trust the proof. A test that fails beside a proof that holds means that the contract is too weak.

## A contract that says it all

Say what the answer is, in a definition of its own. Definitions go in `specs/`. They are written in AnTT, the language of Rattle's proofs, and never run.

```antt specs/Lib.antt
from Prim.Native.Nat use ℕ
from native.Bool use ltb
from std.Bool use cond

abbrev pub larger : ℕ → ℕ → ℕ
larger x y = cond (ltb x y) y x
```

That reads: if `x` is less than `y`, then `y`, or else `x`. The contract names it:

```rattle src/lib.rt
/// The larger of the two.
#[total]
pub fn larger(x: u8, y: u8) -> u8
    ensures { result ≡ specs.larger x y }
{
    if x < y { y } else { x }
}

#[cfg(test)]
mod tests {
    #[test]
    fn of_two() {
        assert!(super::larger(41, 43) == 43);
    }

    #[test]
    fn of_equals() {
        assert!(super::larger(7, 7) == 7);
    }
}
```

```console
$ rat prove
✓ pick 0.1.0
Every proof checks, against these exact versions, in 6.5 s
$ rat test
pick 0.1.0
  ✓ tests::of_two
  ✓ tests::of_equals
2 passed, 0 failed, in 2.5 s
```

[The Rattle Guide](https://firstpair.org/rattle-guide/) has more about contracts, and about what to do when the default tactic can't find a proof.

## While you work on a proof

In a large package, a whole proof can take minutes. `--only` checks the functions whose names start with a word, and what they use:

```console
$ rat prove --only larger
`larger` checks, with what it uses, in 3.9 s. This was a trial: only `rat prove` proves the package.
```

This is a trial, and no proof: other functions may fail, and nothing takes it for a verdict. rat keeps what the prover worked out, so the next trial of the package is faster.

Write a function in a module as `shapes::area`. Rattle has its own names for methods, such as `impl-Circle-area`. Its messages show them, and `--only` takes them too.

## Tests have contracts to keep

A test is code, and it calls your functions as anybody does. `rat test` runs it without a proof. `rat test --prove` also proves that the tests themselves can't fail:

```console
$ rat test --prove
pick 0.1.0
  ✓ tests::of_two
  ✓ tests::of_equals
✓ pick 0.1.0, with its tests
✓ rat_io_tests 0.0.0
2 passed, 0 failed, in 14.3 s
```

The `rat_io_tests` in that list is the small program that runs the tests. It is proved with them.

`rat prove` leaves the tests out, since nobody who uses your package gets them.

## Choosing tests

```console
$ rat test equals
pick 0.1.0
  ✓ tests::of_equals
1 passed, 0 failed, in 2.5 s
```

That runs the tests with `equals` in their names. Each test has a process of its own, so one that never ends stops only itself, after 60 seconds or what `--timeout` says. A test that needs files gets an empty folder, and finds its path in the variable `TEST_TMPDIR`.

`#[should_panic]` and `#[ignore]` work as in Rust. A package that only your tests need goes in with `rat add --dev NAME`. Those who use your package never get it.

`--affected` leaves out the tests that passed before, if nothing in the package or in what it uses has changed since:

```console
$ rat test --affected
pick 0.1.0: 2 tests passed before, and nothing changed since
0 passed, 0 failed, 2 not run again, in 0.0 s
```

That looks at whole packages, so one changed line runs all of a package's tests again. It helps most in a workspace with many packages. A test that failed always runs again.

## What “proved” covers

When `rat prove` says that every proof checks, this holds for your package and for all that it uses, in the versions that `rat.lock` names:

- No function has undefined behavior, if its callers keep to its contract.
- Each function does what its `ensures` says, whenever it returns.
- A `#[total]` function returns, and doesn't panic.

It doesn't mean:

- **That the contract is what you wanted.** You saw that above.
- **That the program can't run out of memory or stack.**
- **That Rattle's compiler made the right machine code.** `rat prove` checks theorems. Rattle's own verdict on a finished program takes Bazel, in [chapter 7](7-bazel-and-ci.md).

Next: [version numbers from contracts](4-versions.md).
