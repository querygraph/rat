#!/usr/bin/env python3
"""Join the chapters into build/rat-guide.md, with links between chapters turned into links inside the book."""
import pathlib, re

HERE = pathlib.Path(__file__).resolve().parent
chapters = sorted(HERE.parent.glob("[0-9]*-*.md"), key=lambda c: int(c.name.split("-")[0]))
assert len(chapters) == 10


def anchor(title):
    """The name that Pandoc's gfm reader gives a heading."""
    return re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")


texts = [(HERE.parent / "README.md").read_text().replace("# The Rat Guide", "# Before you start", 1)]
texts += [c.read_text() for c in chapters]
places = {c.name: anchor(t.splitlines()[0][2:]) for c, t in zip(chapters, texts[1:])}
out = []
for text in texts:
    text = re.sub(r"\n+Next: \[.*\n*$", "\n", text)
    text = re.sub(r"\]\((\d+-[\w-]+\.md)\)", lambda m: f"](#{places[m[1]]})", text)
    # The name of a file goes above it, since a reader would never see it in the fence.
    text = re.sub(r"^```(\w+) (\S+)$", r"**`\2`**\n\n```\1", text, flags=re.M)
    out.append(text.strip())
book = "\n\n".join(out) + "\n"
assert not re.search(r"\]\([^)#]*\d-[\w-]+\.md", book)
(HERE / "build").mkdir(exist_ok=True)
(HERE / "build/rat-guide.md").write_text(book)
print(f"{len(chapters)} chapters, {len(book.split())} words")
