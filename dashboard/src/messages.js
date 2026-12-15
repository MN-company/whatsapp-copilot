function contactButton(c) {
  const b=node("button",null,"contact");b.type="button";
  if(selected?.jid===c.jid) {b.classList.add("selected");b.setAttribute("aria-current","true");}
  const name=c.name||"Contatto", avatar=node("span",name.trim().split(/\s+/).slice(0,2).map(s=>s[0]?.toUpperCase()).join("")||"C","avatar");
  avatar.setAttribute("aria-hidden","true");
  const ownerActive=c.mode==="automatic"&&!c.paused&&Number(c.owner_active_until||0)>Date.now()/1000;
  const active=c.mode==="automatic"&&!c.paused&&!state?.paused&&!ownerActive;
  const trouble=["unknown_no_retry","exception","media_failed","expired","needs_owner","blocked"].includes(c.latest?.state);
  const info=node("div");info.append(node("strong",name),node("small",c.match_reason?contactMatchLabel(c):ownerActive?"Stai rispondendo tu · Bea in attesa":trouble?label(c.latest.state):active?"Bea risponde":c.mode==="draft"?"Bea prepara bozze":c.paused?"In pausa":"Solo tu"));
  b.append(avatar,info,node("span",null,"dot "+(trouble?"warn":active?"good":"")));
  b.onclick=()=>manage(b,()=>choose(c));return b;
}
function showStatus(d) {
  state=d;
  if(selected){const latest=d.contacts.find(c=>c.jid===selected.jid);if(latest){Object.assign(selected,latest);showChatState();}}
  $("app").hidden=$("logout").hidden=$("connection").hidden=$("nav-search").hidden=false;$("login").hidden=true;
  $("updated").textContent="Aggiornato "+fmt(Date.now()/1000);
  $("connection").textContent=d.whatsapp?"WhatsApp connesso":"WhatsApp offline";
  $("connection").className="connection "+(d.whatsapp?"good":"warn");
  $("pause").textContent=d.paused?"Riprendi automazione":"Pausa automazione";
  const active=d.contacts.filter(c=>c.mode==="automatic"&&!c.paused).length;
  $("metrics").replaceChildren(metric("Automazione",d.paused?"In pausa":d.autopilot?.live_event_gate_ready===false?"Sincronizzazione bloccata":"Attiva",d.paused||d.autopilot?.live_event_gate_ready===false?"warn":"good"),metric("Chat automatiche",String(d.paused?0:active),""));
  $("issue-count").textContent=String(d.issues?.length||0);$("issue-count").className=d.issues?.length?"warn":"";
  $("chat-count").textContent=String(d.contacts.length);
  renderNativeNotices(d.notifications||[]);
  const gemini=d.gemini,backup=d.backup;
  $("system-state").textContent=(!d.whatsapp||gemini?.ok===false||backup?.ok===false)?"Da verificare":"";
  $("system-metrics").replaceChildren(metric("WhatsApp",d.whatsapp?"Connesso":"Disconnesso",d.whatsapp?"good":"warn"),metric("Gemini",gemini?(gemini.ok?"Ultimo test OK":"Errore"):"Non verificato",gemini?.ok?"good":"warn"),metric("Backup",backup?(backup.ok?fmt(backup.at):"Errore"):"Non verificato",backup?.ok?"good":"warn"));
  if(!d.whatsapp)notice("WhatsApp è disconnesso. Le risposte automatiche potrebbero non partire.");
  const sorted=[...d.contacts].sort((a,b)=>Math.max(b.last_interaction||0,b.latest?.at||0)-Math.max(a.last_interaction||0,a.latest?.at||0));
  $("contacts").replaceChildren(...sorted.map(contactButton));
  if(!sorted.length)$("contacts").append(node("p","Cerca un contatto per iniziare.","muted"));
}
function renderNativeNotices(items){
  const list=$("native-notice-list");list.replaceChildren();
  $("native-notice-count").textContent=String(items.filter(n=>n.state==="unread").length);
  for(const n of items){
    const who=state?.contacts?.find(c=>c.jid===n.chat_jid)?.name||"Conversazione";
    const details=[who,n.decision_state?label(n.decision_state):null,n.reply_text||n.call_summary||null,(n.proposed_actions||[]).map(x=>x.title).filter(Boolean).join("; "),n.appointment?[n.appointment.title,new Date(n.appointment.start).toLocaleString("it-IT",{timeZone:"Europe/Rome"})].join(" · "):null,n.reason||null].filter(Boolean).join(" · ");
    list.append(row(n.title||"Attività",details,n.state==="unread"?action("Letta",async()=>{await call("notifications_ack",{id:n.id});await refresh();}):null));
  }
  if(!items.length)list.append(node("p","Nessuna nuova attività.","muted"));
}
function pushKeyBytes(s){
  const padded=s.replace(/-/g,"+").replace(/_/g,"/")+"=".repeat((4-s.length%4)%4);
  return Uint8Array.from(atob(padded),c=>c.charCodeAt(0));
}
async function pushRegistration(){
  if(!("serviceWorker" in navigator)||!("PushManager" in window)||!("Notification" in window))throw new Error("Su iPhone aggiungi Copilot alla schermata Home, poi aprilo da lì.");
  return Promise.race([navigator.serviceWorker.ready,new Promise((_,reject)=>setTimeout(()=>reject(new Error("Service worker non pronto: riapri Copilot dalla schermata Home e riprova.")),8000))]);
}
$("push-on").onclick=()=>manage($("push-on"),async()=>{
  if(!("Notification" in window)||!("PushManager" in window))throw new Error("Apri Copilot dalla schermata Home del dispositivo.");
  if(await Notification.requestPermission()!=="granted")throw new Error("Permesso notifiche non concesso.");
  const reg=await pushRegistration(),key=await call("push_key");
  let sub=await reg.pushManager.getSubscription();
  const newKey=pushKeyBytes(key.application_server_key);
  if(sub&&sub.options?.applicationServerKey){
    const oldKey=new Uint8Array(sub.options.applicationServerKey);
    if(oldKey.length!==newKey.length||oldKey.some((x,i)=>x!==newKey[i])){try{await call("push_remove",{endpoint:sub.endpoint});}catch{}await sub.unsubscribe();sub=null;}
  }
  if(!sub)sub=await reg.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:newKey});
  await call("push_register",{endpoint:sub.endpoint});
  notice("Notifiche attivate su questo dispositivo. Puoi inviare una prova.");
});
$("push-off").onclick=()=>manage($("push-off"),async()=>{
  const reg=await pushRegistration(),sub=await reg.pushManager.getSubscription();
  if(sub){await call("push_remove",{endpoint:sub.endpoint});await sub.unsubscribe();}
  notice("Notifiche disattivate su questo dispositivo.");
});
$("push-test").onclick=()=>manage($("push-test"),async()=>{
  const reg=await pushRegistration(),sub=await reg.pushManager.getSubscription();
  if(!sub)throw new Error("Attiva prima le notifiche.");
  const device=await call("push_device_status",{endpoint:sub.endpoint});if(!device.registered)throw new Error("Dispositivo non registrato: premi Attiva notifiche e riprova.");
  const result=await call("push_test",{endpoint:sub.endpoint});
  notice(result.status==="accepted_by_provider"?"Notifica accettata dal servizio push; verifica la ricezione sul dispositivo.":"Test non confermato: "+result.status);
});
function showChatState(){
  if(!selected)return;
  const active=selected.mode==="automatic"&&!selected.paused&&!state?.paused;
  $("chat-state").textContent=active?"Automazione attiva":selected.mode?"In pausa o manuale":"Da configurare";
  $("chat-state").className="eyebrow "+(active?"good":"");
  $("pause-chat").hidden=!(selected.mode==="automatic"&&!selected.paused);
}
function showTab(tab){
  currentTab=tab;
  for(const name of ["activity","settings","history"]){
    $(name+"-view").hidden=name!==tab;
    $("tab-"+name).classList.toggle("active",name===tab);
    $("tab-"+name).setAttribute("aria-pressed",String(name===tab));
  }
}
const reasons = {
  outgoing_message:"Risposta già inviata dalla chat",
  newer_incoming:"Arrivato un nuovo messaggio",
  context_changed:"La conversazione è cambiata",
  deadline:"Tempo massimo superato",
  worker_restart:"Servizio riavviato",
  worker_shutdown:"Servizio in riavvio",
  bridge_offline:"Recuperato dopo una disconnessione",
  bridge_ack_reconciled:"Invio confermato dal bridge"
};
function replyRow(item, heading, button) {
  const last = item.events.at(-1);
  const received = item.message ? fmt(Date.parse(item.message.timestamp)/1000) : fmt(item.events[0]?.at);
  const reason = reasons[last?.reason] || decisionReason(last?.reason);
  const card = node("article", null, "reply");
  card.append(row(heading || label(item.state),
    [heading && label(item.state), received, reason].filter(Boolean).join(" · "), button));
  if(item.message){
    const type=item.message.media_type;
    if(type){
      const media=node("div",null,"attachment");
      const mediaLabel={image:"Foto",audio:"Vocale",ptt:"Vocale",voice:"Vocale",video:"Video",document:"Documento"}[type]||type;
      media.append(node("strong",mediaLabel));
      const caption=item.message.caption??item.message.preview;
      if(caption){media.append(node("p","Didascalia originale","caption"),node("p",caption));}
      if(item.media_analysis){media.append(node("p",["audio","ptt","voice"].includes(type)?"Trascrizione AI":"Descrizione AI","caption"),node("p",item.media_analysis));}
      card.append(media);
    }else card.append(node("p",item.message.preview||"Messaggio"));
  }
  if (item.state === "sent") {
    const stage = item.receipt?.stage || 1;
    card.append(node("small", ["","✓ Inviato","✓✓ Consegnato","✓✓ Letto"][stage] +
      (item.format === "reaction" ? " · Reaction" : item.format === "sticker" ? " · Sticker" : ""),stage === 3 ? "read" : ""));
  }
  if (item.sources?.length) {const sources=node("details");sources.append(node("summary","Contesto utilizzato"),node("small",item.sources.map(s=>s.preview).join(" · ")));card.append(sources);}
  if (["expired","exception","media_failed","needs_owner","blocked"].includes(item.state)) {
    card.append(action("Prepara bozza", async () => {
      const r = await call("recovery_draft",{jid:item.jid,mid:item.mid},90000);
      const draft=node("div",null,"attachment");draft.append(node("strong",r.draft?"Bozza · non inviata":"Nessuna bozza disponibile"),node("p",r.draft||"Serve una decisione o un'informazione del proprietario."));card.append(draft);
    }));
  }
  if (item.events?.length) {
    const detail = node("details");
    detail.append(node("summary", "Mostra i passaggi"));
    const steps = node("ol", null, "steps");
    item.events.forEach((step, index) => {
      const previous = item.events[index - 1];
      const elapsed = previous ? " · +" + Math.round(step.at - previous.at) + " s" : "";
      steps.append(node("li", label(step.state) + " · " + fmt(step.at) + elapsed + (step.reason?" · "+decisionReason(step.reason):"")));
    });
    detail.append(steps); card.append(detail);
  }
  return card;
}
async function loadIssues() {
  if($("issues-panel").hidden||renderingIssues)return;
  renderingIssues=true;
  let list;try{list=await call("reply_feed");}finally{renderingIssues=false;}
  const container = $("issues");
  // Keep an open timeline in place while background polling runs.
  if (container.querySelector("details[open]")) return;
  container.replaceChildren(...list.map(item => {
    const contact = state.contacts.find(c => c.jid === item.jid);
    const button = item.state === "unknown_no_retry" ? action("Verifica invio", async () => {
      const result = await call("reconcile", {jid:item.jid,mid:item.mid});
      container.querySelectorAll("details[open]").forEach(detail => {detail.open = false;});
      await refresh();
      notice(result.state === "sent" ? "WhatsApp ha confermato l’invio." : "Esito ancora incerto.");
    }) : contact ? action("Apri chat", () => choose(contact)) : null;
    return replyRow(item, contact?.name || "Chat •" + item.jid.split("@")[0].slice(-4), button);
  }));
  if (!list.length) container.append(node("p", "Nessun messaggio da controllare.", "muted"));
}
async function refresh() {
  if(refreshing)return;
  refreshing=true;
  try{showStatus(await call("status"));if(!$("issues-panel").hidden)await loadIssues();if(selected&&currentTab==="activity"&&!$("messages-page").hidden)await events();}
  finally{refreshing=false;}
}
async function choose(c) {
  $("chat-workspace").classList.add("chat-open");selected=c;policySnapshot=null;$("policy-fields").disabled=true;$("policy-status").textContent="Caricamento autorizzazioni…";
  $("details").hidden=false; $("empty-chat").hidden=true;
  $("detail-title").textContent=c.name||"Contatto";showChatState();showTab(c.mode?"activity":"settings");
  $("contacts").querySelectorAll(".contact").forEach(b=>b.classList.remove("selected"));
  if(state)showStatus(state);
  $("scope").value=c.scope || "";
  $("message-mode").value=c.mode||"on_request";
  $("message-window").checked=false;$("person-profile").hidden=true;$("person-alias").value="";resetV18Contact();
  loadPolicy(c).catch(e=>{if(selected===c)$("policy-status").textContent=e.message;});
  loadV18Delegations(c).catch(e=>{if(selected===c)$("v18-delegation-status").textContent=e.message;});
  if(/^[0-9]+@(lid|s\.whatsapp\.net)$/.test(c.jid)){loadPerson(c).catch(()=>{});loadV18Contact(c).catch(e=>{if(selected===c)$("v18-card-status").textContent=e.message;});}
  $("media").checked=!!c.media;
  $("example").value="";
  $("history-results").replaceChildren();
  $("events").replaceChildren();
  if(window.matchMedia?.("(max-width:799px)").matches)window.scrollTo?.(0,0);
  $("agent-prefs").hidden=true;
  const prefs = await call("agent_preferences",{jid:c.jid});
  if (selected !== c) return;
  $("memory").value=prefs.memory?.text || ""; $("source").value=prefs.memory?.source || "";
  $("expressive").checked=prefs.expressive; c.test=prefs.test; $("agent-prefs").hidden=false;
  await events();
}
async function events() {
  const c = selected;
  if(!c)return;const list = await call("reply_feed", {jid:c.jid});
  if(selected!==c)return;
  const container = $("events");
  const testItems = c.test ? list.filter(i=>i.message&&Date.parse(i.message.timestamp)/1000>=c.test&&Date.parse(i.message.timestamp)/1000<c.test+900) : [];
  if (selected === c) {
    $("test-status").textContent = !c.test ? "Nessuna prova avviata." :
      (Date.now()/1000 < c.test+900 ? "In corso. " : "Terminata. ") +
      [["Testo",""],["Foto","image"],["Vocale","audio"]].map(([name,type]) => {
        const match=testItems.find(i => i.message && Date.parse(i.message.timestamp)/1000>=c.test &&
          Date.parse(i.message.timestamp)/1000<c.test+900 && (i.message.media_type||"").replace(/^(ptt|voice)$/,"audio")===type);
        return name+" · "+(!match?"in attesa":match.receipt?.stage===3?"letto":match.receipt?.stage===2?"consegnato":label(match.state));
      }).join(" / ");
  }
  if (selected !== c || container.querySelector("details[open]") || container.querySelector(".attachment strong")?.textContent==="Bozza · non inviata") return;
  container.replaceChildren(...list.map(item => replyRow(item)));
  if (!list.length) container.append(node("p", "Nessun messaggio nel registro.", "muted"));
}
function submit(id, callback) {
  $(id).onsubmit=e=>{e.preventDefault(); return manage(e.submitter||$(id).querySelector("button[type=submit],button"),callback);};
}
submit("login-form",async()=>{
  await signIn($("login-password").value,$("access").value.trim());
});
$("logout").onclick=()=>manage($("logout"),async()=>{if("serviceWorker" in navigator&&"PushManager" in window){const reg=await navigator.serviceWorker.getRegistration();const sub=await reg?.pushManager.getSubscription();if(sub){try{await call("push_remove",{endpoint:sub.endpoint});}catch{}finally{await sub.unsubscribe().catch(()=>{});}}}await call("session_logout");clearSession();notice("");});
$("show-issues").onclick=()=>manage($("show-issues"),async()=>{const show=$("issues-panel").hidden;$("issues-panel").hidden=!show;$("show-issues").setAttribute("aria-expanded",String(show));if(show)await loadIssues();});
$("close-issues").onclick=()=>{$("issues-panel").hidden=true;$("show-issues").setAttribute("aria-expanded","false");};
for(const tab of ["activity","settings","history"]){$("tab-"+tab).onclick=()=>manage($("tab-"+tab),async()=>{showTab(tab);if(tab==="activity"&&selected)await events();});}
$("refresh-chat").onclick=()=>manage($("refresh-chat"),events);
$("pause").onclick=()=>manage($("pause"),async()=>{await call("pause_all",{paused:!state.paused});await refresh();});
submit("find",async()=>{
  const d=await call("contacts",{query:$("name").value});
  const matches=[...(d.matches||[]),...(d.suggestions||[])];
  const unique=[...new Map(matches.map(x=>[x.chat_jid,x])).values()];
  $("results").replaceChildren(...unique.map(x=>{
    const c=state.contacts.find(c=>c.jid===x.chat_jid)||{jid:x.chat_jid,name:x.name||x.whatsapp_name};
    return contactButton({...c,...x,jid:x.chat_jid,name:x.name||c.name||"Contatto"});
  }));
  if (!unique.length) $("results").append(node("p","Nessun contatto trovato.","muted"));
});
function policyDays(){return Array.from($("policy-days").querySelectorAll('input[type="checkbox"]'))}
function fillPolicy(c,p){
  if(selected!==c)return;
  policySnapshot={jid:c.jid,data:p};
  $("message-mode").value=p.mode||"on_request";$("scope").value=p.scope||"";
  $("media").checked=p.media_enabled??(p.media_default===true);$("policy-paused").checked=p.paused===true;$("policy-freeform").checked=p.allow_freeform===true;$("policy-learn-memory").checked=p.learn_memory===true;$("policy-learn-style").checked=p.learn_persona===true;$("policy-organize").checked=p.organize_commitments===true;
  const group=c.jid.endsWith("@g.us");$("group-calendar-label").hidden=!group;$("policy-group-calendar").checked=group&&p.group_calendar===true;
  for(const id of ["media","policy-learn-style","policy-organize"]){$(id).disabled=group;if(group)$(id).checked=false;}
  $("policy-stop-phrases").value=(p.stop_phrases||[]).join("\n");
  $("message-window").checked=!!p.active_window;
  $("message-start").value=p.active_window?.start||"09:00";$("message-end").value=p.active_window?.end||"18:00";$("policy-timezone").value=p.active_window?.timezone||"Europe/Rome";
  for(const d of policyDays())d.checked=(p.active_window?.days||[1,2,3,4,5,6,7]).includes(Number(d.value));
  $("policy-confirm").checked=false;$("policy-fields").disabled=false;
  $("policy-status").textContent=p.paused?"Automazione sospesa. Le modifiche non la riattivano.":"Le impostazioni riguardano soltanto questa chat.";
}
async function loadPolicy(c){const p=await call("conversation_policy",{jid:c.jid});fillPolicy(c,p)}
function buildPolicyPatch(p,form){
  const changes={};
  for(const k of ["mode","scope","paused","allow_freeform","media_enabled","learn_memory","learn_persona","organize_commitments","group_calendar"]){const prior=p[k]??(k==="scope"?"":k==="mode"?"on_request":k==="media_enabled"?p.media_default===true:false);if(Object.hasOwn(form,k)&&form[k]!==prior)changes[k]=form[k]}
  if(Object.hasOwn(form,"stop_phrases")&&JSON.stringify(p.stop_phrases||[])!==JSON.stringify(form.stop_phrases))changes.stop_phrases=form.stop_phrases;
  const w=p.active_window||null;const f=form.active_window;
  if(JSON.stringify(w?{start:w.start,end:w.end,timezone:w.timezone,days:[...w.days].sort()}:null)!==JSON.stringify(f))changes.active_window=f;
  return changes;
}
submit("settings",async()=>{
  const c=selected,p=policySnapshot;if(!c||!p||p.jid!==c.jid)throw Error("Carica prima le impostazioni.");
  const mode=$("message-mode").value,scope=$("scope").value;
  if(mode!=="on_request"&&!scope.trim())throw Error("Indica l’ambito delle risposte.");
  const window=$("message-window").checked?{start:$("message-start").value,end:$("message-end").value,timezone:$("policy-timezone").value.trim(),days:policyDays().filter(d=>d.checked).map(d=>Number(d.value)).sort()}:null;
  if(window&&(!window.days.length||!window.timezone||window.start===window.end))throw Error("Controlla giorni, fuso e orari.");
  const stop_phrases=$("policy-stop-phrases").value.split(/\r?\n/).map(x=>x.trim()).filter(Boolean);
  if(stop_phrases.length>20||stop_phrases.some(x=>new TextEncoder().encode(x).length>120))throw Error("Massimo 20 frasi, 120 byte ciascuna.");
  const changes=buildPolicyPatch(p.data,{mode,scope,stop_phrases,paused:$("policy-paused").checked,allow_freeform:$("policy-freeform").checked,media_enabled:$("media").checked,learn_memory:$("policy-learn-memory").checked,learn_persona:$("policy-learn-style").checked,organize_commitments:$("policy-organize").checked,group_calendar:c.jid.endsWith("@g.us")&&$("policy-group-calendar").checked,active_window:window});
  if(p.data.mode==="on_request"&&mode!=="on_request"&&p.data.media_default===true)changes.media_enabled=$("media").checked;
  if(!Object.keys(changes).length){notice("Nessuna modifica.");return}
  if(!$("policy-confirm").checked)throw Error("Conferma esplicitamente le modifiche.");
  if(changes.stop_phrases!==undefined||changes.mode==="automatic"||changes.mode==="draft"||changes.allow_freeform===true||changes.media_enabled===true||changes.learn_memory===true||changes.learn_persona===true||changes.organize_commitments===true||changes.group_calendar===true||changes.paused===false||p.data.mode!=="on_request")changes.confirmed_by_user=true;
  const r=await call("settings",{jid:c.jid,expected_revision:p.data.revision,changes});
  if(selected!==c)return;fillPolicy(c,r);await refresh();notice("Impostazioni salvate per "+c.name+".");
});
$("pause-chat").onclick=()=>manage($("pause-chat"),async()=>{const c=selected;if(!c)return;const p=await call("conversation_policy",{jid:c.jid});if(selected!==c)return;const r=await call("settings",{jid:c.jid,expected_revision:p.revision,changes:{paused:true}});if(selected===c)fillPolicy(c,r);await refresh();});
async function loadPerson(c){
  $("person-favorite").textContent=favorites.some(f=>f.jid===c.jid)?"Rimuovi dai preferiti":"Aggiungi ai preferiti";
  const p=await call("person_profile",{jid:c.jid});if(selected!==c)return;
  $("person-profile").hidden=false;$("person-identity").textContent=p.identity_verified?"Identità WhatsApp verificata":p.person?"Identità collegata in precedenza · verifica attuale non disponibile":"Identità da verificare";
  $("person-alias-save").disabled=!p.identity_verified;
  $("person-call-rule").value=p.call_rule===null?"":String(p.call_rule);
  $("person-alias-list").textContent=(p.records||[]).flatMap(r=>r.data?.aliases||[]).join(" · ");
  // Exact-chat policy has a separate revision-aware form. Person metadata never overwrites it.
}
submit("person-rule-form",async()=>{const c=selected;if(!c)return;const value=$("person-call-rule").value;await call("person_call_rule",{jid:c.jid,rule:value===""?null:value==="manual"?"manual":Number(value)});await loadPerson(c);notice("Regola chiamate salvata.")});
submit("person-alias-form",async()=>{const c=selected;if(!c)return;await call("person_alias",{jid:c.jid,name:c.name,alias:$("person-alias").value});$("person-alias").value="";await loadPerson(c);notice("Alias salvato.")});
submit("agent-prefs",async()=>{await call("save_agent_preferences",{jid:selected.jid,memory:$("memory").value,source:$("source").value,expressive:$("expressive").checked});notice("Preferenze salvate.");});
$("start-test").onclick=()=>manage($("start-test"),async()=>{const c=selected;await call("start_test",{jid:c.jid});await choose(c);});
submit("style",async()=>{await call("style",{jid:selected.jid,example:$("example").value});notice("Esempio salvato.");});
let historyPage=0,historySelection=null;
async function renderHistory(page){
  const c=selected;if(!c)return;
  const list=await call("history",{jid:c.jid,query:$("history-query").value,before:$("before").value||null,page});
  if(selected!==c)return;
  historyPage=page;historySelection=c.jid;
  $("history-results").replaceChildren(...list.map(m=>row(m.content||("["+m.media_type+"]"),new Date(m.timestamp).toLocaleString("it-IT",{timeZone:"Europe/Rome"})+(m.is_from_me?" · Tu":"")+" · ID "+m.id)));
  if(!list.length)$("history-results").append(node("p","Nessun risultato sincronizzato.","muted"));
  $("history-prev").disabled=page===0;$("history-next").disabled=list.length<25;
  $("history-status").textContent="Pagina "+(page+1)+" · Lo storico remoto può essere incompleto.";
}
submit("history",()=>renderHistory(0));
$("history-prev").onclick=()=>manage($("history-prev"),()=>renderHistory(historySelection===selected?.jid?Math.max(0,historyPage-1):0));
$("history-next").onclick=()=>manage($("history-next"),()=>renderHistory(historySelection===selected?.jid?historyPage+1:0));
$("history-request").onclick=()=>manage($("history-request"),async()=>{
  const c=selected;if(!c)return;const a=await call("history_anchor",{jid:c.jid});
  if(selected!==c)return;
  if(!a.can_request){$("history-status").textContent="Nessun messaggio locale da cui richiedere lo storico. Apri la chat sul telefono o attendi la sincronizzazione.";return;}
  if(!window.confirm("Richiedere fino a 50 messaggi precedenti da WhatsApp per questa chat?"))return;
  const r=await call("history_request",{jid:c.jid,confirmed:true,request_id:crypto.randomUUID()},30000);
  if(selected!==c)return;
  $("history-status").textContent="Richiesta: "+(r.state||"ricevuta")+". La disponibilità dei messaggi dipende dal telefono. Non ripetere automaticamente.";
});

