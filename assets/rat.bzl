"""Gives Bazel the packages in rat.lock, and Rattle's compiler. `rat bazel` writes this file, so don't edit it.

Bazel downloads the archives that rat.lock names, by the hashes in it. So the lock file is the only list of
dependencies, and a machine that only builds doesn't need rat.
"""

_BUILD = """load("@rattle//bazel:rules.bzl", "rattle_library")

rattle_library(
    name = "{name}",
    srcs = glob(["src/**", "{root}"]),
    axioms = {axioms},
    const_eval = True,
    crate_env = {environment},
    crate_edition = "{edition}",
    crate_features = {features},
    root = "{root}",
    unproved = {unproved},
    deps = {deps},
)
"""

_STD = "@rattle//library/std"

def _value(text, where):
    if text[:1] not in ['"', "["]:
        fail("rat can't read `%s` in %s" % (text, where))
    return json.decode(text)

def _read(lock, where):
    """The part of TOML that rat writes: `key = "text"`, and lists of texts on one line."""
    head, packages = {}, []
    now = head
    for line in lock.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line == "[[package]]":
            now = {}
            packages.append(now)
            continue
        key, equals, text = line.partition(" = ")
        if not equals:
            fail("rat can't read `%s` in %s" % (line, where))
        if key != "format":
            now[key] = _value(text, where)
        elif text != "1":
            fail("%s has format %s. Run `rat bazel` with a rat that knows it." % (where, text))
    return head, packages

def _crate(name):
    return name.removeprefix("rox:").replace("-", "_")

def _repo(name):
    return "rat_" + _crate(name)

def _run(rctx, *words):
    done = rctx.execute(words)
    if done.return_code:
        fail("%s: %s" % (" ".join([str(w) for w in words]), done.stderr))

def _package_impl(rctx):
    source = rctx.attr.source
    if source.startswith("path:"):
        path = source.removeprefix("path:")
        folder = rctx.path(path) if path.startswith("/") else rctx.workspace_root.get_child(*path.split("/"))
        for part in folder.readdir():
            if part.basename in ["src", "specs", "lemmas", "proofs"]:
                rctx.symlink(part, part.basename)
    elif source.startswith("git:"):
        url, _, commit = source.removeprefix("git:").rpartition("#")
        _run(rctx, "git", "init", "--quiet", ".")
        if rctx.execute(["git", "fetch", "--quiet", "--depth", "1", url, commit]).return_code:
            _run(rctx, "git", "fetch", "--quiet", url, "+refs/*:refs/rat/*")
        _run(rctx, "git", "-c", "advice.detachedHead=false", "checkout", "--quiet", "--force", commit)
        rctx.delete(".git")
    else:
        rctx.download_and_extract(
            [den.removesuffix("/") + "/" + rctx.attr.archive for den in rctx.attr.dens],
            sha256 = rctx.attr.sha256,
            strip_prefix = rctx.attr.strip_prefix,
            type = "tar.gz",
        )
    if source == "rox":
        # Cargo's tests and build scripts aren't part of it. Rox proves each crate with this tactic.
        rctx.delete("proofs")
        rctx.file("proofs/Lib.antt", "pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic\n", executable = False)
    rctx.delete("BUILD")
    rctx.file("BUILD.bazel", rctx.attr.build, executable = False)

_package = repository_rule(
    implementation = _package_impl,
    attrs = {
        "archive": attr.string(),
        "build": attr.string(),
        "dens": attr.string_list(),
        "sha256": attr.string(),
        "source": attr.string(),
        "strip_prefix": attr.string(),
    },
)

def _hub_impl(rctx):
    for path, text in rctx.attr.files.items():
        rctx.file(path, text, executable = False)

_hub = repository_rule(implementation = _hub_impl, attrs = {"files": attr.string_dict()})

def _compiler_impl(rctx):
    for n, part in enumerate(rctx.attr.parts):
        rctx.download(rctx.attr.site.removesuffix("/") + "/" + part, "part%d" % n)
    names = ["part%d" % n for n in range(len(rctx.attr.parts))]
    _run(rctx, "sh", "-c", "cat %s > prover.tar.zst && rm %s" % (" ".join(names), " ".join(names)))

    # Only the whole file has a known hash.
    rctx.download("file://%s" % rctx.path("prover.tar.zst"), "checked.tar.zst", sha256 = rctx.attr.sha256)
    folder, _, name = rctx.attr.program.rpartition("/")
    rctx.extract("checked.tar.zst", "out", strip_prefix = "rattle/" + folder)
    rctx.delete("prover.tar.zst")
    rctx.delete("checked.tar.zst")
    rctx.file("BUILD.bazel", """genrule(
    name = "rattle",
    srcs = ["out/%s"],
    outs = ["bin/rattle"],
    cmd = "cp $< $@",
    executable = True,
    visibility = ["//visibility:public"],
)
""" % name, executable = False)

