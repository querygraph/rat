# 1. Your first package

*Draft. The output of `rat prove` is still missing.*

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
```

The test still passes, since it never asks about 41. The proof fails, and names the promise that the code doesn't keep.

When a proof fails, one of three things is wrong: the code, the contract, or only the proof, because Rattle needs a hint to see why something true is true. The message says which goal is left. Read it as a question about your code before you look for a cleverer proof.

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
