#!/usr/bin/env python3
"""Makes Prizoop start on OS 02.00 too (model 875). On 02.20 it does what it did.

    tools/fix-prizoop.py IN.g3a OUT.g3a     one file (tools/pack-payload.sh does this)
    tools/fix-prizoop.py payload            the payload folder: Prizoop.g3a.zst and its lines in SHA256SUMS and SIZES

The port (xamero's build of 5 Dec 2026) has a table with each OS function's address on 02.00, 02.10 and 02.20, but its
main() always picks the 02.20 column, so on 02.00 the first OS call ends in "TLB ERROR". Its start-up code already looks
at the version, and only knows 02.0x from 02.1x. After this it takes the column from the version's third digit, and
main() leaves it alone.

Prizoop: Tim Williamson (tswilliamson), MIT licence. CG100 port: xamero.
"""
import hashlib, os, struct, subprocess, sys

BEFORE = "790a26bf531d3c7f6c5c5521170ed3d692f4408fddbe3c74f53ccbef26ff9390"
AFTER = "f8c1058df1ba8e0e18e605150127770a5bb2c71eec9fc167bb61b0c17d118aca"
# (offset in the file, what is there, what goes there); the code is mapped at 0x300000 from offset 0x7000
EDITS = [
    # r1 = the version's first four characters, "02.0", "02.1" or "02.2": r4 (the column) = the last one & 3
    (0x7028, "d20d 3210 8b01 a001 e401 e400", "6013 c903 6403 0009 0009 0009"),
    # main(): jsr set_column(2) -> nop (the instruction after it still runs)
    (0x104FA, "400b", "0009"),
]


def sha(b):
    return hashlib.sha256(b).hexdigest()


def fix(data):
    if sha(data) == AFTER:
        return data
    if sha(data) != BEFORE:
        sys.exit("fix-prizoop: not the Prizoop.g3a this was made for (SHA-256 %s)" % sha(data))
    d = bytearray(data)
    for at, old, new in EDITS:
        old, new = bytes.fromhex(old), bytes.fromhex(new)
        assert d[at:at + len(old)] == old and len(old) == len(new)
        d[at:at + len(old)] = new
    # the add-in's checksum, in the header and again at the end: every byte but those two
    total = struct.pack(">I", (sum(d) - sum(d[0x20:0x24]) - sum(d[-4:])) & 0xFFFFFFFF)
    d[0x20:0x24] = d[-4:] = total
    if sha(d) != AFTER:
        sys.exit("fix-prizoop: unexpected result (SHA-256 %s), nothing written" % sha(d))
    return bytes(d)


def in_payload(folder):
    z = os.path.join(folder, "Prizoop.g3a.zst")
    old = subprocess.run(["zstd", "-dqc", z], check=True, capture_output=True).stdout
    new = fix(old)
    if new == old:
        return print("Prizoop.g3a is already fixed")
    sums = os.path.join(folder, "SHA256SUMS")
    text = open(sums).read()
    if text.count("%s  Prizoop.g3a\n" % BEFORE) != 1:
        sys.exit("fix-prizoop: %s doesn't have this Prizoop.g3a, nothing written" % sums)
    packed = subprocess.run(["zstd", "-qc", "-19", "--long=24"], input=new, check=True, capture_output=True).stdout
    open(z, "wb").write(packed)
    open(sums, "w").write(text.replace("%s  Prizoop.g3a\n" % BEFORE, "%s  Prizoop.g3a\n" % AFTER))
    print("Prizoop.g3a fixed (same size, so SIZES stays)")


if len(sys.argv) == 2 and os.path.isdir(sys.argv[1]):
    in_payload(sys.argv[1])
elif len(sys.argv) == 3:
    out = fix(open(sys.argv[1], "rb").read())
    open(sys.argv[2], "wb").write(out)
else:
    sys.exit(__doc__)
