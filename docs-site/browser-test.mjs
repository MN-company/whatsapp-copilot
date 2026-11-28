import {chromium} from 'playwright';
import fs from 'node:fs';import http from 'node:http';import path from 'node:path';import assert from 'node:assert/strict';import {fileURLToPath} from 'node:url';
const root=path.dirname(fileURLToPath(import.meta.url)),dist=path.join(root,'dist'),screens=path.join(root,'qa-screens');
fs.mkdirSync(screens,{recursive:true});
const types={'.html':'text/html','.js':'text/javascript','.css':'text/css','.svg':'image/svg+xml','.json':'application/json','.txt':'text/plain','.md':'text/plain'};
const server=http.createServer((req,res)=>{let p=path.join(dist,decodeURIComponent(new URL(req.url,'http://localhost').pathname));try{if(fs.statSync(p).isDirectory())p=path.join(p,'index.html');res.writeHead(200,{'content-type':types[path.extname(p)]||'application/octet-stream'});res.end(fs.readFileSync(p));}catch{res.writeHead(404);res.end('Not found');}});
await new Promise(r=>server.listen(0,'127.0.0.1',r));const url='http://127.0.0.1:'+server.address().port;
const browser=await chromium.launch();
try{
 for(const [w,h] of [[1440,1000],[390,844],[320,760]]){
  const page=await browser.newPage({viewport:{width:w,height:h},reducedMotion:'reduce'}),errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  await page.goto(url);await page.locator('.route-result:visible').waitFor();
  assert.equal(await page.locator('.route-result:visible').count(),1);
  assert.ok(await page.locator('h1').isVisible());
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),'home overflow '+w);
  await page.screenshot({path:path.join(screens,'home-'+w+'.png'),fullPage:true});
  await page.getByRole('button',{name:'Voice',exact:true}).click();
  assert.equal(await page.locator('.route-result:visible code').textContent(),'start_call');
  await page.getByRole('button',{name:'AI agent',exact:true}).click();
  assert.ok(await page.locator('#agent-prompt').isVisible());
  assert.ok(!(await page.locator('#install-commands').isVisible()));
  await page.getByRole('button',{name:'Terminal',exact:true}).click();
  assert.ok(await page.locator('#install-commands').isVisible());
  await page.goto(url+'/docs/tools/');
  assert.equal(await page.locator('.tool-row:visible').count(),94);
  await page.locator('#tool-mode').selectOption('compact');assert.equal(await page.locator('.tool-row:visible').count(),58);
  await page.locator('#tool-mode').selectOption('all');await page.locator('#tool-filter').fill('start_call');assert.ok(await page.locator('#tool-start_call').isVisible());
  await page.locator('#tool-filter').fill('xyz-no-tool-xyz');assert.ok(await page.locator('#tool-empty').isVisible());
  await page.locator('#tool-clear').click();assert.equal(await page.locator('.tool-row:visible').count(),94);
  await page.goto(url+'/docs/tools/#tool-start_call');assert.equal(await page.locator('#tool-start_call').getAttribute('open'),'');
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),'tools overflow '+w);
  await page.goto(url+'/docs/quickstart/');assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1),'docs overflow '+w);if(w<=800){assert.equal(await page.locator('.docs-disclosure').getAttribute('open'),null);await page.getByText('Browse documentation',{exact:true}).click();assert.ok(await page.getByRole('link',{name:'Cloud deployment',exact:true}).isVisible());await page.getByText('Browse documentation',{exact:true}).click();}else{assert.equal(await page.locator('.docs-disclosure').getAttribute('open'),'');}await page.screenshot({path:path.join(screens,'docs-'+w+'.png'),fullPage:true});
  assert.deepEqual(errors,[]);await page.close();
 }
 const nojs=await browser.newContext({javaScriptEnabled:false,viewport:{width:390,height:844}});const page=await nojs.newPage();await page.goto(url);assert.ok(await page.locator('#install-commands').isVisible());assert.ok(await page.locator('#agent-prompt').isVisible());assert.equal(await page.locator('.route-result:visible').count(),4);await nojs.close();
 console.log('Browser smoke tests passed at 1440, 390, 320px and without JavaScript.');
}finally{await browser.close();await new Promise(r=>server.close(r));}
