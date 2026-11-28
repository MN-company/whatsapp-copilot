"""iCloud free/busy only; owner-configured collection aliases, never model URLs."""
import concurrent.futures as cf
import hashlib,json,os,re,threading,time
from datetime import datetime,timedelta,timezone
from urllib.parse import urlsplit
from service.google_calendar_read import window
TTL=60
LIMIT=131072
POOL=cf.ThreadPoolExecutor(max_workers=5,thread_name_prefix="icloud-read")
LOCK=threading.Lock()
CACHE={}
ACTIVE=[]
AUTO_COLLECTIONS={}
SETUP={"status":"not_started","calendar_count":0}
LAST_PROBE={}
PROVIDER_DIAGNOSTICS={}
SETUP_LOCK=threading.Lock()

def config():
    user=os.getenv("ICLOUD_CALENDAR_USER","")
    secret=os.getenv("ICLOUD_CALENDAR_APP_PASSWORD","")
    explicit=os.getenv("ICLOUD_CALENDAR_COLLECTIONS","")
    urls=json.loads(explicit) if explicit else dict(AUTO_COLLECTIONS) if os.getenv("ICLOUD_CALENDAR_AUTO_DISCOVER")=="1" else {}
    if not user or not secret or not isinstance(urls,dict) or not 1<=len(urls)<=5:
        raise ValueError("iCloud calendar configuration required")
    for alias,url in urls.items():
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}",alias) or not isinstance(url,str):
            raise ValueError("Invalid calendar configuration")
        p=urlsplit(url)
        if (p.scheme!="https" or not re.fullmatch(r"(?:p[0-9]+-)?caldav\.icloud\.com",p.hostname or "")
            or p.username or p.password or p.port not in (None,443) or p.query or p.fragment
            or p.path=="/" or not p.path.endswith("/") or len(url)>1024):
            raise ValueError("Invalid collection URL")
    if len(set(urls.values()))!=len(urls):raise ValueError("Duplicate collection")
    return user,secret,urls

def status(_state=None):
    info={"configured":False,"credentials_present":bool(os.getenv("ICLOUD_CALENDAR_USER") and os.getenv("ICLOUD_CALENDAR_APP_PASSWORD")),
          "auto_discover":os.getenv("ICLOUD_CALENDAR_AUTO_DISCOVER")=="1","setup":dict(SETUP),"writes":False,
          "live_verified":False}
    try:
        _,_,urls=config()
        info.update(configured=True,calendar_ids=sorted(urls),calendar_count=len(urls),all_alias="all")
        if LAST_PROBE.get("calendar_ids")==sorted(urls):
            checked=datetime.fromisoformat(LAST_PROBE["checked_at"])
            age=max(0,(datetime.now(timezone.utc)-checked).total_seconds())
            info.update(last_probe=dict(LAST_PROBE),probe_age_seconds=round(age),live_verified=LAST_PROBE.get("status")=="verified" and age<86400,
                        provider_diagnostics=dict(PROVIDER_DIAGNOSTICS))
    except (ValueError,TypeError):
        pass
    return info

def setup(state):
    """Owner opt-in via Railway variable; never log URLs, titles or credentials."""
    if not SETUP_LOCK.acquire(False):return status(state)
    try:
        if not (os.getenv("ICLOUD_CALENDAR_USER") and os.getenv("ICLOUD_CALENDAR_APP_PASSWORD")):
            SETUP.update(status="credentials_missing",calendar_count=0)
            return status(state)
        if not os.getenv("ICLOUD_CALENDAR_COLLECTIONS"):
            if os.getenv("ICLOUD_CALENDAR_AUTO_DISCOVER")!="1":
                SETUP.update(status="selection_required",calendar_count=0)
                return status(state)
            from service.icloud_discovery import discover
            found=discover()
            rows=found.get("calendars",[])
            SETUP.update(status=found.get("status","discovery_unavailable"),calendar_count=len(rows))
            if found.get("status")!="discovered" or not 1<=len(rows)<=5:
                AUTO_COLLECTIONS.clear()
                if len(rows)>5:SETUP.update(status="too_many_calendars")
                return status(state)
            AUTO_COLLECTIONS.clear()
            AUTO_COLLECTIONS.update({r["alias"]:r["collection_url"] for r in rows})
        _,_,urls=config()
        SETUP.update(status="configured",calendar_count=len(urls))
        result=probe(state)
        SETUP.update(status="verified" if result.get("live_verified") else "freebusy_unavailable")
        return status(state)
    except Exception:
        SETUP.update(status="setup_unavailable")
        return status(state)
    finally:
        SETUP_LOCK.release()

