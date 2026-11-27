# Account and storage terminal parity

Target: `cargo test -p ode-terminal-harness --locked --test accounts_storage -- --ignored --test-threads=1`
with `ODE_TEST_BINARY` set to the absolute prebuilt executable. All accounts,
homeservers, HOME/XDG directories, credential files and key material belong to
local disposable fixtures. Every terminal registers the Matrix password, local
passphrase, predictable fixture token and active tokens before authentication.
Raw terminal captures are never written.

This checklist maps every PASS checkpoint in the requested Python account/storage
scope. The Rust target passed against the built ode executable before the
corresponding Python functions and `smoke-secrets.py` were removed. The initial
Python form smoke remains for its button-padding and inherited file-flag checks,
alongside `widget_client::login_validation_masks_pasted_password_and_saves_no_credentials`.

| Python checkpoint | Rust test / concrete assertion |
| --- | --- |
| Ordinary launch opens setup without config | `onboarding_and_returning_account_use_native_forms_without_writes`: delete config, ordinary startup shows Matrix ID and does not recreate metadata |
| Demo Sign in / Accounts opens setup | Same test: click actual demo action, observe native Matrix ID screen |
| Returning account shows summary/password without editable connection fields | Same test: saved card opens account ID and Password, no Matrix ID/Homeserver/Connection settings; unchanged config and no credentials created |
| Cancel account selection returns to chat/draft | `accounts_switch_and_logout_preserve_other_sessions_keys_and_drafts`: Back to chat, composer-scoped Alice draft |
| Two accounts sign in; saved switch needs no new password login | Same test: exact per-user login counts remain one |
| Drafts restore to correct account | Same test: composer-scoped Alice/Bob drafts; other draft absent |
| Metadata contains no password; sessions encrypted | Same test: envelope schema, no access_token field, credential-byte scan across every fixture file |
| Cancel Ctrl+Shift+P logout preserves chat/draft | Same test: Cancel, composer-scoped draft, no logout requests and identical encrypted session bytes |
| Confirmed logout revokes only current session, preserves profile/device/crypto | Same test: exact Alice logout/token removal, session absent; vault/device/actual SDK crypto DB and both active account registry entries retained |
| Other account retains saved session/draft after logout | Same test: Bob bytes unchanged, reopen Bob without extra login and recover composer draft |
| Recovery automatically opens for configured secret storage | `recovery_key_is_masked_retryable_skippable_and_never_replaces_secret_storage`: automatic recovery title and Skip control |
| Invalid key remains masked and retryable | Same test: visible mask, registered-secret assertion, metadata fetch increments and key field/error returns |
| Recovery can retry and skip without blocking chat | Same test: second independent fetch, Skip closes and remains closed |
| Ctrl+Shift+P reopens recovery after Skip | Same test: actual palette command and a second explicit Skip |
| Failed recovery preserves secret storage and saves no key | Same test: unchanged sensitive-write count, zero message sends and byte scan for password/passphrase/token/recovery key |
| Removal initially focuses Cancel; Enter preserves account | `inactive_and_current_account_removal_preserve_keys_server_accounts_and_draft`: Enter leaves exact session bytes and zero revocations |
| Delete+confirm removes inactive account but retains device/crypto | Same test: keyboard Delete/Tab/Enter, exact Alice revocation, session absent; vault/device/SDK crypto DB retained |
| Removal preserves server account and another saved session | Same test: no deactivation, Alice remains server account, Bob token/session unchanged |
| Current chat/draft remains after removing another account | Same test: Back to chat, composer-scoped Bob draft; unchanged login count |
| Escape cancels active removal without revoking session | Same test: Escape, unchanged Bob session and logout list |
| Last active removal returns to fresh setup, retains keys/server accounts | Same test: Matrix ID form, exact ordered Alice/Bob logouts, both server accounts and Bob vault/device/crypto retained; active account registry entry removed |
| Storage setup masks fields and requires matching confirmation before writes | `vault_setup_retry_restart_and_process_lock_preserve_private_credentials`: no vault/session/SDK store before confirmation; mismatch error, masks and no new vault/message |
| Authenticated setup stores encrypted session and wrapped key without plaintext | Same test: envelope, passphrase provider/wrapped-key metadata and full credential scan |
| Restart follows stored provider; wrong key retries/cancels; no re-login | Same test: change Lua provider preference to keyring, existing passphrase prompt persists; wrong key leaves vault/counts unchanged; Escape clears field; correct key restores session |
| Second process cannot overwrite active profile; draft/TTY intact | Same test: separate PTY, actual account-busy error, identical vault/session bytes, primary composer draft, zero sends, unchanged logins |

Every terminal exits through `Terminal::quit_cleanly`, checking successful exit,
registered-secret masking, alternate-screen restoration and Unix termios.
Credential-at-rest checks use fixed failure messages rather than dumping file
contents or tokens. Shared `tests/support/account_flow.rs` drives the same native
forms and masked storage prompts for upload tests as well.


For the Lua/account-registry cutover, retained synthetic TOML fixtures are explicitly
imported before startup. Adding, selecting, logging out and removing accounts no
longer edit configuration files. Active account metadata and last-used selection
are asserted with read-only SQLite queries; encrypted sessions, vaults and SDK
paths retain their original fixture storage names. New runtime evidence is owned
by the Lua configuration integration record, not the earlier timings above.
