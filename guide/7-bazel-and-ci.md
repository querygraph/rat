# 7. Workspaces, Bazel and CI

## Several packages together

Packages that you change together can share one `rat.lock` and one set of grants. That is a workspace.

```console
$ rat new work --workspace
Made the workspace work. Try: cd work && rat new NAME
$ cd work
$ rat new shapes
Listed shapes in work/rat.toml
Made shapes. Try: cd shapes && rat prove
$ rat new app --bin
Listed app in work/rat.toml
Made app. Try: cd app && rat run
$ rat add -p app shapes
+ app 0.1.0
+ shapes 0.1.0
$ rat tree
app 0.1.0
└─ shapes 0.1.0
shapes 0.1.0
$ rat test
app 0.1.0: no tests to run
shapes 0.1.0
  ✓ tests::after_one
1 passed, 0 failed, in 18.5 s
```

A package here finds the others by name, so `app` needs no path to `shapes`. A command is about all of them, or about one with `-p NAME`, or about the one whose folder you are in.

```console
$ cat rat.toml
[workspace]
members = ["shapes", "app"]
$ cat app/rat.toml
[package]
name = "app"
version = "0.1.0"
description = ""
license = ""

[dependencies]
shapes = "0.1.0"
```

The `rat.toml` at the top has the members, and `[grants]`, `[policy]` and `[den]` for all of them. `rat publish` publishes each library that the den doesn't have yet, in the right order.

The folder at the top can be a package itself. Many repositories have a library there, and its parts in folders beside `src/`. Then one `rat.toml` has both:

```toml
[package]
name = "frame"
version = "0.1.0"
description = "Tables with named columns"
license = "MIT"

[dependencies]
floats = "0.1.0"

[workspace]
members = ["floats", "codecs"]
```

At the top, `rat prove`, `rat test` and `rat publish` are about all of them. A command that needs one package, such as `rat add`, takes the one at the top.

## Bazel

Rattle's own build uses Bazel, and it goes further than `rat prove`. It gives Rattle's verdict on the finished program, and not only on the theorems. For a program that people rely on, take that step too.

It needs x86-64 Linux with AVX2 and 16 GB of memory.

```sh
rat bazel              # once
bazel build //:app
bazel test //:app_test
```

`rat bazel` writes the few files that Bazel wants. After that, Bazel reads `rat.lock` by itself. It downloads the archives that the lock names, checks their hashes, and builds each package. So `rat add` is all that a new dependency takes. There is no second list to keep in step, and a build machine doesn't need rat.

In build rules of your own, the packages are in `@scutes`:

```starlark
load("@scutes//:defs.bzl", "DEPS")      # all that rat.toml lists, with std
deps = ["@scutes//:counter"]            # or one of them
```

The first build checks Rattle's own logic and library. That took 13 minutes on a GitHub runner with four cores. Rattle's compiler comes as a download, checked by its hash, because building it takes hours.

## CI

Three things are worth a check on each change. This is all of it for GitHub:

```yaml
jobs:
  rat:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install --git https://github.com/querygraph/rat --tag v0.3.0
      - run: rat lock --check     # rat.lock fits rat.toml, and every grant is there
      - run: rat test --locked
      - run: rat prove --locked
```

- `--locked` means that nothing may change `rat.lock`. Without it, a build could quietly use something that nobody reviewed. rat also does this by itself where the variable `CI` is set, as it is on GitHub.
- If you use Bazel, add `rat bazel --check`. Bazel doesn't read `[grants]`, so keep `rat lock --check` as well.
- `rat audit` says whether an author has withdrawn a release that you use. Run it every day, and not only on changes, because the news comes from outside.

### A prover for one job

On a machine where the nightly check may have to pause, give it its own worker.
Use the same environment for setup and for all the commands that follow it.

```sh
export RAT_WORKER=night RAT_WORKER_CPUS=2
rat setup --show --json
rat setup --json
rat prove --locked
```

Both answers have `format` equal to `rat-setup-1`. The first gives the full
`container` name, the Rattle revision, `worker` and `requested_cpus` without
contacting Docker. Its `ready` is null. The second gives `ready` true once
the worker is ready. Without `--json`, `--show` prints just the container name.

Use 1 to 24 lowercase ASCII letters, digits or hyphens for the name. The CPU
limit takes a positive whole number and needs a name. If omitted, it defaults
to half of Docker’s CPUs rounded up. If an existing named container has a
different limit, rat stops. Choose a new name or use the limit it has.

With neither variable set, rat keeps using its usual container. Two jobs with
the same name on the same Docker share the proofs kept inside the container.
Jobs with different names can use one `RAT_CACHE` for downloads. They keep
proofs separately, even when checking the very same inputs. Pausing one leaves
the other running. `rat clean` works on the selected worker only.

Next: [your own den](8-your-own-den.md).
