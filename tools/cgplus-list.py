#!/usr/bin/env python3
"""Makes a CG100+ list (cgplus.json, read by src/cgplus.rs).

  tools/cgplus-list.py built-in
      payload/cgplus.json: the CG100+ inside the app, from packaging/cgplus/built-in.json, payload/SHA256SUMS and SIZES.
      tools/pack-payload.sh runs it.
  tools/cgplus-list.py from
      The CG100+ files payload/ has to hold, one per line (names in ref/apps/ and payload/).
  tools/cgplus-list.py embed BUILD DATE NEWS...
      Writes packaging/cgplus/built-in.json for a cg100-addins build with parts. tools/pack-payload.sh cgplus runs it.
  tools/cgplus-list.py remember BUILD
      Adds the build's core to packaging/cgplus/known.json. The release tool runs it once the list is out.
  tools/cgplus-list.py release BUILD OUT BASE_URL DATE NEWS...
      From a cg100-addins build (BUILD holds parts.json, CGOS.g3a, the .CGP files and mpm.bin): copies them to OUT as
      cgplus-VERSION-NAME and writes OUT/cgplus.json with their addresses under BASE_URL. NEWS: 2 to 4 lines.

packaging/cgplus/os.json ({"why": "...", "small": false, "loaders": [...]}) goes into both lists: a calculator whose
add-in menu is one of these loaders has an OS that is too old, and the app writes the OS too. BUILD/os.json, if there is
one, is used in its place. A build without CGGIAC.CGP (exact calculus, 15 MB storage) is refused, unless CG_NO_GIAC=1 says that is meant.

packaging/cgplus/known.json holds the SHA-256 of every core that was ever released, so an old one is recognised."""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")


# Small parts of CG100+ itself, nobody's choice: always sent, no tick on "What do you study?".
ALWAYS = ("CGTEST.CGP", "CGDOCS.CGP")


# All a CG100+ can't do without beside its core: nobody can untick these, not even file by file.
MUST = ("CGCASIO.CGP",)


def plain(name):
    """A part file's name without the dot that hides it on the calculator (".CGMATHS.CGP"; before 29 Dec 2026 there was none)."""
    return name.removeprefix(".")


def required(p):
    return p["required"] or plain(p["file"]) in ALWAYS


def title(p):
    """The words beside the tick."""
    if plain(p["file"]) == "CGCAS.CGP":
        return "Extra CAS app (most don't need it)"
    return f"CG100+ in {p['title']}" if p.get("language") else "Exact answers" if plain(p["file"]) == "CGGIAC.CGP" else p["title"]


def load(*p):
    with open(os.path.join(*p), encoding="utf-8") as f:
        return json.load(f)


def table(name):
    out = {}
    with open(os.path.join(ROOT, "payload", name), encoding="utf-8") as f:
        for line in f:
            v, _, n = line.rstrip("\n").partition("  ")
            out[n] = v
    return out


def known(but):
    return [k for k in load(ROOT, "packaging", "cgplus", "known.json") if k["sha256"] not in but]


def os_need(build=None):
    """Which calculators need the OS written once more, and why. {} when none do."""
    for p in ([os.path.join(build, "os.json")] if build else []) + [os.path.join(ROOT, "packaging", "cgplus", "os.json")]:
        if os.path.exists(p):
            return {"os": load(p)}
    return {}


def built_in():
    sums, sizes = table("SHA256SUMS"), table("SIZES")

    def entry(src):
        return {"size": int(sizes[src]), "sha256": sums[src]}

    d = {"format": 1, **load(ROOT, "packaging", "cgplus", "built-in.json"), **os_need()}
    for p in d["parts"]:
        for f in p["files"]:
            f.update(entry(f.pop("from")))
    d["loader"] = entry("menu-876.bin")
    d["known"] = known({f["sha256"] for p in d["parts"] for f in p["files"]})
    write(os.path.join(ROOT, "payload", "cgplus.json"), d)


def read_build(build):
    pj = load(build, "parts.json")
    if pj.get("format") != 1:
        sys.exit("cgplus-list.py: parts.json has a format this tool doesn't know")
    if not re.fullmatch(r"\d+(\.\d+){1,3}", pj["version"]) or not re.fullmatch(r"[0-9a-f]{8}", pj["set"]):
        sys.exit("cgplus-list.py: parts.json has no plain version or set id")
    return pj


