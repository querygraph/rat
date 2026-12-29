# Changes

## Next

- A den can hold scripts: single files of Rust source, apart from crates and packages. `den script DEN FILE --name NAME --version VERSION --dialect rats --license LICENSE --about TEXT` takes one in, and `script NAME[@VERSION]` prints it to the byte, or writes it to a new file with `-o`. rat never runs one. Each release says in which dialect of Rust it is written, `den.signed` covers that, and rat refuses a dialect that it doesn't know. `rats` is the first. It is the keeper's word: rat doesn't check the text against the dialect. `search` finds them, `search --dialect rats` finds only them, `info script:NAME` shows the releases, and the den’s front page lists them.
- `RAT_WORKER` gives a job its own prover. Set `RAT_WORKER_CPUS` with it for a CPU limit. `rat setup --show --json` says which container a job will use, even if Docker is down.
- A release has ready-built programs, for Macs with either chip and for Linux on x64, with their hashes and GitHub's signed statement of which commit each was built from. `tools/package.py` makes them, and leaves no path or name of the machine in them.
- `profile = "FILE"` in rat.toml, for programs: `build --release` and `run --release` give Rattle the profile, which says what ran most when the program was last measured. No proof depends on it, and Rattle passes over what it says about code that has changed. rat doesn't make the file.
- `rat diff --against ARCHIVE` compares a project with a copy kept from `rat pack`, including two drafts of the same version.
- `run --with FILE...` copies files into the folder where the program runs, under their own names. The program can change its copies, and they go when it ends.
- With `--json`, each command prints one document, and its `format` names the form, such as `rat-prove-1`. Within a form, keys may be added and none goes or changes its meaning. `den reprove --json` and `den history --json` printed bare lists, which are now under `releases` and `lists`.
- `info rox:NAME --functions` lists what Rox found about each function of a crate: what is proved, what isn't and why. With `--json` it prints `verdicts-1`, the form that `rox verdicts` and `vox verdicts` print too.
- `prove --json` says where a proof fails: the message, the file, the line and the open goals.
- `prove`, `test`, `audit` and the checks of `lock`, `bazel` and `cargo` end with 1 for an answer that isn't good, and with 2 if there is no answer, such as when Docker isn't running or time ran out.
- `diff NAME OLD NEW` says too when the newer release needs another version of a package below, as `diff` alone does.
- `diff --json` has the new text of each item that changed, with its clauses, so two candidates can be told apart.
- `audit --json` lists a wrong hash as a row of its own, and goes on to the others.
- `cargo --dry-run` says what `cargo` would write, and writes nothing.
- `info blood:NAME` has the numbers of each count.
- A test that panics without a message says how to get one: with `use std::{assert, panic};` in the test module.
- A den can hold packages for Blood too, on a shelf of their own under the same signature. `den blood DEN FOLDER` takes in a release that was checked in a container: a report and a Git bundle. The ordinary `blood pkg add` installs it from the den, which serves a plain Git repository for each package. `search` and `info` show them as `blood:NAME`, and the two languages have a front page each. A den without Blood packages looks and reads as before.
- The page of a Blood package lists its functions: where a check is still open, which ones Blood’s prover skipped, and each `requires` and `ensures` word for word.
- `den recount DEN FOLDER...` puts down what the same checks of a Blood package find with a newer Blood. The report that a release came with stays, and `den.signed` covers the new one through the record.
- A Blood release that drops or weakens a `requires` or `ensures` waits for `--approve contracts`. One that adds an `ensures` doesn’t need a breaking number any more.
- The page of a Blood package says how many functions Blood’s prover skipped, and then doesn’t say that all checks are proved.
- `den check` covers all languages at once, so a change in any has to pass the checks of the whole den. With `--base`, it also says for what new releases on the other languages' shelves needed somebody's yes, and with `--repository` which new names look like one of opam's.
- A `rat.toml` with only a `[den]` table names the den of a project in another language. A `rat.toml` with a mistake is an error for `info`, `search`, `opam` and the like, which went to the public den instead.
- A den can hold OCaml packages that Vox checked, for OxCaml. We call them voxies. `den opam DEN FOLDER --repository DIR` takes one in, with Vox's verdict on each function. A package that opam's repository has stays there, and the den keeps only the report about those very files. What a den had first is in a repository for opam, `opam/new`, and changed copies are in another, `opam/vox`, at versions that end with `+vox`. `search`, `info`, `den yank` and `den recount` know them as `vox:NAME`, and versions go by opam's own order.
- `den opam` refuses a report about a package of opam's repository if that repository names another archive or patch, names one by MD5 only, applies other patches, or runs commands that the report doesn't mention. It asks for `--approve name` if a new name looks like one of opam's, and `--approve contracts` if a proof takes more for granted than before.
- `den opam-file FILE` prints what a report takes from an `opam` file: license, repository, archives with their hashes, and whether it runs commands besides dune's.
- Several rats at once in one container don't trip over each other's folders any more. Now and then, a build ended with `find: /rat/run/…: No such file or directory`.
- The guide has a chapter about crates, Blood packages and OCaml packages.
- `opam` adds the den's packages to the opam switch in use and says what is proved about those that it has. `opam --check` fails if one isn't what the den signed, was taken back, was built with a compiler that none of its reports is about, or gets other patches on this system. It also checks each file in opam's copy of the den's repository, which opam doesn't. `opam --remove` goes back.
- `den site` writes the lists again that follow from a den's indexes, such as the one for opam.
- `info vox:NAME --functions` lists what Vox found about each function, and with `--json` prints `verdicts-1`.
- Continuous Proving. `den reprove DEN` proves a den's releases again, from nothing and with the newest versions below them, and puts what comes out in `assets/proofs.json`, which `den.signed` covers. Runs that find the same only count up. `den check` and every client refuse a den whose record lost or changed an entry, and a failure stays on the page. `den record DEN FILE` takes the results of other provers.
- `audit` says when the den last proved a release again, whether that was with the project's own versions, and if it failed. `info` shows the whole record.
- A den that proved something again has a part about Continuous Proving on its front page, a page with the whole record, and a list of the crates about which more is known than when they came in. It links to the white paper, and so does the front page for Blood.
- With an `assets/people.json`, a den's front page has a strip of the latest submitters, each with their newest scutes, roxies, Blood packages and voxies.
- `den index DEN NAME...` lists a den's releases for the Rattle Foundation's `cargo rattle` too, in the format of its package index. `den check` makes every line and archive again from the den's own files, `den sign` passes on what was yanked, and a package's page has the command that adds it.