_compiler = repository_rule(
    doc = "The compiler that rat uses too. To build it from source takes hours.",
    implementation = _compiler_impl,
    attrs = {"parts": attr.string_list(), "program": attr.string(), "sha256": attr.string(), "site": attr.string()},
)

def _defs(label, packages, deps, test_deps):
    """What one package lists. AXIOMS are those that some package below it needs."""
    below = {d: None for d in deps + test_deps}
    for _ in packages:
        for name in below.keys():
            below.update({d: None for d in packages[name].get("dependencies", [])})
    axioms = {axiom: None for name in below for axiom in packages[name].get("axioms", [])}
    return """\"\"\"What rat.toml lists, with std. AXIOMS are those that some package below needs.\"\"\"

DEPS = [Label(d) for d in %r]
TEST_DEPS = [Label(d) for d in %r]
AXIOMS = %r
""" % ([_STD] + [label(d) for d in deps], [label(d) for d in test_deps], axioms.keys())

def _environment(p):
    """What Cargo gives rustc, and rat gives the prover."""
    numbers, _, pre = p["version"].partition("+")[0].partition("-")
    major, minor, patch = numbers.split(".")
    return {
        "CARGO_CRATE_NAME": _crate(p["name"]),
        "CARGO_PKG_NAME": p["name"].removeprefix("rox:"),
        "CARGO_PKG_VERSION": p["version"],
        "CARGO_PKG_VERSION_MAJOR": major,
        "CARGO_PKG_VERSION_MINOR": minor,
        "CARGO_PKG_VERSION_PATCH": patch,
        "CARGO_PKG_VERSION_PRE": pre,
    }

def _rat_impl(mctx):
    tags = [tag for mod in mctx.modules for tag in mod.tags.lock]
    if len(tags) != 1:
        fail("MODULE.bazel needs one rat.lock(..)")
    where = tags[0].file
    head, packages = _read(mctx.read(where), str(where))
    if head["rattle"] != "%{rattle}":
        fail("%s is for Rattle %s, and rat.bzl for %{rattle}. Run `rat bazel`." % (where, head["rattle"]))

    # A workspace's own packages are in the main repository.
    members = {p["name"]: p["source"].removeprefix("path:") for p in packages if p["name"] in head.get("members", [])}

    def label(name):
        return "@@//%s:%s" % (members[name], _crate(name)) if name in members else "@%s//:%s" % (_repo(name), _crate(name))

    aliases = ""
    for p in packages:
        if p["name"] in members:
            continue
        name, crate, is_rox = p["name"], _crate(p["name"]), p["source"] == "rox"
        bare = name.removeprefix("rox:")
        archive = "rox/crates/{0}/{1}/{2}.crate" if is_rox else "pkg/{0}/{1}.tar.gz"
        _package(
            name = _repo(name),
            archive = archive.format(bare, p["version"], p.get("sha256", "")),
            build = _BUILD.format(
                name = crate,
                root = p["root"],
                axioms = repr(p.get("axioms", [])),
                edition = p.get("edition", ""),
                environment = repr(_environment(p) if is_rox else dict([e.split("=", 1) for e in p.get("env", [])])),
                features = repr(p.get("features", [])),
                unproved = repr(p.get("unproved", [])),
                deps = repr([_STD] + [label(d) for d in p.get("dependencies", [])]),
            ),
            dens = tags[0].dens,
            sha256 = p.get("sha256", ""),
            source = p["source"],
            strip_prefix = "%s-%s" % (bare, p["version"]) if is_rox else "",
        )
        aliases += 'alias(name = "%s", actual = "@%s//:%s", visibility = ["//visibility:public"])\n' % (crate, _repo(name), crate)
    known = {p["name"]: p for p in packages}
    files = {"BUILD.bazel": aliases}
    if members:
        for name in members:
            own = known[name]
            files[name + "/BUILD.bazel"] = ""
            files[name + "/defs.bzl"] = _defs(label, known, own.get("dependencies", []), own.get("dev-dependencies", []))
    else:
        files["defs.bzl"] = _defs(label, known, head.get("dependencies", []), head.get("dev-dependencies", []))
    _hub(name = "scutes", files = files)
    _compiler(name = "rat_compiler", parts = %{parts}, program = "%{program}", sha256 = "%{sha256}", site = "%{site}")
    return mctx.extension_metadata(reproducible = True)

rat = module_extension(
    implementation = _rat_impl,
    tag_classes = {"lock": tag_class(attrs = {
        "dens": attr.string_list(doc = "Where to look for archives, in order. The hashes in rat.lock decide what is right."),
        "file": attr.label(default = "//:rat.lock"),
    })},
)