def boot_setup(state):
    if not os.getenv("ICLOUD_CALENDAR_USER") or not os.getenv("ICLOUD_CALENDAR_APP_PASSWORD"):return
    import logging
    info=setup(state)
    logging.getLogger(__name__).warning("icloud_setup status=%s calendars=%d live_verified=%s",info["setup"]["status"],info["setup"]["calendar_count"],info["live_verified"])

def probe(state):
    try:
        _,_,urls=config()
        a=datetime.now(timezone.utc).replace(microsecond=0)
        scope={"calendar_ids":sorted(urls),"start":a.isoformat(),"end":(a+timedelta(days=1)).isoformat()}
        result=available_intervals(state,scope,wait_seconds=8)
        LAST_PROBE.clear()
        LAST_PROBE.update(status="verified",calendar_ids=sorted(urls),checked_at=result["checked_at"])
        return {"configured":True,"live_verified":True,"calendar_count":result["calendar_count"],
                "checked_at":result["checked_at"],"writes":False}
    except Exception as exc:
        LAST_PROBE.clear()
        try:
            _,_,urls=config()
            LAST_PROBE.update(status="unavailable",calendar_ids=sorted(urls),checked_at=datetime.now(timezone.utc).isoformat(),reason=type(exc).__name__)
        except Exception:pass
        if isinstance(exc,ProviderError):LAST_PROBE["provider_error"]=exc.code
        return {"configured":status()["configured"],"live_verified":False,"writes":False,"status":"unavailable"}

class ProviderError(ValueError):
    def __init__(self,code):
        self.code=code
        super().__init__(code)

def utc(v):
    return datetime.strptime(v,"%Y%m%dT%H%M%SZ").replace(tzinfo=timezone.utc)

def duration(v):
    m=re.fullmatch(r"P(?:(\d{1,3})W|(?:(\d{1,3})D)?(?:T(?:(\d{1,3})H)?(?:(\d{1,3})M)?(?:(\d{1,3})S)?)?)",v)
    if not m or not any(m.groups()) or ("T" in v and not any(m.groups()[2:])):raise ValueError("Invalid busy duration")
    w,d,h,mn,s=(int(x or 0) for x in m.groups())
    return timedelta(weeks=w,days=d,hours=h,minutes=mn,seconds=s)

def parse_freebusy(body,a,b,authenticated=False):
    if len(body)>LIMIT:raise ValueError("Response limit")
    lines=[x.strip() for x in re.sub(r"\r?\n[ \t]","",body.decode("utf-8")).splitlines() if x.strip()]
    if not lines or lines[0]!="BEGIN:VCALENDAR" or lines[-1]!="END:VCALENDAR":
        raise ValueError("Invalid calendar response")
    if [x for x in lines if x.startswith(("BEGIN:","END:"))]!=["BEGIN:VCALENDAR","BEGIN:VFREEBUSY","END:VFREEBUSY","END:VCALENDAR"]:
        raise ValueError("Unexpected calendar component")
    busy=[];bounds={};inside=False;mandatory=set()
    for line in lines[1:-1]:
        if line=="BEGIN:VFREEBUSY":inside=True;continue
        if line=="END:VFREEBUSY":inside=False;continue
        if not inside:continue
        key,sep,value=line.partition(":")
        if not sep:raise ValueError("Malformed calendar response")
        prop=key.split(";")[0].upper()
        if prop in ("UID","DTSTAMP"):
            if prop in mandatory or not value.strip():raise ValueError("Invalid calendar identity")
            if prop=="DTSTAMP":utc(value)
            mandatory.add(prop)
        if prop in ("DTSTART","DTEND"):
            if key.upper()!=prop or prop in bounds:raise ValueError("Invalid range")
            bounds[prop]=utc(value)
        if prop!="FREEBUSY":continue
        params=key.upper().split(";")[1:]
        if params not in ([],["FBTYPE=BUSY"],["FBTYPE=BUSY-TENTATIVE"],["FBTYPE=BUSY-UNAVAILABLE"],["FBTYPE=FREE"]):
            raise ValueError("Unexpected busy type")
        for period in value.split(","):
            start,end=period.split("/")
            x=utc(start);y=x+duration(end) if end.startswith("P") else utc(end)
            if y<=x:raise ValueError("Invalid period")
            if params!=["FBTYPE=FREE"] and x<b and y>a:busy.append((max(a,x),min(b,y)))
            if len(busy)>1000:raise ValueError("Too many periods")
    # Require explicit complete coverage; a malformed empty response is never free.
    if "DTSTART" in bounds and bounds["DTSTART"]>a or "DTEND" in bounds and bounds["DTEND"]<b:
        raise ValueError("Incomplete range")
    if len(bounds)==2 and bounds["DTSTART"]>=bounds["DTEND"]:raise ValueError("Incomplete range")
    # RFC 4791 binds a successful authenticated REPORT to the requested range.
    # RFC 5545 permits omission of DTSTART/DTEND in VFREEBUSY, but requires UID/DTSTAMP.
    if len(bounds)!=2 and not (authenticated and mandatory=={"UID","DTSTAMP"} and "VERSION:2.0" in lines):
        raise ValueError("Incomplete range")
    return busy

