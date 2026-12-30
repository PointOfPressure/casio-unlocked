# Building the Mac app

Where these steps stand on 30 December 2026: steps 2 and 3 were run as written on an Intel Mac with macOS 26.7.5, from a fresh
clone with the real `payload/` copied in. The build takes about 20 minutes on a busy four-core Mac. The app came out of its zip
and stayed open, and the self-test, run from inside the `.app`, passed. A build made the same way, without the notes for
eActivity, wrote the OS to a real 875 on 29 December.

The Mac app is this repository plus the same `payload/` the Windows and Linux builds use. Nothing in `payload/` depends on the
platform. With the made-up payload (`tools/stub-payload.py`) the app builds and its self-test runs, but it refuses every real
calculator, so an app that can jailbreak needs the real one.

## Tools

Built on macOS 15.7.7 and 26.7.5 (Intel) with Apple's command line tools (clang 17, `xcode-select --install`), Rust 1.97.1, Python 3 and
zstd. Full Xcode isn't needed: the shaders are made when the app starts.

libusb is compiled into the app (`rusb` with `vendored`). Without that the app uses Homebrew's libusb and doesn't start on a
Mac that has none. `tools/make-app.sh` stops if the binary needs a library from Homebrew.

## 1. The payload

Easiest: make it on Linux with `tools/pack-payload.sh`, as for the other builds, and copy the whole `payload/` folder, with the
hidden files (`cp -R payload/. …`, not `payload/*`). The full run of that script uses GNU `stat`, `sed -i` and `sha256sum`;
only `pack-payload.sh cgplus …` and `notes …` have run on a Mac.

What the script needs under `ref/`: the two jailbroken images, the two stock images, CASIO's flasher, `mpm.bin`, CG100+,
eActivity and the apps. The 875's 02.20 images are not extra inputs: the script makes all of them from the 876's.

The notes for eActivity (`NOTES.BIN`) are made from CG100+'s source, on a Mac or on Linux, in a clone of cg100-plus:

```sh
cgos/sim/build.sh                                        # needs CG100_OS, or the stand-in of cgos/sim/standin.py
python3 cgos/tools/allnotes.py /tmp/notes                # about 1,800 pages
```

A full run of `pack-payload.sh` takes them from `ref/notes`. In a payload that is packed already, this adds or replaces only them:

```sh
tools/pack-payload.sh notes /tmp/notes                   # payload/NOTES.BIN.zst, and its lines in SHA256SUMS and SIZES
```

Without that file the app doesn't compile. A payload from before it was added needs this step once. The pages use folders, which
eActivity shows since its build of 29 December 2026: pack one that is as new.

After packing, `payload/SHA256SUMS` should say:

| File | SHA-256 | Where it comes from |
|---|---|---|
| `flasher-bfd.bin` | `315ee0ab4a1a23d8efb06861009fc2ef9e939c51360eaaf91f363da84529c743` | the one 2.0.4 has |
| `menu-875.bin`, `menu-876.bin` | `7284235164dae16fbf15e984226126e4927eff8ce882ac77aedb2aa2f3eda4f2` | `mpm.bin` of 2.0.4 |
| `os-2.20-cu-876.bin` | `d030ef341e944daa20ff72a235cf370f37702417e7091daaba9ac2cf9681b09f` | the one 2.0.4 has |
| `os-2.00-cu-875.bin` | `38812300808d4f3074e38763cd973c693c8b8a2914068f8786d615049ead4b00` | the one 2.0.4 has |
| `os-2.20-stock-876.bin` | `b2bd6048463d062ef9dbc0019757ef4efcc7bd97527211582f5114eeb2b9d04a` | the one 2.0.4 has |
| `os-2.00-stock-875.bin` | `c0429c0aabe0bbbfe921d8ed541d698d1cf45f0167d80968bcb42ef814d35dbe` | the one 2.0.4 has |
| `os-2.20-cu-876-storage.bin` | `5708ec4231ab66d7a9f335409d9beb999c0fb7f2197f7896ffe1536e0ef88d59` | made: `make-storage-patch.py … 142 119` |
| `os-2.20-cu-875.bin` | `55db8cf32e5d7dbea2e25facdec4a6e41832506377a7084d8415a9c6cc461941` | made: model ID only |
| `os-2.20-stock-875.bin` | `1413bb39864b9590c80c3ba761b7a1791d5701b9f4fb3fc25c6d7bd9e89d95e7` | made: model ID only |
| `os-2.20-cu-875-storage.bin` | `3fd05a90e8be030b0cc5dd50d08a2bc2f2e49aa43d809901cf0f0e89e310c5cb` | made: 15 MB on an 875 |

