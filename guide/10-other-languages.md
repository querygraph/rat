# 10. More than Rattle

A den can hold packages that other tools checked. They have names of their own, so nothing gets mixed up:

| For example | What it is | Who checked it | What installs it |
|---|---|---|---|
| `json` | a scute, a package for Rattle | Rattle | rat |
| `rox:atoi` | a Rust crate. If it was changed so that more of it can be checked, we call it a *roxie*. | Rox and Rattle | Cargo |
| `blood:ferry` | a *drop*, a package for Blood | Blood | `blood pkg` |
| `vox:tally` | a *voxie*, a package for OxCaml | Vox | opam |
| `soundness:vacuous-core` | a *moxie*, a Soundness module | Lean on a model, tests on the JVM | `rat soundness fetch` gets the files |

rat proves every scute in full before it builds with it, unless your project lets it in unproved. For the other languages, read which claims the checks cover. Later checks can add to them.

## Look one up

```console
$ rat search ferry
brattle_ferry 0.1.0  Ferry boarding examples from Blood and Rattle, Side by Side. Decode party sizes, keep groups together, and stop a queue at its first refusal.
blood:brattle_ferry 0.1.0  Six worked examples from Blood and Rattle, Side by Side.
```

Two packages, one name. The first is for Rattle and the second for Blood. `rat info` says what is known about each:

```console
$ rat info blood:brattle_ferry | grep -E "Safety|Contracts"
  Safety: Blood proved all 5 overflow and bounds checks in advance.
  Contracts: 1 precondition and 3 postconditions, checked while the program runs. Nobody has proved them.
```

Read both lines. In this package no sum overflows and no index is out of bounds, whatever the input is. Its contracts are another matter: Blood tests them each time the program runs, and one that doesn't hold stops it. The same output has the line for `blood pkg add`, with the hash of the release. rat doesn't install Blood packages itself.

## Function by function

A package that is proved in part is only as good as the functions that you call. This lists them:

```console
$ rat info rox:percent-encoding --functions | head -8
percent-encoding 2.3.2 (revision 2), with features [alloc, default, std]: 25 functions, 12 proved, 13 partial
  partial  percent_encode_byte  src/lib.rs:73
           never panics: open
           `unwrap` may meet an `Err`
  proved   percent_encode  src/lib.rs:117
  proved   utf8_percent_encode  src/lib.rs:136
  partial  PercentEncode::next  src/lib.rs:150
           never panics: open
```

`partial` means that something was proved and something else wasn't. What is left stands below. Here `percent_encode_byte` is safe, and nobody has shown that it never panics. A line with `given:` names something that the proof takes for granted, so check that it holds where you call the function.

The same command works for a voxie, as in `rat info vox:tally --functions`. For a drop, the list is on its page.

## OCaml

The public den has no voxies yet. In a project for OxCaml, `rat opam` adds the public den to the opam switch in use once it has some, and says what is proved about the packages that are installed. `rat opam --check` is for CI. It fails if a package was built from other files than the den signed, with a compiler that no report is about, or from a release that was taken back.

What Vox proves holds for OxCaml. It says nothing about the same code under stock OCaml.

## Soundness

A Soundness module in the den is a *moxie*. The example den has two moxies from the [Soundness](https://soundness.dev/) project `vacuous`, both at 0.88.0. Put this build of rat on your `PATH`. In a checkout of the [den's Soundness branch](https://github.com/querygraph/den/tree/soundness-poc), give the [replay worker](https://github.com/querygraph/den/blob/soundness-poc/tools/soundness.py) a new directory.

```console
$ python3 tools/soundness.py --demo /path/to/new-directory
$ python3 tools/soundness.py --input /path/to/new-directory/fetched
```

The first command makes a local den. The second checks the two moxies fetched from it. With neither option, the worker checks the copies in the repository.

Set `RAT_DEN` to the den's folder and `RAT_DEN_KEY` to its public key, as in [Your own den](8-your-own-den.md#use-it).

```console
$ rat search vacuous
$ rat info soundness:vacuous-core
$ rat info soundness:vacuous-optional
$ rat soundness fetch soundness:vacuous-core --version 0.88.0 --out core
```

Choose a new folder for `--out`. rat checks the den's signature and the hashes of the release report and files. It writes `core/report.json` and `core/files/` without running anything. Omit `--version` to get the newest release that hasn't been yanked.

In `vacuous/core`, can you combine `let` and `lay` into one call to `lay` and get the same value? Lean proves that rule for a model with pure, total functions. In `vacuous/optional`, the model shows why you can't tell “keep” from “clear” once both have become `Unset`. Applying either result to the library requires trusting the model. The JVM tests exercise the actual library on the listed cases. Neither proof covers the compiled JAR.

A keeper runs the checks away from the signing key and reviews the report before admitting a moxie with `rat den soundness den checked`. Here `checked` holds `report.json` and `files/`. For a fresh check of the same release, use `rat den recount den checked`. Then [check the den, write the pages and sign](8-your-own-den.md#the-keepers-work). rat keeps the original report. `rat info` shows the latest successful report and the history of rechecks, including failures.

## For programs

With `--json`, rat prints one document, and its `format` names the form:

```console
$ rat info blood:brattle_ferry --json | grep '"format"'
  "format": "rat-info-blood-1",
$ rat info rox:percent-encoding --functions --json | grep '"format"'
  "format": "verdicts-1",
```

`verdicts-1` is the form that Rox and Vox print themselves, so one program can read all three.

`rat info soundness:vacuous-core --json` returns `rat-info-soundness-1`. Look for `proof_scope`, `latest_report` and each version's `counts`.
