const test=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const vm=require("node:vm");
const root=path.join(__dirname,"..");
const src=fs.readFileSync(path.join(root,"src/today.js"),"utf8");
const card=src.slice(src.indexOf("function goalCard(g)"),src.indexOf("async function loadV20Goals("));
function render(g,overrides={}){
 const node=(tag,text,cls)=>({tag,text,cls,children:[],append(...items){this.children.push(...items)},replaceChildren(...items){this.children=items}});
 const context={node,row:(...args)=>({args}),action:(label,run)=>({label,run}),workLocal:v=>v.slice(0,16),window:{confirm:()=>false},...overrides};
 return vm.runInNewContext(card+"\ngoalCard("+JSON.stringify(g)+")",context);
}
const base={id:"fixture",revision:1,objective:"Fixture",state:"active",source_current:true,steps:[{id:"s",title:"Verifica",kind:"deadline_review",reviewed:false}]};
test("next action explains urgency and stale source",()=>{
 const a=render({...base,next_action:{kind:"review_step",step_id:"s",urgency:"overdue"}});
 assert.ok(a.children.some(x=>x.text==="Scadenza superata: Verifica"));
 const b=render({...base,source_current:false,next_action:{kind:"refresh_plan"}});
 assert.ok(b.children.some(x=>x.text==="Aggiorna il piano: le fonti sono cambiate."));
});
test("terminal goal never renders review advice or controls",()=>{
 const a=render({...base,state:"cancelled",next_action:{kind:"none"}});
 assert.ok(!a.children.some(x=>x.cls==="goal-next-action"));
 const controls=a.children.find(x=>x.cls==="actions");
 assert.equal(controls.children.length,0);
});

test("owner can acknowledge the exact notice and edit bounded travel",async()=>{
 const calls=[];
 const g={...base,notice:{key:"notice-fixture",acknowledged_ms:null},travel:{origin:"A",destination:"B",min_minutes:10,max_minutes:30,arrive_by:"2027-01-01T10:00:00Z"}};
 const a=render(g,{call:async(...args)=>calls.push(args),loadV20Goals:async()=>{}});
 const ack=a.children.find(x=>x.args?.[0]==="Attenzione richiesta").args[2];
 await ack.run();
 assert.equal(calls[0][0],"v20_goal_notice_ack");
 assert.equal(calls[0][1].notice_key,"notice-fixture");
 assert.equal(calls[0][1].expected_revision,1);
 const travel=a.children.find(x=>x.tag==="details");
 const save=travel.children.find(x=>x.label==="Salva spostamento");
 await save.run();
 assert.equal(calls[1][1].operation,"set_travel");
 assert.equal(calls[1][1].travel.min_minutes,10);
 const fields=travel.children.filter(x=>x.tag==="label").map(x=>x.children[0]);
 fields[3].value="5";
 await assert.rejects(save.run(),/Controlla/);
 assert.equal(calls.length,2);
});
test("closed goal can erase travel without reopening",async()=>{
 const calls=[];
 const a=render({...base,state:"cancelled",travel:{origin:"A",destination:"B"}},{call:async(...args)=>calls.push(args),loadV20Goals:async()=>{}});
 const erase=a.children.find(x=>x.args?.[0]==="Dati dello spostamento conservati").args[2];
 await erase.run();
 assert.equal(calls[0][1].operation,"clear_travel");
 assert.equal(calls[0][1].expected_revision,1);
 assert.equal(a.children.find(x=>x.cls==="actions").children.length,0);
});

test("prerequisites block premature review and editor submits exact edges",async()=>{
 const calls=[];
 const g={...base,steps:[...base.steps,{id:"p",title:"Prerequisito",kind:"review_work",reviewed:false}],dependencies:[{step_id:"s",requires:"p"}]};
 const a=render(g,{call:async(...args)=>calls.push(args),loadV20Goals:async()=>{}});
 const blocked=a.children.find(x=>x.args?.[0]==="Verifica");
 assert.match(blocked.args[1],/In attesa dei prerequisiti/);
 assert.equal(blocked.args[2],undefined);
 const prerequisite=a.children.find(x=>x.args?.[0]==="Prerequisito");
 assert.equal(prerequisite.args[2].label,"Verificato");
 const editor=a.children.find(x=>x.tag==="details"&&x.children[0].text==="Dipendenze tra passi");
 const remove=editor.children.find(x=>x.args?.[0]==="Verifica").args[2];
 await remove.run();
 assert.equal(calls[0][1].operation,"set_dependencies");
 assert.equal(calls[0][1].dependencies.length,0);
 const add=editor.children.find(x=>x.label==="Aggiungi dipendenza");
 await assert.rejects(add.run(),/distinti/);
 assert.equal(calls.length,1);
});

