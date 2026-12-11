import test from 'node:test';
import assert from 'node:assert/strict';
import {BeaClient} from './bea-client.mjs';

const client = new BeaClient('https://example.test','fixture-token');
let calls=[];
let response = () => Response.json({ok:true});
globalThis.fetch=async (url,init)=>{calls.push({url,init});return response()};
function last(path,method='GET'){
  const {url,init}=calls.at(-1);
  assert.equal(url.pathname,'/api/v1/'+path);
  assert.equal(init.method,method);
  assert.equal(init.headers.Authorization,'Bearer fixture-token');
  assert.equal(init.redirect,'error');
  return {url,init};
}
test('all read routes',async()=>{
  for(const [path,fn] of [['status',()=>client.status()],['usage',()=>client.usage()],['openapi.json',()=>client.openapi()],['webhooks/status',()=>client.webhookStatus()]]){
    assert.deepEqual(await fn(),{ok:true});last(path);
  }
  await client.messages('123@s.whatsapp.net',5);
  const {url}=last('messages');assert.equal(url.searchParams.get('chat'),'123@s.whatsapp.net');assert.equal(url.searchParams.get('limit'),'5');
});
test('text and streamed document',async()=>{
  await client.sendText('123@s.whatsapp.net','ciao','fixture-request-01');
  assert.deepEqual(JSON.parse(last('messages','POST').init.body),{recipient:'123@s.whatsapp.net',text:'ciao',request_id:'fixture-request-01'});
  const body=new ReadableStream({start(controller){controller.enqueue(new Uint8Array([1,2,3]));controller.close()}});
  await client.sendDocument('123@s.whatsapp.net','test.txt','fixture-request-02',body);
  const {url,init}=last('media','POST');assert.equal(init.duplex,'half');assert.equal(init.headers['Content-Type'],'application/octet-stream');assert.equal(url.searchParams.get('filename'),'test.txt');
});
test('binary download',async()=>{
  response=()=>new Response(new Uint8Array([1,2,3]));
  const stream=await client.download('123@s.whatsapp.net','fixture-id');last('media');
  assert.deepEqual(new Uint8Array(await new Response(stream).arrayBuffer()),new Uint8Array([1,2,3]));
  response=()=>Response.json({ok:true});
});
test('failed write is not retried',async()=>{
  calls=[];response=()=>new Response('fixture',{status:503});
  await assert.rejects(client.sendText('123@s.whatsapp.net','ciao','fixture-request-01'),e=>e.status===503);
  assert.equal(calls.length,1);response=()=>Response.json({ok:true});
});
test('unsafe origins and tokens rejected',()=>{
  for(const url of ['http://example.test','https://user:pass@example.test','https://example.test/path','https://example.test/?q=1'])assert.throws(()=>new BeaClient(url,'fixture'));
  assert.throws(()=>new BeaClient('https://example.test','fixture\nsecret'));
});
