# Windows notification foreground activator

`activator.cpp` is the small, native COM local server embedded by Ode's Windows
build. It has no console or window. It passes foreground permission to the live
notification producer and returns `S_OK`; Ode's retained `ToastNotification.Activated`
handler then performs navigation and requests terminal foregrounding. It never
launches Ode, chooses a terminal, or calls `SetForegroundWindow`.

Build with the Windows SDK and an architecture-matching MSVC compiler:

```text
cl /nologo /std:c++17 /MT /EHsc /DUNICODE /D_UNICODE activator.cpp /link /SUBSYSTEM:WINDOWS ole32.lib shell32.lib advapi32.lib user32.lib
```

The local-server CLSID is `{858D4A4B-7BC7-4DE0-9D3D-9F89F878C9A3}` and the only
accepted AUMID is `io.github.rlcurrall.ode`. Ode owns COM registration, helper
installation, and lease creation/removal. The helper accepts the standard
`-Embedding` argument from COM, or no arguments.

The launch argument is exactly 75 ASCII characters:
`ode-fg-v1:<32 lowercase hexadecimal lease characters>:<32 lowercase hexadecimal notification characters>`.
The second nonce is syntax checked; the live producer owns its notification lookup.
No PID, window handle, command, or path is accepted from the notification.

Lease paths are derived only from `FOLDERID_LocalAppData`:
`Ode\NotificationActivation\leases\<lease nonce>.lease`.
The binary format is little endian:

| Offset | Bytes | Meaning |
| --- | --- | --- |
| 0 | 8 | ASCII `ODEFG001` |
| 8 | 4 | Producer PID |
| 12 | 4 | Windows session ID |
| 16 | 8 | Process creation `FILETIME` |
| 24 | 4 | Image path length in UTF-16 code units |
| 28 | length × 2 | Exact image path, without NUL or trailing bytes |

The path must contain 1–32767 UTF-16 units. The helper holds non-reparse disk
directory/file handles without delete or write sharing, verifies current-user
ownership throughout, and requires protected private DACLs starting at
`NotificationActivation`. Allowed ACEs may name only the current user, LocalSystem,
or Builtin Administrators. LocalAppData and the broader Ode directory retain their
existing ACLs. The lease must be a bounded regular file with one hard link.

The opened process handle is retained through the grant. Its creation time,
current-user SID, session, running state, and `QueryFullProcessImageNameW` path must
match the lease. Image paths use ordinal case-insensitive comparison. Only the
producer PID receives `AllowSetForegroundWindow` permission.

The MTA server waits up to 20 idle seconds for initial activation, then exits after
10 idle seconds. In-flight calls postpone shutdown. At the idle deadline it closes
the request gate, suspends/revokes the class, disconnects retained COM proxies, and
drains method calls before COM teardown. Retaining a proxy or server lock does not
keep an idle helper alive indefinitely. The next activation launches a fresh helper.

`--self-test` checks payload and binary parsing without grants or filesystem IO.
`--validate-lease <nonce>` runs the full lease/process validation without granting
permission. Both modes return 0 on success and 1 on failure, and print no private
metadata. Unknown arguments return 64. Windows native tests must additionally cover
invalid/reparse/overbroad-ACL/stale-process leases and a real banner/history click;
parser self-tests alone do not establish native notification behavior.