## 2. Build and test

```sh
cargo build --release
target/release/casio-unlocked selftest
```

The self-test needs no calculator. It has to end with `SELFTEST PASSED`; with any FAIL, don't use the build. "the 875 image
is the one that was tested" fails when the payload makes another 15 MB image for the 875 than the one that ran on a real 875
on 29 December 2026: then something in the inputs is different. For release builds `CU_LOG_HOOK` is set as in
`tools/make-dist.sh`.

Apple silicon: `cargo build --release --target aarch64-apple-darwin` on or for such a Mac, then one app for both with
`lipo -create -output casio-unlocked INTEL ARM`. Not tried by us: only Intel has been built and run.

## 3. The app

```sh
tools/make-app.sh target/release/casio-unlocked     # dist/Casio Unlocked.app and dist/casio-unlocked-macos-ARCH.zip
tools/try-app.sh dist/casio-unlocked-macos-*.zip     # unzips it, checks the signature, starts it; it must stay open
```

It signs ad-hoc, which needs no Apple account. It isn't notarised, so on first start macOS blocks it: unzip, move the app to
Applications, open it once, then System Settings, Privacy & Security, Open Anyway
([Apple's steps](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac)).

USB: writing the OS needs root. The app asks with macOS's own password window (Get permission). USB Flash mode needs no root.
No driver has to be installed; CASIO's fxASPIDriver2 has to be off. The app doesn't update itself on a Mac.

## GitHub's runners

A Mac runner can compile it and run the self-test with the made-up payload. It can't make the real app from this repository
alone, because `payload/` isn't in it. That takes a private place for the payload that the workflow may read, or a Mac.
Runner names on 29 December 2026: `macos-15-intel` and `macos-26-intel` for Intel, `macos-15` and `macos-26` for Apple silicon
([GitHub's list](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)).

`.github/workflows/mac.yml` does it on both kinds: build, self-test, `tools/make-app.sh`, then `tools/try-app.sh` starts the app
out of its zip and looks if it stays open; last, one app for both kinds. It runs on pull requests that touch the code, and by
hand (Actions, mac, Run workflow).

On 29 December 2026 all its steps passed on `macos-26-intel`, with the made-up payload. The Apple silicon job has not run
yet: GitHub found no free Mac for it, and the job that makes one app for both kinds waits for it. A job that gets no Mac
ends as cancelled after 15 minutes, with no steps: that says nothing about the code.

## What has been tried where, on a Mac

| Feature | Real 875 (OS 02.20, Intel Mac) | Emulator | Pretend calculator |
|---|---|---|---|
| OS write with the add-in menu of 2.0.4, 15 MB storage kept, files kept | yes, 29 Dec 2026 | the image runs | yes |
| 15 MB of storage on an 875 that had 4.7 MB | yes, 27 Dec 2026, with the menu of 1.0.2 | the image runs | yes |
| CG100+ update in USB Flash, old part files removed | yes, 29 Dec 2026 | CG100+ starts | yes |
| eActivity from Games and apps | copied, 29 Dec 2026 | starts | yes |
| Get permission (macOS's password window) | yes, 29 Dec 2026 | | |
| Choosing CG100+'s files one by one | no | CG100+ starts with only the two files it can't do without | yes |
| Restore stock OS, Rescue, Storage size back to 4.7 MB | no | no | yes |
| Erase and restore | the steps, in a separate tool on 02.00 | no | yes |
| Notes for eActivity | no | the pages are drawn in CG100+'s simulator | yes, also with the real pages |
| Add files, the other apps | no | the apps start | yes |
| Update to another build under the same version number, without an OS write | no | the new files start | yes, with the real files |
| The `.app` itself, made by `tools/make-app.sh` | no | | the self-test runs from inside it |
| Any of this on an 876, or from an Apple silicon Mac | no | | the 876 part, on Intel |