$("probe").onclick=()=>manage($("probe"),async()=>{const r=await call("probe");await refresh();notice(r.ok?"Gemini ha risposto.":r.error||"Verifica già in corso.");});
$("backup").onclick=()=>manage($("backup"),async()=>{const r=await call("backup",{},90000);await refresh();notice(r.ok?"Backup verificato: "+r.databases+" database.":r.error||"Backup già in corso.");});


$("chat-back").onclick=()=>{$("chat-workspace").classList.remove("chat-open");selected=null;policySnapshot=null;$("details").hidden=true;$("empty-chat").hidden=false;window.scrollTo?.(0,0);if(state)showStatus(state);};

let v18ContactSnapshot=null,v18ContactRequest=0;
function resetV18Contact(){v18ContactRequest++;resetV18Delegations();v18ContactSnapshot=null;$("v18-contact-card").hidden=true;$("v18-card-content").replaceChildren();$("v18-card-status").textContent="";$("v18-instructions").value="";$("v18-priority").value="0";}
async function loadV18Contact(c){
 const request=++v18ContactRequest,version=generation;
 const p=await call("v18_contact_card",{jid:c.jid});
 if(selected!==c||generation!==version||request!==v18ContactRequest)return;
 v18ContactSnapshot={jid:c.jid,revision:p.settings.revision};
 $("v18-contact-card").hidden=false;$("v18-priority").value=String(p.settings.priority);$("v18-instructions").value=p.settings.instructions||"";
 $("v18-card-status").textContent="Solo owner · storico locale, potenzialmente incompleto. Istruzioni salvate, non ancora operative.";
 const root=$("v18-card-content");root.replaceChildren();
 const section=(title,items,render)=>{const box=node("section");box.append(node("h4",title));for(const v of (items||[]))box.append(render(v));if(!(items||[]).length)box.append(node("p","Nessun dato locale.","muted"));root.append(box);};
 const memory=r=>row(r.data?.text||"Memoria",r.data?.status==="retracted"?"Ritirata":r.data?.confirmed_by_user?"Confermata":"Da verificare");
 section("Relazione",p.relationship,memory);section("Preferenze",p.preferences,memory);section("Memorie",p.memories,memory);
 section("Progetti",p.projects,r=>row(r.name||"Progetto","Collegato alla chat"));
 section("Impegni",p.commitments,r=>row(r.data?.title||"Impegno",r.data?.state||""));
 section("Follow-up",p.follow_up,r=>row(r.data?.title||"Attività",r.data?.state||""));
 section("Documenti scambiati",p.documents,r=>row(r.filename||"Documento","ID "+r.message_id));
 section("Attività di Bea",p.activity?.events,r=>row(r.state||"Decisione",r.reason||""));
}
submit("v18-contact-form",async()=>{const c=selected,p=v18ContactSnapshot;if(!c||!p||p.jid!==c.jid)throw Error("Ricarica la scheda.");await call("v18_contact_save",{jid:c.jid,confirmed:true,priority:Number($("v18-priority").value),instructions:$("v18-instructions").value,expected_revision:p.revision});if(selected===c)await loadV18Contact(c);notice("Scheda salvata.");});

