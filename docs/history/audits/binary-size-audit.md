---
kind: audit
status: historical
---

# Binary size investigation

Measured on macOS arm64 with Rust 1.96.1, using application source `56d44b8`
(documentation-only changes since the accepted `b11d8f0` release). No production
flags or dependencies were changed. The original `target/release/ode` was restored
byte-for-byte; the installed executable was not touched.

Disposition (2026-11-24): **investigation complete; the user chose to retain
current build settings.** The recommendations below are evaluated options, not
approved changes. Local experiment artifacts have been removed; tracked
measurements remain. This work is not an active optimization milestone.

## Findings

The accepted local release is **53.38 MiB** (55,969,568 bytes), already stripped.
It contains approximately 40.45 MiB of machine code, 6.08 MiB of unwind/exception
tables, 5.56 MiB of constant/string data, and 1.28 MiB of other file structures.
These are disk-size measurements, not resident-memory estimates. Mach-O's 4 GiB
`__PAGEZERO` reservation and zero-filled data do not occupy equivalent file space.

A fresh thin-LTO linker map has exactly the same `__text` size as the accepted
release. Its live symbols account for all but 528 bytes of that section.

| Linked owner | Machine code, MiB |
| --- | ---: |
| Matrix SDK, SQLite store, base, common, crypto crates combined | 15.05 |
| Application compilation units | 12.16 |
| Native OpenTUI, including FFmpeg | 3.52 |
| Bundled SQLite C implementation | 1.32 |
| Native AWS-LC crypto | 1.00 |
| Rust OpenTUI wrapper | 0.37 |
| Other compiled code | 7.04 |

This is **linker object ownership**, not an exclusive feature or source-code
allocation. Generic dependency functions and cross-crate inlining appear in
callers' objects. In particular, the application row includes Matrix event
deserialization, SDK operations and other instantiated library code. The table
counts machine code only; it must not be added to whole-file library sizes.

OpenTUI's 35 MiB static archive contributes roughly **4.63 MiB of attributed live
code/data**, of which 3.52 MiB is code. Archive size is not executable contribution.
Its native library includes a minimal FFmpeg build for H.264/AAC decoding and
MP4/MOV demuxing. The optional external `ffmpeg` thumbnail-generation executable
is a separate tool. macOS frameworks are dynamically linked, rather than copied
into ode.

The four embedded rail PNGs total **8,639 bytes**. Test media is behind test
compilation. Neither is the cause of the executable's size.

## Controlled build probes

Both probes retain default features, bundled storage, encryption, desktop
integration and panic unwinding. Dependencies retain their release optimization
level of 2. No source changes or global Cargo configuration changes were needed.

| Build | Stripped size | Saving versus accepted local release |
| --- | ---: | ---: |
| Accepted local release: opt-level 2, thin LTO | 53.38 MiB | — |
| Application package only: opt-level `s`, thin LTO | 49.73 MiB | 3.65 MiB / 6.83% |
| Root full-LTO override: opt-level 2 | 49.27 MiB | 4.11 MiB / 7.69% |

The full-LTO probe used `cargo rustc --release -- -C lto=fat` with the existing
dependency artifacts. It tests the full-link optimization choice; it is **not** an
exact CI `release-lto` package build or a cross-platform release measurement.
The release workflow already requests the `release-lto` profile, while the local
acceptance binary was built with ordinary `--release`. Published artifacts may
therefore already have this benefit.

The application-only `s` output retained symbols during the probe. It was
explicitly stripped before comparison. Apple `strip` was also applied to the
analysis baseline and full-LTO candidate as a normalization check; the normalized
baseline differs by only 1,144 bytes from the accepted executable and has identical
section sizes. Raw unstripped sizes are retained in the evidence, not presented as
fair comparisons.

Both candidates each passed seven registered native scenarios covering MP4
playback, galleries and image viewers, rich messages, context navigation, live
reactions, loaded reply counts, and stale attachment rejection. This is a smoke
suite, not the full acceptance suite or a performance benchmark. CLI help also
matches the baseline when invoked with the same executable name. Runtime speed,
memory, power consumption and Linux/Windows sizes have not been measured here.

