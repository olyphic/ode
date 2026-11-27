---
kind: guide
status: current
---

# Local account secrets

ode protects saved Matrix sessions and private Matrix encryption records with
an account-specific master key. It unlocks that key before reading a saved
session or opening the persistent crypto store. New sign-ins first authenticate
and confirm the Matrix identity using an in-memory client.

The default provider keeps the master key in the system credential store:
macOS Keychain, Windows Credential Manager, or Linux Secret Service. Keychain
access runs off the terminal UI thread. If a new account cannot access its
keychain, the prompt offers a retry or an explicit **Use a passphrase instead**
choice. An existing vault never silently changes provider or creates a
replacement key.

To choose local passphrase storage for new vaults in `config.lua`:

```lua
return {
  storage = { new_vault_provider = "passphrase" },
}
```

This is process policy, independent of selectable preference profiles. On first
setup, enter and confirm a separate storage passphrase of at least 12 characters.
Later launches ask for that storage passphrase. It is distinct from your Matrix
password and Matrix recovery key. Fields remain masked, including pasted text;
Cancel or Escape clears them. The persisted vault determines the provider on
future launches, even if the configuration default changes.

`vault.json`, beside the profile's `session.json`, contains versioned metadata
and an authenticated key check. In passphrase mode, Argon2id derives a wrapping
key and the master key is stored encrypted. Session files use authenticated
XChaCha20-Poly1305 encryption. A separately derived key protects private records
in the SDK crypto store. The profile is bound to its Matrix user and homeserver,
and a process lock prevents two clients from writing it concurrently. On Unix,
secure profile files use owner-only permissions.

Account-scoped derived keys also protect SDK state, cached event history and
media records, including durable outgoing queues and normalized images/avatars/
posters. The existing account unlock covers these stores; there is no additional
password or configuration switch. State custom-value payloads use the same record
protection in Ode. Keys for each store are separate; session/private-crypto key
formats are unchanged.

This is record encryption, not SQLCipher or whole-directory protection. SQLite
structure, some operational metadata and timestamps, account/config/device
identifiers and explicitly enabled logs remain outside it. Explicit downloads
and external-player copies remain plaintext user exports. Decoder/encoder input
files are private plaintext workspaces retained while in use; bounded lease-based
cleanup reclaims abandoned recognized workspaces on the same account's next
media preparation. It does not sweep terminal-owned pasted files, old unmanaged
temps, unknown workspaces or Downloads. Windows native ACL/directory durability
validation remains pending.

See the [cache privacy audit and policy](../architecture/cache-privacy-policy.md) for the precise
boundary and the [single-user converter retirement plan](../history/results/cache-converter-retirement.md).
Keys must be available to read protected caches. The application does not offer
a live vault-lock command: the Accounts picker retains its active connection.

Saved sessions and existing private crypto stores must already be encrypted.
Plaintext credentials/private-crypto databases are rejected unchanged; their old
import/conversion code remains retired. State/event/media caches are now also
required to use the authenticated encrypted generation. The sole retained local
profile was converted with build `92c346f`, and its owner confirmed a second
restart with rooms, history and media intact. The one-time plaintext converter
has been removed from source; unexpected flat databases or orphan sidecars are
rejected unchanged rather than imported, deleted or silently reset.

New accounts initialize fresh encrypted stores and publish one authenticated
manifest only after validation and durable writes. Interrupted initialization
can rebuild recognized owned staging. Wrong/missing keys, unknown schemas and
incomplete/foreign generations fail closed. The finalized manifest format, vault,
key derivation and encrypted record format remain unchanged, so the verified
profile needs no further conversion. Temporary playback-workspace cleanup and
ordinary upstream SDK schema migrations are normal lifetime/maintenance code.
The app does not discover old sessions in configuration directories.

The earlier conversion replaced plaintext files and removed staging copies after
success. This is ordinary file replacement and deletion, not a guarantee of
forensic erasure: backups, filesystem snapshots, and SSD storage may retain
older data. The separate `iamb` data directory was not part of that conversion.

Logging out or removing a saved account revokes its saved device session and
removes the session file. It retains the vault, device information, and local
crypto store so the account can be used again without discarding encryption
keys. Account removal does not delete the Matrix account on the server.

A wrong passphrase can be retried. An unavailable keychain must be unlocked, and
a missing key or damaged vault must be recovered from the original keychain or
backup; ode does not reset or replace it automatically. Keep the vault and its
matching keychain entry or storage passphrase together with backups of the local
crypto store. Matrix encrypted-history recovery is a separate flow after the
local account has been opened.

## Account metadata and Lua preferences

Accounts are application data, separate from Lua preference profiles. The
application-owned `application.sqlite3` under the data root records public account
identities, stable IDs, storage references, local names and remembered selection.
It is readable before account unlock and does not contain passwords, tokens,
vault keys or conversation bodies. This is not a claim of whole-file metadata
encryption. Account management never rewrites user Lua.

Imported accounts retain their existing secure storage identity and paths;
renaming an account does not move stores or change the credential/vault binding.
Preference-profile selection affects behavior/keymaps application-wide and remains
selected across account switches. See [Lua configuration](lua-configuration.md)
for explicit TOML/JSON migration and profile selection.

## Refresh and account cancellation

Restoring a saved session can refresh its tokens before the account opens. Closing
the sign-in screen stops later steps and UI updates, while already-issued
authenticated requests finish within their configured request timeout. Refreshed
credentials are saved through SDK callbacks, including when the retried sign-in
request subsequently fails. Background room sync, history loading, and queued
sends start only after chat accepts the connection.

Failed credential writes retain the latest serialized session in a memory buffer
that is cleared when released, and retry the encrypted write. The profile stays
locked until the repair succeeds, including after the sign-in screen closes.
Failed local deletion after logout is retried
through the same controller; delayed refresh callbacks cannot recreate a revoked
session. A persistent storage error appears in the interface. During normal
shutdown, the terminal is restored and ode waits for supervised account requests,
active-worker cleanup, and pending credential repairs before stopping its runtime.
Repair the reported storage problem if shutdown is waiting on an unsaved session.

Fresh sign-ins still validate the server identity and existing crypto-store
device before replacing saved credentials. Cancelling a new attempt does not
authorize revocation of an existing or reused device. Abrupt process termination
and power loss are outside these normal-cancellation guarantees.

Switching accounts or quitting stops new worker work cooperatively. Issued sync,
history/member requests, receipts, and admitted queued sends settle before their
credential owner and profile lock are released. SDK token exchanges survive a
cancelled request caller; final cleanup waits for them, permanently seals further
refreshes on that retiring client, and checkpoints credentials. Delayed work from
a logged-out generation cannot restore its deleted session. Cancelling a drain
wait does not detach the supervised work; a later drain still waits for it.

This favors credential safety over immediate reuse of the old account. Switching
back can temporarily report a busy profile while old requests finish. Ordinary waiting Matrix sync long-polls are interrupted during retirement.
Already-entered crypto processing, history/member reads and issued writes remain
owned; failures use the configured timeout/retry policy and multiple operations
may need to settle. SDK media transfers
can use longer upload timeouts than the general request timeout. Final exit can show
"Finishing account requests before exiting…" during that wait. Failed remote
logout keeps the account active. A successful remote logout with failed local
cleanup can be retried without revoking the device a second time.

Implementation and validation are recorded in the
[backend hardening plan](../history/results/backend-hardening-plan.md).
