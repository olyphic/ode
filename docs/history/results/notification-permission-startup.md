---
kind: implementation-results
status: completed
---

# macOS notification permission after sign-in

December 11, 2026. Desktop-enabled macOS builds check notification permission
once per process after a signed-in chat starts its event loop. Effective preference
profiles are applied before admission. Disabled notifications and bell-only
settings do not consume the gate; login, config commands and offline demo never
invoke the hook. No notification record, dummy toast, account identity or unlocked
vault owner is needed for authorization.

The native helper queries current settings and calls requestAuthorization only
for NotDetermined. Existing authorization permits delivery silently; denial
returns a notice with the Open notification settings command. Startup RPCs and
normal Show authorization share one broker-wide request and generation fencing.
Waiters, control frames and cancellation queues are bounded. Leaving chat aborts
its task before backend shutdown, removes its Rust waiter and queues native
cancellation. Close, logout and final shutdown do not wait for the OS decision.

Additive version-2 capability negotiation preserves older clients' response shape.
A new client connected to an older live helper reports a controlled restart-needed
error without sending an unknown operation or losing ordinary notification
records. Close all Ode instances and allow the old helper to exit before restarting
to activate the new startup check after such an upgrade.

## Checks

- Seven native helper/transport tests passed. Synthetic protocol controls exercise
  undecided/granted/denied/error, two-owner coalescing, no dummy notification,
  pending delivery closure, cancellation/disconnect and legacy capability fallback.
- Startup-policy tests cover disabled/bell-only eligibility, once across service
  clones, no notification records and shutdown while permission is pending.
- Workspace: 1,324 passed, zero failed, 87 ignored. Strict workspace Clippy passed.
- Native helper strict compilation, source review, pinned formatting and the
  no-desktop build check passed.
- The optimized Mac ARM64 release built successfully in the main worktree.
  Binary SHA-256: `b21266c47e002009549cd3ea14546623a5de2b0acee26497062cb97a7cd7d1dc`.

The helper tests compile and execute the real native broker with explicit test
controls. They do not reset OS permission or prove a newly displayed macOS system
permission dialog. Personal notification settings and accounts were not accessed.
Ignored check logs and release metadata are under target/macos-permission-test/.
