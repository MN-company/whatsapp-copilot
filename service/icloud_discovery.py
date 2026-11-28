"""Explicit owner setup only. Discover calendar collection metadata, not events."""
import hashlib,os,re,threading,time
from urllib.parse import urljoin,urlsplit
from xml.etree import ElementTree as ET
D="{DAV:}"
C="{urn:ietf:params:xml:ns:caldav}"
LOCK=threading.Lock()
LIMIT=262144
def safe_url(base,href):
    if not isinstance(href,str) or len(href)>1024:raise ValueError("Invalid Apple location")
    url=urljoin(base,href)
    p=urlsplit(url)
    if (p.scheme!="https" or not re.fullmatch(r"(?:p[0-9]+-)?caldav\.icloud\.com",p.hostname or "")
        or p.username or p.password or p.port not in (None,443) or p.query or p.fragment):
        raise ValueError("Unexpected Apple location")
    return url
def parse(body):
    if len(body)>LIMIT or b"\x00" in body or b"<!DOCTYPE" in body.upper() or b"<!ENTITY" in body.upper():
        raise ValueError("Unsafe discovery response")
    root=ET.fromstring(body.decode("utf-8"))
    if root.tag!=D+"multistatus":raise ValueError("Unexpected discovery response")
    result=[]
    for row in root.findall(D+"response"):
        href=row.findtext(D+"href")
        if not href:continue
        props={}
        for ps in row.findall(D+"propstat"):
            if not re.search(r"\s200(?:\s|$)",ps.findtext(D+"status","")):continue
            for prop in ps.findall(D+"prop/*"):props[prop.tag]=prop
        result.append((href,props))
        if len(result)>100:raise ValueError("Discovery response limit")
    return result
def query(session,url,depth,fields,user,secret,deadline):
    body='<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>'+fields+'</d:prop></d:propfind>'
    for _ in range(4):
        if time.monotonic()>deadline:raise ValueError("Discovery timed out")
        url=safe_url("https://caldav.icloud.com/",url)
        with session.request("PROPFIND",url,auth=(user,secret),data=body,headers={"Depth":str(depth),"Content-Type":"application/xml; charset=utf-8"},timeout=(2,3),allow_redirects=False,stream=True) as response:
            if response.status_code in (301,302,307,308):
                url=safe_url(url,response.headers.get("Location",""));continue
            if response.status_code in (401,403):raise PermissionError("Apple authorization refused")
            if response.status_code!=207:raise ValueError("Apple discovery unavailable")
            chunks=[];size=0
            for part in response.iter_content(8192):
                size+=len(part)
                if size>LIMIT or time.monotonic()>deadline:raise ValueError("Discovery response limit")
                chunks.append(part)
            return url,parse(b"".join(chunks))
    raise ValueError("Too many Apple redirects")
def property_href(rows,tag):
    values=[props[tag].findtext(D+"href") for _,props in rows if tag in props]
    values=list(dict.fromkeys(x for x in values if x))
    if len(values)!=1:raise ValueError("Apple discovery location unavailable")
    return values[0]
def collections(session,user,secret):
    deadline=time.monotonic()+15
    base,rows=query(session,"https://caldav.icloud.com/",0,"<d:current-user-principal/>",user,secret,deadline)
    principal=safe_url(base,property_href(rows,D+"current-user-principal"))
    base,rows=query(session,principal,0,"<c:calendar-home-set/>",user,secret,deadline)
    home=safe_url(base,property_href(rows,C+"calendar-home-set"))
    base,rows=query(session,home,1,"<d:resourcetype/><d:displayname/><c:supported-calendar-component-set/>",user,secret,deadline)
    found={}
    for href,props in rows:
        typ=props.get(D+"resourcetype")
        if typ is None or typ.find(C+"calendar") is None:continue
        supported=props.get(C+"supported-calendar-component-set")
        if supported is not None and not any(x.get("name")=="VEVENT" for x in supported.findall(C+"comp")):continue
        url=safe_url(base,href)
        if not urlsplit(url).path.endswith("/"):url+="/"
        alias="cal_"+hashlib.sha256(url.encode()).hexdigest()[:12]
        name=props.get(D+"displayname")
        found[alias]={"alias":alias,"display_name":(name.text or "")[:120] if name is not None else "","collection_url":url}
    return sorted(found.values(),key=lambda x:x["alias"])
def discover():
    user=os.getenv("ICLOUD_CALENDAR_USER","")
    secret=os.getenv("ICLOUD_CALENDAR_APP_PASSWORD","")
    if not user or not secret:return {"status":"credentials_missing","calendars":[]}
    if not LOCK.acquire(False):return {"status":"discovery_in_progress","calendars":[]}
    try:
        import requests
        with requests.Session() as session:
            session.trust_env=False
            result=collections(session,user,secret)
        return {"status":"discovered" if result else "no_calendars","calendars":result,
                "note":"Owner-only setup metadata. Explicitly choose up to five aliases and configure ICLOUD_CALENDAR_COLLECTIONS in Railway; never share credentials. No events read."}
    except PermissionError:return {"status":"authorization_refused","calendars":[]}
    except Exception:return {"status":"discovery_unavailable","calendars":[]}
    finally:LOCK.release()

if __name__=="__main__":
    # Railway SSH inside the existing service; no credentials on command line.
    import json
    print(json.dumps(discover(),ensure_ascii=False,indent=2))
