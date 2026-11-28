import fs from 'node:fs';import path from 'node:path';import assert from 'node:assert/strict';import {fileURLToPath} from 'node:url';
const root=path.dirname(fileURLToPath(import.meta.url)),dist=path.join(root,'dist');
const read=f=>fs.readFileSync(path.join(dist,f),'utf8');
for(const f of ['index.html','AGENTS.md','llms.txt','llms-full.txt','install.json','tools.json','robots.txt','sitemap.xml','skills/install-whatsapp-copilot/SKILL.md','docs/quickstart.md','docs/security.md','docs/tools.md','docs/tools/index.html'])assert.ok(read(f).length>20,f);
const manifest=JSON.parse(read('install.json'));assert.equal(manifest.steps[1].human_required,true);assert.equal(manifest.constraints.no_automatic_writes,true);assert.equal(manifest.source.access,'public');
const cat=JSON.parse(read('tools.json'));{assert.equal(cat.tools.length,94);assert.equal(cat.compact_names.length,58);assert.equal(new Set(cat.tools.map(t=>t.name)).size,94);assert.ok(cat.tools.some(t=>t.name==='start_call'));assert.ok(cat.tools.some(t=>t.name==='tool_search'));}
function walk(dir){return fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?walk(path.join(dir,e.name)):[path.join(dir,e.name)]);}
for(const p of walk(dist)){const s=fs.readFileSync(p,'utf8');assert.ok(!/-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----|AIza[0-9A-Za-z_-]{35}|gh[pousr]_[A-Za-z0-9]{30,}|https:\/\/[^\/\s"]+\.up\.railway\.app/i.test(s),'Possible private deployment data: '+p);if(p.endsWith('.html')){assert.ok(s.includes('<main id="main">'));for(const m of s.matchAll(/(?:href|src)="(\/[^"]*)"/g)){const u=m[1].split(/[?#]/)[0];let file=path.join(dist,u);if(u.endsWith('/'))file=path.join(file,'index.html');assert.ok(fs.existsSync(file),'Broken link: '+u+' in '+p);}}}
console.log('Documentation integrity, local links, agent manifest and secret checks passed');
assert.ok(read('index.html').includes('data-copy="install-commands"'));
assert.ok(read('index.html').includes('data-copy="agent-prompt"'));assert.ok(read('index.html').includes('connection_status'));assert.ok(manifest.source.clone_command.includes('MN-company/whatsapp-copilot.git'));assert.ok(!read('llms-full.txt').includes('whatsapp-chatgpt-private'));
