# Linux notification probes

These disposable N0 probes use silent synthetic content in the logged-in desktop
session. Neither signs in, opens account stores, requests foreground focus,
changes shortcuts or implements notification navigation in Ode. Native submission
success, visible delivery, native click signals and application navigation are
separate observations.

## Current production shaped delivery

`src/main.rs` uses the exact locked `notify-rust` version, 4.18.2. Its builder and
`show_async()` match `src/notifications.rs`; synthetic text and the explicit
`SuppressSound(true)` test hint differ. It retains the handle/connection for the
bounded observation interval and deliberately installs **no action handler**,
matching current production behavior. It closes its notification at normal
completion. Forced process termination cannot guarantee native cleanup.

Reuse the actual compiled application dependency to avoid another dependency
resolution. Substitute the precise rlib path from the build being tested:

```sh
rustc +1.96.1 --edition=2024 src/main.rs \
  --extern notify_rust=/absolute/ode/target/debug/deps/libnotify_rust-HASH.rlib \
  -L dependency=/absolute/ode/target/debug/deps \
  -o /owned/evidence/ode-linux-notification-probe
/owned/evidence/ode-linux-notification-probe \
  --seconds 120 --delay-seconds 3 --output-directory /owned/evidence/NEW-rust-run
```

The standalone Cargo manifest is outside Ode's production workspace and pins the
same direct library version. If using Cargo instead, record its resolved lockfile
and verify transitive versions against the tested application before making
dependency-identity claims. No Tokio runtime or procedure macro is required;
the source uses a bounded standard-library future executor.

`events.jsonl` is flushed immediately in a new owned directory. `submitted`
reports the native notification ID and explicitly records that no action or
navigation handler is installed. `close_future_completed` means the library's
close future completed; the library does not expose a close acknowledgement.

## Native action and token feasibility

`dbus-actions.py` uses Ubuntu's system `python3-dbus` and `python3-gi` packages.
It installs D-Bus subscriptions before asynchronous `Notify`, checks the daemon's
unique sender, path and interface, and correlates action, close and activation
token signals. Tokens are hashed, never retained verbatim in evidence. Only
synthetic fixed text is delivered.

```sh
/usr/bin/python3 dbus-actions.py --mode actions \
  --seconds 120 --delay-seconds 3 --output-directory /owned/evidence/NEW-dbus-run
```

Click the banner or its notification-history entry during the interval. Each
signal is immediately flushed to `events.jsonl`. `native_default_received=true`
proves a native default-action callback was received by this probe; it does not
prove room navigation or terminal foregrounding. Owner changes retire the run.
Normal deadline, SIGINT and SIGTERM request cleanup of the probe's own native ID.

To attempt external observation of the Rust notification, use its reported ID:

```sh
/usr/bin/python3 dbus-actions.py --mode observe --notification-id NATIVE_ID \
  --seconds 120 --delay-seconds 0 --output-directory /owned/evidence/NEW-observer-run
```

Observer mode never sends or closes notifications. The desktop may direct signals
only to the originating sender; absence of an external signal is inconclusive.
Do not enable broad D-Bus eavesdropping to overcome this restriction. The Rust
probe's lack of an installed handler is independently established by its source.

Time bounds are 1–240 seconds plus an initial delay of 0–30 seconds. The D-Bus
probe limits evidence to 256 frames of at most 16 KiB each and buffers at most
64 signals before the native ID reply. Evidence timestamps use the guest clock;
record the host capture date separately. Keep screenshots and native delivery
results separate from these probe sources and from production acceptance claims.
