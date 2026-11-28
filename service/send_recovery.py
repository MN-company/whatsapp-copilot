"""Reconcile acknowledgements by ID. This module never dispatches a message."""
import json
from service import bridge_client

def reconcile(db_factory,key=None,limit=10):
 with db_factory() as c:
  sql="SELECT id,payload,state FROM pending WHERE state IN ('dispatching','unknown_no_retry','sent') AND json_extract(payload,'$.bridge_request_id') IS NOT NULL";args=[]
  if key:sql+=' AND id=?';args.append(key)
  rows=c.execute(sql+' ORDER BY rowid DESC LIMIT ?',(*args,limit)).fetchall()
 repaired=0
 for row in rows:
  draft,payload,old_state=row;data=json.loads(payload)
  if old_state=='sent' and data.get('bridge_local_stored') is True:continue
  try:
   result=bridge_client.operation_status(data['bridge_request_id']);ack=result.get('response') or {}
   if result.get('state')!='sent' or not ack.get('success') or not ack.get('message_id'):continue
   if not ack.get('local_stored'):
    recovery=bridge_client.post('/operations/reconcile',{'request_id':data['bridge_request_id']},timeout=5)
    ack['local_stored']=recovery.get('local_stored',False)
   data.update(bridge_message_id=ack['message_id'],bridge_local_stored=bool(ack.get('local_stored')),bridge_timestamp=ack.get('timestamp'))
   with db_factory() as c:c.execute("UPDATE pending SET state='sent',payload=? WHERE id=?",(json.dumps(data,ensure_ascii=False),draft))
   repaired+=1
  except Exception:
   # An unavailable status endpoint is never evidence that a send failed.
   continue
 return {'reconciled':repaired,'resent':False}
