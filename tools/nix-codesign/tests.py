#!/usr/bin/env python3
"""Exercise the build adapter against Apple's real strict verifier; no audio/device access."""
import argparse
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adapter", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    adapter = args.adapter.resolve()
    results = []

    def operation(name, arguments, success=True):
        process = subprocess.run([str(adapter), *arguments], stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, timeout=30, text=True)
        passed = (process.returncode == 0) == success
        results.append({"name": name, "passed": passed, "exit_code": process.returncode,
                        "stderr": process.stderr[-2048:]})
        assert passed, results[-1]

    with tempfile.TemporaryDirectory(prefix="ode-signature-fixtures-") as temporary:
        directory = Path(temporary)
        source = directory / "fixture.c"
        source.write_text('#include <stdio.h>\nint main(void) { puts("ode-nix-signature-fixture-v1"); return 0; }\n')
        binary = directory / "fixture"
        subprocess.run(["cc", str(source), "-o", str(binary)], check=True, timeout=30)
        operation("sign_macho", ["--force", "--sign", "-", "--timestamp=none", str(binary)])
        operation("verify_signed_macho", ["--verify", "--strict", str(binary)])
        broken = directory / "broken"
        data = binary.read_bytes()
        assert data.count(b"ode-nix-signature-fixture-v1") == 1
        broken.write_bytes(data.replace(b"ode-nix-signature-fixture-v1", b"ode-nix-signature-fixture-v2"))
        operation("reject_tampered_macho", ["--verify", "--strict", str(broken)], False)

        bundle = directory / "Fixture.app"
        contents = bundle / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Resources").mkdir()
        shutil.copy2(binary, contents / "MacOS" / "fixture")
        (contents / "Info.plist").write_bytes(plistlib.dumps({
            "CFBundleExecutable": "fixture", "CFBundleIdentifier": "org.ode.nix.signature-fixture",
            "CFBundleName": "Fixture", "CFBundlePackageType": "APPL", "CFBundleVersion": "1",
        }))
        resource = contents / "Resources" / "proof.txt"
        resource.write_text("original resource\n")
        operation("sign_bundle", ["--force", "--sign", "-", "--timestamp=none", str(bundle)])
        operation("verify_signed_bundle", ["--verify", "--strict", str(bundle)])
        resource.write_text("tampered resource\n")
        operation("reject_tampered_resource", ["--verify", "--strict", str(bundle)], False)
        operation("reject_unknown_verification_flags", ["--verify", "--deep", str(binary)], False)
        operation("reject_certificate_identity", ["--force", "--sign", "personal", "--timestamp=none", str(binary)], False)
    args.output.write_text(json.dumps({"passed": True, "cases": results}, indent=2)+"\n")
    print(json.dumps({"passed": True, "cases": len(results)}))


if __name__ == "__main__":
    main()
