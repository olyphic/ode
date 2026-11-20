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

To choose local passphrase storage explicitly:

```toml
[settings.security]
provider = "passphrase"
```

A profile can override this under `[profiles.NAME.settings.security]`. On first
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

This protection covers credentials and private crypto data. Room state, message
history, media previews, and ordinary downloads retain their existing cache and
storage behavior; the entire application data directory is not encrypted.

Saved sessions and existing private crypto stores must already be encrypted.
Plaintext sessions and databases are rejected without modifying their contents;
legacy import and conversion have been retired. Encrypted profiles created by
the earlier build remain compatible, with the same vault and key derivation.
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
