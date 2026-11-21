#!/usr/bin/env python3
"""Run a bounded terminal regression subset and retain credential-free summaries.

Raw process output and terminal captures remain in memory and are never printed
or uploaded. Summaries contain static PASS/assertion text from fixture sources
and structural traceback frames only. Each suite gets a fresh HOME/XDG/TMP tree
and uses synthetic localhost accounts with the explicit passphrase provider.
"""

import argparse
import ast
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time


SCRIPTS = Path(__file__).resolve().parent
INTERRUPT_GRACE = 10
KILL_GRACE = 2


@dataclass(frozen=True)
class Suite:
    name: str
    script: Path
    arguments: tuple = ()


SUITES = (
    Suite("videos", SCRIPTS / "smoke-videos.py"),
    Suite("video-upload", SCRIPTS / "smoke-video-upload.py"),
)


def declared_checks(script):
    """Whitelist static diagnostics, never arbitrary output containing a secret."""
    checks = set()
    for node in ast.walk(ast.parse(script.read_text(encoding="utf-8"))):
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
                and node.func.id == "print" and node.args
                and isinstance(node.args[0], ast.Constant)
                and isinstance(node.args[0].value, str)
                and node.args[0].value.startswith("PASS:")
                and len(node.args[0].value) <= 400):
            checks.add(node.args[0].value)
    return checks


def literal_prefix(node):
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return node.value.split("\n", 1)[0][:240]
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
        return literal_prefix(node.left)
    if isinstance(node, ast.JoinedStr) and node.values:
        return literal_prefix(node.values[0])
    return ""


def failure_context(output, script):
    """Retain known assertion text and structural frames, never runtime values/code."""
    sources = {path.resolve() for path in SCRIPTS.glob("smoke-*.py")} | {script.resolve()}
    reasons = {}
    source_frames = {}
    for source in sources:
        text = source.read_text(encoding="utf-8")
        tree = ast.parse(text)
        source_frames[source] = (len(text.splitlines()), {"<module>"} | {
            node.name for node in ast.walk(tree)
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
        })
        functions = [node for node in ast.walk(tree)
                     if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))]
        for node in ast.walk(tree):
            prefix = ""
            if (isinstance(node, ast.Raise) and isinstance(node.exc, ast.Call)
                    and isinstance(node.exc.func, ast.Name)
                    and node.exc.func.id.endswith(("Error", "Exception")) and node.exc.args):
                prefix = literal_prefix(node.exc.args[0])
            elif isinstance(node, ast.Assert) and node.msg is not None:
                prefix = literal_prefix(node.msg)
            if prefix:
                scopes = [function for function in functions
                          if function.lineno <= node.lineno <= function.end_lineno]
                function = max(scopes, key=lambda item: item.lineno).name if scopes else "<module>"
                reasons.setdefault(prefix, []).append({"script": source.name,
                                                      "line": node.lineno, "function": function})
    frames = []
    error_type = "FixtureFailure"
    reason = None
    for line in output.decode("utf-8", "replace").splitlines():
        frame = re.fullmatch(r'\s*File "([^"\n]+)", line ([0-9]+), in ([A-Za-z0-9_.<>]+)', line)
        if frame:
            path = Path(frame[1]).resolve()
            if (path in sources and frame[3] in source_frames[path][1]
                    and len(frame[2]) < 8 and int(frame[2]) <= source_frames[path][0]):
                frames.append({"script": path.name, "line": int(frame[2]), "function": frame[3]})
        error = re.match(r"^([A-Za-z_][A-Za-z0-9_]*(?:Error|Exception)|KeyboardInterrupt):? ?(.*)$", line)
        message = None
        if error:
            candidate, message = error.groups()
            allowed_errors = {"AssertionError", "ValueError", "OSError", "FileNotFoundError",
                              "PermissionError", "RuntimeError", "TimeoutError", "ConnectionError",
                              "BrokenPipeError", "KeyboardInterrupt", "UnicodeDecodeError",
                              "TypeError", "AttributeError", "KeyError", "IndexError",
                              "ImportError", "ModuleNotFoundError", "SyntaxError"}
            error_type = candidate if candidate in allowed_errors else "Exception"
        elif line.startswith("FAIL: "):
            message = line[6:]
        if message is not None:
            matches = [prefix for prefix in reasons if message.startswith(prefix)]
            if matches:
                reason = max(matches, key=len)
    return {"error_type": error_type, "static_reason_prefix": reason,
            "assertion_sites": reasons.get(reason, [])[:4], "frames": frames[-12:]}


