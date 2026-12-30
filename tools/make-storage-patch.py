#!/usr/bin/env python3
"""The 15 MB storage unlock for fx-CG100 OS 02.20 (model 876), on top of the Casio Unlocked image
(PointOfPressure/cu-loader, build/os-2.20-cu-876.bin). Run by tools/pack-payload.sh as:
    python3 -I tools/make-storage-patch.py os-2.20-cu-876.bin os-2.20-cu-876-storage.bin 142 119
Stock storage uses 61 of the chip's 128 KiB flash blocks (38 for files, 4.7 MB). This gives the flash
translation layer PHYS physical / LOG logical blocks (142 / 119 = 15 MB, 23 spare as stock keeps):
- FTL block counts (physical via mov #PHYS/2 + shll, logical) and the file system driver's sector bound;
- the flash layer's read / address / write / erase bounds moved to the end of the 32 MB chip (0x1380000:
  above it the flash mirrors back onto the bootcode), negative offsets refused;
- the OS's own whole-storage erase (Initialize All) covers all PHYS blocks. It stopped after stock's 61, which
  left old data in the other blocks, and the storage then took no files;
- the storage driver's heap moved from 0x8C0A1C64 (57,336 B) to the bottom of the OS main stack, 128 KiB,
  with the stack floor raised to match (peak stack use measured at ~21 KB);
- USB mass storage: multi-chunk READ/WRITE reported the last 4 KiB chunk's residue in the final CSW, so
  Linux and macOS saw short transfers; the final CSW now reports 0;
- a boot stub that clears the bootcode's USB ring pointers before the OS starts (a stale pointer left
  the calculator in OS ERROR).
Every patch checks the bytes it replaces first, then the OS checksum is recomputed. PHYS / LOG default
to 127 / 104 (an older, smaller layout)."""
import sys, struct, hashlib
src, out = sys.argv[1], sys.argv[2]
PHYS = int(sys.argv[3]) if len(sys.argv) > 3 else 127
LOG = int(sys.argv[4]) if len(sys.argv) > 4 else 104
assert 128 <= PHYS <= 154 and PHYS % 2 == 0 and 38 <= LOG <= 119 and LOG <= PHYS - 23, (PHYS, LOG)
BOUND = LOG * 248
assert BOUND <= 0x7FFF
d = bytearray(open(src, 'rb').read())
assert len(d) == 0xB60000
P = [  # (offset, old bytes, new bytes, what)
    (0x3AEF02, b'\xe1\x3d', bytes([0xe1, PHYS // 2]), 'FTL physical blocks: mov #%d,r1 (doubled below)' % (PHYS // 2)),
    (0x3AEF0A, b'\x55\x43', b'\x41\x00', 'FTL physical blocks: shll r1 -> %d (was a repeat load of r5)' % PHYS),
    (0x3AEF04, b'\xe2\x26', bytes([0xe2, LOG]), 'FTL logical blocks 38 -> %d' % LOG),
    (0x3AF0A8, b'\x24\xd0', BOUND.to_bytes(2, 'big'), 'FS driver bound 9424 -> %d (read/write)' % BOUND),
    (0x3AF2CE, b'\x24\xd0', BOUND.to_bytes(2, 'big'), 'FS driver bound 9424 -> %d (range check)' % BOUND),
    (0x2E2D9A, b'\x00\x00', b'\x01\x38', 'literal 0x0138 in the pool padding (bound 0x0138 << 16 = 0x1380000)'),
    (0x2E2CB4, b'\xe5\x7a', b'\x95\x71', 'flash read bound: mov.w 0x0138 (-> 0x1380000 after shll16)'),
    (0x2E2D80, b'\xe2\x7a', b'\x92\x0b', 'flash addr bound: mov.w 0x0138 (-> 0x1380000)'),
    (0x73954C, bytes.fromhex('61f26243e67a321c'), bytes.fromhex('6243325ce64e4608'), 'flash write bound: r2=off+len (r5=len), r6=78<<2 then shll16 = 0x1380000'),
    (0x7397B6, b'\x00\x00', b'\x00\x9c', 'literal 156 in the pool padding (erase bound = end of chip)'),
    (0x739612, b'\xe2\x3d', b'\x92\xd0', 'flash erase: block < 156 (mov.w literal)'),
    # mov #imm is a signed byte, so 142 can't be loaded in one go: half of it goes in the empty delay slot of a call
    # just before (r10 is saved across calls), and the old constant's place doubles it.
    (0x1F62E0, b'\x00\x09', bytes([0xea, PHYS // 2]), 'whole-storage erase: mov #%d,r10 in an empty delay slot' % (PHYS // 2)),
    (0x1F62EC, b'\xea\x3d', b'\x4a\x00', 'whole-storage erase: shll r10 -> %d blocks (was mov #61,r10)' % PHYS),
    (0x4E5708, bytes.fromhex('8c0e3000'), bytes.fromhex('8c104000'), 'OS main stack floor 0x8C0E3000 -> 0x8C104000'),
    (0x2D9698, bytes.fromhex('8c0a1c64'), bytes.fromhex('8c0e3000'), 'storage heap base -> 0x8C0E3000'),
    (0x2D969C, bytes.fromhex('0000dff8'), bytes.fromhex('0001fff0'), 'storage heap size 57,336 -> 131,056'),
    (0x2D96A0, bytes.fromhex('0000dfe8'), bytes.fromhex('0001ffe0'), 'storage heap first free block size'),
    (0x732A64, b'\x60\xf0', b'\x65\xf0', 'USB READ final CSW: status byte straight into r5'),
    (0x732A6A, b'\x65\x0c', b'\xe7\x00', 'USB READ final CSW: residue 0 (was last chunk residue)'),
    (0x732BCE, b'\x57\xfd', b'\xe7\x00', 'USB WRITE final CSW: residue 0 (was last chunk residue)'),
    # Unbricker: at boot, zero the bootcode USB ring pointers 0x8C04A59C/A5A0 (stale pointer = shared ring in OS ERROR)
    (0xB00300, b'\xff' * 24, bytes.fromhex('d103e00021021101d102412b00090009ac04a59ca0020294'), 'boot stub: zero rescue pointers, jmp 0xA0020294'),
    (0x020114, bytes.fromhex('a0020294'), bytes.fromhex('a0b00300'), 'OS entry first call -> boot stub'),
]
for off, old, new, what in P:
    assert d[off:off+len(old)] == old, (hex(off), d[off:off+2].hex(), what)
    d[off:off+len(new)] = new
    print('patched', hex(off), old.hex(), '->', new.hex(), what)
ver = bytes(d[0x20020:0x2002a])
const = 0x2FD0 if ver == b'02.00.0000' else 0x0FF0
cs = (sum(d[0x20000:0xB20000]) + sum(d[0xB5FEF0:0xB5FFF8]) + const) & 0xffffffff
struct.pack_into('>I', d, 0xB5FFF8, cs)
open(out, 'wb').write(d)
print('version', ver.decode('latin-1'), 'checksum', hex(cs), 'sha256', hashlib.sha256(d).hexdigest())
