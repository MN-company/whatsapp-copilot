"""Expand only schedule fields locally when Apple ignores CalDAV expand.

RFC recurrence handling uses pinned third-party libraries; no raw calendar
payload is retained or logged. Bounds prevent high-frequency resource abuse.
"""
from datetime import datetime,date,timedelta,timezone,time
from zoneinfo import ZoneInfo
import math
ALLOWED={"UID","SEQUENCE","DTSTAMP","LAST-MODIFIED","DTSTART","DTEND","DURATION","TRANSP","STATUS","RRULE","RDATE","EXDATE","EXRULE","RECURRENCE-ID"}
LOCAL=ZoneInfo("Europe/Rome")
def as_utc(value,end=False):
    if type(value) is date:value=datetime.combine(value,time.min)
    if not isinstance(value,datetime):raise ValueError("Invalid recurrence date")
    if value.tzinfo is None:value=value.replace(tzinfo=LOCAL)
    variants=[value.replace(fold=fold).astimezone(timezone.utc) for fold in (0,1)]
    return (max if end else min)(variants)
def expand(data,a,b):
    import icalendar
    import recurring_ical_events
    if len(data.encode("utf-8"))>524288 or b-a>timedelta(days=31):raise ValueError("Recurrence limit")
    try:
        cal=icalendar.Calendar.from_ical(data)
        if not isinstance(cal,icalendar.Calendar) or getattr(cal,"errors",[]):raise ValueError("Invalid recurrence calendar")
        events=list(cal.walk("VEVENT"))
        if not 1<=len(events)<=1000:raise ValueError("Recurrence limit")
        for ev in events:
            if getattr(ev,"errors",[]) or not ev.get("UID") or not ev.get("DTSTART"):raise ValueError("Invalid recurrence identity")
            if ev.get("EXRULE"):raise ValueError("Unsupported recurrence rule")
            dt=ev.decoded("DTSTART")
            if abs((a-as_utc(dt)).days)>36525:raise ValueError("Recurrence horizon limit")
            rule=ev.get("RRULE")
            if rule is not None:
                if isinstance(rule,list) or not hasattr(rule,"get"):raise ValueError("Unsupported recurrence rule")
                freq=rule.get("FREQ",[])
                if len(freq)!=1 or str(freq[0]) not in ("DAILY","WEEKLY","MONTHLY","YEARLY"):raise ValueError("Recurrence frequency limit")
                factors=[max(1,len(rule.get(k,[]))) for k in ("BYMONTH","BYWEEKNO","BYYEARDAY","BYMONTHDAY","BYDAY","BYHOUR","BYMINUTE","BYSECOND")]
                if math.prod(factors)>512:raise ValueError("Recurrence complexity limit")
                if any(int(v)>100000 or int(v)<1 for v in rule.get("COUNT",[])):raise ValueError("Recurrence count limit")
            for key in list(ev.keys()):
                if key not in ALLOWED:ev.pop(key,None)
            ev.subcomponents=[]
        # Preserve provider-supplied VTIMEZONE components and known calendar
        # timezone. Floating dates default to the owner's Europe/Rome zone.
        if not cal.get("X-WR-TIMEZONE"):cal.add("X-WR-TIMEZONE","Europe/Rome")
        expanded=recurring_ical_events.of(cal,skip_bad_series=False).between(a-timedelta(days=1),b+timedelta(days=1))
        if len(expanded)>2000:raise ValueError("Recurrence limit")
        intervals=[]
        for ev in expanded:
            status=str(ev.get("STATUS","CONFIRMED")).upper()
            transparency=str(ev.get("TRANSP","OPAQUE")).upper()
            if status not in ("CONFIRMED","TENTATIVE","CANCELLED") or transparency not in ("OPAQUE","TRANSPARENT"):raise ValueError("Invalid recurrence status")
            if status=="CANCELLED" or transparency=="TRANSPARENT":continue
            start=ev.decoded("DTSTART")
            x=as_utc(start)
            if ev.get("DTEND") is not None:y=as_utc(ev.decoded("DTEND"),True)
            elif ev.get("DURATION") is not None:y=as_utc(start+ev.decoded("DURATION"),True)
            elif type(start) is date:y=as_utc(start+timedelta(days=1),True)
            else:y=x
            if y<x:raise ValueError("Invalid recurrence interval")
            if y>x and x<b and y>a:intervals.append((max(x,a),min(y,b)))
        return intervals
    except Exception as exc:
        # Never include provider-originated text in exceptions or logs.
        if isinstance(exc,ValueError) and str(exc) in {"Recurrence limit","Invalid recurrence calendar","Invalid recurrence identity","Unsupported recurrence rule","Recurrence horizon limit","Recurrence frequency limit","Recurrence complexity limit","Recurrence count limit","Invalid recurrence status","Invalid recurrence interval","Invalid recurrence date"}:raise
        raise ValueError("Recurrence expansion failed") from None