## 0.3.0 (2026-12-25)

Still a preview. Formats may change.

- The den's publishing service is open at [publish.rattle.fast](https://publish.rattle.fast), for `rat login` and `rat publish`.
- A den's front page says how to publish. With an `assets/backlog.json`, a den also has a page about what stops the crates that aren't proved.
- A changed copy of a crate is now called a roxie on a den's pages and in the README. Commands and files keep their names.
- A den can hold procedural macros that were changed, in a group of their own. They run while Cargo builds. Nothing is proved about them, and they never count as proved.
- A den's front page links to the guide, and says when an upload gets in by itself.
- A crate's page says that a proof or report covers `?Sized` type parameters only for types with a size, and that a report doesn't list what the crate's own macros write.
- A report can rest on changed copies of the crates below. The den records which, refuses a report on a copy that it doesn't have, and says so on the page. `rat cargo` tells a project that lacks one, and `den check` works it out again.
- A den's front page lists roxies in a section of their own, apart from the crates as their authors published them.
- rat finds the files of modules inside `#[path = "folder"] mod name { .. }`, and those with a `#[path]` inside such a module. It said that there was no file.
- `prove` shows everything that Rattle said about a proof that fails, up to 400 KB. It showed only the last 4,000 bytes, which could be the end of the last error. From a longer log it leaves out the middle, and says how much.
- `prove --only PREFIX` checks just some functions while you work, with what they use. It says that this is a trial and no proof. The next trial of the same package is faster.
- `map` lists what the project's packages offer, and `map 'json.*'` looks in those that it uses too. `show NAME` has the contract of one function or type, the definitions that this uses, and what is proved. Both have `--json`.
- `build --release` and `run --release` optimize the program and all that it uses as one, with Rattle's `-O3 --whole-program`.
- `test --affected` leaves out the tests that passed before, if nothing in their package or in what it uses has changed since.
- The folder at the top of a workspace can be a package too, with `[package]` and `[workspace]` in one `rat.toml`. So `publish` can send a whole repository that has a library at the top.
- `publish --to` prints the command that says whose the new names are, in a den that asks for that. If the service refuses one package of several, `publish` says how many were sent, and goes on from there the next time.
- A whole path to another package of the same workspace works. It said that the package comes from two places.
- If the connection breaks during a download, such as that of the prover, rat tries again.

## 0.2.0 (2026-12-23)

Still a preview. Formats may change.

- `assets/status.json` counts each crate once, by its newest version, as the front page of a den does. It counted versions.
- `login` and `logout` keep and forget a token, and `publish` without `--to` proves a package and sends it to the den's publishing service. **That service isn't open yet.** Until it is, publish by [pull request](https://github.com/querygraph/den).
- `publish` refuses a new name that looks too much like one in the den before it proves anything.

## 0.1.0 (2026-12-23)

An early preview. The format of `rat.toml`, `rat.lock` and a den may still change.

**Packages**
- `new`, `init`, `add`, `remove`, `update`, `lock`, `tree`, `why`, `outdated`, `vendor` and workspaces.
- One version of each package. An update waits until a release is 72 hours old, unless the project says otherwise.
- `grant`: a package that does IO, calls foreign code, uses axioms or isn't proved has to be let in by name.

**Proofs**
- `build`, `run`, `test` and `prove`, with Rattle in a container that has no network.
- `bump` and `diff` compare contracts, so that a version number says what changed.
- `clean` clears old proofs from the container's disk.
- Each test has an empty folder of its own, named in `TEST_TMPDIR` as with Bazel, for files of up to 2 GB. `env` in `rat.toml` sets what `env!` finds.

**The den**
- A Rox report that turns out wrong can be withdrawn, with the reason. It stays on record, and its counts are no longer used.
- `search`, `info`, `publish`, `audit`, and `den` to look after one. `assets/status.json` says in short how it is, for other sites. A den is a folder of files that any web server can hold.
- Each list is signed, numbered and names the one before. `rat.lock` remembers the last one seen, so a den can't quietly go back or show two people two histories.

**Rust crates**
- `cargo` uses the den's crates, as published or roxified, in an ordinary Cargo project, and says what is proved about each.

**Bazel**
- `bazel` sets a project up. Bazel then reads `rat.lock` by itself.

**Limits**
- Rattle's compiler and prover are for x86-64 Linux. Elsewhere rat runs them in Docker. That was tried on an Intel Mac, and not on Apple chips or Windows.
- What is proved about a crate with unsafe code holds only when it is built with `overflow-checks = true`, `debug-assertions = true` and `panic = "abort"`.
- A crate with a build script, or above one with a build script, can't be proved yet. Nor can a procedural macro.
- A program that needs a C library can't be linked yet.
- The den has only a few Rattle packages so far: zlib, in ten parts.
