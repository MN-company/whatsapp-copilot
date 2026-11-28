"""Offline benchmark evidence tests; no WhatsApp network or user data."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=='deploy' else Path(__file__).resolve().parents[1]))
from service import benchmark as b

class BenchmarkTests(unittest.TestCase):
    def test_stats(self):
        self.assertEqual(b.stats([8,2,4,None]),{"n":3,"median":4,"min":2,"max":8})
        self.assertEqual(b.stats([]),{"n":0})
    def test_combined_success_requires_native_and_pcm(self):
        script='import json; print("[copilot-voice-stage] native_probe_ok");print("[copilot-voice-stage] voip_ready");print(json.dumps({"voice_event":"pair_ready"}));print(json.dumps({"voice_event":"gemini_probe","ok":True,"setup":True,"audio_samples":2400}));print("SECRET fixture")'
        row=b.trial([sys.executable,"-c",script],dict(os.environ),"combined",5)
        self.assertEqual(row["status"],"ok")
        self.assertIn("native_probe_ok",row["stages"])
        self.assertNotIn("SECRET",json.dumps(row))
        self.assertGreaterEqual(row["elapsed_ms"],0)
    def test_no_false_success(self):
        script='import json; print(json.dumps({"voice_event":"gemini_probe","ok":True,"setup":True,"audio_samples":2400}))'
        row=b.trial([sys.executable,"-c",script],dict(os.environ),"combined",5)
        self.assertEqual(row["status"],"failed")
    def test_report_is_versioned_and_bounded(self):
        with tempfile.TemporaryDirectory() as state:
            path=b.location(state,"baseline-v1")
            path.write_text(json.dumps({"schema":1,"label":"baseline-v1","timestamp":1,"summary":{"no_phone_call":True},"raw":"secret"}))
            report=b.report(state)
            self.assertTrue(report["baseline-v1"]["summary"]["no_phone_call"])
            self.assertNotIn("secret",json.dumps(report))
            with self.assertRaises(ValueError):b.location(state,"../bad")
    def test_failed_trials_excluded_not_silently_counted(self):
        s=b.summarize([{"status":"ok","elapsed_ms":100},{"status":"failed","elapsed_ms":1}])
        self.assertEqual((s["attempts"],s["passed"],s["elapsed_ms"]["median"]),(2,1,100))
if __name__=="__main__":unittest.main()
