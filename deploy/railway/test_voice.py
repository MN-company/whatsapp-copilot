"""Offline voice controller regression tests; no network, credentials or calls."""
import os
import tempfile
import sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name == 'deploy' else Path(__file__).resolve().parents[1]))
import unittest
from unittest.mock import patch
from service import voice_manager as v

class Workspace:
    def __init__(self, matches): self.matches=matches
    def resolve_contact(self, recipient): return {"matches":self.matches,"ambiguous":len(self.matches)>1}

class VoiceTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.state=self.temp.name
        self.workspace=Workspace([{"chat_jid":"393331234567@s.whatsapp.net"}])
        self.args={"recipient":"test","objective":"synthetic objective","request_id":"fixture-001","max_duration_seconds":120}
        self.addCleanup(v.PROCESSES.clear)
        self.addCleanup(v.CANCELLED.clear)
    def test_disabled_never_resolves_or_dials(self):
        with patch.dict(os.environ,{"VOICE_AGENT_ENABLED":"false"}):
            with self.assertRaisesRegex(ValueError,"disabled"):
                v.start(self.state,None,self.args)
    def test_idempotency_and_one_active_call(self):
        cfg={"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":True}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread") as thread:
            first=v.start(self.state,self.workspace,self.args)
            again=v.start(self.state,self.workspace,self.args)
            self.assertEqual(first["id"],again["id"])
            self.assertEqual(thread.call_count,1)
            with self.assertRaisesRegex(ValueError,"different call"):
                v.start(self.state,self.workspace,{**self.args,"objective":"different"})
            with self.assertRaisesRegex(ValueError,"already active"):
                v.start(self.state,self.workspace,{**self.args,"request_id":"fixture-002"})
            v.PROCESSES.clear()
            v.reconcile(self.state)
            self.assertEqual(v.get(self.state,first["id"])["state"],"unknown_no_retry")
            self.assertEqual(v.start(self.state,self.workspace,self.args)["state"],"unknown_no_retry")
            self.assertEqual(thread.call_count,1)
    def test_no_ambiguous_or_lid_call(self):
        cfg={"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":True}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread") as thread:
            found=v.start(self.state,Workspace([{"chat_jid":"1@s.whatsapp.net"},{"chat_jid":"2@s.whatsapp.net"}]),self.args)
            self.assertEqual(found["status"],"recipient_unresolved")
            with self.assertRaisesRegex(ValueError,"phone JID"):
                v.start(self.state,Workspace([{"chat_jid":"123456789@lid"}]),self.args)
            thread.assert_not_called()
    def test_daily_budget(self):
        cfg={"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":True}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread"):
            for i in range(5):
                row=v.start(self.state,self.workspace,{**self.args,"request_id":f"fixture-{i:03d}","max_duration_seconds":180})
                v.update(self.state,row["id"],"failed","synthetic")
                v.PROCESSES.clear()
            with self.assertRaisesRegex(ValueError,"budget"):
                v.start(self.state,self.workspace,{**self.args,"request_id":"fixture-999"})
    def test_cancel_before_spawn(self):
        cfg={"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":True}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread"):
            row=v.start(self.state,self.workspace,self.args)
            v.dispatch(self.state,self.workspace,"end_call",{"call_id":row["id"]})
            with patch.object(v.subprocess,"Popen") as popen:
                v.run(self.state,row["id"],"393331234567","test",120)
                popen.assert_not_called()
            self.assertEqual(v.get(self.state,row["id"])["state"],"cancelled")

    def test_persistent_preferences_and_validation(self):
        default=v.config(self.state)
        self.assertFalse(default["enabled"])
        saved=v.save_preferences(self.state,{"max_seconds":90,"max_daily_seconds":120,"max_monthly_seconds":600,"ring_seconds":15,"language":"en","voice":"Kore","instructions":"test"})
        self.assertEqual(saved["max_seconds"],90)
        self.assertEqual(v.config(self.state)["ring_seconds"],15)
        self.assertEqual(v.config(self.state)["voice"],"Kore")
        with self.assertRaises(ValueError):v.save_preferences(self.state,{"max_seconds":601})
        with self.assertRaises(ValueError):v.save_preferences(self.state,{"max_daily_seconds":60})
        with self.assertRaises(ValueError):v.save_preferences(self.state,{"enabled":True})
        self.assertEqual(v.config(self.state)["max_seconds"],90)
    def test_custom_budget_enforced(self):
        v.save_preferences(self.state,{"max_seconds":60,"max_daily_seconds":60,"max_monthly_seconds":120})
        cfg={**v.config(self.state),"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":True}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread") as thread:
            with self.assertRaisesRegex(ValueError,"Durata superiore"):
                v.start(self.state,self.workspace,self.args)
            row=v.start(self.state,self.workspace,{**self.args,"max_duration_seconds":60})
            self.assertEqual(v.usage(self.state)["daily_reserved_seconds"],60)
            v.update(self.state,row["id"],"failed","synthetic")
            v.PROCESSES.clear()
            with self.assertRaisesRegex(ValueError,"budget"):
                v.start(self.state,self.workspace,{**self.args,"request_id":"fixture-002","max_duration_seconds":60})
            self.assertEqual(thread.call_count,1)
    def test_pair_status_does_not_expose_stale_qr(self):
        from pathlib import Path
        folder=Path(self.state)/"auth"
        folder.mkdir()
        (folder/"qr.png").write_bytes(b"\x89PNG\r\n\x1a\nsecret")
        with patch.dict(os.environ,{"VOICE_AUTH_DIR":str(folder)}),patch.object(v,"PAIR_PROCESS",None):
            result=v.pair_status(self.state)
            self.assertIsNone(result["qr"])
            self.assertFalse(result["pairing"])
            self.assertFalse(result["paired"])

    def test_existing_auth_recovery_does_not_create_new_qr(self):
        import json
        from pathlib import Path
        folder=Path(self.state)/"auth"
        folder.mkdir()
        (folder/"creds.json").write_text(json.dumps({"me":{"id":"fixture"}}))
        with patch.dict(os.environ,{"VOICE_AUTH_DIR":str(folder)}),patch.object(v,"start_pair") as start:
            self.assertTrue(v.stored_auth())
            v.recover_on_start(self.state)
            start.assert_called_once_with(self.state,recover_only=True)
            (folder/"paired.ok").write_text("verified")
            v.recover_on_start(self.state)
            start.assert_called_once()
    def test_no_recovery_for_incomplete_credentials(self):
        from pathlib import Path
        folder=Path(self.state)/"auth"
        folder.mkdir()
        (folder/"creds.json").write_text("{}")
        with patch.dict(os.environ,{"VOICE_AUTH_DIR":str(folder)}),patch.object(v,"start_pair") as start:
            self.assertFalse(v.stored_auth())
            v.recover_on_start(self.state)
            start.assert_not_called()
    def test_pair_observer_filters_sensitive_stdout(self):
        from types import SimpleNamespace
        p=SimpleNamespace(stdout=iter(["QR secret fixture\n","[copilot-voice-stage] authenticated\n",
            '{"voice_event":"pair_failed","reason":"wasm_error"}\n',
            '{"voice_event":"pair_failed","reason":"SECRET"}\n']),wait=lambda **_:1)
        with patch.object(v,"stored_auth",return_value=True),patch.dict(v.PAIR_DIAG,clear=True):
            with self.assertLogs("service.voice_manager",level="WARNING") as logs:
                v.observe_pair(p)
            self.assertEqual(v.PAIR_DIAG["stage"],"authenticated")
            self.assertEqual(v.PAIR_DIAG["reason"],"wasm_error")
            self.assertNotIn("SECRET"," ".join(logs.output))
            self.assertNotIn("QR secret"," ".join(logs.output))

    def test_registered_auth_recovery_without_me(self):
        from pathlib import Path
        folder=Path(self.state)/"auth"
        folder.mkdir()
        (folder/"creds.json").write_text('{"registered":true}')
        with patch.dict(os.environ,{"VOICE_AUTH_DIR":str(folder)}),patch.object(v,"start_pair") as start:
            self.assertTrue(v.stored_auth())
            v.recover_on_start(self.state)
            start.assert_called_once_with(self.state,recover_only=True)
            data=v.safe_pair_diagnostics(self.state)
            self.assertTrue(data["saved_auth"])
            self.assertNotIn("qr",data)
            self.assertNotIn("creds",data)

    def test_partial_auth_candidate_recovered_without_qr(self):
        import json
        from pathlib import Path
        folder=Path(self.state)/"auth"
        folder.mkdir()
        (folder/"creds.json").write_text(json.dumps({k:"fixture" for k in ("noiseKey","signedIdentityKey","signedPreKey","registrationId","advSecretKey")}))
        with patch.dict(os.environ,{"VOICE_AUTH_DIR":str(folder)}),patch.object(v,"start_pair") as start:
            self.assertFalse(v.stored_auth())
            self.assertTrue(v.auth_candidate())
            v.recover_on_start(self.state)
            start.assert_called_once_with(self.state,recover_only=True)

    def test_pair_oom_reason(self):
        from types import SimpleNamespace
        p=SimpleNamespace(stdout=iter(["[copilot-voice-stage] wasm_initialize\n"]),wait=lambda **_:-9)
        with patch.object(v,"stored_auth",return_value=True),patch.dict(v.PAIR_DIAG,clear=True),patch.object(v,"memory_events",side_effect=[{"oom_kill":0},{"oom_kill":1}]):
            v.observe_pair(p)
            self.assertEqual(v.PAIR_DIAG["reason"],"oom_kill")

    def test_unverified_gemini_blocks_call_without_contact_lookup(self):
        cfg={"enabled":True,"paired":True,"key_configured":True,"worker_installed":True,"gemini":{"ok":False}}
        with patch.object(v,"config",return_value=cfg),patch.object(v.threading,"Thread") as thread:
            with self.assertRaisesRegex(ValueError,"Gemini Live is not verified"):
                v.start(self.state,None,self.args)
            thread.assert_not_called()
    def test_model_change_invalidates_probe_and_disables_call(self):
        with patch.dict(v.GEMINI_DIAG,{"status":"ready","ok":True},clear=True):
            result=v.save_preferences(self.state,{"live_model":"fixture-live-model"})
            self.assertEqual(result["model"],"fixture-live-model")
            self.assertFalse(result["enabled"])
            self.assertFalse(result["gemini"]["ok"])
    def test_auth_state_not_confused_with_voip_ready(self):
        with patch.object(v,"stored_auth",return_value=True),patch.dict(v.GEMINI_DIAG,{"status":"failed","ok":False},clear=True):
            d=v.safe_pair_diagnostics(self.state)
            self.assertTrue(d["saved_auth"])
            self.assertFalse(d["paired"])
            self.assertIn("voice_preflight",d["server_tools"])
    def test_gemini_probe_uses_only_synthetic_action_and_filters_output(self):
        from types import SimpleNamespace
        import json
        event={"voice_event":"gemini_probe","ok":True,"setup":True,"reason":"audio_verified","audio_samples":2400,
               "available_models":["test-live","SECRET BAD"],"api_key":"SECRET"}
        p=SimpleNamespace(stdout="untrusted log\n"+json.dumps(event))
        with patch.dict(v.GEMINI_DIAG,clear=True),patch.object(v.subprocess,"run",return_value=p) as run:
            d=v.check_gemini(self.state)
            self.assertEqual(d["status"],"ready")
            self.assertEqual(d["audio_samples"],2400)
            self.assertEqual(d["available_models"],["test-live"])
            self.assertNotIn("api_key",d)
            self.assertEqual(run.call_args.args[0][-1],"--gemini-probe")

    def test_media_verification_requires_connected_and_both_directions(self):
        self.assertFalse(v.media_observed(self.state))
        v.record_media(self.state,"fixture",{"connected":True,"audio_in_samples":1600,"audio_out_samples":0})
        self.assertFalse(v.media_observed(self.state))
        v.record_media(self.state,"fixture",{"connected":False,"audio_in_samples":1600,"audio_out_samples":1600})
        self.assertFalse(v.media_observed(self.state))
        v.record_media(self.state,"fixture",{"connected":True,"audio_in_samples":1600,"audio_out_samples":1600})
        self.assertTrue(v.media_observed(self.state))

if __name__=="__main__": unittest.main()
