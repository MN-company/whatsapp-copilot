"""Emit tool contracts only, from isolated fixture configuration. No live access."""
import asyncio,json,os,tempfile
def main():
    os.environ.update(COPILOT_ESSENTIAL="1",GEMINI_API_KEY="fixture",COPILOT_BRIDGE_TOKEN="fixture-bridge-token")
    with tempfile.TemporaryDirectory() as state:
        os.environ["STATE_DIR"]=state
        from service import app,compact_tools
        full=asyncio.run(app.tools())
        compact=compact_tools.compact_catalog(full)
        assert len(full)==94 and len(compact)==58
        assert len({x["name"] for x in full})==94
        print("CATALOG_V11 "+json.dumps({"version":"11.0.1","profile":"essential","full_count":len(full),"compact_count":len(compact),"compact_names":[x["name"] for x in compact],"tools":full},ensure_ascii=True,separators=(",",":")))
if __name__=="__main__":main()
