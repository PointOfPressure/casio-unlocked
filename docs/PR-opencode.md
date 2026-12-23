# PR dossier: `opencode`

**Proposed PR title:** `Add a real macOS installer path and model-875 storage support`
**Proposed author/label:** `opencode`
**Base:** Casio Unlocked `v1.0.2` / branch `storage-875`
**Status:** prepared documentation and working-tree changes; not committed, pushed or opened.

## PR summary

This PR makes the existing Casio Unlocked installer usable on macOS instead of compiling a placeholder
path. It ports the already implemented CASIO OS Update transport to `rusb`, adds macOS USB Flash handling,
adds the CG100+ vendor-link transport, and carries the 875 02.00 storage-expansion image behind an explicit
feature flag.

The PR does not replace the protocol implementation. It reuses the existing packet builder, flash sequence,
model/version restrictions, image checks, storage-layout decisions, file backup safeguards, app copying,
My files conversion and selftest.

## Why this PR exists

Before this work:

- macOS could not claim the calculator's USB Update interface;
- macOS had no real C0/C1/C2 transport;
- macOS storage detection only covered the old small-volume assumption;
- CG100+ cable update was explicitly unavailable on macOS;
- the 875 storage image existed only in the newer private branch and was not integrated into the macOS
  installer build;
- the reconnect logic had no real macOS device-address handling.

The user-visible failure was a UI stuck at “getting ready” after the calculator rebooted during flasher
handoff. The final fix detects the re-enumerated USB address directly through libusb.

## Scope

### Included

1. macOS USB Update transport through `rusb`.
2. macOS USB Flash volume detection, mounting, rereading and ejecting.
3. macOS CG100+ `ff/77` vendor-link transport.
4. macOS device/reconnect integration in the existing installer worker.
5. `storage-875` feature and 875 02.00 storage image integration.
6. 02.00 storage-layout probing.
7. no-OS 875 selection for the storage feature.
8. updated build/distribution documentation.
9. reverse-engineering and implementation documentation.
10. macOS build/selftest support in the distribution script.

### Explicitly not included

- CASIO proprietary source code;
- CASIO OS images or dumps in Git;
- a new flash protocol;
- weakening of SHA-256, model, version or CASIO checksum checks;
- automatic flashing without user action;
- an arm64 or universal macOS binary;
- a claim that every 875 storage capacity has been independently measured;
- a real-hardware Restore/Add apps/My files/cable-update test matrix.

## File-by-file change map

### `Cargo.toml`

- Adds `rusb = "0.9"` for macOS.
- Adds the `storage-875` feature.

### `Cargo.lock`

- Locks the new `rusb` dependency graph and its platform dependencies.

### `src/main.rs`

- Registers `mac` and `mac_link` on macOS.

### `src/mac.rs` — new

- Detects CASIO products.
- Opens `07cf:6101`/`6102`.
- Implements C0 status, C1 read and C2 write through USB mass-storage bulk transfers.
- Handles CBW/CSW framing.
- Releases and reopens the interface after reboot.
- Uses direct libusb bus/address comparison for reconnect.

### `src/mac_link.rs` — new

- Implements `link::Pipe` over the CG100+ `ff/77` bulk interface.
- Supports send, receive, close, presence, reopen and elapsed time.

### `src/storage_mac.rs` — new

- Finds the calculator's FAT volume under `/Volumes`.
- Requires CASIO USB Flash product `6103`.
- Supports both 4.7 MB and approximately 15 MB volumes.
- Uses `diskutil`, `statvfs`, synchronization, remount and eject.

### `src/device.rs`

- Adds macOS USB classification and transport opening.
- Runs flash and rescue work directly on macOS.
- Routes CG100+ updates through `MacLink`.
- Reuses the existing retry/failure machinery.

### `src/storage.rs`

- Maps macOS storage implementation.
- Exports macOS `total` and `reread`.
- Keeps Linux and Windows implementations separate.

### `src/payload.rs`

- Embeds the optional 875 storage patch when `storage-875` is enabled.
- Derives and validates the 875 15 MB image.
- Allows an 875 no-OS result only for the storage-enabled build.

### `src/layout.rs`

- Recognizes the 02.00 storage configuration address in addition to 02.20.
- Preserves existing storage probing and “save files before changing layout” safeguards.

### `src/job.rs`

- Probes layout before applying the model selection.
- Passes no-OS state to the model/version selector.
- Allows the 875 storage job in the feature-enabled build.

### `src/ui.rs`

- Recognizes either model's storage image as an expanded-layout operation.

### `src/selftest.rs`

- Runs storage checks for every enabled kit.
- Adds model-875-specific storage cases.
- Adds fallback and helper-line round-trip checks.

### `README.md`

- Documents macOS support as tested x86_64.
- Documents `storage-875`.
- Documents macOS build and selftest commands.
- Documents macOS transport and CG100+ link files.

### `packaging/dist/README.txt`

- Adds macOS usage notes.
- Describes the storage-875 build flag.

### `tools/make-dist.sh`

- Builds and selftests a macOS storage-875 binary when run on Darwin.
- Packages a macOS archive alongside the existing Linux and Windows artifacts.

### `docs/REVERSE-ENGINEERING.md`

- Describes the original installer behavior, protocol stages, payload checks, layout probing and link
  protocol.

### `docs/OPENCODE-IMPLEMENTATION-REPORT.md`

- Records the implementation, debugging history and validation evidence.

## Technical design