const V18_GRANTS=["spontaneous","follow_up","calendar_create","calendar_update","document_share"];
let v18DelegationSnapshot=null,v18DelegationRequest=0;
function resetV18Delegations(){$("v18-replay-cases").replaceChildren();$("v18-replay-confirm").checked=false;v18DelegationRequest++;v18DelegationSnapshot=null;$("v18-permission-result").textContent="";$("v18-delegation-fields").disabled=true;$("v18-delegation-confirm").checked=false;$("v18-delegation-status").textContent="Carica i permessi.";for(const k of V18_GRANTS)$("v18-grant-"+k).checked=false;$("v18-group-mode").value="contextual";$("v18-group-mode-wrap").hidden=true;}
async function loadV18Delegations(c){
 const req=++v18DelegationRequest,epoch=generation;const p=await call("v18_permissions",{jid:c.jid});
 if(selected!==c||req!==v18DelegationRequest||generation!==epoch)return;
 v18DelegationSnapshot={jid:c.jid,revision:p.revision};
 for(const k of V18_GRANTS)$("v18-grant-"+k).checked=p.delegations?.[k]===true;
 $("v18-group-mode-wrap").hidden=!c.jid.endsWith("@g.us");$("v18-group-mode").value=p.delegations?.group_mode||"contextual";
 $("v18-delegation-confirm").checked=false;$("v18-delegation-fields").disabled=false;
 $("v18-delegation-status").textContent="Deleghe persistenti · esecuzione autonoma non ancora abilitata. Nuovi impegni, posizione e informazioni private richiedono approvazione separata.";
}
submit("v18-delegation-form",async()=>{const c=selected,p=v18DelegationSnapshot;if(!c||!p||p.jid!==c.jid)throw Error("Ricarica le deleghe.");if(!$("v18-delegation-confirm").checked)throw Error("Conferma le deleghe.");const delegations=Object.fromEntries(V18_GRANTS.map(k=>[k,$("v18-grant-"+k).checked]));delegations.group_mode=c.jid.endsWith("@g.us")?$("v18-group-mode").value:"contextual";await call("v18_permissions_save",{jid:c.jid,expected_revision:p.revision,confirmed:true,delegations});if(selected===c){await loadV18Delegations(c);await loadPolicy(c);}notice("Deleghe salvate.");});

