#!/usr/bin/env python3
"""Made-up files in payload/, so that the source builds and its selftest runs without CASIO's OS and without the apps
(CI on Linux, Windows and macOS, code checks, contributors). Python's own library only, nothing to install.

  python3 tools/stub-payload.py              payload/, unless there is one already
  python3 tools/stub-payload.py build DIR    the same made-up CG100+ as a cg100-addins build, for tools/fake-calc.py

Nothing in it is CASIO's or anybody's app: each file is a pattern of bytes with only what this app looks at in the real one
(size, version text, model ID, checksum, the ten bytes of the storage setting, an add-in's header). The build knows it
(payload/STANDIN, build.rs): it refuses to open a real calculator or its drive, so these files can't end up on one.
For a real build use tools/pack-payload.sh (README.md)."""
import hashlib, importlib.util, json, os, struct, subprocess, sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
SAYS = b"MADE-UP FILE of tools/stub-payload.py, NOT CASIO'S, NOT AN APP. "
PAGE = 4096
sha = lambda d: hashlib.sha256(d).hexdigest()

# The sizes are about the real ones: what fits on a calculator, and what doesn't, stays as it is.
APPS = {"CGDoom.g3a": 276376, "DOOM1.WAD": 258117, "BadApple.g3a": 69724, "BADAPPLE.BIN": 32020, "NESizm.g3a": 241116, "Prizoop.g3a": 270912,
        "Abyss.g3a": 230064, "ABYSS.DAT": 97596, "Pips.g3a": 282252, "Duet.g3a": 152072, "Maverick.g3a": 138244, "MOMENTO.g3a": 170756,
        "DCGE.g3a": 100408, "ProtoMin.g3a": 107060}
PARTS = {"CGOS.g3a": 2012064, "CGPYTHON.CGP": 209000, "CGMATHS.CGP": 899468, "CGFURTH.CGP": 471656, "CGGIAC.CGP": 3134688, "CGGCSE.CGP": 229412}
EACT = {"EACT.g3a": 1805864, "CGEACT.CGP": 2474836}      # eActivity: an add-in and a part of its own
bare = lambda name: name.removeprefix(".")              # the parts are .CG*.CGP; before 29 Dec 2026 there was no dot
LOADER, FLASHER = 13856, 0x1077F


def zst(d):
    """A Zstandard frame without a compressor: a page of one byte takes 4 bytes, any other page is stored as it is."""
    out = [b"\x28\xb5\x2f\xfd\xa0", struct.pack("<I", len(d))]
    for at in range(0, len(d), PAGE):
        p = d[at:at + PAGE]
        same = p.count(p[:1]) == len(p)
        out.append(struct.pack("<I", (at + PAGE >= len(d)) | (1 if same else 0) << 1 | len(p) << 3)[:3])
        out.append(p[:1] if same else p)
    return b"".join(out)


