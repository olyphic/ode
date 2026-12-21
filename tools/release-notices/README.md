# Rust license supplements for release packages

`scripts/release-packages.py` normally copies the notices distributed with each
crate. This directory supplies files omitted from the published crate archives.
`upstream.json` records the crate version, source repository, the revision from
the crate's `.cargo_vcs_info.json`, and the original path for each included file.
Crates share a local copy when their upstream files match byte for byte.

For `http-serde` 2.1.1, the pinned upstream manifest offers Apache-2.0 or MIT
and the pinned source has no separate license file. Ode uses the Apache-2.0
option and includes the standard license text from the Apache Software
Foundation. A null original path records this case.

The macOS `objc2` notice records the licensing of individual upstream crates
and links to the full terms. The package also includes the standard MIT and
Zlib texts from SPDX and the Apache-2.0 text from the Apache Software Foundation.
A null original path identifies each standard text.

When updating a dependency, verify its license and attribution files at the
revision declared in its newly locked crate. The packager checks the revision
for supplement entries and fails if an active dependency has no notice files.
