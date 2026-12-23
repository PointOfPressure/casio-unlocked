# OpenCode implementation report

**Project:** Casio Unlocked installer
**Worktree:** `storage-875`
**Date:** 20 December 2026
**Status:** macOS jailbreak path confirmed on real hardware; no commit or pull request has been created yet.

## Executive summary

This work took the existing Casio Unlocked installer source and completed the macOS path instead of leaving
macOS as a placeholder. It also carried the model-875 storage-expansion branch into the newer installer tree.

The result is a real macOS GUI binary that:

- detects CASIO USB Update and USB Flash modes;
- opens the OS Update transport through `rusb`;
- sends the existing C0/C1/C2 vendor SCSI commands;
- uploads the flasher, survives the calculator reboot/re-enumeration, and continues;
- writes through the existing checked OS-update protocol;
- handles USB Flash volumes through macOS `/Volumes` and `diskutil`;
- updates CG100+ over its `ff/77` vendor link;
- includes the model-875 02.00 storage image behind `storage-875`;
- runs the full offline mock selftest with 299 checks and zero failures.

The macOS x86_64 build was run with administrator privileges against the real calculator. The UI reached
the flasher handoff, the calculator rebooted, the transport reconnected after the fix, and the selected
`jailbreak+storage` operation completed successfully.

The calculator's post-flash FAT volume size was not independently measured in this session. Therefore,
the real macOS jailbreak is hardware-confirmed, while the exact 15 MB 875 capacity still needs a separate
measurement before it should be described as hardware-verified.

## Starting point

The installer source already contained the core cross-platform implementation:

- `src/proto.rs`: CASIO OS Update packet format, sequence, checks and mock transport;
- `src/job.rs`: model/version selection and flash job;
- `src/sg.rs`: Linux SG_IO transport;
- `src/spt.rs`: Windows SCSI pass-through transport;
- `src/storage.rs`: USB Flash file operations;
- `src/link.rs`: CG100+ update protocol;
- `src/selftest.rs`: offline mock-calculator checks.

The public working tree had partial macOS files from an earlier port, but the newer `v1.0.2` storage-875
tree did not include them. The payload in the public checkout was stubbed, so the real-payload tree under
the private work area was used for the build. CASIO OS images and dumps remain outside the repository.

## macOS OS Update transport

### `src/mac.rs`

`src/mac.rs` is the macOS equivalent of Linux `src/sg.rs` and Windows `src/spt.rs`.

It provides:

1. CASIO USB detection through `system_profiler`, `ioreg`, and a diskutil fallback.
2. Product filtering for vendor `07cf` and update products `6101` and `6102`.
3. `rusb` device opening and interface claiming.
4. Bulk-only transport framing:
   - CBW signature `USBC`;
   - CSW signature `USBS`;
   - command direction and transfer length;
   - vendor CDB opcodes C0, C1 and C2.
5. C0 status polling before writes and reads.
6. C2 writes in the existing `CHUNK` size.
7. C1 reads until the requested byte count is complete.
8. timeout and transport errors mapped into the existing `Fail` types.
9. interface release and re-open after the calculator reboot.

The existing protocol implementation remains the source of truth. The macOS transport does not duplicate
packet construction, image validation, model checks, checksum checks or write sequencing.

### Reconnect bug and fix

The first macOS implementation waited for a different product ID after the flasher upload. That was wrong:
the calculator reboots but keeps product `07cf:6102`. The UI consequently stayed at:

```text
flasher uploaded, waiting for the calc to come back on USB
```

The next implementation waited for the device to disappear and then return, but macOS enumeration via
`system_profiler` was not reliable during the transition.

The final implementation uses direct `rusb` enumeration and compares the calculator's USB bus/device
address, matching the Linux transport's device-number behavior. A reboot keeps the product ID but gives
the re-enumerated device a new address. The reconnect loop now:

- releases the old interface;
- waits up to the existing reconnect timeout;
- detects a matching CASIO Update device with a new bus/address;
- waits briefly for the device to settle;
- opens and claims the new interface;
- resumes the existing protocol.

This was the change that turned the real macOS run from a two-minute timeout into a successful operation.

## macOS USB Flash storage

### `src/storage_mac.rs`

The macOS storage implementation:

- scans `/Volumes`;
- requires CASIO USB Flash product `6103`;
- accepts both the legacy 4.7 MB volume and the expanded approximately 15 MB volume;
- checks FAT/MS-DOS characteristics where available;
- uses `statvfs` and `diskutil` for volume sizing;
- identifies the device node and whole disk;
- mounts through `diskutil` when necessary;
- synchronizes writes;
- rereads after unmount/remount;
- unmounts and ejects through `diskutil`.

The CASIO vendor-ID/product gate is important: a generic small FAT USB stick must not be mistaken for the
calculator.

## macOS CG100+ cable update

### `src/mac_link.rs`

`src/mac_link.rs` implements the `link::Pipe` trait with `rusb` for the gint/fxlink vendor interface:

- vendor `07cf`;
- product `6102`;
- interface class `ff`;
- interface subclass `77`;
- bulk IN and OUT endpoints.

It supports:

