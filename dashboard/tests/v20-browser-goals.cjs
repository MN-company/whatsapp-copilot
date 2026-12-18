"use strict";
// Browser UI acceptance against a synthetic, in-memory operator contract.
// No account, external network, provider calls or actual message dispatch.
const assert=require("node:assert/strict");
const http=require("node:http"),fs=require("node:fs"),path=require("node:path");
const {chromium}=require("playwright");
const root=path.join(__dirname,"..");
const requests=[];
const base={id:"goal-fixture",revision:1,objective:"Qualificazione obiettivo",state:"active",source_current:true,steps:[{id:"s",title:"Verifica",kind:"review_work",source_id:"source-fixture",reviewed:false},{id:"p",title:"Prerequisito",kind:"deadline_review",reviewed:true}],dependencies:[{step_id:"s",requires:"p"}],travel:{origin:"A",destination:"B",min_minutes:10,max_minutes:40,arrive_by:"2027-01-01T10:00:00Z"},project_chats:["111@lid"],disclosure_grants:[{step_id:"s",recipient:"111@lid",active:true}],executable_work:["s"]};
let goal=structuredClone(base),session=true;
function rpc(a){
 requests.push(a);
 switch(a.action){
 case "session_status":case "account_status":return session?{password_configured:true,authenticated:true}:null;
 case "status":return {contacts:[],whatsapp:true,paused:false};
 case "today":return {connected:true};
 case "favorites":return [];
 case "global_mode":return {mode:"normal"};
 case "v18_release_status":return {api_version:18};
 case "v18_projects":return {projects:[]};
 case "v20_goals_list":return {goals:[goal],total:1,next_offset:null};
 case "v20_goal_travel_observe":assert.equal(a.goal_id,goal.id);assert.equal(a.expected_revision,goal.revision);assert.equal(a.confirmed,true);assert.equal(a.minutes,25);goal={...goal,revision:goal.revision+1,travel_evidence:{samples:3,median_minutes:25,conservative_minutes:35}};return {};
 case "v20_goal_inspect":return {scenario:{overdue_now:0,newly_overdue:1,without_deadline:0,comparisons:[{delay_hours:24,overdue_steps:1,ready_steps_with_due_or_inherited_deadline:1}]}};
 case "v20_goal_calendar_plan":assert.equal(a.provider,"both");return {verified:false,slots:[]};
 case "v20_goal_disclosure_preview":return {message:"Impegno: Verifica"};
 case "v20_goal_disclosure_send":throw Error("Fixture forbids dispatch");
 case "v20_goal_update":
  assert.equal(a.expected_revision,goal.revision);assert.equal(a.confirmed,true);
  if(a.operation==="execute_work_batch"){assert.deepEqual(a.step_ids,["s"]);goal={...goal,revision:goal.revision+1,steps:goal.steps.map(s=>({...s,reviewed:true})),executable_work:[]};}
  else if(a.operation==="cancel"){goal={...goal,revision:goal.revision+1,state:"cancelled"};}
  else throw Error("Unexpected update");
  return {};
 case "session_logout":session=false;return {};
 default:return {};
 }
}
const types={".html":"text/html; charset=utf-8",".js":"application/javascript",".css":"text/css",".webmanifest":"application/manifest+json"};
const server=http.createServer((req,res)=>{
 const url=new URL(req.url,"http://127.0.0.1");
 if(url.pathname==="/api/events"){res.writeHead(200,{"Content-Type":"text/event-stream"});res.end(": fixture\n\n");return;}
 if(url.pathname==="/api/operator"){
  let data="";req.on("data",x=>data+=x);req.on("end",()=>{try{const result=rpc(JSON.parse(data));res.writeHead(result===null?401:200,{"Content-Type":"application/json"});res.end(JSON.stringify(result??{error:"Expired"}));}catch(e){res.writeHead(500,{"Content-Type":"application/json"});res.end(JSON.stringify({error:e.message}));}});return;
 }
 const file=url.pathname==="/"?"index.html":url.pathname.slice(1);
 if(!["index.html","dashboard.js","dashboard.css","sw.js","manifest.webmanifest"].includes(file)){res.writeHead(404);res.end();return;}
 res.writeHead(200,{"Content-Type":types[path.extname(file)]});res.end(fs.readFileSync(path.join(root,file)));
});
(async()=>{
 await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
 const origin="http://127.0.0.1:"+server.address().port;
 let browser;
 try{
  browser=await chromium.launch({executablePath:process.env.CHROMIUM_PATH||undefined,headless:true,args:["--no-sandbox"]});
  const context=await browser.newContext({viewport:{width:390,height:844},serviceWorkers:"block"});
  await context.route("**/*",route=>route.request().url().startsWith(origin+"/")?route.continue():route.abort());
  const page=await context.newPage(),errors=[];
  page.on("pageerror",e=>errors.push(e.message));page.on("dialog",d=>d.dismiss());
  await page.goto(origin);
  const card=page.locator(".goal-card");
  await card.waitFor({state:"visible"});
  assert.equal(await card.count(),1);
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1),"mobile horizontal overflow");
  const travel=card.locator("details").filter({has:page.getByText("Spostamento e orario di arrivo",{exact:true})});
  await travel.locator("summary").click();
  await travel.getByText("Durata effettiva del viaggio (minuti)",{exact:true}).locator("input").fill("25");
  // Automatic background refresh must not silently erase the in-progress draft.
  await page.evaluate(()=>refreshToday());
  await page.waitForTimeout(300);
  assert.equal(await travel.getByText("Durata effettiva del viaggio (minuti)",{exact:true}).locator("input").inputValue(),"25","background refresh erased draft");
  assert(await travel.locator("summary").isVisible());
  await travel.getByRole("button",{name:"Registra viaggio effettuato"}).click();
  await card.getByText("Durata osservata: mediana 25 min, massimo recente 35 min (3 viaggi confermati).").waitFor({state:"attached"});
  await card.getByRole("button",{name:"Simula",exact:true}).click();
  await card.getByText("Fra 24 ore",{exact:true}).waitFor();
  await card.getByLabel("Calendari",{exact:true}).selectOption("both");
  await card.getByRole("button",{name:"Cerca finestre in agenda"}).click();
  await card.getByText("Disponibilità non verificabile: non presumere che sia libero.").waitFor();
  const share=card.locator("details").filter({has:page.getByText("Condivisione fra chat",{exact:true})});
  await share.locator("summary").click();
  await share.getByRole("button",{name:"Verifica testo e invia"}).click();
  await page.waitForTimeout(150);
  assert(requests.some(r=>r.action==="v20_goal_disclosure_preview"));
  assert(!requests.some(r=>r.action==="v20_goal_disclosure_send"));
  const work=card.locator("details").filter({has:page.getByText("Completa impegni nel progetto",{exact:true})});
  await work.locator("summary").click();
  await work.getByRole("checkbox").check();
  page.removeAllListeners("dialog");page.on("dialog",d=>d.accept());
  await work.getByRole("button",{name:"Completa selezionati"}).click();
  await card.getByText("Attivo · 2/2 passi verificati",{exact:true}).waitFor();
  await card.getByRole("button",{name:"Annulla",exact:true}).click();
  await card.getByText("Annullato · 2/2 passi verificati",{exact:true}).waitFor();
  assert.equal(await card.getByRole("button",{name:"Simula",exact:true}).count(),0);
  assert.equal(await card.getByRole("button",{name:"Rimuovi spostamento"}).count(),1);
  await page.setViewportSize({width:1280,height:800});
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1),"desktop horizontal overflow");
  assert.deepEqual(errors,[]);
  console.log("PASS: real Chromium UI, mobile and desktop; refresh preserves draft, travel observation, simulation, calendar fail-closed, declined disclosure, local work, terminal state; mocked backend, no dispatch");
 }finally{if(browser)await browser.close();server.closeAllConnections();server.close();}
})().catch(err=>{console.error(err);process.exitCode=1;});
