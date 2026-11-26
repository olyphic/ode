---
kind: results
status: historical
---

# Keyboard configuration integration record

**TOML/JSON version 1 is accepted locally on macOS arm64.** All 58 native PTY
cases, workspace/frontend tests, strict lint, formatting and disposable-server
integration passed. Independent review found no remaining actionable defect.
The [validation manifest](../baselines/2026-11-26-keyboard-configuration.json)
preserves source/binary identities and typed terminal outcomes.

This follow-up implements the public configuration model on the accepted
[keyboard foundation](keyboard-foundation-results.md). The
[configuration plan](../../planning/keyboard-configuration.md) records the model;
the [user guide](../../guides/keyboard-configuration.md) documents supported syntax.

## Source and application identity

| Item | Value |
| --- | --- |
| Planning/foundation base | `a877246` |
| Implementation | `05c82d2a5ea47f279da5b8b4a01b03482ce041b8`, pushed to `origin/main` |
| Native fixture correction | `340447d`, pushed to `origin/main`; no application source change |
| Application build | Clean `05c82d2`; `cargo build --locked --bin ode`; `target/keyboard-config-build.log` |
| Application SHA-256 | `eff72adcc6eac3fcddb27c4a30df3bcff5068c7426113f28a4492474068d31b0` |
| Host/toolchain | 2026-11-26; macOS arm64; Rust 1.96.1; rustfmt nightly-2026-11-20 |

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

| Finding | Resolution and rationale | Coverage |
| --- | --- | --- |
| KC01: Ordinary default guards could defeat a user remap | Apply ordinary message guards to both providers; exclude redundant structural guards from state priority. Preserve completion as a real state variant. | Core precedence and actual composer/message tests |
| KC02: Active-only metadata rejected valid pre-login config; global keys could disappear | Validate all supported surfaces without widgets; retain eligible global rules independently of live handler declaration contexts. Missing implementations consume with a reason. | Inactive admission, auxiliary rollback and actual Login tests; native startup |
| KC03: Config merging could discard earlier rule arrays | Preserve each discovered/included keyboard document as an ordered provider; unbind affects lower providers, including blocks, and preserves own/child declarations. | Loader TOML/JSON include tests, composition and provenance tests |
| KC04: Selected state-only actions could fall through to typing | Check live completion, finder/source, picker, readers panel and recovery availability after selection. Semantic scope never grants availability. | Actual configured-unavailable tests; owner/session lifetime tests |
| KC05: Empty Help clear could fall through | A selected query-clear action consumes quietly even when already empty. | Actual Help query test |
| KC06: Explicit capability selectors could demote user rules | Track explicit binding origin separately from capability eligibility and use the same precedence in execution, discovery and ambiguity validation. | Capability priority, duplicate and conditional override tests |
| KC07: Conceptual ancestry could advertise unsupported operations | Validate actual wide/narrow semantic paths and narrow target-only actions to implemented contexts; secret capabilities remain restricted. | Pure catalogue path/action tests and secret rejection tests |

All Cargo/native builds are serialized. Native fixtures use disposable HOME/XDG
trees, synthetic credentials and the bounded Rust driver. Independent source
review closed the availability, global/Login routing, structural-guard and
capability-priority findings with no remaining actionable defect. Runtime
acceptance evidence is recorded below.

| Check | Evidence | Outcome |
| --- | --- | --- |
| Workspace | `cargo test --workspace --locked -- --test-threads=1`; `target/keyboard-config-workspace.log` | 1,161 passed across 51 groups; 82 intentional ignored cases; zero failures. Application: 1,040 passed. The final Help-visible/image-scrollable descriptor delta is checked in the subsequent frontend suite and native build. |
| Final frontend | `cargo test --locked --bin ode frontend:: -- --test-threads=1`; `target/keyboard-config-frontend-final.log` | 592 passed, zero failures, including the final context descriptor changes. |
| Actual widgets | Public-config client and Login tests within the frontend suite | Remapped Enter preserves completion; Ctrl+Enter sends; action-wide unbind preserves own declarations; typed chord and result remaps preserve query editing; unavailable configured actions consume; failed replacement retains keys/discovery; global actions work at Login. |
| Strict lint | `cargo clippy --workspace --all-targets --locked -- -D warnings`; `target/keyboard-config-clippy.log` | Passed. Subsequent to the frontend suite, lint cleanup only moved a metadata factory before tests, gated test-only helpers and removed needless borrows. |
| Pinned formatting | `cargo +nightly-2026-11-20 fmt --all -- --check` | Passed, including the final native fixture correction. |
| Read-only CLI | Built binary with disposable HOME/XDG roots; `config check` on `config.example.toml`, `config.full.toml` and `docs/examples/keyboard-model.toml` | All passed. Example `config show --sources` returned eight normalized records with file/table provenance. |
| Focused native configuration | Rust driver with the exact registered configuration case; `target/keyboard-config-terminal-focused-2` | Passed. Initial test incorrectly assumed picker Escape cleared its query before closing and sent two ambiguous legacy Escape bytes together. `340447d` uses enhanced Escape and waits for actual picker disappearance; no application behavior changed. |
| Native terminal inventory | `cargo run -p ode-test-driver --locked -- terminal --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/keyboard-config-terminal"` | All 58 exact registered cases passed; driver exit 0. Typed per-case results and sanitized captures retained. Includes the configuration scenario and all account, secret, completion, dialog, message and media cases. |
| Disposable Matrix integration | `cargo run -p ode-test-driver --locked -- tuwunel --artifacts "$PWD/target/keyboard-config-tuwunel"` | Real-server scenario passed; driver exit 0; disposable container removed. |

## Limits

Lua remains an illustrative authoring experiment; no Lua runtime, scripted action
handlers, multi-action macros or hot reload is included. Configuration is read at
startup. Terminal aliases remain limited by the bytes/events a terminal reports.
Platform execution evidence is local macOS arm64; Linux and Windows runtime
acceptance requires their respective environments. No dependencies or vendored
OpenTUI patches changed in this follow-up.