### Transport layering

The PR deliberately keeps platform transport below `proto.rs`:

```text
UI
  -> device/job
    -> proto::Transport
      -> mac::MacTransport
      -> sg::SgTransport
      -> spt::SptTransport
```

This ensures that macOS uses exactly the same:

- packet encoding;
- packet checksum;
- escape rules;
- image preparation;
- model restrictions;
- CASIO checksum verification;
- flash write and verify sequence;
- failure handling.

### Why `rusb`

macOS does not expose the Linux SG_IO device API and the existing Windows pass-through API is not portable.
`rusb` provides the needed USB device enumeration, interface claim, bulk transfer and release operations
without adding a custom kernel driver.

The real run required administrator privileges to claim the calculator's interface. The installer must
therefore be launched with the appropriate macOS authorization in the current implementation.

### Reconnect semantics

The flasher upload deliberately causes the calculator to reboot/re-enumerate. A product ID comparison is
not sufficient because the calculator keeps the same `07cf:6102` identity. Direct bus/address comparison
is used to recognize the new USB instance.

This is the key behavioral fix from the real hardware run.

## Test plan

### Required automated checks

```sh
cargo check --release --features storage-875
cargo build --release --features storage-875
cargo run --release --features storage-875 -- selftest
```

Expected:

```text
SELFTEST PASSED
299 checks
0 failures
```

### Expected binary evidence

The tested release binary:

```text
target/release/casio-unlocked
SHA-256: d77dce5e76d40abf5de87b3f6fb0e6073c13456ce41aba5cc7fb5619a40db9cb
```

### Real hardware evidence

Confirmed:

- macOS x86_64 binary launched with administrator privileges;
- calculator detected in OS Update mode;
- OS version read as `02.00.2202`;
- flasher upload completed;
- calculator rebooted;
- calculator re-enumerated;
- corrected reconnect path continued;
- selected `jailbreak+storage` operation completed successfully.

Not yet independently captured:

- post-operation FAT size in bytes;
- real-hardware Restore;
- real-hardware Add apps;
- real-hardware My files;
- real-hardware CG100+ cable update;
- macOS arm64 build.

## Reviewer checklist

- [ ] Confirm `rusb` is acceptable for macOS distribution.
- [ ] Confirm the macOS binary should require administrator privileges or decide whether a more polished
      authorization flow is needed.
- [ ] Review CBW/CSW framing and endpoint selection in `src/mac.rs`.
- [ ] Review bus/address reconnect behavior under repeated reboots.
- [ ] Confirm the `6103` vendor gate prevents generic USB sticks from being selected.
- [ ] Confirm 15 MB volume size bounds are appropriate for all supported calculators.
- [ ] Confirm the 875 storage patch hash and source provenance.
- [ ] Run the full private-payload release/distribution workflow.
- [ ] Run a real 875 capacity measurement and record the result.
- [ ] Run real-hardware Restore before release.
- [ ] Decide whether to advertise x86_64 only or add arm64/universal packaging.
- [ ] Confirm all third-party credits and licenses remain complete.

## Risk register

### USB permissions

**Risk:** macOS refuses the interface claim for an unprivileged process.
**Current mitigation:** run the installer with administrator privileges.
**Follow-up:** provide a proper macOS authorization/privilege UX rather than relying on a terminal `sudo`
launch.

### Re-enumeration timing

**Risk:** different macOS/libusb versions may report the new device address at different times.
**Current mitigation:** direct rusb polling with the existing reconnect timeout and post-reconnect settle.
**Follow-up:** capture and test several reboot cycles on supported macOS versions.

### 875 storage image

**Risk:** image/layout mapping could be correct in the mock but differ on a real 875 revision.
**Current mitigation:** explicit feature flag, strict model/version rule, image checks, layout checks and
file backup safeguards.
**Follow-up:** independently measure the real volume and record the calculator bootcode/date.

### Distribution architecture

**Risk:** current tested binary is x86_64 only.
**Current mitigation:** documentation no longer claims Apple Silicon.
**Follow-up:** build and test `aarch64-apple-darwin` or produce a universal binary.

### Cable link

**Risk:** macOS CG100+ link code is implemented but not hardware-tested in this session.
**Current mitigation:** it reuses the existing tested `link::Pipe` protocol and has clear failure reporting.
**Follow-up:** run a real CG100+ Update test separately.

## Suggested PR description

> Adds a real macOS installer path using `rusb` and integrates the model-875 02.00 storage-expansion
> feature.
>
> The macOS build now detects CASIO Update and USB Flash modes, performs C0/C1/C2 transport, reconnects
> across the flasher reboot using direct USB bus/address detection, handles the CG100+ vendor link, and
> supports 4.7 MB and approximately 15 MB calculator volumes.
>
> The 875 storage image is behind `--features storage-875`, with strict payload/image/model/layout checks.
> The offline selftest passes 299 checks with zero failures. The macOS x86_64 build was also run on real
> hardware with administrator privileges; the selected jailbreak+storage operation completed successfully.
>
> The post-flash 875 FAT capacity measurement, real Restore/Add apps/cable-link tests, and arm64 build
> remain follow-up validation items. No CASIO images or dumps are included in this PR.

## Commit and publication policy

This dossier is preparation only. No commit, push, branch rewrite, or GitHub PR has been performed.
When publication is authorized, the changes should be reviewed as one coherent PR named `opencode`, with
the real-hardware evidence and remaining limitations preserved in the final description.
