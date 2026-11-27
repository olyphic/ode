# Configuration discovery terminal parity

Retired source: both scenarios in `scripts/smoke-config-layers.py`. Run with a prebuilt
application, for example:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test config_layers -- --ignored --test-threads=1
```

`xdg_discovery_preserves_location_and_restores_saved_session` runs on Linux and
macOS. `native_override_relative_include_preserves_lower_layers_and_restores_session`
runs on macOS, where the native configuration directory differs from XDG. This
matches the original Python platform coverage; the native layering case is not
silently substituted with explicit `-C` discovery on Linux.

The earlier TOML-runtime acceptance passed on macOS (2 passed, 0 failed;
13.50 seconds). For the Lua cutover these cases explicitly import their synthetic
legacy layers before launch, then exercise discovered Lua and registry accounts.
New execution evidence is recorded separately; Linux remains a platform check.

| Original Python checkpoint | Rust equivalent |
| --- | --- |
| Default discovery signs in through XDG config without `-C` or creating a native override | `xdg_discovery_preserves_location_and_restores_saved_session`: spawn with `discover_config: true`, initial `--login` only; use actual Matrix ID/server/profile form; XDG TOML file remains unchanged; discovered Lua uses the same paths and SQLite receives the account; native override remains absent; exactly one synthetic password login |
| Native override and its relative include control sign-in; save preserves shared config/includes | `native_override_relative_include_preserves_lower_layers_and_restores_session`: XDG account points at unusable localhost port 9; native `include = ["local.toml"]` alone supplies the working fixture URL; authenticate the existing account without editing its connection; assert lower config and include bytes unchanged, native file remains byte-identical because the inherited identity already matches; selection is remembered separately |
| XDG-discovered saved account restores after restart without another password login | First test: quit and drop the first process; same isolated HOME/XDG/profile and server, ordinary startup with no arguments or `-C`; automatically unlock the masked passphrase form; actual room appears, login counts stay unchanged, native override remains absent and saved XDG file is unchanged |
| Layered saved account restores after restart without changing lower layers | Second test: quit/drop, ordinary default-discovery restart; saved session restores without another password login; shared config, relative include and saved native file remain byte-identical |

Both tests use `Fixture` HOME/XDG directories, the localhost-only `MatrixFixture`,
and explicit passphrase storage. Password, passphrase and fixture tokens are
registered before authentication so failure artifacts are sanitized. Every
process exits through `Terminal::quit_cleanly`, checking masking, exit status,
alternate-screen restoration and Unix termios. Both tests also require zero
Matrix message sends. No OS credential store or existing user configuration is
accessed.
