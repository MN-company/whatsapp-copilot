"""Standard Streamable HTTP MCP, with legacy authenticated RPC retained."""
import contextlib,hmac,os,asyncio
from starlette.applications import Starlette
from starlette.routing import Mount,Route
from starlette.responses import JSONResponse,PlainTextResponse
from mcp.server.lowlevel import Server
from mcp.server.streamable_http_manager import StreamableHTTPSessionManager
from mcp.types import Tool,CallToolResult
from service import app as legacy
from service.operator_api import endpoint as operator_endpoint
server=Server('whatsapp-copilot-extended',version='4.2.0')
compact_server=Server('whatsapp-copilot-compact',version='4.2.0')
@server.list_tools()
async def list_tools():return [Tool.model_validate({k:v for k,v in t.items() if k!="outputSchema"}) for t in await legacy.tools()]
@server.call_tool()
async def call_tool(name,arguments):
 response=await legacy.dispatch({'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':arguments}})
 return CallToolResult.model_validate(response['result'])
@compact_server.list_tools()
async def compact_list_tools():
 from service.compact_tools import compact_catalog
 return [Tool.model_validate({k:v for k,v in t.items() if k!='outputSchema'}) for t in compact_catalog(await legacy.tools())]
@compact_server.call_tool()
async def compact_call_tool(name,arguments):return await call_tool(name,arguments)
manager=StreamableHTTPSessionManager(server,json_response=True,stateless=True,max_request_body_size=8_000_000)
compact_manager=StreamableHTTPSessionManager(compact_server,json_response=True,stateless=True,max_request_body_size=8_000_000)
class Transport:
 def __init__(self,selected=manager):self.manager=selected
 async def __call__(self,scope,receive,send):
  headers=dict(scope.get('headers',[]));expected=('Bearer '+legacy.TOKEN).encode()
  if len(legacy.TOKEN)<32 or not hmac.compare_digest(headers.get(b'authorization',b''),expected):
   return await JSONResponse({'error':'Unauthorized'},401)(scope,receive,send)
  # Normalize the observed tunnel header to this server's negotiated contract.
  # Authentication remains mandatory; other unsupported versions still fail.
  if headers.get(b'mcp-protocol-version') == b'2026-07-28':
   scope=dict(scope)
   scope['headers']=[(k,b'2025-11-25' if k==b'mcp-protocol-version' else v) for k,v in scope.get('headers',[])]
  await self.manager.handle_request(scope,receive,send)
@contextlib.asynccontextmanager
async def lifespan(app):
 async with manager.run(),compact_manager.run(),legacy.lifespan(legacy.app):yield
async def healthz(request):return JSONResponse({'status':'alive','runtime':'extended-unified','version':'4.2'})
async def readyz(request):
 from service.runtime_health import check
 if legacy.ESSENTIAL:
  from pathlib import Path
  ready = Path(legacy.wa.MESSAGES_DB_PATH).is_file() and await asyncio.to_thread(legacy.bridge_connected)
  return JSONResponse({"status":"ready" if ready else "degraded"}, status_code=200 if ready else 503)
 data=await asyncio.to_thread(check)
 return JSONResponse(data,status_code=200 if data['status']=='ready' else 503)
async def google_callback(request):
 from service import google_calendar_read as google
 try:
  if request.query_params.get('error'):raise ValueError('Consent not completed')
  await asyncio.to_thread(google.finish,legacy.STATE,request.query_params.get('state'),request.query_params.get('code'))
  return PlainTextResponse('Google Calendar: sola disponibilita autorizzata. Puoi chiudere questa pagina.',headers={'Cache-Control':'no-store','Referrer-Policy':'no-referrer'})
 except Exception:
  return PlainTextResponse('Autorizzazione non completata. Avvia un nuovo collegamento dalla dashboard o da ChatGPT.',status_code=400,headers={'Cache-Control':'no-store','Referrer-Policy':'no-referrer'})
app=Starlette(routes=[Route('/oauth/google/callback',google_callback,methods=['GET']),Route('/operator',operator_endpoint,methods=['POST','OPTIONS']),Route('/healthz',healthz),Route('/readyz',readyz),Route('/mcp',endpoint=Transport(),methods=['GET','POST','DELETE']),Route('/mcp/',endpoint=Transport(),methods=['GET','POST','DELETE']),Route('/mcp/compact',endpoint=Transport(compact_manager),methods=['GET','POST','DELETE']),Route('/mcp/compact/',endpoint=Transport(compact_manager),methods=['GET','POST','DELETE']),*([] if legacy.ESSENTIAL else [Mount('/',app=legacy.app)])],lifespan=lifespan)