$("v18-permission-preview").addEventListener("click",async()=>{const c=selected,p=v18DelegationSnapshot,epoch=generation;if(!c||!p||p.jid!==c.jid)return;const delegations=Object.fromEntries(V18_GRANTS.map(k=>[k,$("v18-grant-"+k).checked]));delegations.group_mode=c.jid.endsWith("@g.us")?$("v18-group-mode").value:"contextual";const result=$("v18-permission-result");result.textContent="Simulazione in corso…";try{const v=await call("v18_permissions_preview",{jid:c.jid,expected_revision:p.revision,delegations});if(selected!==c||generation!==epoch||v18DelegationSnapshot!==p)return;const enabled=v.actions.filter(a=>a.proposed).map(a=>a.capability);result.textContent="Simulazione: "+(enabled.join(", ")||"nessuna capacità disponibile")+". Nessuna azione eseguita; i permessi non sono stati salvati.";}catch(e){if(selected===c&&generation===epoch)result.textContent=e.message;}});

$("v18-replay-load").onclick=()=>manage($("v18-replay-load"),async()=>{
 const c=selected,p=v18DelegationSnapshot,epoch=generation;if(!c||!p||p.jid!==c.jid||c.jid.endsWith("@g.us"))throw Error("Seleziona una chat privata.");
 const data=await call("v18_replay_cases",{jid:c.jid,limit:8});
 if(selected!==c||generation!==epoch||v18DelegationSnapshot!==p)return;
 const root=$("v18-replay-cases");root.replaceChildren();
 for(const x of data.cases||[]){
  const result=node("p","","muted");const card=row(x.incoming,new Date(x.at_ms).toLocaleString("it-IT"));
  card.append(action("Simula",async()=>{
   if(! $("v18-replay-confirm").checked||selected!==c||v18DelegationSnapshot!==p)throw Error("Conferma la simulazione della chat selezionata.");
   const delegations=Object.fromEntries(V18_GRANTS.map(k=>[k,$("v18-grant-"+k).checked]));delegations.group_mode="contextual";
   const v=await call("v18_replay_evaluate",{confirmed:true,jid:c.jid,mid:x.mid,revision:x.revision,expected_revision:p.revision,delegations},45000);
   if(selected!==c||generation!==epoch||v18DelegationSnapshot!==p)return;
   const grants=v.proposed_capabilities.filter(a=>a.proposed).map(a=>a.capability).join(", ");
   result.textContent=(v.hypothetical_reply||"Decisione: "+v.decision)+" · Deleghe disponibili: "+(grants||"nessuna")+" · Nessuna azione eseguita.";
  }),result);root.append(card);
 }
 if(!data.cases?.length)root.append(node("p","Nessun caso testuale idoneo.","muted"));
});
