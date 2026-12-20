---
kind: implementation-plan
status: in-progress
---

# Building and distributing Ode releases

The first public alpha should have one GitHub Releases page with verified
downloads for macOS, Windows, and Linux. Reuse GitHub Actions for native builds,
Cargo and the existing package verifier for assembly, and GitHub Releases for
the draft and release notes. A maintainer publishes the completed draft.

## First release targets

| Platform | Rust target | Download |
| --- | --- | --- |
| Linux x64 | `x86_64-unknown-linux-gnu` | `tar.gz` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | `tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `tar.gz` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `tar.gz` |
| Windows x64 | `x86_64-pc-windows-msvc` | ZIP containing `ode.exe` |

Use a consistent name such as `ode-v<VERSION>-<TARGET>.<EXT>`. Include install
instructions, checksums, and license notices. Publish a matching source and
relink archive for each distinct target as required by the distribution review.

Confirm standard hosted runner availability before committing to the matrix.
Windows ARM64 is a follow-up once we can build and test that release target.
Debian and RPM packages follow after clean install, upgrade, and uninstall
checks. Treat Homebrew, Winget, and other package registries as separate work.
Resolve macOS signing and notarization before claiming a signed download. If the
first alpha is unsigned, document that status and the observed installation
behavior. Record supported OS versions from the final package tests.

## 1. Share native build preparation and rehearse the matrix

- Align the release and CI Rust pins. Start with the existing ThinLTO `release`
  profile for the rehearsal. Record elapsed time, disk use, and artifact size
  before deciding whether the first release benefits from full LTO.
- Reuse [native preparation](../../.github/actions/prepare-native/action.yml) on
  Linux and macOS. Install ALSA development headers on Linux. Verify the exact
  target's OpenTUI archive and prepare the isolated audio helper before building
  Ode. Keep the setup tools' input and artifact verification on cache hits.
- Reuse the Windows audio flow from CI. Build the x64 FFmpeg prefix on Linux,
  transfer it as a short-lived internal artifact, and verify it before building
  the MSVC helper on Windows. Check the final executable and helper dependency
  closure on the Windows runner.
- Build Ode once per target from the same revision and `Cargo.lock`. Hand that
  executable to the packager. Keep a build-only manual mode with a read-only
  repository token and temporary workflow manifests, independent of the public
  distribution switch. Use only authorized hosted runs while Actions is paused.
- Keep routine PR checks independent from release packaging. The blank-tag
  rehearsal in [Release packages](../../.github/workflows/release.yml) replaces
  the separate Binaries workflow and uses the same build and package steps.

**Exit criteria.** One successful hosted rehearsal on all five targets. Each job
records its revision, target, toolchain, native inputs, build time, and size.
Packages are still internal at this point.

## 2. Verify the packages and distribution materials

- Extend the existing package verifier to handle the proposed archive formats.
  Check that each archive contains exactly the executable built for that target,
  along with Ode's `LICENSE`, `NOTICE`, applicable third-party license notices,
  and the installation and source information described in
  [PACKAGING.md](../../PACKAGING.md). Generate the archive from a clean staging
  directory so local state and diagnostics stay outside the download.
- Inventory the linked Rust and native notices for each target. Retain the pinned
  OpenTUI notices and record which dependencies they cover. Verify both static
  FFmpeg paths separately. Export the audio-helper source archive from the final
  binary. For OpenTUI video, identify the exact upstream native source, FFmpeg
  source, changes and build configuration, then prove a user can rebuild and
  relink it into Ode. Pair both sets of materials with the exact release binaries.
  Review the applicable terms before public binary distribution.
  [FFmpeg licensing guidance](https://ffmpeg.org/legal.html)
- Extract every final archive in a clean test location. Check `ode --version`,
  configuration validation and startup, and run a terminal smoke test. Exercise
  the packaged audio helper and video path on the corresponding platform.
  Record the target and OS version for every test. Use clean VM install checks
  for platform behavior that hosted runners cannot show, including launch and
  notification prompts where applicable.
- If signing changes any executable or package, run acceptance against the signed
  bytes. Compute `SHA256SUMS` from the final assets after packaging and signing.

**Exit criteria.** The five final archives pass the same checks, the license
and corresponding-source review is recorded, and installation instructions match
the packages. Keep `ODE_BINARY_DISTRIBUTION_READY` off until these checks pass.

## 3. Assemble a complete draft from a version tag

- A manual release run takes an existing version tag. Require it to resolve to
  the intended commit on `main` and match the root Cargo version. Mark the first
  alpha as a prerelease. Limit the build jobs to read permissions and give only
  the final draft job release write access.
- Build jobs upload the final files and per-target manifests as workflow
  artifacts. The final job checks that all expected targets, archives, and source
  materials are present, verifies the hashes and revision across jobs, and
  attaches the complete set plus `SHA256SUMS` to one GitHub draft. If a build or
  check fails, the draft assembly job skips.
- Make draft assembly retryable for the same tag and revision. Reuse an existing
  matching draft and verify its final asset list. Stop on a published release,
  mismatched revision, or unexpected assets. Publish only after a maintainer
  reviews the draft, notes, checksums, and installation instructions.
  [Managing GitHub releases](https://docs.github.com/en/repositories/releasing-projects-on-github/managing-releases-in-a-repository)

## 4. Write the first alpha notes

Use a short, hand-written summary for the first public alpha. Cover what Ode
does, the major changes users will notice, how to choose a download, known
limitations, and upgrade steps. Show the replacement for the removed
`notifications.via` setting. Link to installation instructions and matching
source materials. Review the notes against the tested feature and platform scope.

For subsequent releases, prepend curated highlights and migration instructions
to GitHub's generated PR and contributor list. Add a small
`.github/release.yml` when PR labels can group changes reliably. Compare against
the previous Ode release tag. Direct commits that matter to users should still
be included in the curated summary.
[GitHub-generated release notes](https://docs.github.com/en/repositories/releasing-projects-on-github/automatically-generated-release-notes)

The work is complete when a full rehearsal passes, package and licensing evidence
is recorded, and the first complete prerelease draft is ready for maintainer
review on GitHub. Publication is the final explicit step.

## Current verification

The local Apple Silicon archive was built from the existing optimized
executable. It passed archive content and byte checks, version and schema smoke
checks, and export of its matching audio source. Local fixtures exercised Windows
ZIP verification, missing and tampered assets, and retrying draft assembly.
Hosted matrix, video rebuild/relink, and final install tests are still open.
