#!@shell@
# Build-only adapter for the exact ad-hoc operations used by Ode's builders.
set -eu

if [ "$#" -eq 5 ] && [ "$1" = "--force" ] && [ "$2" = "--sign" ] &&
    [ "$3" = "-" ] && [ "$4" = "--timestamp=none" ]; then
    # No user config, credential environment or timestamp/network service.
    exec @env@ -i PATH=@runtime_path@ HOME="${TMPDIR:-/tmp}" TMPDIR="${TMPDIR:-/tmp}" \
        @rcodesign@ --config-file /dev/null sign --timestamp-url none -- "$5"
elif [ "$#" -eq 3 ] && [ "$1" = "--verify" ] && [ "$2" = "--strict" ]; then
    exec @verifier@ "$3"
else
    printf '%s\n' 'Only Ode ad-hoc signing and Apple strict verification operations are supported' >&2
    exit 64
fi
