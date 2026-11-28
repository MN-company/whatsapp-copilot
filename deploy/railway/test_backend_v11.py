"""Offline calendar regressions; no external calls."""
import os,sys,unittest
from datetime import datetime,timezone
from pathlib import Path
from unittest.mock import patch
ROOT=Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=="deploy" else Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT))
from service import icloud_calendar_read as ic,voice_scope
A=datetime(2027,1,1,10,tzinfo=timezone.utc); B=A.replace(hour=14)
CFG={"ICLOUD_CALENDAR_USER":"fixture","ICLOUD_CALENDAR_APP_PASSWORD":"fixture","ICLOUD_CALENDAR_COLLECTIONS":'{"work":"https://p01-caldav.icloud.com/a/calendars/b/"}'}
def fixture(*lines):
    return ("\r\n".join(["BEGIN:VCALENDAR","VERSION:2.0","BEGIN:VFREEBUSY","DTSTART:20270101T100000Z","DTEND:20270101T140000Z",*lines,"END:VFREEBUSY","END:VCALENDAR"])+"\r\n").encode()
class Calendar(unittest.TestCase):
    def setUp(self):ic.CACHE.clear();ic.ACTIVE=[]
    def test_parser(self):
        self.assertEqual(ic.parse_freebusy(fixture(),A,B),[])
        for val,seconds in [("PT30M",1800),("P1DT2H",93600),("P1W",604800),("P1D",86400),("PT1S",1)]:
            self.assertEqual(ic.duration(val).total_seconds(),seconds)
        for val in ("P","PT","P1DT","PT-1H","P1WT1H"):
            with self.assertRaises(ValueError):ic.duration(val)
        self.assertEqual(ic.parse_freebusy(fixture("FREEBUSY:20270101T110000Z/PT1H"),A,B)[0][1].hour,12)
        for data in [b"<html>login</html>",b"BEGIN:VCALENDAR\nBEGIN:VFREEBUSY\nEND:VFREEBUSY\nEND:VCALENDAR",fixture("FREEBUSY:garbage"),fixture("FREEBUSY;FBTYPE=UNKNOWN:20270101T110000Z/PT1H"),fixture("DTSTART:20270101T120000Z")]:
            with self.assertRaises(ValueError):ic.parse_freebusy(data,A,B)
    def test_cache_and_fail_closed(self):
        with patch.dict(os.environ,CFG):
            scope={"provider":"icloud","calendar_ids":["work"],"start":A.isoformat(),"end":B.isoformat()}
            self.assertEqual(ic.status()["calendar_ids"],["work"])
            with patch.object(ic,"report",return_value=[(A,A.replace(hour=11))]) as r:
                result=ic.available_intervals(None,scope)
                self.assertEqual(result["common_free"][0]["start"],A.replace(hour=11).isoformat())
                self.assertEqual(ic.available_intervals(None,scope),result)
                self.assertEqual(r.call_count,1)
            with self.assertRaises(ValueError):ic.available_intervals(None,dict(scope,calendar_ids=["unauthorized"]))
            ic.CACHE.clear()
            with patch.object(ic,"report",side_effect=ValueError("provider failure")):
                self.assertEqual(voice_scope.calendar_snapshot(None,scope)["status"],"unavailable")
    def test_hosts(self):
        for url in ["https://evil.example/x/","https://caldav.icloud.com.evil.example/x/","http://caldav.icloud.com/x/","https://user@caldav.icloud.com/x/"]:
            with patch.dict(os.environ,dict(CFG,ICLOUD_CALENDAR_COLLECTIONS='{"work":"'+url+'"}')):
                self.assertFalse(ic.status()["configured"])
class Discovery(unittest.TestCase):
    def test_metadata_and_host(self):
        from service import icloud_discovery as d
        xml=b'<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/home/cal/</d:href><d:propstat><d:prop><d:resourcetype><c:calendar/></d:resourcetype><d:displayname>Fixture</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>'
        self.assertEqual(d.parse(xml)[0][0],"/home/cal/")
        self.assertEqual(d.safe_url("https://caldav.icloud.com/","/home/cal/"),"https://caldav.icloud.com/home/cal/")
        for url in ("https://evil.example/","//caldav.icloud.com.evil.example/","http://caldav.icloud.com/"):
            with self.assertRaises(ValueError):d.safe_url("https://caldav.icloud.com/",url)
        with self.assertRaises(ValueError):d.parse(b'<!DOCTYPE x><x/>')
class AutomaticSetup(unittest.TestCase):
    def test_owner_opt_in_and_verified_status(self):
        from service import icloud_discovery
        cfg={"ICLOUD_CALENDAR_USER":"fixture","ICLOUD_CALENDAR_APP_PASSWORD":"fixture","ICLOUD_CALENDAR_AUTO_DISCOVER":"1","ICLOUD_CALENDAR_COLLECTIONS":""}
        rows=[{"alias":"work","collection_url":"https://p01-caldav.icloud.com/a/calendars/b/"}]
        with patch.dict(os.environ,cfg),patch.object(ic,"AUTO_COLLECTIONS",{}),patch.object(ic,"LAST_PROBE",{}),patch.object(ic,"SETUP",{}),patch.object(ic,"ACTIVE",[]),patch.object(icloud_discovery,"discover",return_value={"status":"discovered","calendars":rows}),patch.object(ic,"report",return_value=[]):
            result=ic.setup(None)
            self.assertTrue(result["configured"])
            self.assertTrue(result["live_verified"])
            self.assertEqual(result["calendar_ids"],["work"])
            self.assertEqual(result["all_alias"],"all")
            with patch.dict(os.environ,{"ICLOUD_CALENDAR_AUTO_DISCOVER":"0"}):
                self.assertFalse(ic.status()["configured"])
    def test_too_many_calendars_fails_closed(self):
        from service import icloud_discovery
        cfg={"ICLOUD_CALENDAR_USER":"fixture","ICLOUD_CALENDAR_APP_PASSWORD":"fixture","ICLOUD_CALENDAR_AUTO_DISCOVER":"1","ICLOUD_CALENDAR_COLLECTIONS":""}
        with patch.dict(os.environ,cfg),patch.object(ic,"AUTO_COLLECTIONS",{}),patch.object(ic,"SETUP",{}),patch.object(icloud_discovery,"discover",return_value={"status":"discovered","calendars":[{}]*6}):
            result=ic.setup(None)
            self.assertFalse(result["configured"])
            self.assertEqual(result["setup"]["status"],"too_many_calendars")