- opening and claiming the vendor interface;
- `send`;
- timed `recv`;
- release and close;
- presence checks;
- reopening after the link disappears;
- elapsed-time tracking required by `link::put`.

The existing `src/link.rs` protocol remains unchanged and handles `putstat`, `putb`, `putc` and `pute`.

## Model-875 storage expansion

### Feature flag

`Cargo.toml` now defines:

```toml
storage-875 = []
```

The feature is intentionally explicit because the 875 storage image had not yet been run on real hardware
when this branch was started.

### Payload

With the feature enabled:

- `os-2.00-cu-875-storage.bin.patch` is embedded;
- the derived 875 storage image is built and checked;
- `Kit::M875.storage_image()` returns the 02.00 storage image;
- model 875 no-OS repair can be selected after layout probing;
- the existing SHA-256 and CASIO image checks still apply.

The storage image is derived from the local 875 02.00 jailbreak image using the project-specific
`tools/make-storage-875.py` mapping. The expected derived-image SHA-256 is:

```text
312bea43e09871ff08fe60183dffa84c5c1ac59faad2d0cba3f7ed6e72bf6779
```

### Layout probing

`src/layout.rs` now recognizes storage configuration locations for both OS versions:

- 02.20: `0x3A_EF02`;
- 02.00: `0x34_9EAA`.

The stock and expanded configuration byte patterns are checked before choosing `Stock`, `Big` or
`Other`. Existing file-save safeguards remain in force: a layout-changing operation must not erase the
calculator storage unless files have been saved successfully.

### No-OS repair

An 875 with no running OS cannot report its OS version. For the storage-875 feature, the model ID plus
`Found::NoOs` result is enough to select the 875 kit. This does not bypass the later checks:

- the image must be the correct size;
- the image version field must be valid;
- the calculator ID must match;
- the payload hash must match;
- the CASIO checksum must match;
- layout decisions and file-preservation rules still run.

An 875 reporting an unsupported version, including 02.10, remains refused.

## Installer integration

`src/device.rs` now has macOS branches for:

- USB mode classification;
- transport open;
- direct flash worker;
- rescue worker;
- CG100+ cable update;
- macOS-specific link handling.

`src/main.rs` registers `mac` and `mac_link` only on macOS. Linux and Windows paths remain separate.

`src/storage.rs` maps the macOS implementation and exports `total` and `reread` consistently with the
other platforms.

`src/ui.rs` recognizes either model's storage image when deciding whether the selected operation is the
expanded-layout operation.

## Documentation and distribution changes

Updated:

- `README.md`;
- `packaging/dist/README.txt`;
- `docs/REVERSE-ENGINEERING.md`;
- `tools/make-dist.sh`.

Added:

- `docs/OPENCODE-IMPLEMENTATION-REPORT.md`;
- `docs/PR-opencode.md`;
- `src/mac.rs`;
- `src/mac_link.rs`;
- `src/storage_mac.rs`.

The README now states that the tested macOS binary is x86_64. It does not claim Apple Silicon support
without an arm64 build.

## Verification evidence

### Build

Command:

```sh
CARGO_PROFILE_RELEASE_OPT_LEVEL=z \
  cargo build --release --features storage-875
```

Result: successful release build. The final tested binary was:

```text
target/release/casio-unlocked
size: 23,249,364 bytes
SHA-256: d77dce5e76d40abf5de87b3f6fb0e6073c13456ce41aba5cc7fb5619a40db9cb
```

`cargo check --release --features storage-875` also completed successfully. Remaining warnings are in
vendored GPUI/Metal code plus the existing unused variable in `src/log.rs`; there are no compile errors.

### Offline selftest

Command:

```sh
cargo run --release --features storage-875 -- selftest
```

Result:

```text
SELFTEST PASSED
299 checks
0 failures
```

The selftest covers OS checksum validation, model selection, packet behavior, storage layout changes,
no-OS cases, file preservation, app sizing and My files conversion. It uses a mock calculator and is not
a substitute for hardware testing.

### CG100+ payload

The CG100+ add-in copied to the calculator's USB Flash volume was verified:

```text
size:    1,952,688 bytes
SHA-256: bc93a83d610911932aede6bf0e70ddf5c5c91467cd83c7f70286908d6cdbdc74
cmp: identical
```

The volume was unmounted and ejected after verification.

### Real macOS run

The installer was started as root because the initial non-root attempt failed at interface claim:

```text
claim: Access denied (insufficient permissions)
```

The elevated run detected the calculator, read version `02.00.2202`, uploaded the flasher, rebooted the
calculator, reconnected using the corrected rusb logic, and completed the selected `jailbreak+storage`
operation. The user confirmed that it worked.

Not recorded:

- an independent post-operation USB Flash volume-size measurement;
- a separate real-hardware Restore test;
- a separate real-hardware Add apps test;
- a separate real-hardware CG100+ cable-update test.

## Safety and scope

- No commit or push was made.
- No CASIO OS dump or image was added to the repository.
- No destructive reset or broad cleanup was run.
- The explicit flash authorization applied to the CGOS.g3a USB Flash copy and the subsequent installer run.
- The installer still validates payload SHA-256 values and CASIO image checksums before writing.
- The 875 storage feature should remain clearly marked as requiring independent capacity measurement.
