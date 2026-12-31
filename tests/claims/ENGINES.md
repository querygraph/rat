# Running `rat claims`

    rat claims check  PROJECT --out DIR [--claim NAME]... [--overlay DIR] [--json]
    rat claims prove  PROJECT --out DIR ...
    rat claims replay PROJECT --out DIR ...

A replay first looks at the saved files. If one is stale, missing or damaged, it says so at once, runs nothing and calls the other claims `not_run`.

`check` keeps an answer if its files and tools are the same as before. `prove` answers everything anew. `replay` makes the saved evidence again and compares: it writes nothing. The exit status is 0 if all is proved, 1 if something was answered and isn't proved, 2 if an answer is missing or the evidence doesn't hold.

`DIR` has to lie outside the project. rat replaces it as a whole, and only if everything in it is rat's.

## The engines

rat runs `box`, `lox`, `vox` and `rox` from the `PATH`, or as `~/.config/rat/engines.toml` says. `RAT_ENGINES` names another file.

    [lox]
    program = "/path/to/lox"
    target = "x86_64-linux"      # without it, this machine's

    [lox.env]
    FTLC = "/path/to/ftlc"

    [box]
    program = "/path/to/box"

    [box.env]
    BOX_BLOOD = "/path/to/box-blood"

An engine gets only `PATH`, `HOME`, `TMPDIR`, `USER`, `LANG`, `DOCKER_HOST` and `DOCKER_CONTEXT` of your environment. An `env` in the file goes before them. Everything else it needs has to stand under `env`. A `target` in `rox.toml` goes before the one here. For Rust it is always `x86_64-linux` unless `rox.toml` says otherwise.

## What the evidence holds

- Each claim gets a run of its own. The folder that its engine wrote is kept whole, as `ENGINE/CLAIM/`, and a model of Lox as `lox/UNIT/`.
- rat takes the digest of every file of the project from a copy that no engine sees, and refuses an answer that names another digest.
- Digests with `measured_by` come from the engine. rat can't check them, for these tools may run in a container. `check` trusts them as long as the engine's own program, its settings and its `toolchain:` files are the same. `prove` and `replay` run everything.
- rat doesn't record the system's shared libraries.
- `.git` and folders with a `CACHEDIR.TAG` aren't copied, so an engine can't read them.
- `postcondition-if-returns` (Box) says that the result is right if the function returns normally. It doesn't say that the function ends or that it can't trap. Its counterexample shows the result under `returned`. The engine computed that value; the kernels confirm that the function returns there and that the clause fails.