def safe_reason(err):
    # Only static authored messages; never expose parser error text containing
    # input, URLs, credentials or calendar content.
    allowed={"Invalid calendar response","Unexpected calendar component","Incomplete range","Invalid range","Malformed calendar response","Invalid calendar identity","Unexpected busy type","Invalid period","Invalid busy duration","Too many periods","Invalid event envelope","Invalid calendar","Invalid event nesting","Unexpected calendar component","Invalid calendar structure","Malformed event","Duplicate schedule property","Incomplete event data","Recurrence not expanded","Unexpected transparency","Unexpected status","Missing event start","Conflicting event end","Mixed date formats","Invalid event interval","Unsupported date","Unsupported UTC date","Unsupported date parameter","Invalid timezone","Unknown timezone","Unsafe query response","Malformed multistatus","Unexpected query result","Incomplete query","Unexpected query response","Failed calendar resource","Failed calendar property","Missing expanded schedule","Too many busy intervals","Response limit","Recurrence limit","Invalid recurrence calendar","Invalid recurrence identity","Unsupported recurrence rule","Recurrence horizon limit","Recurrence frequency limit","Recurrence complexity limit","Recurrence count limit","Invalid recurrence status","Invalid recurrence interval","Invalid recurrence date","Recurrence expansion failed"}
    value=str(err)
    return value.lower().replace(" ","_") if value in allowed else type(err).__name__

