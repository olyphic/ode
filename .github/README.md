# GitHub Actions

Routine pushes to main and pull requests run one Linux check. Documentation-only
changes skip it. A newer run cancels unfinished checks for the same branch or
pull request.

Run **CI** manually with **full** selected for Windows, macOS, vendor, SQLite,
and Nix coverage. Terminal smoke, real Matrix and native credential testing are
separate manual workflows.

Binary and release workflows are manual. Before enabling binary distribution,
verify the applicable license notices, matching source and relinking procedure
described in [PACKAGING.md](../PACKAGING.md), and validate native setup on every
release target. The binary jobs require the repository variable
`ODE_BINARY_DISTRIBUTION_READY=true`. Run the release workflow against the
intended version tag.