test("inherited deadline identifies the blocked downstream task",()=>{
 const a=render({...base,steps:[...base.steps,{id:"p",title:"Prerequisito",kind:"review_work",reviewed:false}],next_action:{kind:"review_step",step_id:"p",urgency:"due_within_24h",deadline_inherited:true,deadline_step_id:"s",effective_due_at:"2027-01-01T10:00:00Z"}});
 assert.ok(a.children.some(x=>x.text==="Scadenza entro 24 ore: Prerequisito"));
 assert.ok(a.children.some(x=>x.text?.startsWith("Sblocca: Verifica · entro ")));
});

test("scenario renders bounded evidence and alternative deadlines",async()=>{
 const data={scenario:{overdue_now:0,newly_overdue:1,without_deadline:0,comparisons:[{delay_hours:24,overdue_steps:1,ready_steps_with_due_or_inherited_deadline:1}]},activity:[{kind:"group",observed_messages:2,observed_other_senders:1,activity_by_rolling_day:[{incoming:1,owner:1}],linked_project_steps:[{title:"Compito collegato",reviewed:false}]}]};
 const a=render(base,{generation:1,v20GoalEpoch:1,authenticated:true,call:async()=>data});
 const scenario=a.children.find(x=>x.cls==="goal-scenario");
 await scenario.children.find(x=>x.label==="Simula").run();
 const out=scenario.children[2];
 assert.ok(out.children.some(x=>x.args?.[0]==="Fra 24 ore"));
 assert.ok(out.children.some(x=>x.cls==="goal-project-activity"&&x.children.some(y=>y.args?.[0]==="Compito collegato")));
});

test("cross-chat send uses exact server preview and explicit confirmation",async()=>{
 const calls=[];const g={...base,project_chats:["456@lid"],disclosure_grants:[{step_id:"s",recipient:"456@lid",active:true}],steps:[{...base.steps[0],source_id:"source"}]};
 const a=render(g,{window:{confirm:()=>true},call:async(...args)=>{calls.push(args);return args[0]==="v20_goal_disclosure_preview"?{message:"Impegno: Verifica"}:{outcome:{state:"accepted"}}},loadV20Goals:async()=>{},notice:()=>{}});
 const d=a.children.find(x=>x.tag==="details"&&x.children[0].text==="Condivisione fra chat");
 await d.children.find(x=>x.label==="Verifica testo e invia").run();
 assert.equal(calls[0][0],"v20_goal_disclosure_preview");
 assert.equal(calls[1][0],"v20_goal_disclosure_send");
 assert.equal(calls[1][1].message,"Impegno: Verifica");
 assert.equal(calls[1][1].recipient,"456@lid");
 assert.equal(calls[1][1].confirmed,true);
});

test("delivery evidence and uncertain review remain distinct",async()=>{
 const calls=[];const g={...base,share_receipts:[{state:"accepted",provider_accepted:true,delivery_verified:true,request_id:"goal-share-a"},{state:"unknown_no_retry",provider_accepted:false,request_id:"goal-share-b"}]};
 const a=render(g,{call:async(...args)=>{calls.push(args);return {}},loadV20Goals:async()=>{}});
 const rows=a.children.filter(x=>x.args?.[0]==="Condivisione registrata");
 assert.equal(rows.length,2);assert.equal(rows[0].args[1],"Consegna verificata");assert.equal(rows[0].args[2],undefined);
 const review=rows[1].args[2];assert.equal(review.label,"Presa visione");await review.run();
 assert.equal(calls[0][0],"v20_goal_dispatch_ack");assert.equal(calls[0][1].request_id,"goal-share-b");
});

