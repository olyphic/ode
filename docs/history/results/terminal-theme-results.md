---
kind: implementation-results
status: completed
---

# Terminal palette and accent results

December 2026. Source snapshot `d275371-theme-954c3851cffb`, with 974 source
files verified before native builds. This records terminal-derived appearance
and the preference-scoped accent override; see the [interface guide](../../guides/interface.md)
and [Lua configuration guide](../../guides/lua-configuration.md).

## Behavior

Auto retains terminal default foreground/background intent and ANSI semantic
colors. Its default accent/focus color is ANSI cyan (palette slot 6), independently
of the cursor; editor cursors retain their reported color. Secondary surfaces
derive from the actual terminal background, including tinted palettes. When the
foreground is known, each surface preserves at least 4.5:1 text contrast or the
terminal's existing lower ratio. Unknown foreground preserves the reported
background; muted text is checked against both canvas and surface.

This follows the terminal-palette approach of OpenCode's system theme, not an
exact copy of its algorithm. “System” here means the terminal's colors, not an
operating-system accent query.

`appearance.accent` accepts `terminal`, 16 standard ANSI names, or `#RRGGBB`.
Shared Lua defaults and profile overrides use the same typed validation. Explicit
`terminal` resets an inherited override; ANSI colors retain palette intent and
RGB remains fixed. Overrides apply in Auto, Light and Dark, including live profile
switches and palette refreshes. Retired named-theme settings remain rejected.

## Verification

- Host workspace: 1,318 passed, zero failed, 87 ignored; strict workspace Clippy
  and the no-desktop build check passed.
- Windows ARM64: native build, seven appearance tests and strict Clippy passed.
  Two pre-existing compiler `unused_mut` video warnings remain. Binary SHA-256:
  `a174faa53f27e949ac7eae16089f47c3e861758bab03b0a1d025a0be9ce9bd1b`
  (111,234,560 bytes). Native GUI acceptance passed as recorded below.
- Ubuntu ARM64: native build, seven appearance tests and strict Clippy passed.
  Binary SHA-256:
  `a5454dc3c172eef67c678c0e1a8cd6d842b285d5c3e81c24cab505f6fb207387`.

On Ubuntu's actual GNOME Terminal, reported foreground was `#ffffff`, background
`#300a24`, ANSI slot 6 `#2aa1b3`, and cursor `#ffffff`. Native Auto, RGB `#bd93f9`,
ANSI blue (slot 4), Light/RGB, Dark/RGB, terminal reset and focus-return checks
passed with matching RGB diagnostics. The unsent draft
`Ubuntu theme draft stays here` survived the switches. Original configuration
and terminal palette were not modified.

On Windows Terminal, reported foreground was `#cccccc`, background `#0c0c0c`,
ANSI slot 6 `#3a96dd`, and cursor `#ffffff`. Auto used slot 6 rather than the white
cursor; its derived surface was `#1d1d1d`. RGB `#bd93f9` immediately recolored the
header and focus border and survived Light, Dark and Auto switches. ANSI blue
resolved slot 4 to `#0037da`; Default reset restored ANSI slot 6. The unsent draft
`Windows theme draft stays here` survived mode/profile changes and focus return
from Explorer. Native GUI checks passed on the same source snapshot and artifact
listed above. Both platforms passed all seven focused appearance tests and strict
native Clippy; no operating-system accent was read.

Both VMs were left in Auto with the Default profile. Original configuration
files and terminal palettes remained unchanged.

Ignored evidence is under `target/terminal-theme-test/`: source snapshot,
workspace/native build/test/lint logs, artifact metadata, and screenshots
`{ubuntu,windows}-{auto,violet,light-violet,dark-violet,blue,reset}.png`, with native
palette traces. Native evidence belongs to the exact artifacts above.
