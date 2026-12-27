# 1. Your first package

In this chapter you make a program, then a small library with a promise about what it does. You test the promise, prove it, and break it to see what a failed proof looks like.

## Install rat

You need [Rust](https://rustup.rs), to build rat, and [Docker](https://docs.docker.com/get-docker/), where Rattle runs.

```sh
cargo install --git https://github.com/querygraph/rat
```

Rattle's compiler and prover are for x86-64 Linux. rat runs them in a container, so your own machine can be something else. We have tried Linux and an Intel Mac, and not Apple chips or Windows.

The first build downloads the prover, 158 MB, and unpacks it to 1.4 GB. `rat setup` does that ahead of time. The container has no network and sees none of your folders: rat sends it your sources and reads back the results.

## A program

```console
$ rat new hello --bin
Made hello. Try: cd hello && rat run
$ cd hello
$ rat run
Hello from Rattle
```

`rat new` wrote four files. `src/main.rt` is the program:

```rattle
#[unconfined]
fn main() {
    println!("Hello from Rattle");
}
```

`#[unconfined]` says that `main` may do any IO. Without it, Rattle would want to know which.

`rat.toml` has the name, the version and what the package uses. `proofs/Lib.antt` names the tactic that Rattle tries on everything it has to prove. `.gitignore` leaves out `.rat/`, where the built program goes.

The program runs in rat's container, where it can't see your files. To give it some, name them, and put the program's own arguments after `--`:

```console
$ rat run --with ../data/words.txt -- words.txt
```

It starts in a folder with a copy of each file, under the file's own name. It can change its copies, and they go when it ends. What you want to keep, print.

## A library that promises something

Leave `hello` and make a library beside it.

```console
$ cd ..
$ rat new counter
Made counter. Try: cd counter && rat prove
$ cd counter
$ cat src/lib.rt
/// The next number, if there is one.
#[total]
pub fn next(n: u8) -> u8
    requires { n < 255 }
    ensures { result ≡ n + 1 }
{
    n + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn after_one() {
        assert!(super::next(1) == 2);
    }
}
```

`next` has three claims, and none of them is a comment:

- `requires { n < 255 }` is what a caller has to make sure of. A `u8` can't hold 256.
- `ensures { result ≡ n + 1 }` is what the caller gets.
- `#[total]` says that it always returns. It doesn't panic, and it doesn't run forever.

You can type `≡` as it is, or copy it from here.

## Test it

```console
$ rat test
counter 0.1.0
  ✓ tests::after_one
1 passed, 0 failed, in 2.5 s
```

A test runs the code on one number. This one passes, and says nothing about the other 254 numbers that `next` accepts.

`rat build` compiles and `rat test` runs, and neither checks a proof. That keeps them quick while you work.

## Prove it

```console
$ rat prove
✓ counter 0.1.0
Every proof checks, against these exact versions, in 8.0 s
```

Now `ensures` holds for every `n` below 255, and `next` never panics. Nobody ran it on each of them: Rattle proved it from the code.

What is proved is the contract, as you wrote it. If the contract says too little, so does the proof. A `next` that promises nothing would be proved too.

## Break it

Change the code, and leave the promise as it is.

```rattle src/lib.rt
/// The next number, if there is one.
#[total]
pub fn next(n: u8) -> u8
    requires { n < 255 }
    ensures { result ≡ n + 1 }
{
    if n == 41 { 0 } else { n + 1 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn after_one() {
        assert!(super::next(1) == 2);
    }
}
```

```console
$ rat test
counter 0.1.0
  ✓ tests::after_one
1 passed, 0 failed, in 2.5 s
$ rat prove
✗ counter 0.1.0
    error: `next` has goals that its tactic doesn't prove
     --> counter/src/lib.rt:3:1
      |
    3 | pub fn next(n: u8) -> u8
      | ^
          this-call : ThisCall
          args : { n : ℕ; }
          requires : ⟦n < 255⟧ where n = args.n
          ranges : { n : args.n < (2 ^ 8); }
          if-n-eq41 : { is : ¬ (args.n ≡ 41); }
          -- no longer known: if-n-eq41
          if-n-eq41 : { value : ℕ; branch :
          | inl way
            if-n-eq41 : { is : args.n ≡ 41; }
            value-is : if-n-eq41.value ≡ 0
          | inr way
            if-n-eq41 : { is : ¬ (args.n ≡ 41); }
            value-is : if-n-eq41.value ≡ args.n + 1
          }
          ranges-if-n-eq41 : { value : if-n-eq41.value < (2 ^ 8); }
        goal returns, line 7 : ⟦result ≡ n + 1⟧ where n = args.n, result = if-n-eq41.value
          -- change the statement, or bring in a hypothesis that rules out the values shown — `grind_qf`: the goal does not follow.
          -- The hypotheses hold, and the goal fails, where it asks for `Rattle.counter.contracts.next-ensures-as-written {𝓁} record {} known.this-call known.args.n known.if-n-eq41.value`, at `known.args.n`
          -- = `41`, `known.if-n-eq41.value` = `0`
        if a goal is false, fix the code, its contract or an invariant
        otherwise answer each goal in proofs/, like this:
          from RattleGenerated.Prelude use ThisTarget
          mod proofs ⦃this_target : ThisTarget⦄ where
          from Rattle.counter.crate.needs use next-returns-goal
          pub next-returns {𝓁} : next-returns-goal {𝓁}
          -- A tactic sees inside an `unfoldable` spec only with the line `unfolding NAME` here.
          next-returns known = grind_qf
    
    found 1 error
error: 1 of 1 package not proved
```

The test still passes, since it never asks about 41. The proof fails, and names the promise that the code doesn't keep: `result ≡ n + 1`, on line 7. Near the end it even names a case: when `args.n` is 41, the value is 0.

When a proof fails, one of three things is wrong: the code, the contract, or only the proof, because Rattle needs a hint to see why something true is true. The message says which goal is left, and lists what Rattle knew when it got there. Read it as a question about your code before you look for a cleverer proof.

Put the old line back before the next chapter:

```rattle src/lib.rt
/// The next number, if there is one.
#[total]
pub fn next(n: u8) -> u8
    requires { n < 255 }
    ensures { result ≡ n + 1 }
{
    n + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn after_one() {
        assert!(super::next(1) == 2);
    }
}
```

## What you have

| Command | What it does | Checks proofs |
|---|---|---|
| `rat build` | Compiles | no |
| `rat run` | Compiles and runs a program | no |
| `rat test` | Runs each `#[test]` in a process of its own | no |
| `rat prove` | Proves your package and all that it uses | yes |

Next: [using other people's code](2-using-packages.md).
