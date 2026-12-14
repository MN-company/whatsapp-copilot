import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
export function sourceCatalog(){
 const read=p=>fs.readFileSync(path.join(root,p),'utf8');
 const manifest=read('native/Cargo.toml');
 const version=manifest.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
 assert.ok(version,'Missing native package version');
 const tools=JSON.parse(read('native/mcp-catalog.json'));
 const mcp=read('native/src/mcp.rs');
 const core=mcp.match(/let\s+core\s*=\s*\[([^\]]+)\]\s*;/)?.[1];
 assert.ok(core,'Adaptive core declaration changed; update generator');
 const compact_names=[...core.matchAll(/"([^"]+)"/g)].map(m=>m[1]);
 const names=new Set(tools.map(t=>t.name));
 assert.equal(tools.length,names.size,'Duplicate native tool');
 assert.equal(compact_names.length,new Set(compact_names).size,'Duplicate core tool');
 for(const name of compact_names)assert.ok(names.has(name),'Unknown core tool '+name);
 assert.ok(mcp.includes('list.push(json!({"name":"call_tool"'),'Adaptive dispatcher changed');
 for(const t of tools){assert.ok(t.inputSchema&&t.annotations&&t.description,t.name);assert.ok(!/\bV1[1-6]\b/i.test(t.description),'Obsolete tool prose: '+t.name);}
 return {version,tools,compact_names,adaptive_dispatcher:'call_tool'};
}
