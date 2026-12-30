#!/usr/bin/env python3
"""The app's own drive code on a disk as the calculator shows it: FAT12 with 4 KiB clusters, 4.7 and 15 MB, made here byte by
byte and attached as the system attaches any disk. No calculator, nothing to install.

  cargo build --profile ci --features fake-drive
  python3 tools/drive-test.py target/ci/casio-unlocked        (Windows: as administrator; Linux: with sudo)

Finding it, its size and free space, copying CG100+ and reading it back, too little space, a write-protected disk, names with
accents, a folder with a space in its name. Windows and macOS: the disk pulled out half way through a copy, and the next copy
putting it right. Windows: ejecting, and the SCSI pass-through the OS write goes through (src/spt.rs). A loop device can't be pulled
out, so Linux leaves that to the selftest."""
import os, shutil, struct, subprocess, sys, tempfile, time

BIN = os.path.abspath(sys.argv[1])
WIN, MAC = sys.platform == "win32", sys.platform == "darwin"
T = tempfile.mkdtemp(prefix="cu drive ")
START, CLUSTER = 64, 8    # the partition's first sector; sectors of a cluster
STOCK, BIG = 4739072, 15024128    # src/layout.rs
bad, skipped = [], []
MINE = {"NOTES.TXT": b"my notes\r\n" * 900, "Zo\u00eb notes.txt": b"accents\n" * 50, "R\u00e9ponse \u00e0 tout.g3m": os.urandom(70001),
        "PICT/\u0141\u00f3d\u017a 1.g3p": os.urandom(4096), "EMPTY.TXT": b""}


def check(what, ok, more=""):
    print((" ok   " if ok else " FAIL ") + what + ("" if ok else f"\n      {more}"), flush=True)
    if not ok:
        bad.append(what)