def filler(n, seed):
    """n bytes. Neighbouring pages differ, every byte value comes up, every 16th page is mixed: a page left out, sent twice
    or in the wrong place shows."""
    out = bytearray()
    for i in range((n + PAGE - 1) // PAGE):
        out += hashlib.sha256(b"%d %d" % (seed, i)).digest() * (PAGE // 32) if i % 16 == 5 else bytes([(i * 37 + seed) & 0xFF]) * PAGE
    return out[:n]


def plain(name, n):
    d = filler(n, sum(name.encode()))
    d[:len(SAYS)] = SAYS
    return d


def addin(name, n, text=b""):
    """An add-in's header: its magic and its own length, both inverted."""
    d = plain(name, n)
    d[:0x20] = bytes(0x20)
    d[:8] = bytes(b ^ 0xFF for b in b"USBPower")
    d[0x10:0x14] = struct.pack(">I", len(d) ^ 0xFFFFFFFF)
    at = 0x7000
    d[at:at + len(SAYS)] = SAYS
    d[at + 0x100:at + 0x100 + len(text)] = text
    return d


def part(name, n, mark):
    d = plain(name, n)
    d[:0x60] = bytes(0x60)
    d[:7] = b"CGPARTS"
    d[8:12] = struct.pack(">I", n)
    d[0x10:0x18] = mark.encode()
    d[0x60:0x60 + len(SAYS)] = SAYS
    return d


# ---------------------------------------------------------------- the OS images (src/proto.rs, src/layout.rs, src/selftest.rs)
OS_END, ID_AT, SUM_AT = 0xB60000, 0xB5FE80, 0xB5FFF8
STOCK, BIG = bytes.fromhex("e13de226554315725543"), bytes.fromhex("e147e277554315724100")


def summed(d, version):
    s = sum(d[0x20000:0xB20000]) + sum(d[0xB5FEF0:SUM_AT]) + (0x2FD0 if version == b"02.00.0000" else 0x0FF0)
    d[SUM_AT:SUM_AT + 4] = struct.pack(">I", s & 0xFFFFFFFF)
    return d


def os_image(version, model, config_at, seed):
    d = filler(OS_END, seed)
    d[:len(SAYS)] = SAYS
    d[0x20000:0x20030] = bytes(0x30)
    d[0x20000:0x20008] = b"CASIOWIN"
    d[0x20020:0x2002A] = version
    d[0x20100:0x20100 + len(SAYS)] = SAYS
    d[config_at:config_at + 10] = STOCK
    d[0xB00000:0xB00400] = b"\xff" * 0x400    # free in CASIO's: the hook's place
    d[ID_AT:ID_AT + 6] = model
    return summed(d, version)


def hooked(stock, version, sites):
    """The "jailbreak" of it: other bytes in the places where the real one has them."""
    d = bytearray(stock)
    for at, n in sites:
        for i in range(at, at + n):
            d[i] ^= 0x55
    return summed(d, version)


def patch(have, want):
    """tools/mkpatch.py's format: what turns "have" into "want"."""
    out, i = bytearray(b"CUP1"), 0
    for at in range(0, len(have), PAGE):
        if have[at:at + PAGE] == want[at:at + PAGE]:
            continue
        i, end = at, min(at + PAGE, len(have))
        while i < end:
            if have[i] == want[i]:
                i += 1
                continue
            j = i
            while j < end and have[j] != want[j]:
                j += 1
            out += struct.pack(">II", i, j - i) + want[i:j]
            i = j
    return bytes(out)


# ---------------------------------------------------------------- CG100+
def cgplus():
    """{name: bytes} of the files packaging/cgplus/built-in.json names."""
    out = {}
    for p in json.load(open(ROOT + "/packaging/cgplus/built-in.json", encoding="utf-8"))["parts"]:
        for f in p["files"]:
            n = f["name"]
            size = PARTS.get(bare(n), 620000 if bare(n).startswith("CGLANG") else 90000)
            out[f["from"]] = addin(n, size, b"CGSET:" + f["build"].encode()) if n.endswith(".g3a") else part(n, size, f["build"])
    return out


def old():
    """What a calculator from before 2.0.0 has: its loader, and the two kinds of CG100+ 1.0.2."""
    return {"mpm.bin": plain("old mpm.bin", 8512), "CGOS.g3a": addin("old CGOS.g3a", 1500000), "CGOS-giac.g3a": addin("old giac", 4700000)}


def eact():
    """The name of eActivity's part: with a dot when CG100+'s have one."""
    rows = json.load(open(ROOT + "/packaging/cgplus/built-in.json", encoding="utf-8"))["parts"]
    return ("." if any(f["name"].startswith(".") for p in rows for f in p["files"]) else "") + "CGEACT.CGP"


def notes():
    """The pages for eActivity (tools/pack-notes.py): made-up ones in folders like the real ones."""
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("pack_notes", ROOT + "/tools/pack-notes.py")
    tool = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tool)
    out = {"NOTES/TITLE.TXT": b"Notes\n", "NOTES/EVERYKIN.G4E": plain("EVERYKIN", 700)}
    for n, (folder, title, pages) in enumerate([("CHEM", "Chemistry", 9), ("CPPVI", "C++ Vi\u1ec7t", 6), ("CPPVI/01CPPBAS", "C\u01a1 b\u1ea3n", 12),
                                               ("NOTES/FURTHER", "Further Maths", 90), ("NOTES/MATHS", "A-level Maths", 40)]):
        out[folder + "/TITLE.TXT"] = title.encode() + b"\n"
        for k in range(pages):
            out[f"{folder}/{k + 1:02}PAGE.G4E"] = plain(f"{folder} {k}", 300 + (k * 977 + n * 131) % 6000)
    return tool.pack(out)


def payload():
    to = ROOT + "/payload"
    if os.path.exists(to + "/SHA256SUMS"):
        return print("payload/ is already there" + (" (made-up files)" if os.path.exists(to + "/STANDIN") else " (the real one)"))
    v220, v200 = b"02.20.0000", b"02.00.0000"
    stock876 = os_image(v220, b"876\0\0U", 0x3AEF02, 3)
    stock875 = os_image(v200, b"875\0\0U", 0x349EAA, 90)
    # The places src/selftest.rs allows, and no others.
    cu876 = hooked(stock876, v220, [(0x3A468C, 12), (0x22D444, 4), (0x29C7F0, 4), (0x3A400C, 4), (0x7464F, 1), (0x72C893, 1), (0x2B5ABC, 16), (0xB00000, 0x200)])
    cu875 = hooked(stock875, v200, [(0x33F690, 12), (0x1D295C, 4), (0x238B2C, 4), (0x33F038, 4), (0x73D57, 1), (0x6B50A7, 1), (0x251DF4, 16), (0xB00000, 0x200)])
    big = bytearray(cu876)
    big[0x3AEF02:0x3AEF0C] = BIG
    for i in range(0x739000, 0x739000 + 67):    # as many bytes as tools/make-storage-patch.py changes
        big[i] ^= 0x55
    summed(big, v220)
    as875 = lambda d: d[:ID_AT] + b"875\0\0U" + d[ID_AT + 6:]
    files = {"flasher-bfd.bin": plain("flasher", FLASHER), "os-pair.bin": cu876 + cu875,
             "menu-876.bin": plain("mpm.bin", LOADER), "menu-875.bin": plain("mpm.bin", LOADER),
             **{n: addin(n, s) if n.endswith(".g3a") else plain(n, s) for n, s in APPS.items()},
             "EACT.g3a": addin("EACT.g3a", EACT["EACT.g3a"], b"CGSET:0eac7000"), eact(): part("CGEACT.CGP", EACT["CGEACT.CGP"], "0eac7000"),
             "NOTES.BIN": notes(),
             "os-2.20-stock-876.bin.patch": patch(cu876, stock876), "os-2.00-stock-875.bin.patch": patch(cu875, stock875),
             "os-2.20-cu-875.bin.patch": patch(cu876, as875(cu876)), "os-2.20-cu-876-storage.bin.patch": patch(cu876, big), **cgplus()}
    whole = {"os-2.20-cu-876.bin": cu876, "os-2.00-cu-875.bin": cu875, "os-2.20-stock-876.bin": stock876, "os-2.00-stock-875.bin": stock875,
             "os-2.20-cu-875.bin": as875(cu876), "os-2.20-stock-875.bin": as875(stock876), "os-2.20-cu-876-storage.bin": big,
             "os-2.20-cu-875-storage.bin": as875(big)}
    os.makedirs(to, exist_ok=True)
    def put(name, d):
        with open(to + "/" + name, "wb") as f:
            f.write(d)
    for n, d in files.items():
        put(n + ".zst", zst(d))
    lines = lambda f, of: "".join(f"{f(d)}  {n}\n" for n, d in of.items()).encode()
    put("STANDIN", SAYS + b"\n")
    put("SIZES", lines(len, {**files, **whole}))
    put("CGOS.info", b"")
    put("SHA256SUMS", lines(sha, {**files, **whole}))
    subprocess.run([sys.executable, ROOT + "/tools/cgplus-list.py", "built-in"], check=True)
    print(f"payload/ written: {len(files)} made-up files. Builds and tests; never opens a real calculator.")


def build(to):
    os.makedirs(to + "/old")
    made = {**cgplus(), "mpm.bin": plain("mpm.bin", LOADER)}
    for n, d in [*made.items(), *(("old/" + n, d) for n, d in old().items())]:
        with open(f"{to}/{n}", "wb") as f:
            f.write(d)
    rows = json.load(open(ROOT + "/packaging/cgplus/built-in.json", encoding="utf-8"))
    core, parts = rows["parts"][0], rows["parts"][1:]
    ids = {p["id"]: p["files"][0]["name"] for p in rows["parts"]}
    file = lambda n: {"file": n, "size": len(made[n]), "sha256": sha(made[n])}
    mark = core["files"][0]["build"]
    out = []
    for p in parts:
        f = p["files"][0]
        q = {**file(f["name"]), "title": p["title"], "about": p["about"], "required": p["needed"], "default": p["on"], "needs": [ids[n] for n in p.get("needs", [])]}
        if f["build"] != mark:
            q["mark"] = f["build"]
        if f.get("storage"):
            q["storage"] = "15 MB"
        if bare(f["name"]).startswith("CGLANG"):
            q.update(language=bare(f["name"])[6:8].lower(), title=p["title"].removeprefix("CG100+ in "))
        if p.get("subject") and bare(f["name"]) != "CGGIAC.CGP":
            q.update({k: p[k] for k in ("subject", "level", "boards")})
        out.append(q)
    with open(to + "/parts.json", "w") as f:
        json.dump({"format": 1, "version": rows["version"], "set": mark, "core": file("CGOS.g3a"), "parts": out}, f)
    # The made-up old loader is one of those that came with an older OS.
    need = json.load(open(ROOT + "/packaging/cgplus/os.json", encoding="utf-8"))
    need["loaders"].append(sha(old()["mpm.bin"]))
    with open(to + "/os.json", "w") as f:
        json.dump(need, f)
    print(f"{to}: a made-up CG100+ {rows['version']} with {len(out)} parts")


if __name__ == "__main__":
    if sys.argv[1:2] == ["build"] and len(sys.argv) == 3:
        build(sys.argv[2])
    elif len(sys.argv) == 1:
        payload()
    else:
        sys.exit(__doc__)
