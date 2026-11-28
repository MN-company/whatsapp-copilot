"""CalDAV compatibility: compute busy intervals from expanded scheduling fields.

No event details are requested, stored, logged or sent to Gemini. An incomplete
or unsupported response fails closed, rather than representing free time.
"""
import re,time
from datetime import datetime,timezone,timedelta
from xml.etree import ElementTree as ET
from zoneinfo import ZoneInfo
D="{DAV:}"
C="{urn:ietf:params:xml:ns:caldav}"
LIMIT=524288
SCHEDULE_FIELDS={"DTSTART","DTEND","DURATION","TRANSP","STATUS","RRULE","RDATE","EXDATE","EXRULE","RECURRENCE-ID"}
IDENTITY_FIELDS={"UID","SEQUENCE","DTSTAMP","LAST-MODIFIED"}
def stamp(v):
    return v.strftime("%Y%m%dT%H%M%SZ")
def date_value(key,value):
    params=key.split(";")[1:]
    # Date-only values and floating times refer to the owner's local calendar
    # timezone. Conservative DST conversion covers both ambiguous folds.
    if re.fullmatch(r"\d{8}",value):
        if params not in ([],["VALUE=DATE"]):raise ValueError("Unsupported date")
        return datetime.strptime(value,"%Y%m%d"),True,ZoneInfo("Europe/Rome")
    if re.fullmatch(r"\d{8}T\d{6}Z",value):
        if params not in ([],["VALUE=DATE-TIME"]):raise ValueError("Unsupported UTC date")
        return datetime.strptime(value,"%Y%m%dT%H%M%SZ"),False,timezone.utc
    if not re.fullmatch(r"\d{8}T\d{6}",value):raise ValueError("Unsupported date")
    zone=ZoneInfo("Europe/Rome")
    for x in params:
        if x=="VALUE=DATE-TIME":continue
        if not x.startswith("TZID="):raise ValueError("Unsupported date parameter")
        tz=x[5:].strip('"')
        if not re.fullmatch(r"[A-Za-z0-9_+/-]{1,80}",tz):raise ValueError("Invalid timezone")
        try:zone=ZoneInfo(tz)
        except Exception as e:raise ValueError("Unknown timezone") from e
    return datetime.strptime(value,"%Y%m%dT%H%M%S"),False,zone
def bound(dt,zone,end=False):
    variants=[dt.replace(tzinfo=zone,fold=fold).astimezone(timezone.utc) for fold in (0,1)]
    return (max if end else min)(variants)
def event_range(props,a,b):
    from service.icloud_calendar_read import duration
    if any(k in props for k in ("RRULE","RDATE","EXDATE","EXRULE")):raise ValueError("Recurrence not expanded")
    if "TRANSP" in props and props["TRANSP"][1] not in ("OPAQUE","TRANSPARENT"):raise ValueError("Unexpected transparency")
    if "STATUS" in props and props["STATUS"][1] not in ("CONFIRMED","TENTATIVE","CANCELLED"):raise ValueError("Unexpected status")
    if props.get("TRANSP",("", ""))[1]=="TRANSPARENT" or props.get("STATUS",("", ""))[1]=="CANCELLED":return None
    if "DTSTART" not in props:raise ValueError("Missing event start")
    dt,day,zone=date_value(*props["DTSTART"])
    x=bound(dt,zone)
    if "DTEND" in props and "DURATION" in props:raise ValueError("Conflicting event end")
    if "DTEND" in props:
        end,end_day,end_zone=date_value(*props["DTEND"])
        if day!=end_day:raise ValueError("Mixed date formats")
        y=bound(end,end_zone,True)
    elif "DURATION" in props:y=bound(dt+duration(props["DURATION"][1]),zone,True)
    elif day:y=bound(dt+timedelta(days=1),zone,True)
    else:y=x
    if y<x:raise ValueError("Invalid event interval")
    if y==x or x>=b or y<=a:return None
    return max(a,x),min(b,y)
