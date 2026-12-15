import importlib.util
import pathlib
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("backup_pull", pathlib.Path(__file__).resolve().parents[1] / "scripts/v18_backup_pull.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class BackupPullTests(unittest.TestCase):
    def test_deduplicates_and_never_overwrites(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            data = m.MAGIC + bytes(32)
            source = root / "source.enc"
            source.write_bytes(data)
            result = m.archive(source, root, len(data))
            target = root / (result["sha256"] + ".enc")
            self.assertEqual(target.read_bytes(), data)
            self.assertFalse(result["authenticated"])
            second = root / "second.enc"
            second.write_bytes(data)
            self.assertEqual(m.archive(second, root, len(data)), result)
            target.chmod(0o600)
            target.write_bytes(b"X" * len(data))
            with self.assertRaises(ValueError):
                m.archive(second, root, len(data))
            self.assertEqual(target.read_bytes(), b"X" * len(data))

    def test_rejects_bad_headers_and_symlink_directories(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            source = root / "bad.enc"
            source.write_bytes(bytes(60))
            with self.assertRaises(ValueError):
                m.archive(source, root, 60)
            alias = root / "alias"
            alias.symlink_to(root, target_is_directory=True)
            with self.assertRaises(ValueError):
                m.private_dir(alias)

    def test_read_only_command_allowlist(self):
        with self.assertRaises(ValueError):
            m.aws("unused", "delete-object")


if __name__ == "__main__":
    unittest.main()
