# What the original installer does, and how this app reproduces it

This is a code-level inventory, not a claim that any build has been proven on a real calculator.
The private reverse-engineering notes (`CG100-KNOWLEDGE`, `REPORT-storage1.md`, `ref/restore/cg100_restore.py`)
are not in this exported tree, so the facts below come from the checked-in implementation and its comments.

## CASIO OS Update protocol

`src/proto.rs` is the port of `ref/restore/cg100_restore.py`. It says it uses the same packets, order and
checks, and the selftest prints packet hashes so the Python implementation can be compared byte for byte.
The sequence is:

1. `05 00` opening check. `15 04` means the bootcode's OS ERROR screen.
2. `01 07`, `01 0A`, then `01 06`; if `01 06` is not ACKed, device info is skipped, as the official app does.
3. `01 01` device info; the 188-byte reply carries the OS version at offset `0x60..0x6A`.
4. Upload CASIO's flasher with `01 56` and `0x1000`-byte `02 56` packets, then reconnect.
5. `01 0A` (reply ignored), `01 4F`, role swap `03 00`, `fls0` announce.
6. Read back 64 KiB in 256 packets.
7. `01 57` write packets, then `01 58` with the negated 16-bit sum; up to three retries on rejection.
8. `18 00` terminate OK, `18 04` terminate error.

Packet bodies are escaped (`\` doubled; bytes below `0x20` become `\` plus byte+`0x20`) and checksummed with
the negated low byte. `check_image()` requires a `0xB60000`-byte image with a dotted version at `0x20020`.
`check_before_write()` copies the calculator's 6-byte ID into the image, exactly as the original does; the
bootcode is never written.

## USB modes and platform transports

The calculator appears as `07cf:6101`/`07cf:6102` in OS Update mode, `07cf:6103` in USB Flash mode, and as
`07cf:6102` with gint's vendor interface `ff/77` when CG100+ is running with the cable in.

- Linux: `src/sg.rs` sends vendor SCSI C0/C1/C2 over SG_IO; `src/usbfs.rs` owns the CG100+ vendor link.
- Windows: `src/spt.rs` sends the same CDBs through `IOCTL_SCSI_PASS_THROUGH_DIRECT`.
- macOS: `src/mac.rs` uses `rusb` for the C0/C1/C2 USB mass-storage commands, and `src/mac_link.rs` uses
  `rusb` for the CG100+ `ff/77` link. `src/storage_mac.rs` uses `/Volumes` plus `diskutil` for USB Flash.

The timing constants and retries are documented in `src/spt.rs` and `src/device.rs`: the bootcode polls at
400 ms, the flasher after reconnect at 20 ms, and a pre-write failure is retried up to four times total.
Nothing is retried after the OS write has started.

## OS images, storage layout and files

`src/payload.rs` embeds zstd streams, checks every unpacked file against `payload/SHA256SUMS`, and derives
stock and storage-unlocked images from patches in the same format (`tools/mkpatch.py`: `CUP1`, BE32 offset,
BE32 length, bytes). The two OS images share one zstd stream because most of their bytes are identical.

`src/layout.rs` reads the storage config bytes in each OS (`0x3A_EF02` on 02.20, `0x34_9EAA` on 02.00) and
uses both the flasher's range-sum answer and the USB Flash drive size to decide between 4.7 MB and 15 MB.
A layout change is never made without backing the files up first (`src/files.rs`): every file is read twice,
written to the computer, and checked; `mpm.bin` is restored first so an interrupted restore still boots.

`src/cudb.rs` converts notes, sheets, tables, pictures and PDFs into CG100+'s `Database > My files` format
and writes `INDEX.TXT` last, so an interrupted copy leaves the old index intact.

## CG100+ cable update

`src/link.rs` implements the add-in's `putstat` / `putb` / `putc` / `pute` protocol. `pute` has no answer:
CG100+ closes the link, replaces `CGOS.g3a` in 32 KiB parts, records the result in `PUTLAST.TXT` and exits
with 3; the menu restarts it. Packed uploads are capped at 900 KiB because larger malloc blocks collided
with memory the OS still used.

## Validation lines

`src/selftest.rs` mirrors the Python selftest and checks the CASIO checksum of each OS image. The macOS
build adds no new flash protocol: it reuses the checked `proto.rs`, `job.rs`, `payload.rs` and `layout.rs`
paths. The 875 storage image is built from Casio Unlocked's own 02.20 storage patch by
`tools/make-storage-875.py` and checked against the same SHA-256 list.

A mock-selftest proves packet and file-check logic; it is not a substitute for hardware testing. On 20 Dec
2026, the macOS x86_64 build was run as root against the real calculator in OS Update mode. The UI reached
the flasher handoff, the calculator rebooted and re-enumerated, and the jailbreak+storage operation completed
successfully. The post-flash FAT volume size was not independently recorded in this session, so the 15 MB
875 expansion still needs that separate measurement before being called hardware-verified.