def parse_events(data,a,b):
    if re.search(r"(?im)^(?:RRULE|RDATE|EXDATE|EXRULE|RECURRENCE-ID)[;:]",data):
        from service.icloud_recurrence import expand
        return expand(data,a,b)
    lines=[x.strip() for x in re.sub(r"\r?\n[ \t]","",data).splitlines() if x.strip()]
    if not lines or lines[0]!="BEGIN:VCALENDAR" or lines[-1]!="END:VCALENDAR":raise ValueError("Invalid event envelope")
    stack=[];props=None;result=[];events=0
    for line in lines:
        if line.startswith("BEGIN:"):
            kind=line[6:]
            if not stack and kind!="VCALENDAR":raise ValueError("Invalid calendar")
            if kind=="VEVENT":
                if stack!=["VCALENDAR"]:raise ValueError("Invalid event nesting")
                props={};events+=1
            if kind not in ("VCALENDAR","VEVENT","VTIMEZONE","STANDARD","DAYLIGHT","VALARM"):raise ValueError("Unexpected calendar component")
            stack.append(kind);continue
        if line.startswith("END:"):
            if not stack or stack[-1]!=line[4:]:raise ValueError("Invalid calendar structure")
            if stack[-1]=="VEVENT":
                interval=event_range(props,a,b)
                if interval:result.append(interval)
                props=None
            stack.pop();continue
        if stack!=["VCALENDAR","VEVENT"]:continue
        key,sep,value=line.partition(":")
        if not sep:raise ValueError("Malformed event")
        name=key.split(";")[0].upper()
        if name in SCHEDULE_FIELDS:
            if name in props:raise ValueError("Duplicate schedule property")
            props[name]=(key,value)
    if stack or events>1000:raise ValueError("Incomplete event data")
    # A successful expanded calendar-data result can contain just the VCALENDAR
    # wrapper when the underlying recurrence has no overlapping instances.
    if not events and any(line.startswith(("BEGIN:VTODO","BEGIN:VFREEBUSY","BEGIN:VJOURNAL")) for line in lines):
        raise ValueError("Unexpected calendar component")
    return result
def parse_response(body,a,b):
    if len(body)>LIMIT or b"\x00" in body or b"<!DOCTYPE" in body.upper() or b"<!ENTITY" in body.upper():raise ValueError("Unsafe query response")
    try:root=ET.fromstring(body.decode("utf-8"))
    except ET.ParseError as exc:raise ValueError("Malformed multistatus") from exc
    if root.tag!=D+"multistatus":raise ValueError("Unexpected query result")
    busy=[];count=0
    if root.find(D+"error") is not None:raise ValueError("Incomplete query")
    for response in root:
        if response.tag==D+"responsedescription":continue
        if response.tag!=D+"response":raise ValueError("Unexpected query response")
        count+=1
        if count>1000 or not response.findtext(D+"href") or response.find(D+"error") is not None:raise ValueError("Incomplete query")
        if response.find(D+"status") is not None and not re.search(r"\s200(?:\s|$)",response.findtext(D+"status","")):raise ValueError("Failed calendar resource")
        found=[]
        for ps in response.findall(D+"propstat"):
            if ps.find(D+"error") is not None or not re.search(r"\s200(?:\s|$)",ps.findtext(D+"status","")):raise ValueError("Failed calendar property")
            found.extend(ps.findall(D+"prop/"+C+"calendar-data"))
        if len(found)!=1 or not found[0].text:raise ValueError("Missing expanded schedule")
        busy.extend(parse_events(found[0].text,a,b))
        if len(busy)>1000:raise ValueError("Too many busy intervals")
    return busy
def fallback(session,url,user,secret,a,b):
    from service.icloud_calendar_read import ProviderError
    tr=' start="'+stamp(a)+'" end="'+stamp(b)+'"'
    props=''.join('<c:prop name="'+name+'"/>' for name in sorted(SCHEDULE_FIELDS|IDENTITY_FIELDS))
    payload=('<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">'
             '<d:prop><c:calendar-data><c:comp name="VCALENDAR"><c:prop name="VERSION"/><c:prop name="X-WR-TIMEZONE"/>'
             '<c:comp name="VTIMEZONE"><c:allprop/><c:allcomp/></c:comp>'
             '<c:comp name="VEVENT">'+props+'</c:comp></c:comp>'
             '</c:calendar-data></d:prop><c:filter><c:comp-filter name="VCALENDAR">'
             '<c:comp-filter name="VEVENT"><c:time-range'+tr+'/></c:comp-filter>'
             '</c:comp-filter></c:filter></c:calendar-query>')
    with session.request("REPORT",url,auth=(user,secret),data=payload,headers={"Depth":"1","Content-Type":"application/xml; charset=utf-8","Accept":"application/xml"},timeout=(2,3),allow_redirects=False,stream=True) as r:
        if r.status_code!=207:raise ProviderError("calendar_query_http_"+str(r.status_code))
        chunks=[];size=0;started=time.monotonic()
        for chunk in r.iter_content(8192):
            size+=len(chunk)
            if size>LIMIT or time.monotonic()-started>3:raise ProviderError("calendar_query_limit")
            chunks.append(chunk)
        return parse_response(b"".join(chunks),a,b)
