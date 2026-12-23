# Casio Unlocked installer

[![Discord](https://img.shields.io/badge/Discord-Join%20Casio%20Unlocked-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/RHapgDBtj7)
[![Download](https://img.shields.io/badge/Download-casio--unlocked.pages.dev-ff1a08?style=for-the-badge)](https://casio-unlocked.pages.dev/)

**Help, bug reports and new apps: [join the Discord](https://discord.gg/RHapgDBtj7)**.

The desktop app that jailbreaks the CASIO fx-CG100 / Graph Math+. Rust binaries for Windows 10/11 x64,
Linux x86_64 and macOS (the tested build is macOS x86_64), with a [GPUI](https://www.gpui.rs) window. It does this:

- **Jailbreak**: writes CASIO's OS with the add-in menu hook over CASIO's own OS Update protocol, then copies the
  add-in menu and the apps you tick in USB Flash mode. Open the
  menu on the calculator with HOME, then TOOLS.
- **15 MB storage**: on a model 876 with 02.20, Jailbreak also makes the storage 15 MB instead of 4.7 MB (the files
  on it are copied to the computer first and put back after), and CG100+ comes with giac. Builds made with
  `--features storage-875` do the same for a model 875 on 02.00. Other models and versions get the normal
  jailbreak. Tick **Legacy storage (4.7 MB)** to keep the storage as it was.
- **Restore stock OS**: writes CASIO's unmodified OS back. Files on the calculator stay.
- **Erase and restore** (Mac, model 875 on 02.00 only): for a calculator that starts but says File System ERROR, from
  OS Update mode. Erases every file, then writes CASIO's 02.00 (`src/recover.rs`). It asks for ERASE to be typed.
  The same steps worked on one real 875 on 22 December 2026, in a separate tool; as part of this app they have only
  run on the selftest's mock calculator. It can't restore a calculator on its OS ERROR screen. Steps, checks and
  limits: `docs/ERASE-AND-RESTORE-875.md`.
- **Add apps**: copies games and apps to a calculator that's already jailbroken, without writing the OS.
- **My files**: in the Apps step (and in Add apps), drop notes (.txt, .md), formula sheets (.md), tables (.csv),
  pictures (.png, .jpg) and PDFs on the window. The app converts them on the computer into the form CG100+'s
  Database > My files reads (`src/cudb.rs`; the format is `docs/cudb.md` in CG100+), shows the space they take,
  checks it fits with the apps, and copies them. Nothing is uploaded.
- **Update CG100+**: replaces CG100+ with the version inside the app (in USB Flash mode, or over CG100+'s own
  USB link while it runs on Linux and in the macOS build).

If a flash stops before anything is written (on Windows usually error 55, a calculator still settling on USB),
the app waits and tries again by itself, up to 3 more times. It never retries once the write has started.

**Supported:** model 876 on any OS version, and model 875 on 02.00.0202 or 02.00.2202. Other models and versions
are refused before anything is written. Model 875 is offered CG100+ only, until the other apps
have been tested on one.

## Questions

**Is Casio Unlocked the same as MPM?**
No. Casio Unlocked has its own OS hook and its own add-in loader. It does not install, run or automate MPM. MPM (the Math+ Mod) is a separate project by Lephenixnoir with its own Windows installer. The loader file on the calculator is called mpm.bin only so that existing installs keep working.

**What is MPM 3?**
There is no MPM 3. As of December 2026 the MPM installer is version 1.0 (beta) and its menu is version 1.1. Casio Unlocked is not a version of MPM.

**Does it work on a model 876 (the newer display)?**
Yes. On a model 876 it writes CASIO's OS 02.20 with the add-in hook, whatever version the calculator had (02.00.0212, 02.10 or 02.20). MPM's own installer supports only model 875 on 02.00.0202 or 02.00.2202.

**How do I know which model I have?**
The app reads the model and the OS version before it writes anything, and stops if they aren't supported.

**Can I use mpm.bin from another site?**
No. Copying an mpm.bin from MPM's or KhiCAS's download page replaces the Casio Unlocked loader, and the add-ins it installed may stop starting. CG100+ on 15 MB storage already includes giac, the maths engine behind KhiCAS.

**Can I use it in an exam?**
No. Before an exam, use Restore stock OS to put CASIO's own OS back.

**Downloads** (ready to run, with everything inside): https://casio-unlocked.pages.dev/

- Windows: https://casio-unlocked.pages.dev/dl/casio-unlocked-windows.zip
- Linux: https://casio-unlocked.pages.dev/dl/casio-unlocked-linux-x86_64.tar.xz

Each GitHub release here holds only `latest.json`, which the app reads on start to offer a newer version
(the builds themselves are on the site above).

Related repositories:

- [CG100+](https://github.com/PointOfPressure/cg100-plus): CASIO's OS rebuilt as an add-in, with exact answers
  and worked steps. The installer offers it first.
- [cg100-sdk](https://github.com/PointOfPressure/cg100-sdk): write your own add-ins, with a prebuilt toolchain.

## The payload is not in this repository

The app carries its files inside the binary, in `payload/`: CASIO's OS images (with and without the hook),
CASIO's flasher, the add-in menu, and the apps it offers (CG100+, CGDoom with the DOOM shareware WAD, Bad Apple
and others, each under its own authors' terms). None of that is ours to publish as source, so **`payload/` is
left out here**.

To compile without it (CI, code checks, pull requests), `tools/stub-payload.sh` writes empty payload files. That
build can't flash or copy anything: every file fails its SHA-256 check.

For a working build, put the inputs under `ref/` at the paths `tools/pack-payload.sh` names (the OS images, the
flasher, `mpm.bin`, the `.g3a` apps and their data files) and run:

```sh
tools/pack-payload.sh      # writes payload/*.zst, payload/SHA256SUMS, payload/SIZES, payload/CGOS.info
```

How the images are made is public: the hook, the loader (`mpm.bin`) and `tools/make-os.py`, which patches a stock
OS 02.00 / 02.20 image, are in [cu-loader](https://github.com/PointOfPressure/cu-loader) and rebuild 1.0.2's
images byte for byte. `tools/make-storage-patch.py` here turns the 02.20 image into the 15 MB storage one,
and `tools/make-storage-875.py` does the same for the 875's 02.00.

The app checks every file it unpacks against `payload/SHA256SUMS` and refuses on any mismatch, and its
selftest checks each OS image's CASIO checksum, so a wrong file can't be written to a calculator.

## Building

Rust (edition 2024), plus on Linux the usual GPUI libraries (xkbcommon, wayland, vulkan, fontconfig,
freetype). The Windows exe cross-builds from Linux with mingw:

```sh
cargo build --release                                   # Linux
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release --target x86_64-pc-windows-gnu  # Windows exe
cargo build --release --features storage-875            # macOS/Linux with 15 MB for model 875
target/release/casio-unlocked selftest                  # offline: mock calculator, no device needed
cargo run --release --features storage-875 -- selftest          # offline, 875 feature on
tools/make-dist.sh                                      # both builds, both selftests (wine), dist/
```

On macOS, build with the same `cargo build --release --features storage-875` command. The macOS binary uses
`rusb` and needs no kernel driver, but writing an OS needs root: press Get permission in the app, or start it with
`sudo`. The update check is off by default in local builds if
`CU_NO_UPDATE=1` is set.

The `storage-875` feature adds the 875's 15 MB image and lets an 875 with no OS be repaired. An
earlier build of that image has run on a real 875. The current one, where the calculator's own Initialize All
erases all 142 storage blocks instead of 61, has only run in an emulator, and the
876's image with the same fix has only been checked by the selftest; say so in any PR or bug report. Details: `docs/ERASE-AND-RESTORE-875.md`.

`vendor/gpui` is gpui 0.2.2 with two changes: its Windows shaders are compiled at run time (D3DCompile), so the
exe builds without fxc.exe, and on Linux its renderer makes a new window surface when the old one is lost.
`vendor/blade-graphics` is blade-graphics 0.7.1, changed to report a lost surface (ERROR_SURFACE_LOST_KHR, seen on
KDE Wayland) instead of panicking. `vendor/xattr` fixes a libc constant. Each keeps its own licence (Apache-2.0,
MIT). The changes are marked "Casio Unlocked patch".

Optional build-time settings (environment):

- `CU_LOG_HOOK`: a URL the app posts its log to after each step, so failures can be fixed. Unset: it sends
  nothing. Not in this repository.

At run time, `CU_NO_UPDATE=1` turns off the update check.

## Layout

`docs/REVERSE-ENGINEERING.md` records what the original CASIO installer does and which checked-in code
reproduces each part.

- `src/main.rs`: start-up, the `selftest` command, the root helper on Linux.
- `src/proto.rs`: CASIO's OS Update protocol (packets, sequence, a mock calculator for the selftest).
- `src/device.rs`, `src/job.rs`: the flash job and its retries; Linux runs it as root through pkexec, over SG_IO
  (`src/sg.rs`); Windows over SCSI pass-through (`src/spt.rs`); macOS directly over `rusb` (`src/mac.rs`).
- `src/payload.rs`: the packed files, their SHA-256 check, which OS image fits which model, the app list.
- `src/storage.rs`, `src/storage_win.rs`, `src/storage_mac.rs`, `src/apps.rs`: USB Flash mode: the drive, free
  space, copy, eject.
- `src/cudb.rs`: My files: notes, sheets, tables, pictures and PDFs converted for CG100+, its index merged.
- `src/layout.rs`, `src/files.rs`: the 15 MB storage: which layout the calculator has, the files saved and put back.
- `src/link.rs`, `src/usbfs.rs`, `src/mac_link.rs`, `src/lz.rs`: Update CG100+ over CG100+'s own USB link
  (Linux and macOS).
- `src/update.rs`: the app's own update (`latest.json`, SHA-256 check, swap, restart).
- `src/selftest.rs`: every job against the mock calculator, plus the OS images' CASIO checksums.
- `src/ui.rs`: the window. `src/log.rs`: `casio-unlocked.log`.
- `tools/`: `make-dist.sh` (both builds and selftests), `pack-payload.sh`, `stub-payload.sh`, `mkpatch.py` (the
  stock-OS patch), `make-storage-patch.py` (the 15 MB storage unlock), `release.sh`, `export-public.sh` (how this repo is made from the private tree).

## Contributing

Read `AGENTS.md` first. This repo is exported from a private tree that holds the payload, so pull requests are
ported over by hand: keep each one small and about one thing, and say what was run on a real calculator.

## Credits

- gint and the fxSDK by Lephenixnoir.
- giac by Bernard Parisse (GPL-3.0-or-later), in CG100+ on 15 MB storage.
- PDFs in My files are drawn with [hayro](https://github.com/LaurenzV/hayro) by Laurenz Stampfl (MIT/Apache-2.0).
- CGDoom by MPoupe and Lephenixnoir, from id Software's DOOM.
- Duet by Yatis and Lephenixnoir.
- Maverick Bird by Lephenixnoir, after Terry Cavanagh.
- Momento, Dumb Clicker Goto Edition and ProtoMine by KikooDX.
- Bad Apple!! by ZUN and Alstroemeria Records, video by Anira.
- [NESizm](https://github.com/tswilliamson/nesizm) and [Prizoop](https://github.com/tswilliamson/prizoop) by Tim Williamson (MIT), CG100 ports by xamero.
- [Abyss](https://github.com/TheoPetreanu/abyss-cg100) by ~TanksForDying (GPL-2.0-or-later), after Krillion. ABYSS.DAT is CC BY-SA 4.0, with word frequencies from [wordfreq](https://github.com/rspeer/wordfreq) by Robyn Speer and words from [SCOWL](http://wordlist.aspell.net/).

The other CG100 ports, CG100+, Pips and the Bad Apple player are by Casio Unlocked. The originals and their authors are credited above.

## Licence

LGPL-3.0-or-later: see `LICENSE` (the GNU Lesser General Public License v3) and `COPYING` (the GNU General
Public License v3 it builds on). The payload files are not covered by it. CG100+ is GPL-3.0-or-later from 1.0.0;
its source is at [cg100-plus](https://github.com/PointOfPressure/cg100-plus).

Not affiliated with CASIO. Jailbreaking can leave a calculator needing a reflash; use at your own risk.

Questions or a failed flash? Ask in the [Discord](https://discord.gg/RHapgDBtj7). The downloads send their log to us
after each step by themselves, so there's no need to post it.
