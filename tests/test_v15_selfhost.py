import importlib.util
import pathlib
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("setup_v15", ROOT / "scripts/setup_v15.py")
setup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(setup)

class FreshInstall(unittest.TestCase):
    def test_isolation_and_safe_defaults(self):
        a = setup.configuration("bea.example.test", "", setup.grant(100)[1])
        b = setup.configuration("other.example.test", "", setup.grant(100)[1])
        for key in ("V12_OPERATOR_TOKEN", "COPILOT_MCP_TOKEN", "V12_BACKUP_KEY", "V18_VAULT_KEY"):
            self.assertNotEqual(a[key], b[key])
        self.assertNotEqual(a["V12_OPERATOR_TOKEN"], a["COPILOT_MCP_TOKEN"])
        self.assertNotEqual(a["V12_BACKUP_KEY"], a["V18_VAULT_KEY"])
        self.assertEqual(len(a["V18_VAULT_KEY"]), 64)
        self.assertEqual(a["WACOPILOT_PASSKEYS"], "1")
        for key in ("V12_ENABLE_WRITES", "V12_ENABLE_AUTOPILOT", "V12_AUTO_ANSWER", "V15_BEA_MICRO_ENABLED"):
            self.assertEqual(a[key], "0")
        self.assertEqual(a["V14_GUARDIAN_RECOVERY"], "1")
        self.assertEqual(a["DASHBOARD_ORIGIN"], "https://bea.example.test")
        self.assertNotIn("GEMINI_API_KEY", a)

    def test_secret_permissions_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / ".env"
            setup.write_new(p, {"TOKEN": "fixture"})
            self.assertEqual(p.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                setup.write_new(p, {"TOKEN": "new"})
            self.assertEqual(p.read_text(), "TOKEN=fixture\n")

    def test_grant(self):
        import hashlib
        code, setting = setup.grant(100)
        self.assertEqual(len(code), 43)
        self.assertEqual(setting, hashlib.sha256(code.encode()).hexdigest() + ":3700")

    def test_reject_injection(self):
        for domain in ("https://example.test", "x.test/path", "x.test\nTOKEN=x", "*.test", "x..test"):
            with self.assertRaises(ValueError):
                setup.configuration(domain, "", "")
        with self.assertRaises(ValueError):
            setup.configuration("bea.example.test", "key\nBAD=1", "")

    def test_refresh_grant_preserves_other_credentials(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)/".env"
            values = setup.configuration("bea.example.test", "", setup.grant(100)[1])
            setup.write_new(p, values)
            code = setup.refresh_setup_grant(p, values)
            import hashlib
            saved = dict(line.split("=",1) for line in p.read_text().splitlines())
            self.assertTrue(saved["WACOPILOT_OWNER_SETUP_SHA256"].startswith(hashlib.sha256(code.encode()).hexdigest()+":"))
            self.assertEqual(saved["COPILOT_MCP_TOKEN"], values["COPILOT_MCP_TOKEN"])
            self.assertEqual(p.stat().st_mode & 0o777, 0o600)

    def test_prebuilt_image_requires_immutable_digest(self):
        self.assertTrue(setup.image_valid("ghcr.io/example/bea@sha256:"+"a"*64))
        for x in ("ghcr.io/example/bea:latest","x; echo ok","ghcr.io/example/bea@sha256:abc","-arg",""):
            self.assertFalse(setup.image_valid(x))

# V17 policy defaults are independent from permission to send.
class V17SetupPolicyTest(unittest.TestCase):
    def test_gemini_only_safe_defaults(self):
        v = setup.configuration("bea.example.test", "synthetic_fixture", setup.grant(100)[1])
        self.assertEqual(v["V12_ENABLE_WRITES"], "0")
        self.assertEqual(v["V12_ENABLE_AUTOPILOT"], "0")
        self.assertEqual(v["V15_SYSTEM1_SHADOW"], "0")
        self.assertEqual(v["V15_BEA_CONTEXT_ENABLED"], "0")
        self.assertEqual(v["V17_MEMORY_RETROSPECTIVE_PROVIDER"], "0")
        self.assertEqual(v["V16_GEMINI_DECISIONS"], "1")
