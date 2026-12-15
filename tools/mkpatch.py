"""Writes the bytes that turn BASE into TARGET (same size) as a small patch:
"CUP1", then records of offset (BE32), length (BE32), bytes. Runs closer than 16 bytes are merged.
Usage: python3 -I tools/mkpatch.py BASE TARGET OUT"""
import struct, sys
a = open(sys.argv[1], "rb").read()
b = open(sys.argv[2], "rb").read()
assert len(a) == len(b), "sizes differ"
runs, i, n = [], 0, len(a)
while i < n:
    if a[i] != b[i]:
        j = i
        while j < n and a[j] != b[j]:
            j += 1
        if runs and i - runs[-1][1] < 16:
            runs[-1][1] = j
        else:
            runs.append([i, j])
        i = j
    else:
        i += 1
out = bytearray(b"CUP1")
for s, e in runs:
    out += struct.pack(">II", s, e - s) + b[s:e]
open(sys.argv[3], "wb").write(out)
print("%s: %d regions, %d bytes" % (sys.argv[3], len(runs), len(out)))
