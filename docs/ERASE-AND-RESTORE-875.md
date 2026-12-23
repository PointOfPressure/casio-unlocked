# Erase and restore for model 875, and the storage erase fix

## When to use it

For an fx-CG100 model 875 on OS 02.00.0202 or 02.00.2202 that still starts, but stops at **File System ERROR**
because its storage was written in another layout. Mac only.

**It deletes every file on the calculator** and writes CASIO's own OS 02.00. It does not work from the **OS ERROR**
screen, and refuses every other model and version.

## How to use it

1. Put fresh batteries in the calculator, plug the computer into its charger, and quit other CASIO programs.
2. Start Casio Unlocked. If it asks, press **Get permission** and type the Mac password in the macOS window: macOS
   lets only root claim the calculator's USB interface. The app never sees the password.
3. Plug the cable in and choose **OS Update** on the calculator.
4. Press **Erase and restore**, type `ERASE`, and press the button.
5. Leave the cable, the calculator and the computer alone for about 8 minutes.

If it stops while the OS is being written, don't unplug or restart the calculator: press the button again at once.

To run every check without writing: `sudo target/release/casio-unlocked dryrun recover-875`.

## What it does

`src/recover.rs` stops before the first erase unless all of this is true:

- the OS image is CASIO's 02.00, by a SHA-256 pinned in the source, and its own checksum is right;
- the calculator is an 875 on a supported version, and its first 64 KiB equal CASIO's;
- its flasher answers memory checks truthfully (one right sum, one wrong sum), and the chip is 32 MB.

Then it blanks the storage (0x0C80000-0x1FFFFFF), has the calculator verify that, writes the OS
(0x0020000-0x0B5FFFF) and has that verified too. Nothing below 0x20000, the start-up code, is ever written.

## The Mac's USB code

An 875 in OS Update mode shows up as 07cf:6101, a vendor interface that takes the packets straight over bulk. The
running flasher is 07cf:6102 and takes them inside CASIO's SCSI commands. `src/mac.rs` now handles both. While a
write runs, the Mac is kept awake, and Ctrl-C or closing the Terminal window doesn't end the write halfway.

## The storage erase fix

The OS's own **Initialize All** erased 61 flash blocks, which is all of CASIO's storage. The 15 MB images use 142
blocks but kept that count, so 81 blocks kept old data and the storage then accepted no files.
`tools/make-storage-patch.py` (876) and `tools/make-storage-875.py` (875) now correct the count. The selftest
compares it with the storage size in every image.

A calculator that already has the 15 MB storage keeps the old count until it is jailbroken again with a build that has
the fix. Until then, don't choose Initialize All on it.

Payloads made before this change don't have the fix: run `tools/pack-payload.sh` again, or the selftest fails.

## What has been tested

| | Selftest (mock calculator) | Emulator | Real calculator |
|---|---|---|---|
| Erase and restore, in this app | yes | no | **no** (a separate tool did the same steps on one 875, 22 Dec 2026) |
| USB 07cf:6101 code and Get permission, in this app | only the parts without USB or the password | no | **no** |
| 875 15 MB image with the erase fix | yes | yes: 142 blocks erased, 13.6 MB written and read back after a restart | **no** (the image without the fix ran on one 875) |
| 876 15 MB image with the erase fix | yes | no | **no** |