class CalDAVCompatibility(unittest.TestCase):
    def test_authenticated_freebusy_without_bounds(self):
        body=b"BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VFREEBUSY\nUID:fixture\nDTSTAMP:20270101T100000Z\nEND:VFREEBUSY\nEND:VCALENDAR"
        self.assertEqual(ic.parse_freebusy(body,A,B,authenticated=True),[])
        with self.assertRaises(ValueError):ic.parse_freebusy(body,A,B)
    def test_expanded_query(self):
        from service.icloud_query import parse_events,parse_response
        def event(*lines):
            return "\n".join(["BEGIN:VCALENDAR","VERSION:2.0","BEGIN:VEVENT",*lines,"END:VEVENT","END:VCALENDAR"])
        self.assertEqual(parse_events(event("DTSTART:20270101T110000Z","DTEND:20270101T120000Z"),A,B),[(A.replace(hour=11),A.replace(hour=12))])
        self.assertEqual(parse_events(event("DTSTART;VALUE=DATE:20270101"),A,B),[(A,B)])
        self.assertEqual(parse_events(event("DTSTART:20270101T110000Z","TRANSP:TRANSPARENT"),A,B),[])
        with self.assertRaises(ValueError):parse_events(event("DTSTART:20270101T110000Z","RRULE:FREQ=DAILY"),A,B)
        empty=b'<d:multistatus xmlns:d="DAV:"/>'
        self.assertEqual(parse_response(empty,A,B),[])
        self.assertEqual(parse_events("BEGIN:VCALENDAR\nVERSION:2.0\nEND:VCALENDAR",A,B),[])
        self.assertEqual(ic.safe_reason(ValueError("Incomplete event data")),"incomplete_event_data")
        self.assertEqual(ic.safe_reason(ValueError("private source value")),"ValueError")
        bad=b'<d:multistatus xmlns:d="DAV:"><d:response><d:href>/event</d:href><d:status>HTTP/1.1 507 Insufficient Storage</d:status></d:response></d:multistatus>'
        with self.assertRaises(ValueError):parse_response(bad,A,B)
class LocalRecurrence(unittest.TestCase):
    def test_daily_exclusion_and_override(self):
        from service.icloud_query import parse_events
        data="\r\n".join(["BEGIN:VCALENDAR","VERSION:2.0","PRODID:-//fixture//EN",
          "BEGIN:VEVENT","UID:fixture-1","DTSTAMP:20270101T000000Z","DTSTART:20270101T110000Z","DTEND:20270101T120000Z","RRULE:FREQ=DAILY;COUNT=4","EXDATE:20270102T110000Z","END:VEVENT",
          "BEGIN:VEVENT","UID:fixture-1","DTSTAMP:20270101T000000Z","RECURRENCE-ID:20270103T110000Z","DTSTART:20270103T130000Z","DTEND:20270103T140000Z","SEQUENCE:1","END:VEVENT",
          "END:VCALENDAR",""])
        result=parse_events(data,A,A.replace(day=4,hour=15))
        self.assertEqual(sorted((x.day,x.hour,y.hour) for x,y in result),[(1,11,12),(3,13,14),(4,11,12)])
    def test_recurring_all_day(self):
        from service.icloud_query import parse_events
        data="\r\n".join(["BEGIN:VCALENDAR","VERSION:2.0","BEGIN:VEVENT","UID:fixture-2","DTSTAMP:20270101T000000Z","DTSTART;VALUE=DATE:20270101","RRULE:FREQ=DAILY;COUNT=2","END:VEVENT","END:VCALENDAR",""])
        self.assertEqual(parse_events(data,A,B),[(A,B)])
class FinalReview(unittest.TestCase):
    def test_fractional_voice_scope(self):
        from datetime import datetime,timezone,timedelta
        a=datetime.now(timezone.utc).replace(microsecond=123456)+timedelta(minutes=1)
        b=a+timedelta(hours=1)
        s=voice_scope.validate({"calendar":{"provider":"icloud","calendar_ids":["all"],"start":a.isoformat(),"end":b.isoformat()}})["calendar"]
        self.assertEqual(datetime.fromisoformat(s["start"]),a.replace(microsecond=0))
        self.assertEqual(datetime.fromisoformat(s["end"]),b.replace(microsecond=0)+timedelta(seconds=1))
class Outbound(unittest.TestCase):
    def test_persistent_pause(self):
        import tempfile
        from service import outbound_control as control
        with tempfile.TemporaryDirectory() as root:
            self.assertFalse(control.paused(root))
            self.assertTrue(control.set_paused(root,True)["paused"])
            self.assertTrue(control.set_paused(root,True)["paused"])
            with self.assertRaises(ValueError):control.ensure(root)
            self.assertFalse(control.set_paused(root,False)["paused"])
            control.ensure(root)
            with self.assertRaises(ValueError):control.set_paused(root,"false")
if __name__=="__main__":unittest.main()