def report(url,user,secret,a,b):
    import requests
    from service.icloud_query import fallback
    alias="cal_"+hashlib.sha256(url.encode()).hexdigest()[:12]
    primary="not_checked"
    stamp=lambda x:x.strftime("%Y%m%dT%H%M%SZ")
    payload=('<c:free-busy-query xmlns:c="urn:ietf:params:xml:ns:caldav">'
             '<c:time-range start="'+stamp(a)+'" end="'+stamp(b)+'"/></c:free-busy-query>')
    with requests.Session() as s:
        s.trust_env=False
        # Apple responded HTTP 400 for every collection. Once verified, avoid
        # repeating the failed free-busy request in the live voice hot path.
        if PROVIDER_DIAGNOSTICS.get(alias,{}).get("method")=="calendar_query":
            try:return fallback(s,url,user,secret,a,b)
            except ProviderError as err:
                PROVIDER_DIAGNOSTICS[alias]={"status":"unavailable","fallback":err.code}
                raise
            except (ValueError,UnicodeError) as err:
                code=safe_reason(err)
                PROVIDER_DIAGNOSTICS[alias]={"status":"unavailable","fallback":code}
                raise ProviderError("calendar_query_"+code)
        with s.request("REPORT",url,auth=(user,secret),data=payload,headers={"Depth":"1","Content-Type":"application/xml; charset=utf-8","Accept":"text/calendar"},timeout=(2,3),allow_redirects=False,stream=True) as r:
            primary="http_"+str(r.status_code)
            if r.status_code==401:raise ProviderError("authorization_refused")
            if r.status_code==200 and r.headers.get("Content-Type","").split(";")[0].strip().lower()=="text/calendar":
                chunks=[];size=0;started=time.monotonic()
                for chunk in r.iter_content(8192):
                    size+=len(chunk)
                    if size>LIMIT or time.monotonic()-started>3:raise ProviderError("response_limit")
                    chunks.append(chunk)
                try:
                    result=parse_freebusy(b"".join(chunks),a,b,authenticated=True)
                    PROVIDER_DIAGNOSTICS[alias]={"method":"freebusy","status":"verified"}
                    return result
                except (ValueError,UnicodeError) as err:
                    primary="parse_"+safe_reason(err)
            elif r.status_code not in (200,400,403,404,405,415,422,501):
                raise ProviderError("freebusy_http_"+str(r.status_code))
        # Some Apple collections cannot supply free-busy REPORT. Ask only
        # for expanded scheduling fields, not names/descriptions/attendees.
        try:
            result=fallback(s,url,user,secret,a,b)
            PROVIDER_DIAGNOSTICS[alias]={"method":"calendar_query","status":"verified","primary":primary}
            return result
        except ProviderError as err:
            PROVIDER_DIAGNOSTICS[alias]={"status":"unavailable","primary":primary,"fallback":err.code}
            raise
        except (ValueError,UnicodeError) as err:
            code=safe_reason(err)
            PROVIDER_DIAGNOSTICS[alias]={"status":"unavailable","primary":primary,"fallback":code}
            raise ProviderError("calendar_query_"+code)

def available_intervals(_state,scope,wait_seconds=2):
    global ACTIVE
    a,b=window(scope["start"],scope["end"])
    if a.microsecond or b.microsecond:raise ValueError("Whole-second boundaries required")
    user,secret,urls=config()
    ids=scope["calendar_ids"]
    if ids==["all"]:ids=sorted(urls)
    if not ids or any(x not in urls for x in ids):raise ValueError("Unauthorized calendar alias")
    selected=[urls[x] for x in ids]
    key=hashlib.sha256(json.dumps([user,secret,selected,a.isoformat(),b.isoformat()]).encode()).hexdigest()
    with LOCK:
        now=time.monotonic()
        for old,(expiry,_) in list(CACHE.items()):
            if expiry<=now:del CACHE[old]
        if key in CACHE:return dict(CACHE[key][1])
        # Timed-out provider threads may still be alive. Do not enqueue more
        # requests until all previous network tasks have actually terminated.
        if any(not task.done() for task in ACTIVE):raise ValueError("Calendar refresh in progress")
        futures=[POOL.submit(report,url,user,secret,a,b) for url in selected]
        ACTIVE=futures
    try:
        done,pending=cf.wait(futures,timeout=wait_seconds)
        if pending:raise ValueError("Calendar timeout")
        results=[]
        failures=[]
        for future in futures:
            try:results.extend(future.result())
            except Exception as exc:failures.append(exc)
        if failures:
            if LAST_PROBE.get("status")=="verified":LAST_PROBE.update(status="unavailable",reason="provider_read_failed")
            raise failures[0]
        busy=results
        free=[];cursor=a
        for start,end in sorted(busy):
            if start>cursor:free.append({"start":cursor.isoformat(),"end":start.isoformat()})
            cursor=max(cursor,end)
        if cursor<b:free.append({"start":cursor.isoformat(),"end":b.isoformat()})
        result={"status":"verified_snapshot","provider":"icloud","checked_at":datetime.now(timezone.utc).isoformat(),
                "start":a.isoformat(),"end":b.isoformat(),"common_free":free[:48],"truncated":len(free)>48,
                "calendar_count":len(selected),"must_recheck_before_booking":True}
        with LOCK:
            CACHE[key]=(time.monotonic()+TTL,result)
            if len(CACHE)>32:del CACHE[min(CACHE,key=lambda k:CACHE[k][0])]
        return dict(result)
    finally:
        for future in futures:future.cancel()
        # Keep outstanding futures until done; next call checks them under LOCK.
