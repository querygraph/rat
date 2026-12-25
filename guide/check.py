#!/usr/bin/env python3
"""Run every command of the guide and compare what it says with what the guide says.

    guide/check.py RAT [--write] [--no-proofs] [CHAPTER.md ...]

Each chapter starts in an empty folder. A block marked `console` has commands after `$ ` and what they print. A block
marked `rattle PATH`, `antt PATH` or `toml PATH` is a file that the reader writes there. --write puts the real output in the guide.
"""
import os, pathlib, re, shlex, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
BLOCK = re.compile(r"^```(console|rattle|toml|antt)(?: (\S+))?\n(.*?)^```$", re.S | re.M)


def plain(text):
    # What differs from run to run: times, keys and hashes, days.
    text = re.sub(r"\b\d+(\.\d+)? s\b", "N s", text)
    text = re.sub(r"\b[0-9a-f]{16,64}\b", "HASH", text)
    text = re.sub(r"\b20\d\d-\d\d-\d\d\b", "DAY", text)
    # The prover keeps the proofs of earlier runs, the last run of this guide among them.
    text = re.sub(r"\bproved here\b", "no proof here yet", text)
    return "\n".join(line.rstrip() for line in text.strip().splitlines())


def chapter(path, rat, write, proofs):
    text, bad = path.read_text(), 0
    with tempfile.TemporaryDirectory() as home:
        home = os.path.realpath(home)
        at, env = home, {**os.environ, "RAT_CACHE": home + "/.cache", "PATH": f"{os.path.dirname(rat)}:{os.environ['PATH']}"}

        def block(m):
            nonlocal at, bad
            kind, name, body = m.groups()
            if kind != "console":
                if name:
                    file = pathlib.Path(at, name)
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_text(body)
                return m[0]
            out = []
            for part in re.split(r"^\$ ", body, flags=re.M)[1:]:
                command, _, said = part.partition("\n")
                words = shlex.split(command)
                if words[0] == "cd":
                    at = os.path.normpath(os.path.join(at, words[1]))
                    out.append(f"$ {command}\n")
                    continue
                if words[0] == "export":
                    key = words[1].partition("=")[0]
                    line = command.partition("=")[2]
                    env[key] = subprocess.run(f'printf %s "{line}"', shell=True, cwd=at, env={**env, "PWD": at}, stdout=subprocess.PIPE, text=True).stdout
                    out.append(f"$ {command}\n")
                    continue
                if not proofs and ("prove" in words or "--prove" in words or "publish" in words):
                    print(f"  not run: {command}")
                    out.append(f"$ {command}\n{said}")
                    continue
                done = subprocess.run(command, shell=True, cwd=at, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                real = done.stdout.replace(home + "/", "")
                if plain(real) != plain(said):
                    bad += 1
                    if not write:
                        print(f"  {command}\n    the guide: {plain(said)!r}\n    really:    {plain(real)!r}")
                    said = real.strip() + "\n" if real.strip() else ""
                out.append(f"$ {command}\n{said}")
            return f"```console\n{''.join(out)}```"

        new = BLOCK.sub(block, text)
    if write and new != text:
        path.write_text(new)
    print(f"{path.name}: {bad} {'changed' if write else 'different'}")
    return bad


def main():
    flags = {a for a in sys.argv[1:] if a.startswith("--")}
    rat, *names = [a for a in sys.argv[1:] if not a.startswith("--")]
    rat = os.path.realpath(rat)
    paths = [HERE / n for n in names] or sorted(HERE.glob("[0-9]*.md"))
    bad = sum(chapter(p, rat, "--write" in flags, "--no-proofs" not in flags) for p in paths)
    sys.exit(1 if bad and "--write" not in flags else 0)


main()