def make(build, date, news, entry):
    """The list for a build. entry(name, what parts.json says or None) gives a file's fields."""
    if not 2 <= len(news) <= 4 or any(len(n) > 110 for n in news):
        sys.exit("cgplus-list.py: what's new is 2 to 4 lines of at most 110 characters")
    pj = read_build(build)

    def checked(name, want):
        with open(os.path.join(build, name), "rb") as f:
            d = f.read()
        if want["sha256"] != hashlib.sha256(d).hexdigest() or want["size"] != len(d):
            sys.exit(f"cgplus-list.py: {name} isn't the one parts.json describes")
        return entry(name)

    if all(plain(p["file"]) != "CGGIAC.CGP" for p in pj["parts"]) and os.environ.get("CG_NO_GIAC") != "1":
        sys.exit("cgplus-list.py: this build has no CGGIAC.CGP (CG_NO_GIAC=1 if that's meant)")
    core = pj["core"]
    with open(os.path.join(build, core["file"]), "rb") as f:
        m = re.search(rb"CGSET:([0-9a-f]{8})", f.read())
    if not m or m.group(1).decode() != pj["set"]:
        sys.exit("cgplus-list.py: the core's set id isn't parts.json's")
    ident = lambda f: plain(f).rsplit(".", 1)[0].lower()

    def files(c):
        # A part with a "mark" (giac) carries that in place of the set id: one file fits several builds.
        f = {"name": c["file"], "build": c.get("mark", pj["set"]), **checked(c["file"], c)}
        if "storage" in c:
            if c["storage"] != "15 MB":
                sys.exit(f"cgplus-list.py: {c['file']} is for a storage this tool doesn't know")
            f["storage"] = "big"
        return [f]

    parts = [{"id": ident(core["file"]), "title": "CG100+", "about": core.get("about", "Calculate, graphs, search and settings."),
              "needed": True, "must": True, "on": True, "files": files(core)}]
    for p in pj["parts"]:
        with open(os.path.join(build, p["file"]), "rb") as f:
            h = f.read(0x60)
        if h[:7] != b"CGPARTS" or h[0x10:0x18].decode() != p.get("mark", pj["set"]):
            sys.exit(f"cgplus-list.py: {p['file']} isn't a part of this build")
        # What is only for the 15 MB storage is ticked there (PARTS-FORMAT.md, giac).
        q = {"id": ident(p["file"]), "title": title(p), "about": p["about"], "needed": required(p), "must": plain(p["file"]) in MUST,
             "on": (p["default"] or "storage" in p) and plain(p["file"]) != "CGCAS.CGP", "needs": [ident(n) for n in p.get("needs", [])], "files": files(p)}
        if p.get("subject"):
            q.update(subject=p["subject"], level=p["level"], boards=p["boards"])
        parts.append(q)
    # giac is an engine and no choice: people took it for a second CAS (27 Dec 2026). It comes with A-level Maths, without a row of its own.
    # The CAS app goes last: A-level Maths does algebra with letters by itself, and people thought they had to have it.
    maths = next((q for q in parts if q["id"] == "cgmaths"), {})
    for q in parts:
        if q["id"] == "cggiac" and "subject" in maths:
            q.update({k: maths[k] for k in ("subject", "level", "boards")})
    parts.sort(key=lambda q: q["id"] == "cgcas")
    return {"version": pj["version"], "date": date, "news": list(news), "parts": parts}


def embed(build, date, *news):
    write(os.path.join(ROOT, "packaging", "cgplus", "built-in.json"), make(build, date, news, lambda n: {"from": n}))


def release(build, out, base, date, *news):
    v = read_build(build)["version"]
    os.makedirs(out, exist_ok=True)

    def entry(name, path=None):
        path = path or os.path.join(build, name)
        with open(path, "rb") as f:
            d = f.read()
        pub = f"cgplus-{v}-{name}"
        shutil.copyfile(path, os.path.join(out, pub))
        return {"size": len(d), "sha256": hashlib.sha256(d).hexdigest(), "url": f"{base}/{pub}"}

    d = {"format": 1, **make(build, date, news, entry), **os_need(build)}
    # The add-in menu's loader: the build's own if it brings one, else the one in this app.
    own = os.path.join(build, "mpm.bin")
    if os.path.exists(own):
        d["loader"] = entry("mpm.bin")
    else:
        with tempfile.TemporaryDirectory() as t:
            p = os.path.join(t, "mpm.bin")
            subprocess.run(["zstd", "-dqc", os.path.join(ROOT, "payload", "menu-876.bin.zst")], check=True, stdout=open(p, "wb"))
            d["loader"] = entry("mpm.bin", p)
        if d["loader"]["sha256"] != table("SHA256SUMS")["menu-876.bin"]:
            sys.exit("cgplus-list.py: payload/menu-876.bin.zst doesn't match payload/SHA256SUMS")
    d["known"] = known({d["parts"][0]["files"][0]["sha256"]})
    write(os.path.join(out, "cgplus.json"), d)
    print(v)


def remember(build):
    pj = read_build(build)
    k = load(ROOT, "packaging", "cgplus", "known.json")
    if all(e["sha256"] != pj["core"]["sha256"] for e in k):
        k.append({"version": pj["version"], "sha256": pj["core"]["sha256"]})
        write(os.path.join(ROOT, "packaging", "cgplus", "known.json"), k)


def write(path, d):
    with open(path + ".new", "w", encoding="utf-8") as f:
        f.write(json.dumps(d, indent=1, ensure_ascii=False) + "\n")
    os.replace(path + ".new", path)


if __name__ == "__main__":
    if sys.argv[1:] == ["built-in"]:
        built_in()
    elif sys.argv[1:] == ["from"]:
        print("\n".join(f["from"] for p in load(ROOT, "packaging", "cgplus", "built-in.json")["parts"] for f in p["files"]))
    elif len(sys.argv) >= 6 and sys.argv[1] == "embed":
        embed(*sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "remember":
        remember(sys.argv[2])
    elif len(sys.argv) >= 7 and sys.argv[1] == "release":
        release(*sys.argv[2:])
    else:
        sys.exit(__doc__)
