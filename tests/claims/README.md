# Example records for `rat claims`

Written by hand as test input. **Nothing here was proved**: the hashes of the tools and the engines' reports are made up. The hashes of the project's files and of the artifacts are right.

- `project/` is the example: Blood's `words.pair` and C++'s `FK::under`, with `rox.toml`.
- `edited/` lies over it and changes one thing: the shift in `under.cpp` is 31, not 32.
- `passing/`: `check` on the project. All four claims proved, exit 0.
- `changed/`: `check` with `edited/` over the project. The three claims about Blood alone are proved and reused. The equality is refuted at (1, 0), exit 1.
- `stale/`: `replay` of `passing/evidence.json` with `edited/` over the project. The equality is stale, exit 2. No engine runs, so the other claims are `not_run`. No old verdict is repeated.

`evidence.json` is the record. `run.json` is what `rat claims --json` prints. Numbers in a witness are strings, because JSON numbers lose digits above 2^53.
- `requests/`: what Rat gives an engine, `ENGINE claims REQUEST.json --out DIR`, form `engine-request-1`. `/given/…` stands for folders outside the snapshot that Rat hands over; such paths never go into a result.

An equality that is proved names its own theorem in `theorem`, and in `returns` the theorem that its function returns, for the kernels compare values of a model that has one even where the program stops with an error. A refuted one has a `witness` with `results` that differ, under the function's name and `specification`, or with `"traps": true` where the program stops.
