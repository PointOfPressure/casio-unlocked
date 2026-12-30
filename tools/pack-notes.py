#!/usr/bin/env python3
"""The notes for eActivity as one file for payload/ (src/notes.rs reads it).

  tools/pack-notes.py FOLDER OUT     FOLDER: what cg100-plus' cgos/tools/allnotes.py wrote (BIOLOGY, CHEM, ...)

"CUN1", then for each file, sorted by path: the path's length (1 byte), the path from the calculator's EACT folder on with "/",
the size (BE32), the bytes. The same pages always give the same file."""
import os, re, struct, sys

NAME = re.compile(r"[A-Z0-9_]{1,8}")


def pack(files):
    """{path: bytes} -> the file. Refuses what the calculator or the app couldn't take."""
    out = [b"CUN1"]
    for path in sorted(files):
        *folders, name = path.split("/")
        stem, _, ext = name.partition(".")
        if not 1 <= len(folders) <= 2 or not all(NAME.fullmatch(n) for n in [*folders, stem]) or not (ext == "G4E" or name == "TITLE.TXT"):
            raise SystemExit(f"{path}: not a page's name (one or two folders, 8 capitals or digits, .G4E)")
        for k in range(len(folders)):
            if "/".join(folders[:k + 1]) + "/TITLE.TXT" not in files:
                raise SystemExit(f"{path}: its folder has no TITLE.TXT")
        if not files[path]:
            raise SystemExit(f"{path}: empty")
        out += [bytes([len(path)]), path.encode(), struct.pack(">I", len(files[path])), files[path]]
    return b"".join(out)


def read(folder):
    out = {}
    for d, _, names in os.walk(folder):
        for n in names:
            if n == ".DS_Store" or n.startswith("._"):    # a Mac's own
                continue
            p = os.path.join(d, n)
            with open(p, "rb") as f:
                out[os.path.relpath(p, folder).replace(os.sep, "/")] = f.read()
    return out


if __name__ == "__main__":
    if len(sys.argv) != 3 or not os.path.isdir(sys.argv[1]):
        sys.exit(__doc__)
    files = read(sys.argv[1])
    if not files:
        sys.exit(f"{sys.argv[1]}: no pages in it")
    with open(sys.argv[2], "wb") as f:
        f.write(pack(files))
    print(f"{sum(n.endswith('.G4E') for n in files)} pages, {sum(map(len, files.values()))} bytes")
