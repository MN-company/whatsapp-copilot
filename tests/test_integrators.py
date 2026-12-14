import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "manage_integrators.py"

class IntegratorManagement(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        (self.root / "copilot-rust.db").touch()
    def tearDown(self):
        self.temp.cleanup()
    def cmd(self, *args, check=True):
        return subprocess.run([sys.executable, str(SCRIPT), "--state", str(self.root), *args],
                              capture_output=True, text=True, check=check)
    def create(self):
        return self.cmd("create", "--scope", "status", "--scope", "usage", "--daily-limit", "25").stdout.strip()
    def test_issue_rotate_revoke(self):
        token = self.create()
        key_id = token.split(".")[0][4:]
        path = self.root / "rest-integrators" / (key_id + ".json")
        record = json.loads(path.read_text())
        self.assertNotIn(token, path.read_text())
        self.assertEqual(record["digest"], hashlib.sha256(token.encode()).hexdigest())
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        listing = self.cmd("list").stdout
        self.assertNotIn(token, listing)
        self.assertNotIn(record["digest"], listing)
        new = self.cmd("rotate", key_id).stdout.strip()
        self.assertNotEqual(token, new)
        self.assertTrue(new.startswith("bea_" + key_id + "."))
        self.assertEqual(json.loads(path.read_text())["digest"], hashlib.sha256(new.encode()).hexdigest())
        self.cmd("revoke", key_id)
        self.assertFalse(json.loads(path.read_text())["enabled"])
        self.assertNotEqual(self.cmd("rotate", key_id, check=False).returncode, 0)
    def test_invalid_grants_and_paths(self):
        self.assertNotEqual(self.cmd("create", "--scope", "messages:read", "--chat", "*", check=False).returncode, 0)
        self.assertNotEqual(self.cmd("create", "--scope", "status", "--daily-limit", "0", check=False).returncode, 0)
        self.assertNotEqual(self.cmd("revoke", "../../escape", check=False).returncode, 0)

if __name__ == "__main__":
    unittest.main()