## Recommendations, in order

1. **Keep full LTO for distributed releases and measure the exact packaged
   profile.** The probe saves about 4 MiB without cutting features or panic
   recovery. Use the existing `cargo build --profile release-lto --locked --bin
   ode` path when evaluating distribution size. Keep faster local iteration
   builds available. Verify actual package size per target before changing any
   release defaults.
2. **Evaluate size optimization after establishing that full-LTO baseline.**
   Application-only `s` is promising, but slightly larger than the full-LTO probe.
   A combined configuration and whole-graph `s`/`z` remain unmeasured. Their savings
   cannot be added together. Benchmark cold start, sync/backfill, timeline
   scrolling, search, encrypted-store operations and media processing; run full
   acceptance before adopting a new profile. Keep `panic = "unwind"` initially.
3. **Add a size regression report to release CI.** Record bytes, profile, toolchain,
   target and enabled features, comparing like-for-like builds. Initially flag
   growth exceeding 1 MiB or 2% for review, rather than silently accepting it.
   Establish a separate baseline for each platform.
4. **Consolidate emoji versions as a modest follow-up.** The application uses
   `emojis` 0.9.1 while Comrak's shortcode feature uses 0.8.2. Their separately
   attributed data totals about 0.32 MiB, not all of which would disappear. Prefer
   a compatible upstream dependency upgrade. Preserve shortcode and completion
   behavior; do not remove either feature just to deduplicate the data.
5. **Profile larger Rust instantiations before architectural changes.** Matrix
   protocol handling, SDK/store operations and serialization are the main areas
   to inspect. Large UI functions exist too, but no single function dominates:
   the two largest attributed functions are about 99 and 95 KiB. Investigate
   repeated generic instantiations/shared serialization boundaries only where
   another measured probe proves a benefit. Source line count and Cargo dependency
   count are not size measurements.

Potential additional experiments include release-only logging-level limits
(`max_level_warn` already exists), but that would remove verbose diagnostics and
has not been measured. It should be an explicit supportability decision.

Do **not** adopt the existing `release-light` profile unchanged: it selects
`panic = "abort"`, bypassing current panic recovery in authentication, upload and
media operations. The 6.08 MiB of exception/unwind tables is not a promise that
all of those bytes could safely disappear. Do not disable encryption/history,
swap bundled SQLite for an untested system version, or split OpenTUI into a
separate shared library merely to make one file look smaller.

Gzip level 9 compresses the accepted executable to 22.82 MiB. Existing tar.gz
packaging helps download size; it does not reduce the installed executable.

## Evidence and reproduction

[The measurement manifest](../baselines/2026-11-23-binary-size-audit.json) records
identities, commands, sizes, top linked owners/functions, validation and limits.
Detailed maps/logs were local under `target/size-audit`; only synthetic fixture
accounts were used for smoke tests. Experiments were serialized, with two Cargo
build jobs. On 2026-11-24, the local audit directory, candidate binaries and three
experimental root Cargo artifacts were removed at the user's request. The manifest
retains the measurements; the accepted release was verified unchanged. Normal build
caches remain. No build-setting recommendation was adopted.

The baseline map was generated with:

```sh
CARGO_BUILD_JOBS=2 cargo rustc --locked --release --bin ode -- \
  -C strip=none -C link-arg=-Wl,-map,/absolute/path/baseline.map
```

The probes add respectively a Cargo package override
`--config 'profile.release.package.ode.opt-level="s"'`, or root rustc flags
`-C lto=fat`. On macOS, inspect sections with `size -m`, imports with `otool -L`,
and normalize disposable copies with `xcrun strip -o OUTPUT INPUT`. Preserve the
accepted executable before any probe, since Cargo normally writes the same
`target/release/ode` path.

Cargo documents both profile overrides and the need to measure optimization
choices: [`s`/`z` are not guaranteed to yield smaller binaries](https://doc.rust-lang.org/cargo/reference/profiles.html#opt-level).
This investigation's recommendations rely on the measured results above.
