# Nix Darwin build signing

This build-only adapter supports the two exact ad-hoc operations used by Ode's
audio and notification builders. It is not installed into Ode or used at runtime.

`rcodesign` signs both standalone Mach-O files and application bundles. Configuration
and credential environment are excluded, and timestamp requests are disabled.
Verification uses Apple's public `Security.framework` directly with
`kSecCSStrictValidate | kSecCSCheckAllArchitectures`; it does not use rcodesign's
known-incomplete verifier or silently ignore unsupported flags.

The Nix derivation checks signed binary/bundle acceptance, rejection after binary
or resource modification, and rejection of unrecognized operations. Native Apple
`/usr/bin/codesign --verify --strict` remains an independent final-output check
outside the Nix builder. No global Nix sandbox/host-dependency settings are changed.