test("owner confirms exact local execution and does not send externally",async()=>{
 const calls=[];const g={...base,executable_work:["s"]};
 const a=render(g,{window:{confirm:()=>true},call:async(...args)=>calls.push(args),loadV20Goals:async()=>{}});
 const panel=a.children.find(x=>x.tag==="details"&&x.children[0].text==="Completa impegni nel progetto");
 panel.children.find(x=>x.tag==="label").children[0].checked=true;
 await panel.children.find(x=>x.label==="Completa selezionati").run();
 assert.equal(calls[0][0],"v20_goal_update");assert.equal(calls[0][1].operation,"execute_work_batch");assert.equal(calls[0][1].step_ids[0],"s");assert.equal(calls[0][1].confirmed,true);
});
test("confirmed trip observation is exact and range checked",async()=>{
 const calls=[];const g={...base,travel:{origin:"A",destination:"B",min_minutes:10,max_minutes:40,arrive_by:"2027-01-01T10:00:00Z"}};
 const a=render(g,{call:async(...args)=>calls.push(args),loadV20Goals:async()=>{}});
 const travel=a.children.find(x=>x.tag==="details");
 const field=travel.children.find(x=>x.tag==="label"&&x.text==="Durata effettiva del viaggio (minuti)").children[0];
 const action=travel.children.find(x=>x.label==="Registra viaggio effettuato");
 field.value="0";await assert.rejects(action.run(),/durata/);field.value="25";await action.run();
 assert.equal(calls[0][0],"v20_goal_travel_observe");assert.equal(calls[0][1].minutes,25);
});

function refreshHarness(){
 const handlers={},flags={open:false,focused:false,busy:false},calls=[];
 const root={children:[],addEventListener:(name,fn)=>handlers[name]=fn,contains:()=>flags.focused,querySelector:()=>flags.open||flags.busy?{}:null,replaceChildren(...args){this.children=args},append(x){this.children.push(x)}};
 const nodes={"v20-goal-list":root,"v20-goal-project":{value:"",replaceChildren(){}}, "v20-goal-status":{}, "v20-goals-prev":{}, "v20-goals-next":{}};
 let resume;
 const delay=new Promise(r=>resume=r);
 const ctx={generation:1,v20GoalEpoch:0,v20GoalOffset:0,v20GoalNext:null,authenticated:true,document:{activeElement:null},$:(id)=>nodes[id],call:async(name)=>{calls.push(name);await delay;return name==="v20_goals_list"?{goals:[{id:"latest"}],total:1}:{}},goalCard:x=>x,benchmarkOption:()=>({}),node:()=>({})};
 const start=src.indexOf("let v20GoalDraftDirty=false;"),mid=src.indexOf("function goalCard(g)",start),end=src.indexOf('$("v20-goals-refresh").onclick');
 assert(start>=0&&mid>start&&end>mid);
 vm.createContext(ctx);
 vm.runInContext(src.slice(start,mid)+src.slice(src.indexOf("async function loadV20Goals(",mid),end),ctx);
 return {ctx,root,nodes,handlers,flags,calls,resume,refresh:(background=true)=>vm.runInContext("loadV20Goals({background:"+background+"})",ctx)};
}
test("automatic refresh never replaces a dirty draft, focused or open goal",async()=>{
 const h=refreshHarness();h.root.children=["draft"];h.flags.open=true;await h.refresh();
 h.flags.open=false;h.flags.focused=true;await h.refresh();
 h.flags.focused=false;h.handlers.input();await h.refresh();
 assert.deepEqual(h.calls,[]);assert.deepEqual(h.root.children,["draft"]);
 assert.match(h.nodes["v20-goal-status"].textContent,/sospeso/);
 h.resume();await h.refresh(false);
 assert.deepEqual(h.root.children,[{id:"latest"}]);
 assert.match(h.nodes["v20-goal-status"].textContent,/autorizzazione esplicita/);
 await h.refresh();assert.equal(h.calls.length,4);
});
test("late background response cannot replace a draft started during the request",async()=>{
 const h=refreshHarness();h.root.children=["draft"];const pending=h.refresh();
 assert.equal(h.calls.length,2);h.handlers.change();h.resume();await pending;
 assert.deepEqual(h.root.children,["draft"]);
});
test("busy goal write and session change cannot be overwritten by polling",async()=>{
 const h=refreshHarness();h.root.children=["draft"];h.flags.busy=true;await h.refresh();
 assert.equal(h.calls.length,0);
 h.flags.busy=false;const pending=h.refresh();h.ctx.generation++;h.resume();await pending;
 assert.deepEqual(h.root.children,["draft"]);
});
