"""Persistent isolated Extended imports; never connects a WhatsApp session."""
import asyncio,contextlib,io,json,logging,os,sys
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
os.environ['WA_STORE_PATH']=str(ROOT/'vendor/whatsapp-bridge/store')
os.environ['BRIDGE_HOST']=os.environ.get('BRIDGE_URL','http://127.0.0.1:8080/api').removeprefix('http://').removesuffix('/api')
os.environ['WHATSAPP_MCP_TOOLSETS']='all'
sys.path.insert(0,str(ROOT/'vendor/extended-mcp-server'))
logging.disable(logging.CRITICAL)
async def run():
 with contextlib.redirect_stdout(io.StringIO()),contextlib.redirect_stderr(io.StringIO()):
  import main
 for line in sys.stdin:
  try:
   request=json.loads(line)
   os.environ['COPILOT_REQUEST_ID']=str(request.get('request_id') or '')
   with contextlib.redirect_stdout(io.StringIO()),contextlib.redirect_stderr(io.StringIO()):
    if request['method']=='list':
     result=[t.model_dump(exclude_none=True) for t in await main.mcp.list_tools()]
    else:
     result=await main.mcp.call_tool(request['name'],request['arguments'])
     if isinstance(result,tuple):result=result[0]
     result={'content':[v.model_dump(exclude_none=True) for v in result]}
   print(json.dumps(result,default=str),flush=True)
  except Exception:
   print(json.dumps({'content':[{'type':'text','text':'Extended operation failed; outcome may be uncertain. Do not retry writes.'}],'isError':True}),flush=True)
if __name__=='__main__':asyncio.run(run())
