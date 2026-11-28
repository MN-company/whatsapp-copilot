"""Same startup contract on the local Mac and in Docker; safe for spawned inference children."""
import os,sys
from pathlib import Path

def main():
 state=Path(os.environ.get('STATE_DIR','/app/data'))
 os.environ['BRIDGE_TOKEN']=(state/'bridge-token').read_text().strip();os.environ['API_KEY']=os.environ['BRIDGE_TOKEN']
 if sys.argv[1]=='gateway':
  import uvicorn
  uvicorn.run('service.mcp_gateway:app',host=os.environ.get('GATEWAY_BIND','127.0.0.1'),port=int(os.environ.get('GATEWAY_PORT','8090')),access_log=False,log_level='error')
 elif sys.argv[1]=='transcriber':
  from service.transcription import worker
  worker()
 else:raise SystemExit('Use gateway or transcriber')
if __name__=='__main__':main()
