---
kind: results
status: active
---

# Keyboard configuration integration record

This follow-up implements the public configuration model on the accepted
[keyboard foundation](keyboard-foundation-results.md). The
[configuration plan](../../planning/keyboard-configuration.md) records the model;
the [user guide](../../guides/keyboard-configuration.md) documents supported syntax.

## Delivered behavior

- Process-wide TOML and JSON documents use `bind`, `unbind` and `block`.
  Existing discovery/include ordering supplies provider layers. Within a document,
  declarations are unordered; unbinds affect lower providers and preserve new
  bindings in that document and independently declared child-context bindings.
- A pure catalogue validates supported contexts, action signatures, capability
  selectors, boolean conditions, aliases, chord prefixes and complete generations
  before an App, account store or native widget is constructed.
- Ordinary composer Enter remaps preserve completion acceptance. Ordinary message
  guards apply consistently to defaults and configured bindings; structural guards
  do not manufacture extra priority. Explicit capability selectors filter an
  explicit binding without turning it into an inherited capability default.
- Global rules remain eligible before authentication. An unavailable selected
  action consumes the key with a reason, including when its implementation is
  absent from the current UI. Live navigation availability guards prevent keys
  falling through to text when finder, picker, panel or recovery state changes.
- Prepared generations activate coherently across live adapters, native maps and
  discovery. Failed replacements retain the valid generation and pending state.
  Supported inactive surfaces are admitted when their widgets appear.
- `config check` and `config show --sources` use the startup validator without
  constructing native widgets. Help retains its discovery origin while its own
  input uses live focus. Source/table provenance accompanies normalized records.

## Review and verification

All Cargo/native builds are serialized. Native fixtures use disposable HOME/XDG
trees, synthetic credentials and the bounded Rust driver. Independent source
review closed the availability, global/Login routing, structural-guard and
capability-priority findings with no remaining actionable defect. Runtime
acceptance evidence is recorded below as checks complete.

| Check | Evidence | Outcome |
| --- | --- | --- |
| Workspace | `cargo test --workspace --locked -- --test-threads=1`; `target/keyboard-config-workspace.log` | 1,161 passed across 51 groups; 82 intentional ignored cases; zero failures. Application: 1,040 passed. The final Help-visible/image-scrollable descriptor delta is checked in the subsequent frontend suite and native build. |
| Final frontend | `cargo test --locked --bin ode frontend:: -- --test-threads=1`; `target/keyboard-config-frontend-final.log` | 592 passed, zero failures, including the final context descriptor changes. |
| Actual widgets | Public-config client and Login tests within the frontend suite | Remapped Enter preserves completion; Ctrl+Enter sends; action-wide unbind preserves own declarations; typed chord and result remaps preserve query editing; unavailable configured actions consume; failed replacement retains keys/discovery; global actions work at Login. |
| Strict lint | `cargo clippy --workspace --all-targets --locked -- -D warnings`; `target/keyboard-config-clippy.log` | Passed. Subsequent to the frontend suite, lint cleanup only moved a metadata factory before tests, gated test-only helpers and removed needless borrows. |

## Limits

Lua remains an illustrative authoring experiment; no Lua runtime, scripted action
handlers, multi-action macros or hot reload is included. Configuration is read at
startup. Terminal aliases remain limited by the bytes/events a terminal reports.
Platform execution evidence is local macOS arm64; Linux and Windows runtime
acceptance requires their respective environments. No dependencies or vendored
OpenTUI patches changed in this follow-up.
