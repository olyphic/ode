# Tuwunel driver parity

`ode-test-driver tuwunel` replaces the orchestration in the former `scripts/test-tuwunel.sh` while leaving
the actual `ode-tuwunel-tests::real_server` SDK scenario unchanged.

| Shell-runner contract | Rust implementation / proof |
| --- | --- |
| Official multi-platform v2.0.0 image, exact digest | `tuwunel::IMAGE` retains `sha256:3dde1e9b3503c68218f95415ec3ebff522bd945065ba76019d408543540d1730`; native validation used the cached Linux/aarch64 image. |
| Fresh private work/profiles/config, unpredictable registration token | `TempDir`, profiles mode `0700` and config mode `0600` on Unix, a 24-byte `getrandom` token and an independent random container suffix. Unit tests and the native probe check permissions and path removal. |
| Federation disabled; token-required registration, no first-user admin; media reserve | Identical Tuwunel TOML with federation off, registration token, no admin grant, empty display-name suffix and 32 MiB reserve. The real SDK test requires the token UIAA stage and real media upload. |
| Build before starting the server; no vacuous pass | `infra::build` builds only `ode-tuwunel-tests --test real_server`; `require_tests` validates the ignored exact name before Docker. `run_exact` requires that test plus exactly one passing result. `--test-binary` preserves discovery/result validation. |
| Docker resource and network limits | Exact 2 CPUs, 2 GiB memory, 512 MiB tmpfs/nosuid/noexec, read-only config mount and Docker-assigned `127.0.0.1` port. Port parsing rejects wildcard, zero, overflow and ambiguous bindings. |
| Readiness within 90 seconds with JSON Matrix versions | Bounded local HTTP requests require HTTP 200 and JSON `versions` containing `v1.*`; supports chunked bodies, caps 64 KiB and enforces an absolute per-query deadline within the remaining startup budget. A real slow-drip TCP regression prevents per-read timeout extension. |
| Real SDK accounts/sync/messages/media/space/E2EE/store restart | Unchanged real-server scenario ran successfully through the driver with exact registration/result checks. No TUI/OpenTUI build is needed. |
| Custom `-- COMMAND...` with disposable ODE environment | `base_command` clears unrelated environment and supplies URL, name, registration token, private profiles and artifact directory. Native Rust probe validates these and confirms nonzero exit 23 is recorded without SDK-test artifacts or claims. |
| 300-second command deadline and process-group interruption | Shared bounded process runner owns descendants; timeout/interruption records a static classification and fails the CLI. The native interrupt test cancels the outer runner, delivers SIGINT to the real driver, and checks its own command recorded `interrupted`. |
| Cleanup after success, failure and interruption | RAII plus explicit `finish`; Docker logs/removal use `Limits.cleanup=true` with their own deadlines, so latched interruption cannot prevent teardown. Native SDK, custom failure and interruption runs all left no owned container; custom probes also prove private profile/config directories disappeared. |
| Redacted diagnostics, no persistent raw server/client data | Docker logs capture both streams in memory; known fixture secrets and generic Bearer/JSON token fields are sanitized before writing. Custom stdout/stderr is similarly bounded/redacted, verified with synthetic canaries. No raw config, environment, database or full Docker inspection is archived. |

Intentional driver conventions: the CLI has a success/failure exit contract, while typed custom
outcomes retain original exit codes and stop reasons. SDK/Cargo raw diagnostics remain private;
artifacts contain validated identities and typed classifications, plus sanitized server/custom
logs. Custom commands never imply that the SDK scenario ran. Artifact directories must be empty,
so a previous SDK pass cannot survive as misleading evidence for a custom command.
Private profiles/configuration are explicitly removed and their absence checked before the
fixture reports PASS. A deterministic filesystem-error regression proves cleanup failure cannot
mark a fixture finished, and that the owned cleanup can be retried after the obstruction is removed.

Validation commands (Docker required only for the opt-in/native cases):

```sh
cargo test --locked -p ode-test-driver --lib
cargo test --locked -p ode-test-driver --test tuwunel_lifecycle -- --ignored --test-threads=1
cargo run --locked -p ode-test-driver -- tuwunel --test-binary /absolute/path/to/real_server
```

Omit `--test-binary` to exercise Cargo discovery/build as well as the real-server lifecycle.
No Python, Bash, GNU timeout or external HTTP client is needed.