def process_snapshot():
    """PID -> (parent PID, creation identity), without command lines or environments."""
    if Path("/proc").is_dir():
        result = {}
        for path in Path("/proc").glob("[0-9]*/stat"):
            try:
                fields = path.read_text().rsplit(")", 1)[1].split()
                result[int(path.parent.name)] = (int(fields[1]), fields[19])
            except (OSError, IndexError, ValueError, UnicodeError):
                continue
        return result
    process = subprocess.run(["ps", "-axo", "pid=,ppid=,lstart="],
                             capture_output=True, text=True, timeout=2, check=True)
    result = {}
    for line in process.stdout.splitlines():
        fields = line.split(maxsplit=2)
        if len(fields) == 3:
            result[int(fields[0])] = (int(fields[1]), fields[2])
    return result


def owned_descendants(parent, snapshot):
    owned = {}
    parents = {parent}
    while True:
        children = {pid: identity for pid, (ppid, identity) in snapshot.items()
                    if ppid in parents and pid not in owned}
        if not children:
            return owned
        owned.update(children)
        parents.update(children)


def kill_owned(owned):
    current = process_snapshot()
    for pid, identity in owned.items():
        if pid in current and current[pid][1] == identity:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass


def interrupt_and_clean(process):
    # DemoPty intentionally starts ode in its own session; a process-group kill alone misses it.
    owned = owned_descendants(process.pid, process_snapshot())
    process.send_signal(signal.SIGINT)
    try:
        output, _ = process.communicate(timeout=INTERRUPT_GRACE)
    except subprocess.TimeoutExpired:
        owned.update(owned_descendants(process.pid, process_snapshot()))
        kill_owned(owned)
        process.kill()
        try:
            output, _ = process.communicate(timeout=KILL_GRACE)
        except subprocess.TimeoutExpired as failure:
            output = failure.output or b""
            process.stdout.close()
            process.wait(timeout=KILL_GRACE)
    finally:
        # Also handles fixtures that exit on SIGINT but forgot to close a detached PTY child.
        kill_owned(owned)
    return output, len(owned)


def run_suite(suite, binary, artifacts, timeout):
    checks = declared_checks(suite.script)
    started = time.monotonic()
    timed_out = False
    cleaned = 0
    with tempfile.TemporaryDirectory(prefix="ode-terminal-ci-") as temporary:
        root = Path(temporary)
        environment = dict(os.environ, RUST_BACKTRACE="0", PYTHONUNBUFFERED="1")
        for variable, directory in (
            ("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
        ):
            path = root / directory
            path.mkdir(mode=0o700)
            environment[variable] = str(path)
        # No display/native-picker/keyring interaction is part of these fixtures.
        for variable in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                         "OPENTUI_IMAGE_PROTOCOL"):
            environment.pop(variable, None)
        process = subprocess.Popen(
            [sys.executable, "-u", str(suite.script), str(binary), *suite.arguments],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            env=environment,
        )
        try:
            output, _ = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            output, cleaned = interrupt_and_clean(process)
        passed = [line for line in output.decode("utf-8", "replace").splitlines()
                  if line in checks]
        ok = process.returncode == 0 and not timed_out and bool(passed)
        record = {
            "suite": suite.name,
            "status": "passed" if ok else "failed",
            "exit_code": process.returncode,
            "timed_out": timed_out,
            "elapsed_seconds": round(time.monotonic() - started, 2),
            "passed_checks": passed,
            "failure": None if ok else failure_context(output, suite.script),
            "owned_descendants_cleaned": cleaned,
            "diagnostic_policy": "Static diagnostics and structural traceback frames only; no raw output, code excerpts, terminal captures, profiles, tokens, or passphrases retained.",
        }
        artifacts.mkdir(parents=True, exist_ok=True)
        (artifacts / f"{suite.name}.json").write_text(
            json.dumps(record, indent=2) + "\n", encoding="utf-8")
        for line in passed:
            print(line, flush=True)
        print(f"{'PASS' if ok else 'FAIL'}: {suite.name}: {len(passed)} checks, "
              f"{record['elapsed_seconds']}s, exit {process.returncode}"
              + (" (timed out)" if timed_out else ""), flush=True)
        return ok


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=SCRIPTS.parent / "target/debug/ode")
    parser.add_argument("--artifacts", type=Path, default=SCRIPTS.parent / "target/terminal-smoke-results")
    parser.add_argument("--suite", action="append", choices=[suite.name for suite in SUITES],
                        help="repeat to select suites; defaults to all remaining media suites")
    parser.add_argument("--timeout", type=float, default=240,
                        help="seconds per suite, followed by bounded interrupt/kill cleanup")
    arguments = parser.parse_args()
    if not SUITES:
        parser.error("No Python scenarios remain; use the Rust terminal harness.")
    binary = arguments.binary.resolve()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("--binary must name an existing executable")
    if arguments.timeout <= 0:
        parser.error("--timeout must be positive")
    ok = True
    for suite in SUITES:
        if arguments.suite is None or suite.name in arguments.suite:
            ok = run_suite(suite, binary, arguments.artifacts.resolve(), arguments.timeout) and ok
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
