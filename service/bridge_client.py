"""One authenticated, connection-pooled bridge transport for all Copilot operations."""
import os, threading
import requests
from pathlib import Path
_local=threading.local()
def base_url(): return os.environ.get('BRIDGE_URL','http://127.0.0.1:8080/api').rstrip('/')
def token():
 value=os.environ.get("COPILOT_BRIDGE_TOKEN") or os.environ.get('BRIDGE_TOKEN') or os.environ.get('API_KEY')
 if value:return value
 return (Path(os.environ.get('STATE_DIR',str(Path(__file__).resolve().parents[1]/'data')))/'bridge-token').read_text().strip()
def post(endpoint,payload,timeout=60,request_id=None):
 if not hasattr(_local,'session'):_local.session=requests.Session();_local.session.trust_env=False
 headers={'X-API-Key':token()}
 if request_id:headers['X-Request-ID']=request_id
 r=_local.session.post(base_url()+endpoint,json=payload,headers=headers,timeout=timeout,allow_redirects=False)
 r.raise_for_status();result=r.json()
 if not result.get('success'):raise ValueError('Bridge operation failed')
 return result

def operation_status(request_id):
 if not hasattr(_local,'session'):_local.session=requests.Session();_local.session.trust_env=False
 r=_local.session.get(base_url()+'/operations/status',params={'request_id':request_id},headers={'X-API-Key':token()},timeout=5)
 r.raise_for_status();return r.json()

def get(endpoint,params=None,timeout=(3,10)):
 if not hasattr(_local,'session'):_local.session=requests.Session();_local.session.trust_env=False
 r=_local.session.get(base_url()+endpoint,params=params,headers={'X-API-Key':token()},timeout=timeout,allow_redirects=False)
 r.raise_for_status();result=r.json()
 if not result.get('success'):raise ValueError('Bridge read failed')
 return result
