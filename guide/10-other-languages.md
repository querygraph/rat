# 10. More than Rattle

A den can hold packages that other tools checked. They have names of their own, so nothing gets mixed up:

| For example | What it is | Who checked it | What installs it |
|---|---|---|---|
| `json` | a scute, a package for Rattle | Rattle | rat |
| `rox:atoi` | a Rust crate. If it was changed so that more of it can be checked, we call it a *roxie*. | Rox and Rattle | Cargo |
| `blood:ferry` | a *drop*, a package for Blood | Blood | `blood pkg` |
| `vox:tally` | a *voxie*, a package for OxCaml | Vox | opam |

rat proves every scute in full before it builds with it, unless your project lets it in unproved. The other three may be proved only in part. Then the den says which part, and later checks can add to it.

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

The public den has no voxies yet. In a project for OxCaml whose den has some, `rat opam` adds the den to the opam switch in use, and says what is proved about the packages that are installed. `rat opam --check` is for CI. It fails if a package was built from other files than the den signed, with another compiler than the report is about, or from a release that was taken back.

What Vox proves holds for OxCaml. It says nothing about the same code under stock OCaml.

## For programs

With `--json`, rat prints one document, and its `format` names the form:

```console
$ rat info blood:brattle_ferry --json | grep '"format"'
  "format": "rat-info-blood-1",
$ rat info rox:percent-encoding --functions --json | grep '"format"'
  "format": "verdicts-1",
```

`verdicts-1` is the form that Rox and Vox print themselves, so one program can read all three.