def disk(size):
    """A disk of a whole number of MiB: a partition table, then a FAT12 partition whose files have exactly "size" bytes."""
    clusters = size // (CLUSTER * 512)
    fat = ((clusters + 2) * 3 // 2 + 511) // 512
    sectors = 1 + 2 * fat + 32 + clusters * CLUSTER
    whole = -(-(START + sectors) * 512 // 2**20) * 2**20
    d = bytearray(whole)
    d[440:444] = b"CuTd"    # a disk signature, or Windows writes one
    d[446:462] = struct.pack("<B3sB3sII", 0, b"\xfe\xff\xff", 1, b"\xfe\xff\xff", START, sectors)
    d[510:512] = b"\x55\xaa"
    boot = bytearray(512)
    boot[:62] = struct.pack("<3s8sHBHBHHBHHHIIBBBI11s8s", b"\xeb\x3c\x90", b"MSDOS5.0", 512, CLUSTER, 1, 2, 512, sectors, 0xF8, fat, 63, 255, START, 0,
                            0x80, 0, 0x29, 0x20261228, b"CASIO TEST ", b"FAT12   ")
    boot[510:512] = b"\x55\xaa"
    at = START * 512
    d[at:at + 512] = boot
    for k in range(2):
        f = at + (1 + k * fat) * 512
        d[f:f + 3] = b"\xf8\xff\xff"
    return bytes(d)


def footer(n):
    """What makes a plain image a fixed VHD (Microsoft's format, 1.0)."""
    sectors = n // 512
    heads, spt = 4, 17
    f = struct.pack(">8sIIQI4sI4sQQHBBI", b"conectix", 2, 0x10000, 2**64 - 1, 0, b"cu  ", 0x10000, b"Wi2k", n, n, sectors // heads // spt, heads, spt, 2)
    rest = b"CasioUnlockedVHD" + bytes(1)
    s = ~(sum(f) + sum(rest)) & 0xFFFFFFFF
    return (f + struct.pack(">I", s) + rest).ljust(512, b"\0")


class Disk:
    """One made-up storage, attached while "at" says where."""

    def __init__(self, size):
        self.size, self.at, self.dev = size, None, None
        self.img = f"{T}/calc {size}." + ("vhd" if WIN else "img")
        d = disk(size)
        with open(self.img, "wb") as f:
            f.write(d + (footer(len(d)) if WIN else b""))

    def diskpart(self, *lines):
        with open(T + "/dp.txt", "w") as f:
            f.write("\n".join([f'select vdisk file="{os.path.normpath(self.img)}"', *lines, "exit", ""]))
        r = subprocess.run(["diskpart", "/s", T + "/dp.txt"], capture_output=True, text=True, errors="replace")
        return r.returncode, r.stdout

    def attach(self, ro=False):
        if WIN:
            free = next(c for c in "VUTSRQPON" if not os.path.exists(c + ":\\"))
            rc, out = self.diskpart("attach vdisk" + (" readonly" if ro else ""))
            time.sleep(2)
            # It may come with a letter of its own by now, or without one.
            rc2, out2 = self.diskpart("select partition 1", f"assign letter={free}")
            end = time.time() + 30
            while time.time() < end and not os.path.exists(free + ":\\"):
                time.sleep(0.5)
            self.at, self.dev = free + ":\\", free + ":"
            if not os.path.exists(self.at):
                print(out, out2)
                sys.exit("the virtual disk didn't attach: this machine can't run this test")
        elif MAC:
            r = subprocess.run(["hdiutil", "attach", "-imagekey", "diskimage-class=CRawDiskImage", *(["-readonly"] if ro else []), self.img],
                               check=True, capture_output=True, text=True).stdout
            self.disk = r.split()[0]
            self.at = self.dev = r.strip().split("\t")[-1].strip()
        else:
            self.dev = subprocess.run(["losetup", "--find", "--show", "-o", str(START * 512), *(["-r"] if ro else []), self.img], check=True, capture_output=True, text=True).stdout.strip()
            self.at = T + "/mnt"
            os.makedirs(self.at, exist_ok=True)
            subprocess.run(["mount", "-t", "vfat", "-o", "utf8,shortname=mixed" + (",ro" if ro else ""), self.dev, self.at], check=True)

    def detach(self, pull=False):
        if not self.at:
            return
        if WIN:
            self.diskpart("detach vdisk")
            time.sleep(1)
        elif MAC:
            subprocess.run(["hdiutil", "detach", *(["-force"] if pull else []), self.disk], capture_output=True)
        else:
            subprocess.run(["umount", self.at], check=True)
            subprocess.run(["losetup", "-d", self.dev], check=True)
        self.at = None

    def env(self):
        return {**os.environ, "CU_FAKE_DRIVE": self.dev}

    def app(self, *a):
        """(exit code, what it said)"""
        r = subprocess.run([BIN, "disktest", *a], env=self.env(), capture_output=True, text=True, encoding="utf-8", errors="replace", stdin=subprocess.DEVNULL, timeout=300)
        return r.returncode, r.stdout + r.stderr

    def pulled(self, *a):
        """The same, with the disk pulled out when the app says it is there."""
        p = subprocess.Popen([BIN, "disktest", *a], env=self.env(), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
        said = ""
        for line in p.stdout:
            said += line
            if line.startswith("WAIT"):
                self.detach(pull=True)
                p.stdin.write("\n")
                p.stdin.flush()
        return p.wait(), said

    def put(self, files):
        for n, d in files.items():
            os.makedirs(os.path.dirname(os.path.join(self.at, n)) or ".", exist_ok=True)
            with open(os.path.join(self.at, n), "wb") as f:
                f.write(d)

    def holds(self, files):
        try:
            return all(open(os.path.join(self.at, n), "rb").read() == d for n, d in files.items())
        except OSError as e:
            print("     ", e)
            return False

    def free(self):
        return shutil.disk_usage(self.at).free


def main():
    for size, name in (STOCK, "stock"), (BIG, "big"):
        mb = f"{size / 1e6:.1f} MB"
        d = Disk(size)
        d.attach()
        print(f"{mb}, attached as {d.dev}")
        try:
            rc, said = d.app("find")
            check(f"{mb}: found, and known by its size", rc == 0 and f"layout={name} " in said and f"total={size} " in said and f" free={d.free()} " in said, said)
            d.put(MINE)
            rc, said = d.app("copy")
            check(f"{mb}: CG100+ and a game copied and read back", rc == 0, said)
            rc, said = d.app("copy")
            check(f"{mb}: once more: nothing to do, no error", rc == 0, said)
            d.detach()
            d.attach()
            check(f"{mb}: the person's files are as they were", d.holds(MINE))
            pc = f"{T}/On this PC Zo\u00eb \u0141"
            os.makedirs(pc, exist_ok=True)
            rc, said = d.app("files", pc)
            check(f"{mb}: files with accents: to a folder of this computer, off the drive and back", rc == 0 and d.holds(MINE), said)
            d.detach()
        finally:
            d.detach()

    d = Disk(STOCK)
    d.attach()
    try:
        d.put({**MINE, "BIG.BIN": bytes(d.free() - 400000)})
        before = d.free()
        rc, said = d.app("copy")
        check("no space: refused before anything is written", rc == 1 and "NoSpace" in said and d.holds(MINE) and not os.path.exists(os.path.join(d.at, "CGOS.g3a")), f"{before} {d.free()} {said}")
    finally:
        d.detach()

    d = Disk(BIG)
    d.attach()
    d.put(MINE)
    d.detach()
    d.attach(ro=True)
    try:
        rc, said = d.app("find")
        check("write-protected: found all the same", rc == 0 and "layout=big" in said, said)
        rc, said = d.app("copy")
        check("write-protected: the copy says so, nothing has changed", rc == 1 and "CG100+:" in said and "Err(" in said and d.holds(MINE), said)
        print("      " + next((ln for ln in said.splitlines() if "Err(" in ln), ""))
    finally:
        d.detach()

    if not WIN and not MAC:
        skipped.append("the disk pulled out half way (a loop device can't be)")
    else:
        d = Disk(BIG)
        try:
            d.attach()
            d.put(MINE)
            d.detach()
            for n in (1, 2, 9, 20, 30):
                d.attach()
                rc, said = d.pulled("copy", str(n))
                if "WAIT" not in said:
                    check(f"pulled out before change {n}", False, said)
                    break
                why = next((ln for ln in said.splitlines() if "Err(" in ln), "")
                d.attach()
                mine = d.holds(MINE)
                rc2, said2 = d.app("copy")
                check(f"pulled out before change {n}: the copy ends with an error, the next one puts it right", rc == 1 and why and mine and rc2 == 0, f"{rc} {mine} {rc2}\n{said}\n{said2}")
                print("      " + why)
                for f in os.listdir(d.at):
                    if f.startswith(("CG", ".CG")) or f == "mpm.bin":
                        os.remove(os.path.join(d.at, f))
                d.detach()
        finally:
            d.detach()

    if WIN:
        d = Disk(STOCK)
        try:
            d.attach()
            d.put(MINE)
            rc, said = d.pulled("scsi")
            print(said, end="")
            check("the SCSI pass-through", rc == 0 and " FAIL" not in said, said)
            d.attach()
            rc, said = d.app("eject", "held")
            check("eject while a file is open: says that it is in use", rc == 1 and "in use" in said, said)
            rc, said = d.app("eject")
            check("eject", rc == 0, said)
            d.detach()
            rc, said = d.app("eject-gone")
            check("eject after the cable was pulled: no error", rc == 0, said)
        finally:
            d.detach()
    else:
        skipped.append("ejecting and the SCSI pass-through (Windows only)")


try:
    main()
finally:
    shutil.rmtree(T, ignore_errors=True)
for s in skipped:
    print("left out: " + s)
print("DRIVE TEST " + ("FAILED: " + "; ".join(bad) if bad else "PASSED"))
sys.exit(bool(bad))
