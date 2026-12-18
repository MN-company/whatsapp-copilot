// Runs with node --test dashboard/tests/voice-contract.test.cjs.
// Real dashboard source, synthetic DOM and deterministic API fixture. No network.
const test=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const js=fs.readFileSync(path.join(__dirname,"../dashboard.js"),"utf8");
const html=fs.readFileSync(path.join(__dirname,"../index.html"),"utf8");
class El {
  constructor(){this.children=[];this.parentElement={addEventListener(){}};this.hidden=false;this.textContent="";this.classList={toggle(){},add(){},remove(){}};this.scrollHeight=0;this.scrollTop=0;this.clientHeight=100;this.value="";}
  append(...e){this.children.push(...e)}
  replaceChildren(...e){this.children=e}
  setAttribute(){} removeAttribute(){} addEventListener(){}
  querySelector(){return new El()}
  querySelectorAll(){return []}
  focus(){} reset(){this.value="";}
}
function fixture(hash=""){
  const ids=new Map([...html.matchAll(/\bid="([^"]+)"/g)].map(x=>[x[1],new El()]));
  const document={getElementById:id=>{if(!ids.has(id))throw Error("missing "+id);return ids.get(id)},createElement:()=>new El(),addEventListener(){},hidden:false,documentElement:new El(),hasFocus(){return true}};
  const sampleCall={id:"call-fixture",recipient:"123@s.whatsapp.net",name:"Test",direction:"inbound",created:Date.now()/1000-5,active:true,state:"media_ready",media_verified:true};
  const requests=[];
  const models={text:"gemini-3.5-flash-lite",fallback:"gemini-3.8-flash",media:"gemini-3.5-flash-lite",learning:"gemini-3.5-flash-lite",reasoning:"gemini-3.8-flash",search:"gemini-3.5-flash-lite",live:"gemini-3.8-live"};
  const options=Object.fromEntries(Object.keys(models).map(r=>[r,r==="live"?[models[r]]:["gemini-3.5-flash-lite","gemini-3.6-flash","gemini-3.8-flash"]]));
  const modelSettings=()=>({selection:{...models},options,last_test:{}});
  const calls=[];let late;
  const mock=async(u,o)=>{
    const a=JSON.parse(o.body);requests.push(a.action);calls.push(a);let data={};
    switch(a.action){
      case "voice_incoming":data={offers:[{id:"offer-fixture",recipient:"456@lid",auto_in:12}]};break;
      case "voice_live":data={calls:[sampleCall]};break;
      case "voice_detail":data={live:{phase:"speaking"},transcript:[{speaker:"assistant",text:"Ciao",at_ms:1000},{speaker:"assistant",text:"test",at_ms:1100},{speaker:"recipient",text:"Pronto",at_ms:2000}],proposals:[],summary:null};break;
      case "gemini_model_settings":data=modelSettings();break;
      case "gemini_model_test":data={model:a.model,role:a.role,ok:true,latency_ms:321};break;
      case "gemini_model_save":Object.assign(models,a.changes);data={saved:true,settings:modelSettings(),tests:[{role:"text",model:models.text,ok:true,latency_ms:123}]};break;
      case "actual_auto_replies":data={items:[{name:"Fixture",jid:"123@lid",at:1796314000,kind:"text",reply:"Risposta fixture",delivery_verified:true,model:models.text}]};break;
      case "account_status":data={password_configured:true};break;
      case "today":data={};break;
      case "v18_cost_status":data={configured:false,revision:0};break;
      case "v18_memory_schedule":data={scheduled:false,window:{start:"01:00",end:"06:00"}};break;
      case "v18_price_status":data={revision:0,prices:{},source:"default"};break;
      case "v18_free_models_status":data={revision:0,enabled:false,hybrid:false,candidates:[],extractor:null,reviewer:null};break;
      case "v18_free_reactive_status":data={revision:0,enabled:false,chat_jids:[],candidate:null};break;
      case "v18_benchmark_runs":data={runs:[]};break;
      case "v18_benchmark_catalog":data={cases:200,models:[]};break;
      case "memory_review_groups":data={groups:[]};break;
      case "memory_review_list":data={records:[]};break;
      case "security_fixture_late":return {status:200,ok:true,json:()=>new Promise(resolve=>{late=resolve})};
      case "voice_routing":data={default_delay:15,unknown_delay:20,rules:{"123@s.whatsapp.net":"manual"}};break;
      default:throw Error(a.action);
    }
    return {status:200,ok:true,json:async()=>data};
  };
  const fn=new Function("document","navigator","window","fetch","setInterval","setTimeout","clearTimeout","AbortController","sessionStorage",js.replace("restoreSession().finally(updatePrivacyShield);","")+"\nreturn {start(){authenticated=true;showPage('voice');showVoiceTab('calls')},refreshIncoming,refreshLive,renderRouting,loadRouting,resetVoice,openNotificationRoute,loadModelSettings,showSettingsArea,showPage,renderLoginMode,loadAccountSettings,clearSession,call};");
  const api=fn(document,{}, {location:{hash},addEventListener(){}},mock,()=>0,()=>0,()=>{},class{signal={};abort(){}},{getItem(){return null},removeItem(){}});
  return {api,ids,requests,calls,finishLate(){late({private:"fixture"});}};
}
test("every literal DOM ID exists and IDs are unique",()=>{
  const ids=[...html.matchAll(/\bid="([^"]+)"/g)].map(x=>x[1]);
  assert.equal(new Set(ids).size,ids.length);
  for(const x of js.matchAll(/\$\("([^"]+)"\)/g))assert.ok(ids.includes(x[1]),x[1]);
});
test("incoming calls, state and transcript render from API fixture",async()=>{
  const {api,ids,requests}=fixture();api.start();await api.refreshIncoming();await api.refreshLive();
  assert.equal(ids.get("voice-incoming").hidden,false);
  assert.equal(ids.get("voice-incoming-list").children.length,1);
  assert.equal(ids.get("voice-live-panel").hidden,false);
  assert.equal(ids.get("voice-live-phase").textContent,"Bea sta parlando");
  assert.equal(ids.get("voice-live-transcript").children.length,2);
  assert.equal(ids.get("voice-live-transcript").children[0].children[1].textContent,"Ciao test");
  assert.deepEqual(requests,["voice_incoming","voice_live","voice_detail"]);
});
test("routing persistence display and private state cleared on logout",async()=>{
  const {api,ids}=fixture();api.start();await api.refreshIncoming();await api.refreshLive();await api.loadRouting();
  assert.equal(ids.get("voice-route-list").children.length,1);
  assert.equal(ids.get("voice-default-delay").value,15);
  api.resetVoice();
  assert.equal(ids.get("voice-live-transcript").children.length,0);
  assert.equal(ids.get("voice-incoming-list").children.length,0);
});

test("Bark deep link opens authenticated memory review",async()=>{const {api,ids,requests}=fixture("#memory");api.start();await api.openNotificationRoute();assert.equal(ids.get("memory-page").hidden,false);assert.equal(ids.get("voice-page").hidden,true);assert.deepEqual(requests,["memory_review_groups"])});

test("model selector tests and saves the chosen role; real replies render and clear on logout",async()=>{
 const {api,ids,calls}=fixture();api.start();await api.loadModelSettings();
 assert.equal(ids.get("gemini-text").value,"gemini-3.5-flash-lite");
 ids.get("gemini-text").value="gemini-3.6-flash";await ids.get("gemini-test-text").onclick();
 assert.equal(calls.at(-1).model,"gemini-3.6-flash");
 await ids.get("gemini-model-form").onsubmit({preventDefault(){},submitter:new El()});
 assert.deepEqual(calls.at(-1).changes,{text:"gemini-3.6-flash"});
 assert.equal(ids.get("gemini-text").value,"gemini-3.6-flash");
 await ids.get("today-more-replies").onclick();
 assert.ok(JSON.stringify(ids.get("today-real-replies").children).includes("Risposta fixture"));
 assert.ok(JSON.stringify(ids.get("today-real-replies").children).includes("Consegna verificata"));
 api.resetVoice();assert.equal(ids.get("today-real-replies").children.length,0);assert.equal(ids.get("gemini-text").children.length,0);
});

test("mobile settings retain direct navigation and show login alternatives",async()=>{
 const {api,ids}=fixture();api.start();api.showPage("settings");
 assert.equal(ids.get("settings-menu").hidden,false);
 await api.showSettingsArea("ai");assert.equal(ids.get("settings-menu").hidden,false);
 assert.equal(ids.get("setting-ai").hidden,false);assert.equal(ids.get("setting-security").hidden,true);
 await api.showSettingsArea("security");assert.equal(ids.get("setting-ai").hidden,true);assert.equal(ids.get("setting-security").hidden,false);
 assert.equal(ids.get("current-password-field").hidden,false);
 api.renderLoginMode(true);assert.equal(ids.get("bootstrap-field").hidden,true);assert.equal(ids.get("access").required,false);assert.equal(ids.get("recovery-toggle").disabled,false);assert.equal(ids.get("passkey-login").disabled,true);
 api.renderLoginMode(false);assert.equal(ids.get("bootstrap-field").hidden,false);assert.equal(ids.get("access").required,true);assert.equal(ids.get("recovery-toggle").disabled,true);
 await api.showSettingsArea(null);assert.equal(ids.get("settings-menu").hidden,false);
});

test("logout clears memory/search and rejects late JSON from prior session",async()=>{const {api,ids,finishLate}=fixture();api.start();ids.get("memory-review-list").append(new El());ids.get("universal-results").append(new El());ids.get("v20-operations-list").append(new El());const pending=api.call("security_fixture_late");const rejected=assert.rejects(pending,/Sessione terminata/);await new Promise(setImmediate);api.clearSession();finishLate();await rejected;assert.equal(ids.get("memory-review-list").children.length,0);assert.equal(ids.get("universal-results").children.length,0);assert.equal(ids.get("v20-operations-list").children.length,0);});
