"""Exercise smoke-runner privacy, non-vacuous results, and timeout cleanup."""
import importlib.util
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("terminal_smoke_runner", Path(__file__).with_name("run-terminal-smoke.py"))
runner = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = runner
SPEC.loader.exec_module(runner)


class RunnerTests(unittest.TestCase):
    def fixture(self, root, source):
        script = root / "fixture.py"
        script.write_text(source, encoding="utf-8")
        return runner.Suite("fixture", script)

    def run_fixture(self, suite, root, timeout=5):
        # Expected fixture failures must not look like failures of the runner's own tests.
        with contextlib.redirect_stdout(io.StringIO()):
            return runner.run_suite(suite, Path(sys.executable), root / "logs", timeout)

    def test_failure_artifacts_exclude_raw_output_and_synthetic_credentials(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            suite = self.fixture(root, """print('PASS: fixture reached validation')
print('FAIL: synthetic-access-token-private')
print('Synthetic-local-vault-private-password')
detail = 'synthetic-access-token-private'
raise AssertionError('fixture failed validation: ' + detail)
""")
            self.assertFalse(self.run_fixture(suite, root))
            output = (root / "logs/fixture.json").read_text()
            self.assertNotIn("synthetic-access-token-private", output)
            self.assertNotIn("private-password", output)
            record = json.loads(output)
            self.assertEqual(record["passed_checks"], ["PASS: fixture reached validation"])
            self.assertEqual(record["failure"]["error_type"], "AssertionError")
            self.assertEqual(record["failure"]["static_reason_prefix"], "fixture failed validation: ")
            self.assertEqual(record["failure"]["frames"], [{"script": "fixture.py", "line": 5, "function": "<module>"}])

    def test_empty_success_cannot_pass_without_a_recognized_check(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            suite = self.fixture(root, "print('runtime output is not a completed regression')\n")
            self.assertFalse(self.run_fixture(suite, root))
            self.assertEqual(json.loads((root / "logs/fixture.json").read_text())["passed_checks"], [])

    def test_empty_cli_suite_configuration_cannot_report_a_green_run(self):
        with patch.object(runner, "SUITES", ()), patch.object(sys, "argv", ["smoke-runner"]), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as result:
                runner.main()
        self.assertEqual(result.exception.code, 2)

    def test_timeout_interrupts_fixture_and_runs_its_cleanup(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / "cleanup-ran"
            suite = self.fixture(root, f"""from pathlib import Path
import time
print('PASS: fixture owns a resource')
try:
    while True:
        time.sleep(0.01)
finally:
    Path({str(marker)!r}).write_text('closed')
""")
            self.assertFalse(self.run_fixture(suite, root, 0.5))
            self.assertEqual(marker.read_text(), "closed")
            self.assertTrue(json.loads((root / "logs/fixture.json").read_text())["timed_out"])

    def test_hard_timeout_kills_a_detached_child_holding_the_output_pipe(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            marker = root / "detached-child.pid"
            suite = self.fixture(root, f"""import signal
import subprocess
import sys
import time
from pathlib import Path
signal.signal(signal.SIGINT, signal.SIG_IGN)
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], start_new_session=True)
Path({str(marker)!r}).write_text(str(child.pid))
print('PASS: fixture owns a detached child')
while True:
    time.sleep(0.01)
""")
            with patch.object(runner, "INTERRUPT_GRACE", 0.1), patch.object(runner, "KILL_GRACE", 1):
                self.assertFalse(self.run_fixture(suite, root, 0.5))
            pid = int(marker.read_text())
            state = runner.subprocess.run(["ps", "-o", "stat=", "-p", str(pid)],
                                          capture_output=True, text=True, timeout=2).stdout.strip()
            # PID1 may not immediately reap the killed orphan in a container; a zombie is stopped.
            self.assertTrue(not state or state.startswith("Z"), f"owned detached child still running: {state}")
            record = json.loads((root / "logs/fixture.json").read_text())
            self.assertTrue(record["timed_out"])
            self.assertGreaterEqual(record["owned_descendants_cleaned"], 1)


if __name__ == "__main__":
    unittest.main()
