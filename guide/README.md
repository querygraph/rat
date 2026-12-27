# The Rat Guide

Rattle is a language in which a function can promise something, and a machine checks the promise for every input. rat is a package manager for it. It gets other people's code for you, checks their promises together with yours, and tells you what you still have to take on trust.

This guide is for somebody who can read a little Rust. You need no Rattle and no experience with proofs. Each chapter starts from an empty folder and takes a few minutes, so you can start with the one that you need:

1. [Your first package](1-first-package.md)
2. [Using other people's code](2-using-packages.md)
3. [Tests and proofs](3-tests-and-proofs.md)
4. [Version numbers from contracts](4-versions.md)
5. [Publishing a scute](5-publishing.md)
6. [Rust crates](6-rust-crates.md)
7. [Workspaces, Bazel and CI](7-bazel-and-ci.md)
8. [Your own den](8-your-own-den.md)
9. [A real example: zlib](9-zlib.md)
10. [More than Rattle](10-other-languages.md)

A line that starts with `$` is a command to type, and what follows is what it printed. We ran these with rat 0.2.0 on an Intel Mac, on 23 December 2026. Your times, keys and dates will differ, and the den will have grown. The parts of chapter 7 about Bazel and CI are for Linux, and rat's own tests run Bazel there.

rat 0.2.0 is an early release. Commands and files may still change before 1.0.
