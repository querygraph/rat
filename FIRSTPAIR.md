# The Rat Guide on First Pair

slug: rat
shelf: programming, querygraph
default_edition: full

## Ownership

rat owns [the guide](guide/), [the cover and headboard](cover/), [the manifest](book.build.json) and [the typesetting](guide/book/). First Pair owns the builder, the catalog, the readers and the uploads. Read `~/src/firstpair/AGENTS.md` before you publish.

## Build

```sh
python3 guide/check.py "$(which rat)"        # what the guide prints is what rat prints
"$HOME/src/firstpair/publishing/scripts/build-library-book.sh" --repo-root "$PWD"
```

The version is the one in `Cargo.toml`. Generated files in `guide/book/build` and `guide/book/dist` stay out of Git.

## Publish

Commit and push rat, build from that commit, and then run this in `~/src/firstpair`:

```sh
publish_rat_guide() {
  npm run library:publish -- "$HOME/src/rat" \
    --title "The Rat Guide" \
    --kicker "Packages with proofs, for Rattle" \
    --accent "#b3420f" \
    --description "Make a Rattle package, prove what it promises, and use other people's code without taking their word for it. Every command was run, and what it printed is in the book. Ends with a zlib whose decompressor is proved to undo its compressor." \
    --source "https://github.com/querygraph/rat" \
    --tags "rat,Rattle,Rust,AnTT,Package manager,Formal verification,Bazel" \
    --lang en "$@"
}
publish_rat_guide --dry-run --no-build --no-smoke --no-deploy --no-icloud
publish_rat_guide --no-deploy
```

Pushing First Pair deploys it. Compare the public [PDF](https://firstpair.org/rat/pdf/) and [EPUB](https://firstpair.org/rat/epub/) with the build, and open [the reader](https://firstpair.org/read/rat/).

## Published editions

- **0.1.0-70ca1edf**, 2026-12-23: the first edition, with rat 0.1.0. It has nine chapters. First Pair published it in [bbac57a](https://github.com/firstpair/firstpair/commit/bbac57a). The public PDF and EPUB matched the build.
