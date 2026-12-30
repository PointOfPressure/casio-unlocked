# AGENTS.md

Read this before changing anything here. It is for coding agents and for people; CLAUDE.md points here.

## What this is

Casio Unlocked, the desktop app that jailbreaks the CASIO fx-CG100 / Graph Math+: it writes CASIO's OS with the
add-in menu hook over CASIO's own OS Update protocol, copies the menu and apps in USB flash drive mode, and can put
the stock OS back. Rust 2024, GPUI window, one binary per platform (Linux x86_64, Windows x64). Layout: README.md.

This repo is exported from a private tree that also holds the payload; pull requests are ported over by hand, so
keep each one small and about one thing.

## Set up and build

    python3 tools/stub-payload.py               # empty payload/: compiles, but can't flash (see below)
    cargo build --release
    cargo clippy --release

Linux needs the GPUI libraries (Ubuntu: `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev
libfontconfig-dev libfreetype-dev libx11-xcb-dev libxcb1-dev`). Windows exe: cross-build with mingw (README.md).
CI (`.github/workflows/ci.yml`) builds with the stub payload on every push and PR.

`payload/` (CASIO's OS images, the flasher, the menu, the apps) is never in this repo and never committed.
`target/release/casio-unlocked selftest` needs the real payload: it runs every job against a mock calculator
(`src/proto.rs`) and checks the OS images' CASIO checksums. With the stub, say in the PR that it wasn't run.

## Done means

1. `cargo build --release` and `cargo clippy` pass with no new warnings, on Linux; Windows-only code
   (`storage_win.rs`, `spt.rs`, `cfg(windows)`) also cross-builds for `x86_64-pc-windows-gnu`.
2. With the real payload: `selftest` passes on Linux and under Wine (`tools/make-dist.sh` does both).
3. Anything that touches the flash path (`proto.rs`, `job.rs`, `device.rs`, `sg.rs`, `spt.rs`, `payload.rs`) has
   a selftest case, and the PR says it has not been run on a calculator until it has.
4. The PR says plainly what was run on a real calculator and what was not (template in `.github/`). Building is not
   testing. Never write "works" for something only compiled or only run against the mock.

## Rules that keep calculators alive

- Never run a flash, OS update, USB copy or eject against a real calculator unless the person you work for says so
  for that step. The selftest's mock calculator is the only device you use on your own.
- Every file written to a calculator is checked against `payload/SHA256SUMS` first, and OS images against CASIO's
  checksum. Never weaken, skip or bypass those checks, not even behind a flag.
- Model rules are deliberate: 876 on any OS; 875 (experimental) on CASIO's 02.00, 02.10 and 02.20 only, with
  15 MB of storage on 02.20 only (run on a real 875, 27 Dec 2026) and left alone on 02.00. Don't
  widen them without a real calculator of that kind tested.
- The Linux flash runs as root through pkexec: keep that part small, take no paths or commands from outside, and
  never add network access to it.
- A failure must end on a screen that says what happened and what to do, and in `casio-unlocked.log`.
- The log hook (`CU_LOG_HOOK`) and any token or key stay out of the code and the repo.

## Style

- Match the code around you; `cargo fmt` only on lines you touch.
- No new crates without a reason in the PR (binary size matters: each download must stay small).
- Text in the window: short, plain, no jargon. Say what the person should do next.
- Credit other people's apps and code by name and licence (README Credits, the app's credit line).

## Where to ask

Issues here, the [Casio Unlocked Discord](https://discord.gg/RHapgDBtj7).
