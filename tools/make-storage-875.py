#!/usr/bin/env python3
"""Makes the 15 MB storage image for a model 875 from Casio Unlocked's OS 02.00 image.

Usage: python3 -I make-storage-875.py os-2.00-cu-875.bin OUT.bin

The changes are those of Casio Unlocked's tools/make-storage-patch.py (OS 02.20, model 876, LGPL-3.0-or-later,
https://github.com/PointOfPressure/casio-unlocked), moved to the same code in OS 02.00. Nothing is written unless the
input, every place, CASIO's checksum and the result are as expected. It only makes a file: it never talks to a
calculator. Without the two lines of part 6 the image (SHA-256 312bea43...) has run on one real 875; with them it
has only run in an emulator."""
import hashlib
import struct
import sys

CU200 = "56b32efd5b386bd0290c3f9b8150bfafc082fdd3518124165faee97ae14ee3e8"
OUT = "0e61abc0b4df0aa627d9c5989f88e76fdaa99b0391c3e35d475bbc79d2bbd878"
SUM = 0xB5FFF8
BLOCKS = 142  # 128 KiB flash blocks for storage (CASIO: 61)
FILES = 119  # of them for files (CASIO: 38); the other 23 stay spare, as in CASIO's OS
SECTORS = FILES * 248  # 512-byte sectors the file system may use (CASIO: 9424)

PATCH = [  # (offset, old bytes, new bytes, what)
    # 1. how big the storage is
    (0x349EAA, "e13d", f"e1{BLOCKS // 2:02x}", "flash blocks 61 -> 142 (71, doubled by the next line)"),
    (0x349EB2, "5543", "4100", "double it"),
    (0x349EAC, "e226", f"e2{FILES:02x}", "blocks for files 38 -> 119"),
    (0x34A050, "24d0", f"{SECTORS:04x}", "file system limit (read, write)"),
    (0x34A276, "24d0", f"{SECTORS:04x}", "file system limit (range check)"),
    # 2. how far the flash driver may go: 0x1380000 past the storage's start 0xC80000 is the 32 MB chip's end
    (0x27ED86, "0000", "0138", "the number 0x0138, for the next two"),
    (0x27ECA0, "e57a", "9571", "read limit"),
    (0x27ED6C, "e27a", "920b", "address limit"),
    (0x6C1420, "61f26243e67a321c", "6243325ce64e4608", "write limit"),
    (0x6C168A, "0000", "009c", "the number 156, for the next one"),
    (0x6C14E6, "e23d", "92d0", "erase limit in blocks"),
    # 3. more memory for the bigger block table
    (0x46E140, "8c0e3000", "8c104000", "the OS main stack gives up 132 KiB at its bottom"),
    (0x275698, "8c0a0784", "8c0e3000", "storage driver memory: moved there"),
    (0x27569C, "0000dff8", "0001fff0", "storage driver memory: 57,336 -> 131,056 bytes"),
    (0x2756A0, "0000dfe8", "0001ffe0", "storage driver memory: first free piece"),
    # 4. USB: long transfers ended with a wrong "bytes left" count, so Linux and macOS saw them as cut short
    (0x6BA938, "60f0", "65f0", "USB read: final status"),
    (0x6BA93E, "650c", "e700", "USB read: 0 bytes left"),
    (0x6BAAA2, "57fd", "e700", "USB write: 0 bytes left"),
    # 5. at start, clear two old USB pointers that could leave the calculator in OS ERROR
    (0xB00300, "ff" * 24, "d103e00021021101d102412b00090009ac04a59ca0020294", "start-up code"),
    (0x020114, "a0020294", "a0b00300", "run it first"),
    # 6. the OS's own whole-storage erase (Initialize All) did only 61 blocks. mov # takes a signed byte, so 142 is
    # made from 71: loaded in the empty delay slot of a call just before (r10 is saved across calls), then doubled.
    (0x19B7F8, "0009", f"ea{BLOCKS // 2:02x}", "whole-storage erase: 71"),
    (0x19B804, "ea3d", "4a00", "double it"),
]


def checksum(img):
    return (sum(img[0x20000:0xB20000]) + sum(img[0xB5FEF0:SUM]) + 0x2FD0) & 0xFFFFFFFF


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    img = bytearray(open(sys.argv[1], "rb").read())
    got = hashlib.sha256(img).hexdigest()
    if got != CU200:
        sys.exit(f"refused: {sys.argv[1]} has SHA-256 {got}, expected {CU200}")
    if checksum(img) != struct.unpack_from(">I", img, SUM)[0]:
        sys.exit("refused: the input's CASIO checksum is wrong")
    for off, old, new, what in PATCH:
        old, new = bytes.fromhex(old), bytes.fromhex(new)
        if len(old) != len(new) or img[off:off + len(old)] != old:
            sys.exit(f"refused: unexpected bytes at {off:#x} ({what})")
        img[off:off + len(new)] = new
        print(f"{off:#08x}  {old.hex()} -> {new.hex()}  {what}")
    struct.pack_into(">I", img, SUM, checksum(img))
    got = hashlib.sha256(img).hexdigest()
    if got != OUT:
        sys.exit(f"refused: the result has SHA-256 {got}, expected {OUT}")
    with open(sys.argv[2], "wb") as f:
        f.write(img)
    print(f"{sys.argv[2]}: {len(img)} bytes, SHA-256 {got}")


main()
