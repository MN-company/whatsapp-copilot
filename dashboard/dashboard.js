"use strict";
const endpoint = "/api/operator";
const $ = id => document.getElementById(id);
const node = (tag, text, cls) => {
  const el = document.createElement(tag);
  el.textContent = text ?? "";
  if (cls) el.className = cls;
  return el;
};
const fmt = stamp => stamp ? new Date(stamp * 1000).toLocaleString("it-IT", {timeZone:"Europe/Rome", dateStyle:"short", timeStyle:"short"}) : "—";
const labels = {sent:"Inviato",queued:"In coda",analyzing:"In elaborazione",dispatching:"Invio in corso",unknown_no_retry:"Invio da verificare",exception:"Errore",expired:"Scaduto",superseded:"Superato da un messaggio successivo",covered:"Gestito nella stessa risposta",handled_outgoing:"Già risposto",media_failed:"Media non elaborato",media_ready:"Media analizzato",cancelled_policy_changed:"Interrotto da impostazioni",stale:"Contesto cambiato",no_reply:"Nessuna risposta necessaria",needs_owner:"Risposta non automatizzata",blocked:"Fuori dalle autorizzazioni"};
const label = value => labels[value] || value || "—";
function decisionReason(r){return ({owner_active:"Stai rispondendo tu: Bea in attesa",manual_mode:"Solo su richiesta",owner_consent_missing:"Autorizzazione mancante",contact_paused:"Chat sospesa",global_pause:"Pausa generale",global_mode_restricts_messages:"Modalità globale restrittiva",outside_active_window:"Fuori fascia oraria",before_policy_activation:"Messaggio precedente all’autorizzazione",coalesced_newer_input:"Accorpato a messaggio successivo",newer_message_or_owner_reply:"Contesto superato",ingestion_not_observed_or_newer_context:"Contesto non ancora sincronizzato",media_permission_or_provider_disabled:"Allegati o provider non abilitati (registro precedente)",media_permission_disabled:"Elaborazione allegati disattivata",media_provider_disabled:"Provider allegati non attivo",media_download_failed:"Allegato non scaricabile",media_size_limit:"Allegato oltre il limite",media_unsupported_mime:"Formato non supportato",media_timeout:"Tempo elaborazione allegato superato",media_provider_failed:"Interpretazione allegato fallita",document_extraction_failed:"Documento non leggibile",unsupported_message_type:"Tipo di messaggio non supportato",media_unavailable:"Allegato non disponibile",provider_auth:"Autenticazione Gemini non valida",provider_rate_limit:"Limite richieste Gemini",provider_configuration:"Configurazione o modello Gemini non valido",provider_unavailable:"Gemini temporaneamente indisponibile",provider_timeout:"Gemini non ha risposto in tempo",provider_transport:"Errore connessione Gemini",provider_output_limit:"Risposta Gemini troncata",provider_empty_output:"Risposta Gemini vuota",provider_invalid_json:"Formato Gemini non valido",provider_invalid_decision:"Decisione Gemini non valida",provider_safety_block:"Blocco di sicurezza Gemini",provider_incomplete:"Risposta Gemini incompleta",provider_budget:"Budget richieste esaurito",provider_http_error:"Errore HTTP Gemini",local_processing_failed:"Errore interno da diagnosticare",ingestion_not_observed:"Messaggio non ancora acquisito",owner_decision_required:"Serve una tua decisione",outside_scope:"Fuori ambito autorizzato",no_response_needed:"Non richiede una risposta",configured_stop_signal:"Segnale di fine conversazione",uncertain:"Informazioni insufficienti",clarification:"Richiesta di chiarimento",action_not_approved:"Azione non autorizzata",memory_grant_changed:"Autorizzazione memoria cambiata",context_budget:"Contesto troppo grande",provider_or_policy_or_context_failure:"Errore precedente non classificato",policy_changed:"Impostazioni cambiate",provider_decision_failed:"Errore Gemini",outside_scope_or_uncertain:"Fuori ambito o risposta incerta",persistent_queue_full:"Coda piena",expired_in_queue:"Scaduto in coda"})[r]||r||""}
let authenticated = false;
function oldAccess(){try{return sessionStorage.getItem("copilot_access")||""}catch{return ""}}
function forgetOldAccess(){try{sessionStorage.removeItem("copilot_access")}catch{}}
let selected, state, generation = 0, currentTab="activity", refreshing=false, renderingIssues=false;
let policySnapshot=null;
function notice(text) { $("notice").hidden = !text; $("notice").textContent = text || ""; }
function clearSession() {
  generation++;authenticated=false;resetV18Release();resetV18Projects();resetV20Goals();resetV18Extensions();resetKnowledge();resetV18Contact();resetV18Costs();resetV18Connections();resetV18Benchmark();resetV18Initiatives();favorites=[];modeDirty=false;
  stopEvents();resetApiKeys();editingProposal=null;resetVoice();resetWorkEditor();resetBeaTest();$("bea-test-panel").hidden=true;organizerDirty=false;
  for(const id of ["today-activity","today-review","today-inbox","today-work","today-decisions","today-proposals","today-favorites","today-call-list","today-integrations","today-real-replies","profile-message-list","profile-call-list","v20-operations-list"])$(id).replaceChildren();
  document.documentElement.classList.remove("privacy-shield-active"); $("lock-app").hidden=true; selected = state = null; policySnapshot=null;$("policy-fields").disabled=true;forgetOldAccess();
  $("access").value = "";$("login-password").value="";$("current-password").value="";$("new-password").value="";$("confirm-password").value="";$("passkey-current-password").value="";for(const id of ["recovery-code","recovery-password","recovery-confirm"])$(id).value="";clearRecoveryKey();$("recovery-panel").hidden=true;$("recovery-toggle").setAttribute("aria-expanded","false");$("nav-search").hidden=true;$("chat-workspace").classList.remove("chat-open");refreshLoginMode().catch(()=>{});
  for (const id of ["contacts","results","issues","events","history-results","metrics","system-metrics","native-notice-list"]) $(id).replaceChildren();
  for (const id of ["name","scope","memory","source","example","history-query","before","policy-stop-phrases"]) $(id).value="";
  $("connection").hidden=true; $("empty-chat").hidden=false; $("issues-panel").hidden=true; $("show-issues").setAttribute("aria-expanded","false");
  $("app").hidden = $("details").hidden = $("logout").hidden = true; $("login").hidden = false;
}
async function call(action, extra = {}, timeout = 30000, access = "") {
  const version = generation;
  const headers={"Content-Type":"application/json"};
  if(access)headers.Authorization="Bearer "+access;
  const controller=new AbortController();const timer=setTimeout(()=>controller.abort(),timeout);
  let r;try{r=await fetch(endpoint,{method:"POST",headers,credentials:"same-origin",cache:"no-store",body:JSON.stringify({action,...extra}),signal:controller.signal});}catch(e){throw new Error(e.name==="AbortError"?"Il backend non risponde entro il tempo previsto.":"Connessione al backend non disponibile.");}finally{clearTimeout(timer);}
  if (version !== generation) throw new Error("Sessione terminata");
  if (r.status === 401) { if(!["session_login","account_setup","account_change","account_recover","passkey_register_begin","passkey_register_finish","passkey_login_begin","passkey_login_finish","passkey_recover_begin","passkey_recover_finish","recovery_key_issue"].includes(action)&&authenticated)clearSession(); const error=new Error(["session_login","account_setup","account_change","account_recover","passkey_register_begin","passkey_register_finish","passkey_login_begin","passkey_login_finish","passkey_recover_begin","passkey_recover_finish","recovery_key_issue"].includes(action)?"Credenziali non valide.":"Sessione scaduta. Accedi nuovamente.");error.status=401;throw error; }
  let data;try{data=await r.json();}catch{throw new Error("Risposta non valida dal backend (HTTP "+r.status+").");}
  if(version!==generation)throw new Error("Sessione terminata");
  if (!r.ok) {const err=new Error([data.error||"Operazione non disponibile.",data.recovery].filter(Boolean).join(" "));err.code=data.code;err.status=r.status;throw err;}
  return data;
}
function action(text, fn) {
  const button = node("button",text); button.type = "button";
  button.onclick = () => manage(button, fn);
  return button;
}
async function manage(button, fn) {
  if (button) button.disabled = true;
  try { notice(""); await fn(); }
  catch (error) { notice(error.message || "Operazione non disponibile."); }
  finally { if (button) button.disabled = false; }
}
function row(title, subtitle, button) {
  const r = node("div",null,"row"), info = node("div");
  info.append(node("strong",title),node("small",subtitle)); r.append(info);
  if (button) r.append(button);
  return r;
}
function metric(title,value,level) {
  const item = node("div",null,"metric"); item.append(node("small",title),node("strong",value,level)); return item;
}
function contactMatchLabel(c){const labels={confirmed_alias:"Soprannome confermato",exact_name:"Nome esatto",exact_id:"Identità esatta",nickname_expansion:"Diminutivo compatibile",name_token:"Nome compatibile",name_prefix:"Nome parziale",substring:"Corrispondenza testuale"};const e=c.relationship_evidence||{};return [labels[c.match_reason]||"Corrispondenza",e.last_interaction_ms?"Ultima interazione "+fmt(e.last_interaction_ms/1000):"Nessuna interazione osservata",e.messages_30d?e.messages_30d+" messaggi negli ultimi 30 giorni":""].filter(Boolean).join(" · ")}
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
let voiceSettings=null, voiceView="calls", voiceBusy=false, voiceLoading=false, pairLoading=false, qrUrl=null, voicePending=null, voiceChosen=null;
let routing=null,routeChosen=null,incomingBusy=false,incomingSignature="",lastPairRefresh=0,liveSelected=null,liveDismissed=null,liveBusy=false,liveSignature="",liveHistorySignature="";
const voiceLabels={offer_sent:"Offerta inviata",accepted:"Accettata · connessione",media_ready:"Audio collegato",duration_limit:"Limite raggiunto",queued:"In coda",initializing:"Connessione",dialing:"Chiamata in avvio",ringing:"Squilla",connected:"In corso",completed:"Completata",ended:"Terminata",failed:"Errore",no_answer:"Nessuna risposta",rejected:"Rifiutata",cancelled:"Interrotta",unknown_no_retry:"Esito incerto"};
const voiceActive=new Set(["offer_sent","accepted","media_ready","queued","initializing","dialing","ringing","connected"]);
const isActive=c=>typeof c.active==="boolean"?c.active:voiceActive.has(c.state);
const voiceReady=s=>!!(s?.enabled&&s?.paired&&s?.worker_installed&&s?.key_configured);
const failureLabel=r=>({oom_kill:"Memoria insufficiente",voip_stack_error:"Stack VoIP non pronto",model_unavailable:"Modello Live non disponibile",setup_rejected:"Setup Gemini rifiutato",auth_denied:"Accesso Gemini negato",quota:"Quota Gemini esaurita",audio_timeout:"Nessun audio ricevuto",requires_qr:"Sessione scaduta",timeout:"Tempo di avvio scaduto",worker_killed:"Worker terminato"}[r]||r||"Da verificare");
const voiceMinutes=sec=>new Intl.NumberFormat("it-IT",{maximumFractionDigits:1}).format((sec||0)/60)+" min";
function voiceNotice(text){$("voice-message").textContent=text||"";$("voice-message").hidden=!text;if($("voice-page").hidden)notice(text||"")}
async function voiceCall(name,extra={}){
  const d=await call(name,extra);
  if(d?.voice_error){const error=Error(d.voice_error);error.noCall=true;throw error}
  return d;
}
function clearQr(){
  if(qrUrl){URL.revokeObjectURL(qrUrl);qrUrl=null}
  $("voice-qr").removeAttribute("src");$("voice-qr-area").hidden=true;
}
function resetVoice(){
  for(const id of ["today-real-replies","gemini-model-results","today-inbox","today-call-list","today-proposals","today-integrations","today-review","today-work","today-decisions","today-favorites","universal-results","memory-review-list","calendar-results"])$(id).replaceChildren();$("universal-query").value="";$("memory-new-text").value="";favorites=[];$("person-alias").value="";$("person-alias-list").textContent="";$("person-profile").hidden=true;
  geminiModelSelection=null;for(const [r] of GEMINI_ROLES){$("gemini-"+r).replaceChildren();$("gemini-"+r).disabled=true;$("gemini-test-"+r).disabled=true}$("gemini-model-save").disabled=true;$("gemini-model-status").textContent="Carica le impostazioni del provider.";
  routing=null;routeChosen=null;incomingSignature="";$("voice-incoming").hidden=true;$("voice-incoming-list").replaceChildren();$("voice-route-list").replaceChildren();$("voice-route-results").replaceChildren();$("voice-route-rule").hidden=true;
  clearQr();voiceSettings=null;voicePending=null;voiceChosen=null;voiceBusy=false;liveSelected=null;liveDismissed=null;liveSignature="";liveHistorySignature="";$("voice-live-panel").hidden=true;$("voice-live-transcript").replaceChildren();$("voice-live-summary").replaceChildren();
  for(const id of ["voice-recipient","voice-objective","voice-instructions"])$(id).value="";
  $("voice-confirm").checked=false;
  for(const id of ["voice-candidates","voice-history","voice-connections","voice-usage"])$(id).replaceChildren();
  $("voice-pair-status").textContent="";voiceNotice("");
  $("chat-workspace").classList.remove("chat-open");showPage("messages");
}
const PAGE_NAMES=["today","messages","voice","search","memory","settings"];
function showPage(name,settingsArea=null){
  const available=PAGE_NAMES.filter(n=>$(n+"-page")&&$("nav-"+n));
  const next=available.includes(name)?name:available.includes("today")?"today":available[0];
  if(!next){notice("Interfaccia non aggiornata. Ricarica la pagina.");return false;}
  for(const n of available){const active=n===next;$(n+"-page").hidden=!active;$("nav-"+n).classList.toggle("active",active);$("nav-"+n).setAttribute("aria-pressed",String(active));}
  if(next==="messages"&&!selected)$("chat-workspace").classList.remove("chat-open");if(next==="settings")showSettingsArea(settingsArea).catch(e=>notice(e.message));else{clearQr();cancelV18Credential();$("nav-connections").classList.remove("active");$("nav-connections").setAttribute("aria-pressed","false");}window.scrollTo?.(0,0);
  return next===name;
}
// Call history remains a single screen; all configuration is in Settings.
function voiceSettingsVisible(){return !$("settings-page").hidden&&!$("setting-voice").hidden}
function connectionSettingsVisible(){return !$("settings-page").hidden&&!$("setting-links").hidden}
function voiceContextVisible(){return !$("voice-page").hidden||voiceSettingsVisible()||connectionSettingsVisible()}
function showVoiceTab(tab){
  voiceView="calls";$("voice-calls").hidden=false;
  if(tab!=="calls"){showPage("settings");showSettingsArea(tab==="connection"?"links":"voice").catch(e=>notice(e.message))}
}
function renderVoiceSettings(s,fill){
  voiceSettings=s;
  $("voice-release").textContent=s.backend_release?`Runtime ${s.backend_release} · ${s.incoming_auto_answer?.mode==="all"?"Risposta automatica attiva":"Assistente vocale"}`:"Versione runtime non comunicata";
  const caps=s.capabilities||{}; $("voice-capabilities").replaceChildren(...[["Ragionamento",caps.public_reasoning?(s.gemini?.reasoning?.ok?"Verificato":s.reasoning_model||"Configurato"):"Non verificato"],["Ricerca pubblica",caps.public_search?(s.gemini?.public_search?.ok?"Verificata":"Configurata · da verificare"):"Non verificata"],["Memoria",caps.scoped_memory?"Solo dati autorizzati":"Non verificata"],["Calendario in ingresso",caps.incoming_calendar_configured?"Contatti autorizzati":"Non autorizzato"],["Trascrizione",caps.live_transcript?"Live · nessun audio grezzo":"Non verificata"]].map(([a,b])=>row(a,b)));
  $("voice-state").textContent=voiceReady(s)?(s.gemini?.ok?"Chiamate abilitate":"Abilitate · verifica audio consigliata"):s.paired&&s.gemini?.ok?"Pronto · in pausa":s.saved_auth?"WhatsApp collegato · "+(s.pairing_active?"verifica in corso":"motore da verificare"):"Da collegare";
  $("voice-state").className="voice-state "+(voiceReady(s)&&s.gemini?.ok?"good":"");
  $("voice-enabled").checked=!!s.enabled;
  $("voice-enabled").disabled=!s.enabled&&!(s.paired&&s.worker_installed&&s.key_configured);
  $("voice-pair").disabled=!!s.paired||!s.worker_installed||!!s.pairing_active||s.gemini?.status==="checking";
  $("voice-pair").textContent=s.saved_auth&&!["requires_qr","whatsapp_401","whatsapp_403","whatsapp_440"].includes(s.voip_reason)?"Verifica sessione salvata":"Genera QR";
  $("voice-pair-help").textContent=s.saved_auth?"La sessione WhatsApp è salvata. Non occorre ripetere il QR, salvo revoca del dispositivo.":"Usa WhatsApp → Dispositivi collegati → Collega un dispositivo. Il QR resta nella sessione privata.";
  $("voice-dial").disabled=voiceBusy||!voiceReady(s);
  $("voice-duration").max=String(s.max_seconds);
  if(fill){
    $("voice-duration").value=String(Math.min(s.max_seconds,Number($("voice-duration").value)||s.max_seconds));
    $("voice-language").value=s.language;
    $("voice-model").value=s.live_model||s.model||"";
    $("voice-name").value=s.voice;
    $("voice-instructions").value=s.instructions;
    $("voice-max").value=s.max_seconds;
    $("voice-ring").value=s.ring_seconds;
    $("voice-day").value=s.max_daily_seconds/60;
    $("voice-month").value=s.max_monthly_seconds/60;
  }
  $("voice-models").replaceChildren(...(s.gemini?.available_models||[]).map(model=>{const el=node("option");el.value=model;return el}));
  $("voice-connections").replaceChildren(
    row("Autenticazione WhatsApp",s.saved_auth?"Collegata · credenziali salvate":"Non abbinata"),
    row("Motore VoIP",s.paired?"Pronto · verificato":s.pairing_active?"Verifica: "+(s.voip_stage||"avvio"):s.voip_reason?failureLabel(s.voip_reason):s.worker_installed?"Installato · da verificare":"Non disponibile"),
    row("Gemini Live",s.gemini?.ok?s.model+" · audio sintetico verificato":s.gemini?.status==="checking"?"Verifica audio in corso":s.key_configured?s.model+" · "+failureLabel(s.gemini?.reason):"Chiave non configurata"),
    row("Chiamate reali",s.live_call_verified?"Collaudate":"Da collaudare"),
    row("Google Calendar · sola disponibilità",s.google_calendar?.connected?"Autorizzato":s.google_calendar?.configured?"Da autorizzare":"OAuth da configurare"));
  if(s.google_calendar?.configured){
    $("voice-connections").append(action(s.google_calendar.connected?"Scollega Google Calendar":"Autorizza Google Calendar",async()=>{
      if(s.google_calendar.connected){if(!window.confirm("Rimuovere l’autorizzazione locale Google Calendar?"))return;await voiceCall("voice_google_disconnect");await refreshVoice(false);return;}
      const grant=await voiceCall("voice_google_connect");
      if(grant.status!=="consent_required")throw Error("Configura prima OAuth Google.");
      const url=new URL(grant.authorization_url);if(url.origin!=="https://accounts.google.com")throw Error("Indirizzo OAuth non valido");
      window.location.assign(url.href);
    }));
  }
  const usage=(title,reserved,max)=>{
    const el=node("div",null,"usage-item"),top=node("div",null,"usage-top");
    top.append(node("span",title),node("strong",voiceMinutes(reserved)+" / "+voiceMinutes(max)));
    const meter=node("progress");meter.max=max;meter.value=Math.min(max,reserved||0);meter.setAttribute("aria-label",title);
    el.append(top,meter,node("small","Durata massima riservata"));return el;
  };
  $("voice-usage").replaceChildren(usage("Oggi",s.daily_reserved_seconds,s.max_daily_seconds),usage("Questo mese",s.monthly_reserved_seconds,s.max_monthly_seconds));
}
async function refreshIncoming(){
  if(incomingBusy||!authenticated||document.hidden)return;
  incomingBusy=true;const epoch=generation;
  try{
    const d=await voiceCall("voice_incoming");if(epoch!==generation||!authenticated)return;
    const offers=d.offers||[],signature=JSON.stringify(offers);
    if(signature===incomingSignature)return;incomingSignature=signature;
    $("voice-incoming").hidden=!offers.length;
    $("voice-incoming-list").replaceChildren(...offers.map(o=>{
      const wrap=node("div",null,"voice-record");wrap.append(node("strong",callerName(o)),node("p",o.auto_in===null?"In attesa della tua risposta":"Bea risponderà tra "+o.auto_in+" s","muted"));
      const buttons=node("div",null,"voice-live-actions");
      for(const [label,decision] of [["Rispondo io","manual"],["Fai rispondere Bea","delegate"]]){
        const b=action(label,async()=>{await voiceCall("voice_incoming_decision",{call_id:o.id,decision});incomingSignature="";await refreshIncoming();if(decision==="delegate"){showPage("voice");showVoiceTab("calls");await refreshVoice(false)}});buttons.append(b);
      }wrap.append(buttons);return wrap;
    }));
  }finally{incomingBusy=false}
}
function renderRouting(v){
  routing=v;$("voice-default-delay").value=v.default_delay;$("voice-unknown-delay").value=v.unknown_delay;
  $("voice-route-list").replaceChildren(...Object.entries(v.rules||{}).map(([id,rule])=>row(callerName({recipient:id}),rule==="manual"?"Solo io":"Bea dopo "+rule+" s",action("Rimuovi",async()=>{const rules={...routing.rules};delete rules[id];renderRouting(await voiceCall("voice_route_save",{settings:{...routing,rules}}))}))));
}
async function loadRouting(){renderRouting(await voiceCall("voice_routing"))}
submit("voice-routing-form",async()=>{if(!routing)return;renderRouting(await voiceCall("voice_route_save",{settings:{...routing,default_delay:Number($("voice-default-delay").value),unknown_delay:Number($("voice-unknown-delay").value)}}));voiceNotice("Regole salvate.")});
submit("voice-route-lookup",async()=>{
  routeChosen=null;$("voice-route-rule").hidden=true;const result=await voiceCall("contacts",{query:$("voice-route-query").value.trim()});const rows=(result.matches||[]).filter(c=>/^[0-9]+@(lid|s\.whatsapp\.net)$/.test(c.chat_jid));
  $("voice-route-results").replaceChildren(...rows.map(c=>action((c.name||"Contatto")+" · "+c.chat_jid.split("@")[0].slice(-4),()=>{routeChosen=c.chat_jid;$("voice-route-rule").hidden=false;$("voice-route-results").replaceChildren(node("p",c.name||c.chat_jid));const old=routing?.rules?.[routeChosen];$("voice-route-mode").value=old==="manual"?"manual":[2,15,20].includes(old)?String(old):"15"})));
  if(!rows.length)$("voice-route-results").append(node("p","Nessun contatto trovato.","muted"));
});
submit("voice-route-rule",async()=>{if(!routing||!routeChosen)return;const mode=$("voice-route-mode").value;renderRouting(await voiceCall("voice_route_save",{settings:{...routing,rules:{...routing.rules,[routeChosen]:mode==="manual"?mode:Number(mode)}}}));routeChosen=null;$("voice-route-rule").hidden=true;$("voice-route-results").replaceChildren();voiceNotice("Eccezione salvata.")});
function callerName(c){const contact=state?.contacts?.find(x=>x.jid===c.recipient);return c.name||contact?.name||"Contatto •"+String(c.recipient||"").split("@")[0].slice(-4)}
function selectLive(id){liveSelected=id;liveDismissed=null;liveSignature="";$("voice-live-panel").hidden=false;$("voice-live-transcript").replaceChildren(node("p","Caricamento…","muted"));$("voice-live-summary").replaceChildren();refreshLive().catch(e=>voiceNotice(e.message))}
$("voice-live-close").onclick=()=>{liveDismissed=liveSelected;liveSelected=null;liveSignature="";$("voice-live-panel").hidden=true;$("voice-live-transcript").replaceChildren();$("voice-live-summary").replaceChildren()};
$("voice-live-end").onclick=()=>manage($("voice-live-end"),async()=>{if(liveSelected)await voiceCall("voice_end",{call_id:liveSelected});await refreshLive()});
function renderLiveDetail(d,c){
  const transcript=$("voice-live-transcript"), wasNearBottom=transcript.scrollHeight-transcript.scrollTop-transcript.clientHeight<60;
  const phase={listening:"In ascolto",speaking:"Bea sta parlando",thinking:"Bea sta elaborando"}[d.live?.phase];
  $("voice-live-heading").textContent=callerName(c);
  $("voice-live-kind").textContent=isActive(c)?"In diretta":"Conversazione conclusa";
  const seconds=Math.max(0,Math.floor((c.ended||Date.now()/1000)-c.created));
  $("voice-live-meta").textContent=(c.direction==="inbound"?"In entrata":"In uscita")+" · "+fmt(c.created)+" · "+Math.floor(seconds/60)+":"+String(seconds%60).padStart(2,"0");
  $("voice-live-phase").textContent=isActive(c)?(c.media_verified&&phase?phase:voiceLabels[c.state]||c.state):(voiceLabels[c.state]||c.state);
  $("voice-live-phase").className="voice-state "+(isActive(c)?"good":"");
  $("voice-live-end").hidden=!isActive(c);
  const signature=JSON.stringify([d.transcript,d.summary,d.proposals,d.metrics]);
  if(signature!==liveSignature){
    liveSignature=signature;
    const groups=[];
    for(const seg of d.transcript||[]){const last=groups[groups.length-1];if(last&&last.speaker===seg.speaker&&seg.at_ms-last.at<2000){last.text+=" "+seg.text;last.at=seg.at_ms}else groups.push({speaker:seg.speaker,text:seg.text,at:seg.at_ms})}
    transcript.replaceChildren(...groups.map(g=>{const line=node("div",null,"voice-turn "+(g.speaker==="assistant"?"assistant":"recipient"));line.append(node("small",g.speaker==="assistant"?"Bea":"Interlocutore"),node("p",g.text));return line}));
    if(!groups.length)transcript.append(node("p",isActive(c)?"In attesa della prima frase…":"Nessuna trascrizione disponibile.","muted"));
    if(wasNearBottom)transcript.scrollTop=transcript.scrollHeight;
    const summary=$("voice-live-summary");summary.replaceChildren();
    if(d.summary?.summary)summary.append(node("h3","Riepilogo"),node("p",d.summary.summary,"voice-summary"));
    for(const p of d.proposals||[]){summary.append(row("Proposta · "+(p.state||"da verificare"),p.proposal?.summary||""))}
    const metrics=d.metrics;
    if(metrics&&typeof metrics==="object"&&Object.hasOwn(metrics,"input_frames")){
      const detail=node("details");detail.append(node("summary","Qualità della chiamata"));
      const ms=n=>Number.isFinite(n)?n+" ms":"Non misurato";
      detail.append(row("Primo audio locale",ms(metrics.first_playout_ms)),row("Trascrizione → audio locale",ms(metrics.transcript_to_playout_mean_ms)),row("Interruzioni gestite",String(metrics.interruptions??"—")),row("Frame in ingresso persi",String(metrics.input_dropped??"—")),row("Picco audio in attesa",ms(metrics.peak_pending_audio_ms)),node("p","Misure del bridge locale, non latenza percepita dall’interlocutore.","muted"));
      summary.append(detail);
    }
  }
  $("voice-live-sync").textContent=(isActive(c)?"Aggiornato "+new Date().toLocaleTimeString("it-IT")+" · ":"")+"Trascrizione automatica, non verificata. Nessun audio grezzo conservato.";
}
async function refreshLive(){
  if(liveBusy||!authenticated||$("voice-page").hidden||voiceView!=="calls"||document.hidden)return;
  liveBusy=true;const epoch=generation;
  try{
    const data=await voiceCall("voice_live");
    if(epoch!==generation||!authenticated||$("voice-page").hidden||voiceView!=="calls")return;
    renderCalls(data.calls||[]);
    const current=(data.calls||[]).find(c=>isActive(c));
    if(current&&current.id!==liveDismissed&&current.id!==liveSelected){liveSelected=current.id;liveSignature="";$("voice-live-panel").hidden=false}
    const selected=(data.calls||[]).find(c=>c.id===liveSelected);
    if(!selected)return;
    const id=selected.id,detail=await voiceCall("voice_detail",{call_id:id});
    if(epoch===generation&&authenticated&&liveSelected===id&&!$("voice-page").hidden&&voiceView==="calls"){ $("voice-live-panel").hidden=false;renderLiveDetail(detail,selected)}
  }finally{liveBusy=false}
}
function renderCalls(calls){
  const parent=$("voice-history");
  const signature=JSON.stringify(calls);if(signature===liveHistorySignature)return;liveHistorySignature=signature;
  const items=calls.map(c=>{
    const item=node("article",null,"voice-record"),top=node("div",null,"voice-record-top"),meta=node("div");
    meta.append(node("strong",callerName(c)),node("small",(c.direction==="inbound"?"Entrata":"Uscita")+" · "+fmt(c.created)));
    const status=node("span",voiceLabels[c.state]||c.state,"voice-record-state"+(c.state==="completed"?" good":""));
    top.append(meta,status);item.append(top,node("p",c.objective||""));
    if(c.summary)item.append(node("p",c.summary,"voice-summary"));
    for(const proposal of c.proposed_actions||[]){
      const box=node("div",null,"attachment");box.append(node("strong","Proposta per ChatGPT · non eseguita"),node("p",proposal.title),node("small",[proposal.details,proposal.start,proposal.end,(proposal.participants||[]).join(", ")].filter(Boolean).join(" · ")));item.append(box);
    }
    item.append(action(isActive(c)?"Segui in diretta":"Apri conversazione",()=>selectLive(c.id)));
    if(isActive(c)){
      item.append(action("Interrompi chiamata",async()=>{await voiceCall("voice_end",{call_id:c.id});await refreshVoice(false)}));
    }else if(c.state==="unknown_no_retry")item.append(node("small","Non richiamare senza verificare l’esito.","warn"));
    return item;
  });
  parent.replaceChildren(...items);
  $("voice-dial").disabled=voiceBusy||!voiceReady(voiceSettings)||calls.some(isActive);
  if(!items.length){const empty=node("div",null,"voice-empty");empty.append(node("h3","Nessuna chiamata"),node("p","Gli esiti delle chiamate compariranno qui.","muted"));parent.append(empty)}
}
async function refreshVoice(fill=false){
  if(voiceLoading)return;
  voiceLoading=true;
  try{
    const d=await voiceCall("voice_overview");
    if(!voiceContextVisible()||!authenticated)return;
    renderVoiceSettings(d.settings,fill||!voiceSettings);liveHistorySignature="";renderCalls(d.calls);
    if(!$("voice-page").hidden){await refreshIncoming().catch(()=>{});await refreshLive().catch(()=>{});}if(voiceSettingsVisible()&&(fill||!routing))await loadRouting();if(connectionSettingsVisible())await refreshIntegrations().catch(e=>voiceNotice(e.message));
  }finally{voiceLoading=false}
}
function selectCandidate(c){
  voiceChosen=c.chat_jid;
  $("voice-recipient").value=c.name||c.whatsapp_name||c.chat_jid;
  $("voice-candidates").replaceChildren(node("small","Contatto selezionato •"+c.chat_jid.split("@")[0].slice(-4)));
}
function renderCandidates(matches){
  const parent=$("voice-candidates");
  parent.replaceChildren(node("p",matches?.length?"Seleziona il destinatario esatto.":"Nessun contatto verificato trovato.","muted"));
  for(const c of matches||[]){
    if(!c.chat_jid||c.chat_jid.endsWith("@g.us"))continue;
    parent.append(row(c.name||c.whatsapp_name||"Contatto",contactMatchLabel(c),action("Seleziona",()=>selectCandidate(c))));
  }
}
function renderPair(d){
  if(!connectionSettingsVisible())return;
  $("voice-pair").disabled=d.pairing||d.paired||voiceSettings?.gemini?.status==="checking";
  $("voice-pair-status").textContent=d.paired?"Motore VoIP verificato.":d.pairing?(d.saved_auth?"Sessione salvata; verifica del motore: "+(d.stage||"avvio"):"In attesa di scansione."):d.failed?(d.saved_auth?"WhatsApp collegato. Motore: "+failureLabel(d.reason):"Abbinamento non riuscito. Genera un nuovo QR."):"";
  clearQr();
  if(d.qr&&d.pairing&&!d.paired){
    qrUrl=URL.createObjectURL(new Blob([Uint8Array.from(atob(d.qr),x=>x.charCodeAt(0))],{type:d.qr_mime==="image/svg+xml"?"image/svg+xml":"image/png"}));
    $("voice-qr").src=qrUrl;$("voice-qr-area").hidden=false;
  }
}
async function refreshPair(){
  if(pairLoading||!connectionSettingsVisible()||!authenticated)return;
  pairLoading=true;
  try{
    const d=await voiceCall("voice_pair_status");
    renderPair(d);
    await refreshVoice(false);
  }finally{pairLoading=false}
}
function renderIntegrations(b,c){
  $("bark-status").textContent=b.configured?(b.last_result?.provider_accepted?"Ultima richiesta accettata da Bark · consegna da verificare":"Pronto · prova consigliata"):"Configura la chiave Bark in Impostazioni · Connessioni";
  $("bark-previews").checked=!!b.previews;$("bark-previews").disabled=!b.configured;$("bark-enabled").checked=!!b.enabled;$("bark-enabled").disabled=!b.configured;$("bark-test").disabled=!b.configured;
  $("icloud-contacts-status").textContent=c.syncing?"Sincronizzazione in corso…":!c.configured?"Configura account e password app iCloud in Impostazioni · Connessioni":c.last_result?.ok===false?"Ultima sincronizzazione non riuscita":c.last_sync?c.count+" numeri · "+fmt(c.last_sync):"Pronto per la prima sincronizzazione";
  $("icloud-contacts-enabled").checked=!!c.enabled;$("icloud-contacts-enabled").disabled=!c.configured;$("icloud-contacts-sync").disabled=!c.enabled||c.syncing;
}
async function refreshIntegrations(){const [b,c,cal]=await Promise.all([voiceCall("bark_status"),voiceCall("icloud_contacts_status"),call("calendar_status")]);renderIntegrations(b,c);renderCalendar(cal)}
function renderCalendar(c){$("calendar-status").textContent=c.live_verified?"Disponibilità verificata":c.credentials_present?"Credenziali presenti · verifica necessaria":"Credenziali mancanti";$("calendar-results").replaceChildren(...(c.calendar_results||c.last_probe?.calendar_results||[]).map(r=>row(r.alias,r.verified?"Verificato":"Non verificato · "+(r.error_code||"Errore"))))}
$("calendar-probe").onclick=()=>manage($("calendar-probe"),async()=>{const r=await call("calendar_probe",{},50000);renderCalendar({...r,credentials_present:true});voiceNotice(r.live_verified?"Calendari verificati.":"Disponibilità non ancora verificata per tutti i calendari.")});
$("bark-enabled").onchange=()=>manage($("bark-enabled"),async()=>{await voiceCall("bark_save",{enabled:$("bark-enabled").checked});await refreshIntegrations()});
$("bark-previews").onchange=()=>manage($("bark-previews"),async()=>{if($("bark-previews").checked&&!window.confirm("Mostrare estratti dei contenuti nelle notifiche inviate tramite Bark?")){$("bark-previews").checked=false;return}await voiceCall("bark_save",{enabled:$("bark-enabled").checked,previews:$("bark-previews").checked});await refreshIntegrations()});
$("bark-test").onclick=()=>manage($("bark-test"),async()=>{const r=await voiceCall("bark_test");await refreshIntegrations();voiceNotice(r.provider_accepted?"Bark ha accettato la notifica. Verifica l'iPhone.":"Bark non ha accettato la notifica.")});
$("icloud-contacts-enabled").onchange=()=>manage($("icloud-contacts-enabled"),async()=>{await voiceCall("icloud_contacts_save",{enabled:$("icloud-contacts-enabled").checked});await refreshIntegrations()});
$("icloud-contacts-sync").onclick=()=>manage($("icloud-contacts-sync"),async()=>{await voiceCall("icloud_contacts_sync");voiceNotice("Sincronizzazione richiesta. Lo stato si aggiorna automaticamente.");await refreshIntegrations()});

const GEMINI_ROLES=[["text","Risposte automatiche e bozze"],["fallback","Fallback automatico"],["media","Foto, vocali, video e documenti"],["learning","Memoria e stile"],["reasoning","Ragionamento durante le chiamate"],["search","Ricerca online"],["live","Voce Gemini Live"]];
let geminiModelSelection=null,geminiModelBusy=false;
function renderModelSettings(d){
  geminiModelSelection=d.selection||null;
  for(const [role] of GEMINI_ROLES){
    const el=$("gemini-"+role),selected=d.selection?.[role]||"",list=d.options?.[role]||[];
    el.replaceChildren(...list.map(model=>{const e=node("option",model);e.value=model;return e}));
    el.value=selected;el.disabled=!selected;$("gemini-test-"+role).disabled=!selected;
  }
  $("gemini-model-save").disabled=!geminiModelSelection;
  $("gemini-model-status").textContent=d.catalog_checked_at?"Catalogo verificato · "+fmt(d.catalog_checked_at):"Modelli configurati · aggiorna il catalogo per verificare la disponibilità";
  $("gemini-model-results").replaceChildren(...GEMINI_ROLES.filter(([r])=>d.last_test?.[r]).map(([r,label])=>modelResult(label,d.last_test[r])));
}
function modelResult(label,r){
  return row(label,r.model+" · "+(r.ok?"Test riuscito"+(r.latency_ms!=null?" · "+r.latency_ms+" ms":""):decisionReason(r.reason)||"Test fallito"));
}
async function loadModelSettings(){
  loadV18Costs().catch(e=>{if(authenticated)$("v18-cost-status").textContent=e.message;});
  if(geminiModelBusy)return;const epoch=generation;
  try{const d=await call("gemini_model_settings");if(authenticated&&epoch===generation)renderModelSettings(d)}
  catch(e){if(epoch===generation)$("gemini-model-status").textContent="Impostazioni non disponibili: "+e.message}
}
async function modelOperation(fn){
  if(geminiModelBusy)return;geminiModelBusy=true;const epoch=generation;
  for(const [r] of GEMINI_ROLES){$("gemini-"+r).disabled=true;$("gemini-test-"+r).disabled=true}
  $("gemini-model-save").disabled=$("gemini-model-refresh").disabled=true;
  try{await fn(epoch)}
  finally{
    geminiModelBusy=false;
    if(authenticated&&epoch===generation){
      for(const [r] of GEMINI_ROLES){$("gemini-"+r).disabled=!geminiModelSelection;$("gemini-test-"+r).disabled=!geminiModelSelection}
      $("gemini-model-save").disabled=!geminiModelSelection;$("gemini-model-refresh").disabled=false;
    }
  }
}
$("gemini-model-refresh").onclick=()=>manage($("gemini-model-refresh"),()=>modelOperation(async epoch=>{
  const d=await call("gemini_model_catalog",{},50000);
  if(epoch===generation&&authenticated)renderModelSettings(d);
}));
for(const [role,label] of GEMINI_ROLES){
  $("gemini-test-"+role).onclick=()=>manage($("gemini-test-"+role),()=>modelOperation(async epoch=>{
    const r=await call("gemini_model_test",{role,model:$("gemini-"+role).value},45000);
    if(epoch===generation&&authenticated)$("gemini-model-results").replaceChildren(modelResult(label,r));
  }));
}
submit("gemini-model-form",()=>modelOperation(async epoch=>{
  if(!geminiModelSelection)return;
  const changes={};
  for(const [role] of GEMINI_ROLES){const v=$("gemini-"+role).value;if(v&&v!==geminiModelSelection[role])changes[role]=v;}
  if(!Object.keys(changes).length){$("gemini-model-status").textContent="Nessuna modifica.";return}
  const result=await call("gemini_model_save",{changes},50000);
  if(epoch!==generation||!authenticated)return;
  renderModelSettings(result.settings);
  $("gemini-model-status").textContent=result.saved?"Modelli salvati e verificati.":"Nessuna modifica applicata: uno o più test sono falliti.";
  if(result.tests?.length)$("gemini-model-results").replaceChildren(...result.tests.map(r=>modelResult(GEMINI_ROLES.find(([id])=>id===r.role)?.[1]||r.role,r)));
}));

function clearIssuedApiKey(){
  $("api-key-token").value="";
  $("api-key-issued").hidden=true;clearWebhookSecret();
}
function resetApiKeys(){
  clearIssuedApiKey();$("api-keys-list").replaceChildren();
  $("api-key-form").reset();$("webhook-form").reset();$("webhook-list").replaceChildren();$("webhook-id").replaceChildren();$("api-keys-panel").open=false;
  $("api-keys-status").textContent="Apri per consultare le chiavi.";
}
function showIssuedApiKey(result){
  if(!authenticated||!result.token)return;
  $("api-key-token").value=result.token;
  $("api-key-issued").hidden=false;
  $("api-key-token").focus();$("api-key-token").select();
}
async function loadApiKeys(){
  const epoch=generation;
  const data=await call("integrator_list");
  if(!authenticated||epoch!==generation)return;
  $("api-keys-status").textContent=data.configured?"API configurate":"Chiavi gestibili; REST integratori non ancora attive sul backend.";
  $("api-keys-list").replaceChildren(...(data.items||[]).map(item=>{
    const active=item.enabled&&!item.expired;
    const actions=node("div",null,"actions");
    if(active)actions.append(action("Ruota",async()=>{
      if(!window.confirm("Sostituire la chiave "+item.id+"? La precedente non sarà più valida."))return;
      clearIssuedApiKey();const r=await call("integrator_rotate",{id:item.id,confirmed:true});showIssuedApiKey(r);await loadApiKeys();
    }),action("Revoca",async()=>{
      if(!window.confirm("Revocare definitivamente questa chiave?"))return;
      clearIssuedApiKey();await call("integrator_revoke",{id:item.id,confirmed:true});await loadApiKeys();
    }));
    return row(item.id,(active?"Attiva":item.expired?"Scaduta":"Revocata")+" · "+item.daily_limit+" richieste/giorno · "+item.chats.length+" chat · "+item.scopes.join(", "),actions);
  }));
  await loadWebhooks(data.items||[],epoch);
}
$("api-keys-panel").addEventListener("toggle",()=>{
  if(!authenticated||!$("api-keys-panel").open){clearIssuedApiKey();return}
  manage(null,loadApiKeys);
});
$("api-keys-refresh").onclick=()=>manage($("api-keys-refresh"),loadApiKeys);
$("api-key-hide").onclick=clearIssuedApiKey;
submit("api-key-form",async()=>{
  if(!$("api-key-confirm").checked)throw Error("Conferma i permessi.");
  const scopes=[...$("api-key-form").querySelectorAll('input[name="api-scope"]:checked')].map(e=>e.value);
  const chats=[...new Set($("api-key-chats").value.split(/\r?\n/).map(x=>x.trim()).filter(Boolean))];
  if(!scopes.length||chats.length>100)throw Error("Seleziona almeno un permesso e non più di 100 chat.");
  if(scopes.some(s=>s.startsWith("messages:")||s.startsWith("media:"))&&!chats.length)throw Error("Indica le chat autorizzate.");
  clearIssuedApiKey();
  const r=await call("integrator_create",{scopes,chats,daily_limit:Number($("api-key-limit").value),days:Number($("api-key-days").value),confirmed:true});
  $("api-key-form").reset();showIssuedApiKey(r);await loadApiKeys();
});

function clearWebhookSecret(){$("webhook-secret").value="";$("webhook-issued").hidden=true;}
$("webhook-hide").onclick=clearWebhookSecret;
async function loadWebhooks(keys,epoch){
  const eligible=keys.filter(k=>k.enabled&&!k.expired&&k.scopes.includes("messages:read")&&k.scopes.includes("webhooks:status")&&k.chats.length);
  const selection=$("webhook-id").value;
  $("webhook-id").replaceChildren(...eligible.map(k=>{const o=node("option",k.id);o.value=k.id;return o}));
  if(eligible.some(k=>k.id===selection))$("webhook-id").value=selection;
  const result=await call("integrator_webhook_list");
  if(!authenticated||epoch!==generation)return;
  $("webhook-status").textContent=result.enabled?"Webhook abilitati":"Configurazione disponibile; attivazione backend necessaria.";
  $("webhook-list").replaceChildren(...(result.items||[]).map(w=>row(w.id,w.url+" · "+w.chats.length+" chat · "+(w.active&&result.enabled?"attivo":"non attivo"),action("Rimuovi",async()=>{
    if(!window.confirm("Rimuovere questo webhook e annullare le consegne in attesa?"))return;
    clearWebhookSecret();await call("integrator_webhook_remove",{id:w.id,confirmed:true});await loadApiKeys();
  }))));
}
submit("webhook-form",async()=>{
  const epoch=generation,id=$("webhook-id").value,url=$("webhook-url").value.trim();
  const chats=[...new Set($("webhook-chats").value.split(/\r?\n/).map(x=>x.trim()).filter(Boolean))];
  if(!id||!chats.length||!$("webhook-confirm").checked)throw Error("Conferma integrazione, endpoint e chat.");
  clearWebhookSecret();
  const r=await call("integrator_webhook_save",{id,url,chats,confirmed:true});
  if(!authenticated||epoch!==generation)return;
  $("webhook-form").reset();$("webhook-secret").value=r.signing_secret||"";$("webhook-issued").hidden=false;
  $("webhook-secret").select();await loadApiKeys();
});

let v18CostRevision=null,v18PriceRevision=null,v18FreeRevision=null,v18ReactiveRevision=null,v18FreeHold=null;
let v18RunOptions=new Map();

function renderFreeCandidates(candidates){
 const root=$("v18-free-candidates");root.replaceChildren();
 for(let i=0;i<4;i++){
  const row=node("div",null,"candidate-row"),a=node("label","Modello "+(i+1)),b=node("label","Provider");
  const model=node("input"),provider=node("input");model.type=provider.type="text";model.maxLength=200;provider.maxLength=120;model.placeholder="autore/modello:free";provider.placeholder="provider";model.spellcheck=provider.spellcheck=false;
  model.dataset.field="model";provider.dataset.field="provider";model.value=candidates[i]?.model||"";provider.value=candidates[i]?.provider||"";a.append(model);b.append(provider);row.append(a,b);root.append(row);
 }
}
function readFreeCandidates(){
 const rows=[];
 for(const row of $("v18-free-candidates").querySelectorAll(".candidate-row")){
  const model=row.querySelector('[data-field="model"]').value.trim(),provider=row.querySelector('[data-field="provider"]').value.trim();
  if(!model&&!provider)continue;
  if(!model||!provider)throw Error("Indica modello e provider per ogni candidato.");
  rows.push({model,provider});
 }
 return rows;
}
function renderFreeRuns(runs,configs){
 v18RunOptions=new Map();
 for(const r of runs||[]){
  if(typeof r.model!=="string"||!r.model.startsWith("openrouter:")||!r.run_id)continue;
  const raw=r.model.slice("openrouter:".length),at=raw.lastIndexOf("@");
  if(at<1)continue;
  v18RunOptions.set(r.run_id,{model:raw.slice(0,at),provider:raw.slice(at+1),run_id:r.run_id});
 }
 for(const v of configs){if(v?.run_id&&!v18RunOptions.has(v.run_id))v18RunOptions.set(v.run_id,{model:v.model,provider:v.provider,run_id:v.run_id});}
 for(const [index,id] of ["v18-free-extractor","v18-free-reviewer","v18-reactive-model"].entries()){
  const el=$(id);el.replaceChildren(benchmarkOption("","Seleziona una sessione benchmark"),...[...v18RunOptions.values()].map(v=>benchmarkOption(v.run_id,v.model+" · "+v.provider+" · "+v.run_id.slice(0,8))));
  el.value=configs[index]?.run_id||"";
 }
}
function chosenFreeRun(id){return v18RunOptions.get($(id).value)||null}
function toggleFreeMode(){
 const mode=$("v18-free-mode").value;
 $("v18-free-extractor").disabled=mode==="off";
 $("v18-free-reviewer").disabled=mode!=="free";
}
$("v18-free-mode").onchange=toggleFreeMode;
function resetV18Costs(){v18RunOptions.clear();$("v18-free-candidates").replaceChildren();resetV18Attempts();v18CostRevision=null;v18PriceRevision=null;v18FreeRevision=null;v18ReactiveRevision=null;v18FreeHold=null;$("v18-reactive-form").reset();$("v18-reactive-save").disabled=true;$("v18-free-hold-clear").hidden=true;$("v18-free-form").reset();$("v18-free-save").disabled=true;$("v18-free-status").textContent="";$("v18-price-form").reset();$("v18-price-save").disabled=true;$("v18-price-status").textContent="";$("v18-cost-save").disabled=true;$("v18-batch-save").disabled=true;$("v18-total").value="";$("v18-audio").value="";$("v18-cost-confirm").checked=false;$("v18-cost-status").textContent="";$("v18-batch-status").textContent="";$("v18-batch-enabled").checked=false;}
async function loadV18Costs(){const epoch=generation;const [c,b,p,f,r,runs]=await Promise.all([call("v18_cost_status"),call("v18_memory_schedule"),call("v18_price_status"),call("v18_free_models_status"),call("v18_free_reactive_status"),call("v18_benchmark_runs")]);if(!authenticated||epoch!==generation)return;v18CostRevision=c.revision;v18PriceRevision=p.revision;v18FreeRevision=f.revision;v18ReactiveRevision=r.revision;v18FreeHold=f.cost_hold||null;$("v18-free-hold-clear").hidden=!v18FreeHold;$("v18-reactive-enabled").checked=r.enabled===true;renderFreeRuns(runs.runs,[f.extractor,f.reviewer,r.candidate]);$("v18-reactive-chats").value=(r.chat_jids||[]).join("\n");$("v18-reactive-confirm").checked=false;$("v18-reactive-save").disabled=false;renderFreeCandidates(f.candidates||[]);$("v18-free-mode").value=f.enabled?"free":f.hybrid?"hybrid":"off";toggleFreeMode();$("v18-free-confirm").checked=false;$("v18-free-save").disabled=false;$("v18-free-status").textContent=f.enabled?"Modalità gratuita attiva; qualifica sintetica, non certificazione semantica.":f.hybrid?"Ibrido: estrazione gratuita e verifica Gemini Decision API.":"Modelli da qualificare.";$("v18-prices").value=JSON.stringify(p.prices||{},null,2);$("v18-price-confirm").checked=false;$("v18-price-save").disabled=false;$("v18-price-status").textContent=p.source==="dashboard"?"Massimali salvati · routing economico con budget attivo.":"Massimali non ancora configurati dalla dashboard.";$("v18-total").value=c.configured?String(c.total/1e6):"";$("v18-audio").value=c.configured?String(c.audio_reserved/1e6):"";$("v18-cost-confirm").checked=false;$("v18-cost-save").disabled=false;$("v18-cost-status").textContent=c.configured?"Residuo contabile stimato: $"+(c.remaining/1e6).toFixed(6)+" · "+(c.settled_attempts||0)+" costi riconciliati, "+((c.unknown_attempts||0)+(c.reserved_attempts||0))+" riserve non riconciliate. Riserva stimata, non fattura. Per le chiamate imposta un massimale per sessione e modello (live_session_bounded:MODELLO e voice_probe_bounded:MODELLO).":"Nessun budget configurato. Serve una configurazione prezzi verificata prima dell'attivazione."; $("v18-batch-enabled").checked=b.scheduled===true;$("v18-batch-start").value=b.window?.start||"01:00";$("v18-batch-end").value=b.window?.end||"06:00";$("v18-batch-save").disabled=false;$("v18-batch-status").textContent=b.free_only?"Percorso gratuito esclusivo configurato, nessun fallback a pagamento.":b.hybrid?"Estrazione gratuita e verifica Gemini Decision API.":"Percorso Gemini precedente; modelli gratuiti da qualificare.";}
function microUSD(value){if(!/^\d+(?:\.\d{1,6})?$/.test(value))throw Error("Importo non valido.");const [a,b=""]=value.split(".");const n=Number(a)*1e6+Number(b.padEnd(6,"0"));if(!Number.isSafeInteger(n)||n>1e12)throw Error("Importo non valido.");return n;}
submit("v18-cost-form",async()=>{if(v18CostRevision===null||!$("v18-cost-confirm").checked)throw Error("Conferma il budget.");const total=microUSD($("v18-total").value),audio=microUSD($("v18-audio").value);if(audio>total)throw Error("Riserva superiore al budget.");await call("v18_cost_configure",{confirmed:true,total_micros:total,audio_micros:audio,expected_revision:v18CostRevision});await loadV18Costs();notice("Budget salvato.");});
submit("v18-price-form",async()=>{if(v18PriceRevision===null||!$("v18-price-confirm").checked)throw Error("Conferma i massimali.");let prices;try{prices=JSON.parse($("v18-prices").value)}catch{throw Error("Tabella JSON non valida.")}await call("v18_price_configure",{confirmed:true,prices,expected_revision:v18PriceRevision});await loadV18Costs();notice("Massimali salvati.");});
$("v18-free-hold-clear").onclick=()=>manage($("v18-free-hold-clear"),async()=>{if(!v18FreeHold||!window.confirm("Hai verificato il costo effettivo presso OpenRouter?"))return;await call("v18_free_hold_clear",{confirmed:true,expected:v18FreeHold});await loadV18Costs();});
submit("v18-reactive-form",async()=>{if(v18ReactiveRevision===null||!$("v18-reactive-confirm").checked)throw Error("Conferma il routing.");await call("v18_free_reactive_save",{confirmed:true,expected_revision:v18ReactiveRevision,enabled:$("v18-reactive-enabled").checked,candidate:chosenFreeRun("v18-reactive-model"),chat_jids:$("v18-reactive-chats").value.split(/\s+/).filter(Boolean)},60000);await loadV18Costs();notice("Routing salvato.");});
submit("v18-free-form",async()=>{if(v18FreeRevision===null||!$("v18-free-confirm").checked)throw Error("Autorizza il trattamento dei dati prima di attivare OpenRouter.");const mode=$("v18-free-mode").value;const candidates=readFreeCandidates();const extractor=mode==="off"?null:chosenFreeRun("v18-free-extractor"),reviewer=mode==="free"?chosenFreeRun("v18-free-reviewer"):null;if(mode!=="off"&&!extractor||mode==="free"&&!reviewer)throw Error("Seleziona le sessioni benchmark richieste.");await call("v18_free_models_save",{confirmed:true,expected_revision:v18FreeRevision,enabled:mode==="free",hybrid:mode==="hybrid",candidates,extractor,reviewer});await loadV18Costs();await loadV18Benchmarks();notice("Configurazione OpenRouter salvata.");});
submit("v18-batch-form",async()=>{const window=$("v18-batch-enabled").checked?{start:$("v18-batch-start").value,end:$("v18-batch-end").value,timezone:"Europe/Rome",days:[1,2,3,4,5,6,7]}:null;await call("v18_memory_schedule_save",{confirmed:true,window});await loadV18Costs();notice("Fascia salvata.");});

let v18ConnectionEpoch=0;
function cancelV18Credential(){
  for(const form of $("v18-connections-list").querySelectorAll("form"))form.reset();
}
function resetV18Connections(){resetV18CalendarSelection();v18ConnectionEpoch++;cancelV18Credential();$("v18-connections-list").replaceChildren();$("v18-connections-status").textContent="";}
const connectionMeta={
  GEMINI_API_KEY:{mark:"G",hint:"Risposte, decisioni e memoria",url:"https://aistudio.google.com/apikey"},
  OPENROUTER_API_KEY:{mark:"O",hint:"Modelli alternativi e gratuiti",url:"https://openrouter.ai/keys"},
  WACOPILOT_BARK_DEVICE_KEY:{mark:"B",hint:"Notifiche sul tuo iPhone"},
  ICLOUD_CALENDAR:{mark:"C",hint:"Disponibilità e calendari"},
  ICLOUD_CONTACTS:{mark:"R",hint:"Rubrica in sola lettura"},
  GOOGLE_OAUTH:{mark:"G",hint:"Autorizzazione Google Calendar"}
};
function renderV18Connection(item,ready){
  const meta=connectionMeta[item.name]||{mark:"·",hint:"Servizio esterno"};
  const card=node("article",null,"connection-card");
  const head=node("div",null,"connection-card-head"),badge=node("span",meta.mark,"connection-mark"),identity=node("div");
  identity.append(node("h3",item.label),node("p",meta.hint,"muted"));
  const state=node("span",item.configured?"Collegato":item.source==="disabled"?"Disconnesso":"Da collegare","connection-state"+(item.configured?" connected":""));
  head.append(badge,identity,state);card.append(head);
  const form=node("form",null,"connection-card-form");form.autocomplete="off";
  let account=null;
  if(item.paired){
    const label=node("label",item.name==="GOOGLE_OAUTH"?"OAuth Client ID":"Account iCloud");
    account=node("input");account.type=item.name==="GOOGLE_OAUTH"?"text":"email";account.maxLength=320;account.required=true;account.autocomplete="off";
    label.append(account);form.append(label);
  }
  const label=node("label",item.name==="GOOGLE_OAUTH"?"OAuth Client Secret":item.paired?"Password specifica per l’app":item.name==="WACOPILOT_BARK_DEVICE_KEY"?"Chiave dispositivo":"Chiave API");
  const secret=node("input");secret.type="password";secret.maxLength=4096;secret.required=true;secret.autocomplete="off";secret.spellcheck=false;secret.autocapitalize="off";
  secret.placeholder=item.configured?"Inserisci una nuova chiave":item.name==="OPENROUTER_API_KEY"?"sk-or-v1-…":"Incolla la chiave";
  label.append(secret);form.append(label);
  const feedback=node("p","","connection-feedback");feedback.setAttribute("role","status");
  const actions=node("div",null,"connection-card-actions"),save=node("button",item.configured?"Sostituisci":"Collega","primary");
  save.type="submit";save.disabled=!ready;actions.append(save);
  let busy=false;
  async function change(disable){
    if(busy||!ready||!authenticated)return;
    const epoch=generation,local=v18ConnectionEpoch;
    const payload={name:item.name,expected_revision:item.revision,disable,confirmed:true};
    if(!disable){payload.credential=secret.value.trim();if(account)payload.account=account.value.trim();}
    busy=true;save.disabled=true;if(off)off.disabled=true;
    form.reset();feedback.textContent=disable?"Disconnessione…":"Verifica della chiave…";
    try{
      const result=await call("v18_connections_save",payload,50000);
      if(!authenticated||epoch!==generation||local!==v18ConnectionEpoch)return;
      await loadV18Connections();
      notice(disable?"Connessione disattivata.":result.verification?.oauth_consent_required?"Client OAuth salvato. Completa il consenso Google Calendar.":"Connessione salvata.");
    }catch(e){if(authenticated&&epoch===generation&&local===v18ConnectionEpoch){feedback.textContent=e.message;feedback.classList.add("warn");}}
    finally{if("credential" in payload)payload.credential="";if("account" in payload)payload.account="";busy=false;save.disabled=!ready;if(off)off.disabled=!ready;}
  }
  let off=null;
  if(item.configured||item.source==="dashboard"){
    off=node("button","Disconnetti","quiet");off.type="button";off.disabled=!ready;
    off.onclick=()=>{if(window.confirm("Disconnettere "+item.label+" da Bea?"))void change(true)};actions.append(off);
  }
  if(meta.url){const link=node("a","Ottieni chiave");link.href=meta.url;link.target="_blank";link.rel="noopener noreferrer";actions.append(link);}
  form.append(actions,feedback);form.addEventListener("submit",e=>{e.preventDefault();void change(false)});
  if(!ready){secret.disabled=true;if(account)account.disabled=true;}
  card.append(form);return card;
}
async function loadV18Connections(){
 const epoch=generation,local=++v18ConnectionEpoch;cancelV18Credential();
 const root=$("v18-connections-list");root.replaceChildren();
 $("v18-connections-status").textContent="Caricamento delle connessioni…";
 try{
  const data=await call("v18_connections_status");
  if(!authenticated||epoch!==generation||local!==v18ConnectionEpoch)return;
  const items=Array.isArray(data.services)?data.services:[];
  $("v18-connections-status").textContent=data.vault_ready?items.filter(i=>i.configured).length+" di "+items.length+" servizi collegati · archivio cifrato":"Archivio cifrato non disponibile. Le modifiche sono bloccate.";
  root.replaceChildren(...items.map(item=>renderV18Connection(item,data.vault_ready===true)));
  if(!items.length)root.append(node("p","Nessun servizio disponibile.","muted"));
 }catch(e){if(epoch===generation&&local===v18ConnectionEpoch)$("v18-connections-status").textContent=e.message;}
}
$("v18-connections-refresh").onclick=()=>manage($("v18-connections-refresh"),loadV18Connections);

let v18BenchmarkEpoch=0,v18BenchmarkBusy=false,v18BenchmarkStopped=false;
function resetV18Benchmark(){v18BenchmarkEpoch++;v18BenchmarkStopped=true;v18BenchmarkBusy=false;for(const id of ["v18-benchmark-model","v18-benchmark-run"]){$(id).replaceChildren();$(id).disabled=true;}for(const id of ["v18-benchmark-start","v18-benchmark-next","v18-benchmark-stop"])$(id).disabled=true;$("v18-benchmark-results").replaceChildren();$("v18-benchmark-status").textContent="";}
function benchmarkOption(value,label){const el=node("option",label);el.value=value;return el;}
function renderV18Benchmark(v){$("v18-benchmark-status").dataset.runId=v.run_id||"";$("v18-benchmark-status").textContent=(v.run_id?"Run "+v.run_id+" · ":"")+v.attempted+"/"+v.total+" casi · "+v.correct+" corretti · "+v.failures+" errori · "+v.uncertain+" incerti"+(v.complete?" · completato":"");$("v18-benchmark-results").replaceChildren(...v.results.map(x=>row("Caso "+(x.index+1),x.state==="uncertain"?"Esito incerto, non ripetuto":("Atteso: "+x.expected+" · ottenuto: "+(x.predicted||"errore")+" · "+x.latency_ms+" ms"))));$("v18-benchmark-next").disabled=v.attempted>=v.total;}
async function loadV18Benchmarks(preferred){const epoch=generation,local=++v18BenchmarkEpoch;const [c,r]=await Promise.all([call("v18_benchmark_catalog"),call("v18_benchmark_runs")]);if(!authenticated||epoch!==generation||local!==v18BenchmarkEpoch)return;$("v18-benchmark-count").textContent=String(c.cases)+" casi sintetici";const m=$("v18-benchmark-model"),s=$("v18-benchmark-run");m.replaceChildren(...c.models.map(x=>benchmarkOption(x,x)));m.disabled=!c.models.length;$("v18-benchmark-start").disabled=m.disabled;s.replaceChildren(...r.runs.map(x=>benchmarkOption(x.run_id,x.model+" · "+new Date(x.created_ms).toLocaleString("it-IT"))));s.disabled=!r.runs.length;if(preferred)s.value=preferred;if(s.value)await loadV18BenchmarkProgress();else $("v18-benchmark-status").textContent="Nessuna valutazione registrata.";}
async function loadV18BenchmarkProgress(){const id=$("v18-benchmark-run").value,epoch=generation,local=v18BenchmarkEpoch;if(!id)return;const v=await call("v18_benchmark_progress",{run_id:id});if(authenticated&&epoch===generation&&local===v18BenchmarkEpoch&&id===$("v18-benchmark-run").value)renderV18Benchmark(v);}
$("v18-benchmark-refresh").onclick=()=>manage($("v18-benchmark-refresh"),()=>loadV18Benchmarks());
$("v18-benchmark-start").onclick=()=>manage($("v18-benchmark-start"),async()=>{if(v18BenchmarkBusy)return;const r=await call("v18_benchmark_start",{model:$("v18-benchmark-model").value,confirmed:true});await loadV18Benchmarks(r.run_id);});
$("v18-benchmark-run").onchange=()=>manage(null,loadV18BenchmarkProgress);
$("v18-benchmark-stop").onclick=()=>{v18BenchmarkStopped=true;};
$("v18-benchmark-next").onclick=()=>manage(null,async()=>{if(v18BenchmarkBusy)return;const id=$("v18-benchmark-run").value,epoch=generation,local=v18BenchmarkEpoch;if(!id)return;v18BenchmarkBusy=true;v18BenchmarkStopped=false;$("v18-benchmark-stop").disabled=false;$("v18-benchmark-start").disabled=true;$("v18-benchmark-run").disabled=true;$("v18-benchmark-refresh").disabled=true;$("v18-benchmark-next").disabled=true;try{for(let i=0;i<200&&!v18BenchmarkStopped&&authenticated&&epoch===generation&&local===v18BenchmarkEpoch;i++){const v=await call("v18_benchmark_advance",{run_id:id,confirmed:true},35000);if(epoch!==generation||local!==v18BenchmarkEpoch)return;renderV18Benchmark(v);$("v18-benchmark-next").disabled=true;if(v.attempted>=v.total||v.failures>0||v.uncertain>0)break;}}finally{if(epoch===generation&&local===v18BenchmarkEpoch){v18BenchmarkBusy=false;$("v18-benchmark-stop").disabled=true;$("v18-benchmark-start").disabled=false;$("v18-benchmark-run").disabled=false;$("v18-benchmark-refresh").disabled=false;await loadV18BenchmarkProgress();}}});


let v18CalendarSelection=null;
function resetV18CalendarSelection(){v18CalendarSelection=null;$("v18-calendar-selection").hidden=true;$("v18-calendar-options").replaceChildren();$("v18-calendar-selection-status").textContent="";}
$("v18-calendar-cancel").onclick=resetV18CalendarSelection;
$("v18-calendar-discover").onclick=()=>manage($("v18-calendar-discover"),async()=>{
 resetV18CalendarSelection();const epoch=generation;const r=await call("v18_calendar_selection_list",{},30000);if(epoch!==generation)return;
 v18CalendarSelection={revision:r.revision,credentialRevision:r.credential_revision};const selected=new Set(r.selected||[]);
 for(const cal of r.calendars||[]){const label=document.createElement("label");label.className="check";const input=document.createElement("input");input.type="checkbox";input.value=cal.alias;input.checked=selected.has(cal.alias);label.append(input,document.createTextNode(" "+(cal.display_name||cal.alias)));$("v18-calendar-options").append(label);}
 $("v18-calendar-selection-status").textContent=r.reconfirmation_required?"Credenziali aggiornate: conferma nuovamente la selezione.":"Seleziona i calendari da usare per la disponibilità.";
 $("v18-calendar-selection").hidden=false;
});
submit("v18-calendar-selection",async()=>{
 const selection=v18CalendarSelection;if(!selection)throw Error("Ricarica i calendari.");
 const aliases=Array.from($("v18-calendar-options").querySelectorAll("input:checked"),e=>e.value);
 if(aliases.length<1||aliases.length>5)throw Error("Seleziona da 1 a 5 calendari.");
 const epoch=generation;await call("v18_calendar_selection_save",{aliases,expected_revision:selection.revision,credential_revision:selection.credentialRevision,confirmed:true},30000);
 if(epoch!==generation)return;resetV18CalendarSelection();await refreshIntegrations();voiceNotice("Selezione salvata. Verifica ora la disponibilità.");
});

let v18AttemptsOffset=0,v18AttemptsEpoch=0;
function resetV18Attempts(){v18AttemptsEpoch++;v18AttemptsOffset=0;$("v18-cost-attempts-list").replaceChildren();$("v18-cost-attempts-panel").open=false;$("v18-cost-attempts-prev").disabled=true;$("v18-cost-attempts-next").disabled=true;}
async function loadV18Attempts(offset=0){
 const epoch=generation,local=++v18AttemptsEpoch;const v=await call("v18_cost_attempts",{offset});if(!authenticated||epoch!==generation||local!==v18AttemptsEpoch)return;
 v18AttemptsOffset=v.offset;$("v18-cost-attempts-prev").disabled=offset===0;$("v18-cost-attempts-next").disabled=!v.has_more;
 const root=$("v18-cost-attempts-list");root.replaceChildren();
 for(const x of v.attempts){const controls=node("div",null,"actions");if(x.manual_reconciliation_allowed)controls.append(action("Riconcilia",async()=>{
  if(!authenticated||epoch!==generation||local!==v18AttemptsEpoch)return;const amount=window.prompt("Costo effettivo della singola richiesta in micro-USD. Nessuna stima.",String(x.charged));if(amount===null)return;
  if(!/^\d+$/.test(amount)||!Number.isSafeInteger(Number(amount)))throw Error("Importo non valido.");const receipt=window.prompt("Identificativo univoco della ricevuta della singola richiesta (non segreti, non fattura aggregata).");if(!receipt)return;
  if(!window.confirm("Confermi la verifica esterna del costo attribuibile a questa richiesta?"))return;
  await call("v18_cost_owner_reconcile",{confirmed:true,id:x.id,actual_micros:Number(amount),expected_charged:x.charged,receipt});await loadV18Attempts(v18AttemptsOffset);await loadV18Costs();
 }));
 root.append(row(x.kind||"Richiesta precedente",[(x.model||"Modello non registrato"),x.id,x.state,x.source||"Fonte non registrata","Riserva "+x.reserved+" · addebito "+x.charged].join(" · "),controls));}
 if(!v.attempts.length)root.append(node("p","Nessun movimento registrato.","muted"));
}
$("v18-cost-attempts-panel").addEventListener("toggle",()=>{if(authenticated&&$("v18-cost-attempts-panel").open)loadV18Attempts(0).catch(e=>notice(e.message));});
$("v18-cost-attempts-refresh").onclick=()=>manage(null,()=>loadV18Attempts(v18AttemptsOffset));
$("v18-cost-attempts-prev").onclick=()=>manage(null,()=>loadV18Attempts(Math.max(0,v18AttemptsOffset-50)));
$("v18-cost-attempts-next").onclick=()=>manage(null,()=>loadV18Attempts(v18AttemptsOffset+50));
let favorites=[];
async function loadFavorites(){const v=await call("favorites");favorites=Array.isArray(v)?v:[];$("today-favorites").replaceChildren(...favorites.map(c=>row(c.name,"Contatto preferito",action("Apri",async()=>{showPage("messages");await choose(c)}))));if(!favorites.length)$("today-favorites").append(node("p","Aggiungi preferiti dalla scheda persona.","muted"))}
$("person-favorite").onclick=()=>manage($("person-favorite"),async()=>{const c=selected;if(!c)return;favorites=await call("favorite_save",{jid:c.jid,name:c.name,enabled:!favorites.some(f=>f.jid===c.jid)});if(selected===c)$("person-favorite").textContent=favorites.some(f=>f.jid===c.jid)?"Rimuovi dai preferiti":"Aggiungi ai preferiti"});
const modeDescriptions={normal:"Rispetta tutte le regole per contatto.",manual:"Sospende tutte le risposte automatiche. Le azioni manuali restano disponibili."};
let modeDirty=false;
const ruleLabel=r=>r==="authorized"?"solo autorizzazioni esistenti":r==="selected"?"solo eccezioni selezionate":"sospese";
async function previewMode(){const mode=$("mode-select").value;$("mode-minutes").disabled=mode==="normal";if(modeDescriptions[mode]){$("mode-preview").textContent=modeDescriptions[mode];return}try{const p=await call("global_mode_profile",{mode});if($("mode-select").value===mode)$("mode-preview").textContent="Messaggi: "+ruleLabel(p.messages)+" · chiamate: "+ruleLabel(p.calls)}catch(e){if($("mode-select").value===mode)$("mode-preview").textContent=e.message}}
function renderMode(m){$("mode-status").textContent=m.until?m.mode+" attiva fino alle "+fmt(m.until):"Modalità normale";if(!modeDirty&&$("mode-select").value!==m.mode){$("mode-select").value=m.mode;previewMode()}}
$("mode-select").onchange=()=>{modeDirty=true;previewMode()};$("mode-minutes").oninput=()=>{modeDirty=true};
submit("mode-form",async()=>{const r=await call("global_mode_save",{mode:$("mode-select").value,minutes:Number($("mode-minutes").value)});modeDirty=false;renderMode(r);await previewMode();notice("Modalità aggiornata.")});
function profileChecks(root,selected){const list=[...new Map([...favorites,...selected.map(jid=>({jid,name:"Contatto •"+jid.split("@")[0].slice(-4)}))].map(x=>[x.jid,x])).values()];root.replaceChildren(...list.map(c=>{const l=node("label",null,"check"),i=node("input");i.type="checkbox";i.value=c.jid;i.checked=selected.includes(c.jid);l.append(i,node("span",c.name));return l}));}
async function loadModeProfile(){const mode=$("profile-mode").value,p=await call("global_mode_profile",{mode});if($("profile-mode").value!==mode)return;$("profile-messages").value=p.messages;$("profile-calls").value=p.calls;profileChecks($("profile-message-list"),p.message_jids||[]);profileChecks($("profile-call-list"),p.call_jids||[]);$("profile-confirm").checked=false}
$("profile-mode").onchange=()=>manage(null,loadModeProfile);
$("mode-profile-form").parentElement.addEventListener("toggle",e=>{if(e.currentTarget.open)loadModeProfile().catch(x=>notice(x.message))});
submit("mode-profile-form",async()=>{if(!$("profile-confirm").checked)throw Error("Conferma le restrizioni.");const get=id=>[...$(id).querySelectorAll('input:checked')].map(e=>e.value);await call("global_mode_profile_save",{mode:$("profile-mode").value,messages:$("profile-messages").value,calls:$("profile-calls").value,message_jids:get("profile-message-list"),call_jids:get("profile-call-list"),confirmed_by_user:true});$("profile-confirm").checked=false;await previewMode();notice("Profilo modalità salvato.")});
async function openTranscript(id){showPage("voice");showVoiceTab("calls");await refreshVoice(false);selectLive(id)}
$("nav-search").onclick=()=>{showPage("search");$("universal-query").focus()};
$("nav-memory").onclick=()=>manage($("nav-memory"),async()=>{showPage("memory");await loadMemory()});
document.addEventListener("keydown",e=>{if(authenticated&&(e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==="k"){e.preventDefault();showPage("search");$("universal-query").focus()}});
submit("universal-form",async()=>{
 const q=$("universal-query").value.trim();const d=await call("universal_search",{query:q});
 const root=$("universal-results");root.replaceChildren();
 const section=(title,rows)=>{root.append(node("h3",title));if(!rows.length)root.append(node("p","Nessun risultato.","muted"));else root.append(...rows)};
 section("Contatti",(d.contacts||[]).map(c=>row(c.name,contactMatchLabel(c),action("Apri",async()=>{showPage("messages");await choose({...c,jid:c.preferred_chat_jid||c.jid})}))));
 section("Messaggi",(d.messages||[]).map(m=>row(m.content||"Allegato",m.timestamp||"",action("Apri chat",async()=>{showPage("messages");await choose({jid:m.chat_jid,name:m.chat_jid})}))));
 section("Trascrizioni",(d.transcripts||[]).map(t=>row(t.text,fmt(t.at_ms/1000),action("Apri telefonata",()=>openTranscript(t.call_id)))));
 section("Memorie",(d.memory||[]).map(m=>row(m.data?.text||"",m.data?.confirmed_by_user?"Confermata":"Da rivedere")));
 const media=d.media?.items||d.media?.results||d.media?.media||[];section("Allegati",Array.isArray(media)?media.map(m=>row(m.filename||m.caption||m.media_type||"Allegato",m.timestamp||"")):[]);
});
let memoryPage=0;
let memoryRequest=0;
let memoryGroup=null;
let memoryGroupPage=0;
function resetKnowledge(){memoryRequest++;memoryPage=0;memoryGroup=null;memoryGroupPage=0;for(const id of ["memory-review-list","universal-results"])$(id).replaceChildren();for(const id of ["memory-query","memory-new-text","universal-query"])$(id).value="";$("memory-group-title").textContent="Per contatto";$("memory-coverage").textContent="";$("memory-group-back").hidden=true;}
$("memory-group-back").onclick=()=>manage($("memory-group-back"),async()=>{memoryGroup=null;memoryPage=memoryGroupPage;await loadMemory()});
$("memory-prev").onclick=()=>manage($("memory-prev"),async()=>{memoryPage=Math.max(0,memoryPage-1);await loadMemory()});
$("memory-next").onclick=()=>manage($("memory-next"),async()=>{memoryPage++;await loadMemory()});
submit("memory-filter",async()=>{memoryPage=0;memoryGroup=null;await loadMemory()});
$("memory-state").onchange=()=>{memoryPage=0;loadMemory().catch(e=>notice(e.message))};
async function loadMemory(){
 const seq=++memoryRequest;
 const params={query:$("memory-query").value.trim(),filter:$("memory-state").value,page:memoryPage};
 const d=memoryGroup===null?await call("memory_review_groups",params):await call("memory_review_list",{...params,group_key:memoryGroup.key});
 if(seq!==memoryRequest)return;
 const root=$("memory-review-list");root.replaceChildren();
 root.classList.toggle("memory-card-grid",memoryGroup===null);
 $("memory-group-back").hidden=memoryGroup===null;
 $("memory-group-title").textContent=memoryGroup===null?"Per contatto":memoryGroup.name;
 const status=d.status||{},acq=d.acquisition||{},coverage=acq.coverage||{};
 const totals=[];
 if(Number.isFinite(status.pending_review))totals.push(status.pending_review+" da confermare");
 if(Number.isFinite(status.confirmed_active_before_validity_filter))totals.push(status.confirmed_active_before_validity_filter+" confermate");
 if(Number.isFinite(coverage.chats_processed))totals.push(coverage.chats_processed+" chat analizzate");
 if(Number.isFinite(coverage.chats_with_unprocessed_eligible_text))totals.push(coverage.chats_with_unprocessed_eligible_text+" con messaggi ancora da analizzare");
 if(acq.state==="daily_budget")totals.push("Limite giornaliero raggiunto");
 if(acq.state==="disabled_or_paused")totals.push("Acquisizione sospesa");
 $("memory-coverage").textContent=totals.join(" · ");
 $("memory-prev").disabled=memoryPage===0;
 $("memory-next").disabled=d.has_more!==true;
 if(memoryGroup===null){
   for(const g of d.groups||[]){
     const card=node("button",null,"memory-contact-card");card.type="button";
     const avatar=node("span",g.key===""?"O":(g.name||"C").slice(0,2).toUpperCase(),"memory-avatar");avatar.setAttribute("aria-hidden","true");
     const body=node("span",null,"memory-card-copy");body.append(node("strong",g.name),node("small",g.key===""?"Memorie su di te":g.key.endsWith("@g.us")?"Gruppo":g.key),node("span",g.pending+" da confermare · "+g.confirmed+" confermate","memory-counts"),node("small","Aggiornata "+fmt(g.updated_ms/1000)));
     card.append(avatar,body);card.onclick=()=>manage(card,async()=>{const previous=memoryPage;memoryGroup=g;memoryGroupPage=previous;memoryPage=0;try{await loadMemory()}catch(e){memoryGroup=null;memoryPage=previous;throw e}});root.append(card);
   }
   if(!root.children.length)root.append(node("p","Nessun contatto in questa vista.","muted"));return;
 }
 for(const r of d.records||[]){
   const info=r.data||{},el=node("div",null,"voice-record"),direct=/^(?:[0-9]+@(lid|s\.whatsapp\.net)|[0-9]+(?:-[0-9]+)*@g\.us)$/.test(r.chat_jid||"");
   const groupChat=(r.chat_jid||"").endsWith("@g.us"),canUse=direct&&(!groupChat||r.group_memory_use_permitted===true);
   const contact=r.contact_name||state?.contacts?.find(c=>c.jid===r.chat_jid)?.name||(direct?"Contatto "+r.chat_jid:"Memoria personale");
   const title=node("textarea");title.value=info.text||"";title.maxLength=8000;title.rows=3;title.setAttribute("aria-label","Testo della memoria");
   const subject=info.subject==="owner"?"Owner":info.subject==="shared"?"Owner e "+contact:info.subject==="contact"||info.subject==="group"?contact:contact;
   el.append(node("strong",subject),node("small",r.chat_jid?"Chat: "+contact:"Memoria personale"),node("p",info.status==="retracted"?"Ritirata":info.confirmed_by_user?(info.owner_global?"Confermata · tutte le chat autorizzate":info.shareable?"Confermata · solo chat di origine":"Confermata · privata"):"Da confermare"),title);
   if(groupChat&&!canUse)el.append(node("p","Uso automatico disabilitato: puoi confermare privatamente o abilitare la memoria nelle impostazioni del gruppo.","muted"));
   if(r.possible_duplicate===true)el.append(node("p","Possibile duplicato nella stessa chat. Nessuna unione automatica.","muted"));
   if(info.why_useful)el.append(node("p",info.why_useful,"muted"));
   const sources=Array.isArray(info.sources)?info.sources:[];
   if(sources.length){for(const source of sources.slice(0,5))el.append(node("small",(source.speaker==="owner"?"Owner":source.speaker?.startsWith("participant_")?"Partecipante "+source.speaker.slice(12):contact)+" · "+(source.timestamp_ms?fmt(source.timestamp_ms/1000):"")+" · «"+(source.excerpt||"messaggio "+source.message_id)+"»"))}
   else if(info.source_message_id)el.append(node("small","Fonte: messaggio "+info.source_message_id));
   const buttons=node("div",null,"actions");
   const review=async(decision,confirmed=false)=>{await call("memory_review_save",{kind:r.kind,record_id:r.record_id,decision,confirmed,text:title.value,expected_updated_ms:r.updated_ms,expected_data:info});await loadMemory()};
   if(info.status==="active"&&!info.confirmed_by_user){
     buttons.append(action("Conferma privata",()=>review("confirm")));
     if(canUse)buttons.append(action("Conferma e usa in chat",async()=>{
       if(title.value!==info.text)throw Error("Salva prima la correzione.");
       if(window.confirm("Confermi la memoria e autorizzi Bea a usarla soltanto in questa chat?"))await review("confirm_use",true);
     }));
   }
   if(info.status==="active"){
     buttons.append(action("Salva correzione",()=>review("save")),action("Ritira",()=>review("retract")));
   }
   if(info.confirmed_by_user&&info.status==="active"){
     const setScope=async(scope,question)=>{
       if(title.value!==info.text)throw Error("Salva prima la correzione.");
       if(!window.confirm(question))return;
       await call("memory_scope",{kind:r.kind,record_id:r.record_id,expected_data:info,confirmed:true,scope});await loadMemory();
     };
     if(info.shareable)buttons.append(action("Mantieni privata",()=>setScope("private","Revocare l’uso automatico di questa memoria in tutte le chat?")));
     if(canUse&&(!info.shareable||info.owner_global))buttons.append(action("Solo questa chat",()=>setScope("chat","Consentire l’uso soltanto nella chat di origine?")));
     if(!groupChat&&r.kind==="memory"&&info.subject==="owner"&&!info.owner_global)buttons.append(action("Tutte le chat",()=>setScope("global","Autorizzi Bea a usare questo fatto personale anche con altri contatti e nei gruppi abilitati? Non scegliere questa opzione per informazioni riservate o relative a terzi.")));
   }
   el.append(buttons);root.append(el);
 }
 if(!root.children.length)root.append(node("p",memoryPage?"Nessun risultato in questa pagina.":"Nessuna memoria in questa vista.","muted"));
}
submit("memory-new",async()=>{await call("memory_review_save",{kind:"memory",decision:"save",text:$("memory-new-text").value});$("memory-new-text").value="";await loadMemory()});
let editingProposal=null;
async function executeProposal(p,root){
  editingProposal=p.action_id;
  root.replaceChildren(node("p","Controlla i dati proposti da Bea. Solo la conferma finale esegue l’azione.","muted"),action("Annulla modifica",async()=>{editingProposal=null;await refreshToday()}));
  const type=p.proposal?.kind;const args={call_id:p.call_id,action_id:p.action_id,confirmed:true};
  const field=(label,kind="text")=>{const el=node("input");el.type=kind;el.setAttribute("aria-label",label);el.placeholder=label;root.append(node("label",label),el);return el};
  if(type==="message"){
    const q=field("Cerca destinatario");q.value=p.proposal?.details?.recipient_hint||"";const choices=node("div");let recipient=null;
    root.append(action("Cerca",async()=>{recipient=null;const d=await call("contacts",{query:q.value.trim()});choices.replaceChildren(...(d.matches||[]).filter(c=>c.identity_verified&&/^[0-9]+@(s\.whatsapp\.net|lid)$/.test(c.chat_jid||c.jid)).map(c=>action(c.name+" · "+c.jid.split("@")[0].slice(-4),()=>{recipient=c.chat_jid||c.jid;choices.replaceChildren(node("p","Destinatario: "+c.name))})));}),choices);
    const message=node("textarea");message.maxLength=5000;message.rows=4;message.value=p.proposal?.details?.message||"";message.setAttribute("aria-label","Testo esatto da inviare");root.append(node("label","Testo esatto da inviare"),message);
    root.append(action("Conferma e invia",async()=>{if(!recipient||!message.value.trim())throw Error("Seleziona il destinatario e scrivi il messaggio.");const d=await call("today_proposal_execute",{...args,recipient,message:message.value.trim()},45000);notice(d.provider_accepted?"Invio accettato da WhatsApp.":"Esito non confermato. Non riprovare automaticamente.");editingProposal=null;await refreshToday()}));
  }else if(type==="calendar"){
    const d=await call("proposal_meetings");if(!d.calendar?.writes||!d.calendar?.live_verified){root.append(node("p","Calendario non abilitato o disponibilità non ancora verificata.","muted"));return}
    const title=field("Titolo");title.value=p.proposal?.details?.title||"";const start=field("Inizio","datetime-local");const end=field("Fine","datetime-local");const localInput=v=>{if(!v)return "";const t=new Date(v);return Number.isNaN(t.getTime())?"":new Date(t.getTime()-t.getTimezoneOffset()*60000).toISOString().slice(0,16)};start.value=localInput(p.proposal?.details?.start);end.value=localInput(p.proposal?.details?.end);const select=node("select");select.setAttribute("aria-label","Calendario");for(const id of d.calendar.calendar_ids||[]){const o=node("option",id);o.value=id;select.append(o)}root.append(select);
    root.append(action("Conferma appuntamento",async()=>{if(!title.value.trim()||!start.value||!end.value||!select.value)throw Error("Compila i dati dell’appuntamento.");const a=new Date(start.value),b=new Date(end.value);if(!(b>a))throw Error("Intervallo non valido.");const r=await call("today_proposal_execute",{...args,meeting:{title:title.value.trim(),start:a.toISOString(),end:b.toISOString()},calendar_alias:select.value},60000);notice(r.provider_accepted?"Appuntamento accettato da iCloud.":"Esito non verificato. Controlla prima di riprovare.");editingProposal=null;await refreshToday()}));
  }else if(type==="follow_up"){
    const title=field("Titolo del promemoria");title.value=p.proposal?.details?.title||p.proposal?.summary||"";
    const due=field("Scadenza (facoltativa)","datetime-local"),remind=field("Promemoria (facoltativo)","datetime-local");
    const stamp=e=>e.value?new Date(e.value).toISOString():null;
    root.append(action("Conferma impegno locale",async()=>{if(!title.value.trim())throw Error("Inserisci un titolo.");const r=await call("today_proposal_execute",{...args,title:title.value.trim(),due_at:stamp(due),remind_at:stamp(remind)});notice(r.local_work_created?"Impegno salvato. Nessun messaggio inviato.":"Proposta già risolta.");editingProposal=null;await refreshToday()}));
  }else root.append(node("p","Questo promemoria richiede una decisione manuale.","muted"));
}
let editingWork=null,organizerDirty=false;
const workLocal=v=>{if(!v)return "";const t=new Date(v);return Number.isNaN(t.getTime())?"":new Date(t.getTime()-t.getTimezoneOffset()*60000).toISOString().slice(0,16)};
function resetWorkEditor(){editingWork=null;for(const id of ["work-title","work-due","work-remind"])$(id).value="";$("work-editor").open=false}
function editWork(w){editingWork=w.record_id;$("work-title").value=w.data?.title||"";$("work-due").value=workLocal(w.data?.due_at);$("work-remind").value=workLocal(w.data?.remind_at);$("work-editor").open=true;$("work-title").focus()}
function organizerSettings(v){if(organizerDirty)return;const s=v?.settings||{};$("organizer-reminders").checked=s.reminders_enabled===true;$("organizer-hour").value=s.digest_hour??"";$("organizer-zone").value=s.timezone||"Europe/Rome"}
$("work-cancel").onclick=resetWorkEditor;
submit("work-form",async()=>{const title=$("work-title").value.trim();if(!title)throw Error("Inserisci un titolo.");const stamp=id=>$(id).value?new Date($(id).value).toISOString():null;const args={changes:{title,due_at:stamp("work-due"),remind_at:stamp("work-remind")}};if(editingWork)args.record_id=editingWork;await call("organizer_work_save",args);resetWorkEditor();notice("Impegno salvato.");await refreshToday()});
for(const id of ["organizer-reminders","organizer-hour","organizer-zone"])$(id).addEventListener("input",()=>{organizerDirty=true});
submit("organizer-form",async()=>{const h=$("organizer-hour").value;const d=await call("organizer_configure",{settings:{confirmed_by_user:true,reminders_enabled:$("organizer-reminders").checked,digest_hour:h===""?null:Number(h),timezone:$("organizer-zone").value}});organizerDirty=false;organizerSettings(d);notice("Preferenze promemoria salvate.");await refreshToday()});
function isPendingInvitation(p){
  if(p?.state!=="pending"||p.proposal?.kind!=="calendar")return false;
  const e=String(p.proposal.evidence||"").toLowerCase();
  if(/\b(?:non ti invito|già accettato|non sei invitato)\b/u.test(e))return false;
  return /(?:\bti invito\b|\bsei invitat[oa]\b|\b(?:vuoi|puoi|riesci a|ti va di|ti andrebbe di) (?:venire|partecipare|unirti|esserci)\b|\b(?:confermi|accetti) (?:la tua presenza|l['’]invito|la partecipazione)\b|\byou(?: are|'re) invited\b)/u.test(e);
}
function guardianSummary(g){
  if(!g||g.state==="unavailable")return "Stato non disponibile";
  if(g.state==="checking")return "Controllo iniziale in corso";
  const names={runtime:"WhatsApp e Bea",style_training:"Apprendimento stile",backup_local:"Backup locale",backup_external:"Backup esterno",semantic_index:"Memoria semantica",calendar_availability:"Calendario iCloud",system1_metrics:"Motore decisionale",adaptive_feedback:"Apprendimento decisioni"};
  const labels={autopilot_queue_expired:"Messaggi scaduti",autopilot_job_errors:"Errori automazione",autopilot_jobs_dropped:"Attività perse",autopilot_local_finalization_pending:"Finalizzazione locale",provider_circuit_degraded:"Provider AI",whatsapp_disconnected:"WhatsApp offline",client_stopped:"Client arrestato",autopilot_worker_unavailable:"Autopilot non disponibile",live_gate_not_ready:"Ricezione in attesa",queue_read_failed:"Coda non leggibile",resource_pressure:"Risorse insufficienti"};
  const r=g.runtime||{},p=r.provider_probe||{};
  const faults=Object.entries(g.workers||{}).filter(([,w])=>w.consecutive_failures>0||["degraded","stalled","heartbeat_overdue","retry_budget_exhausted"].includes(w.state)).map(([k])=>names[k]||k);
  for(const key of (Array.isArray(r.faults)?r.faults:[]))faults.push(labels[key]||"Anomalia operativa");
  const mode=g.mode==="bounded_local_recovery"?(p.enabled===true?"Recupero autonomo attivo":"Recupero locale attivo"):"Solo monitoraggio";
  const details=[];
  if(g.state==="needs_attention"||faults.length)details.push(faults.length?[...new Set(faults)].join(", ")+" da controllare":"Anomalia rilevata");
  else if(r.functional_sample_complete===false)details.push("Verifica funzionale incompleta");
  else details.push("nessun guasto rilevato nei controlli coperti");
  if((r.queue?.chats_near_deadline||0)>0)details.push(r.queue.chats_near_deadline+" chat a rischio di scadenza");
  if(p.verified===true)details.push("Ripristino provider verificato");
  else if(p.attempted===true)details.push("Tentativo provider non verificato");
  else if(p.reason==="persistent_probe_budget")details.push("Recupero provider in attesa del limite di sicurezza");
  return mode+" · "+details.join(" · ");
}
function adaptiveSummary(s,f){
  if(!f||f.state!=="evaluated")return "Valutazione decisionale in attesa";
  return (f.samples||0)+" esiti valutati · "+(f.accuracy==null?"accuratezza non misurata":(100*f.accuracy).toFixed(1)+"% accuracy")+" · nessuna modifica automatica delle regole";
}
const decisionFeedbackLabels={correct:"Corretta",should_reply:"Doveva rispondere",should_skip:"Doveva tacere",should_review:"Doveva chiedermi"};
function decisionFeedbackRow(r){
  const el=row(r.state==="accepted"?"Invio accettato da WhatsApp":r.state==="draft_ready"?"Bozza pronta":label(r.state),[state?.contacts?.find(c=>c.jid===r.jid)?.name||"Conversazione",fmt(r.at),decisionReason(r.reason),r.feedback?"Valutazione: "+(decisionFeedbackLabels[r.feedback]||"Registrata"):""].filter(Boolean).join(" · "),action("Apri",async()=>{showPage("messages");await choose({jid:r.jid,name:state?.contacts?.find(c=>c.jid===r.jid)?.name||"Conversazione"})}));
  if(r.reviewable||r.feedback){
    const panel=node("div",null,"actions");panel.hidden=true;
    const save=async value=>{await call("decision_feedback_save",{jid:r.jid,mid:r.mid,event_updated_ms:r.event_updated_ms,label:value});await refreshToday()};
    if(r.reviewable)for(const [value,name] of Object.entries(decisionFeedbackLabels))panel.append(action(name,()=>save(value)));
    if(r.feedback)panel.append(action("Rimuovi valutazione",()=>save("remove")));
    el.append(action("Valuta",async()=>{panel.hidden=!panel.hidden}),panel);
  }
  return el;
}
async function loadBlindReview(){
  const epoch=generation;const root=$("blind-review");root.replaceChildren(node("p","Caricamento…","muted"));
  const [result,metrics]=await Promise.all([call("blind_review_next"),call("blind_review_metrics")]);
  if(!authenticated||epoch!==generation)return;
  root.replaceChildren(node("p",`${metrics.labeled_total||0} valutazioni · ${metrics.samples||0} decisioni storiche confrontabili`,"muted"));
  const bm=metrics.current_engine_sandbox;if(bm)root.append(node("p",`Motore attuale: ${bm.samples||0} casi · accuracy ${bm.accuracy==null?"—":(bm.accuracy*100).toFixed(1)+"%"} · F1 ${bm.macro_f1==null?"—":bm.macro_f1.toFixed(3)}`,"muted"));
  const c=result.case;if(!c){root.append(node("p","Nessun caso disponibile."));return}
  for(const t of c.context||[])root.append(node("p",(t.role==="contact"?"Contatto: ":"Messaggio precedente: ")+t.text,"muted"));
  root.append(node("h3","Messaggio da valutare"),node("p",state?.contacts?.find(x=>x.jid===c.jid)?.name||"Conversazione privata","muted"),node("p",c.incoming));
  const answer=node("textarea");answer.maxLength=4000;answer.rows=3;answer.placeholder="Come avresti voluto che rispondesse? (facoltativo)";answer.setAttribute("aria-label","Risposta desiderata");root.append(answer);
  const buttons=node("div",null,"actions");root.append(buttons);
  const save=async label=>{const r=await call("blind_review_save",{jid:c.jid,mid:c.mid,revision:c.revision,label,expected_reply:label==="reply"?answer.value.trim():""});if(!authenticated||epoch!==generation)return;root.replaceChildren(node("p","Valutazione salvata. Nessun messaggio inviato."),node("p","Esito osservato: "+labelBlindState(r.observed_state),"muted"));if(r.following_manual_candidate)root.append(node("p","Messaggio manuale successivo: "+r.following_manual_candidate));const compared=node("div");root.append(action("Misura Bea con Gemini",async()=>{const v=await call("blind_review_evaluate",{jid:c.jid,mid:c.mid,revision:c.revision,confirmed:true},60000);if(!authenticated||epoch!==generation||!compared.isConnected)return;compared.replaceChildren(node("p","Decisione del motore attuale: "+labelBlindState(v.observed_state)),node("p",v.reply||"Nessuna risposta testuale."));}),compared,action("Prossimo caso",loadBlindReview));};
  buttons.append(action("Doveva rispondere",()=>save("reply")),action("Doveva tacere",()=>save("skip")),action("Doveva chiedermi",()=>save("review")));
}
function labelBlindState(v){return ({accepted:"risposta accettata",draft_ready:"bozza",skipped:"nessuna risposta",needs_owner:"intervento umano",not_evaluated:"non valutato da Bea"})[v]||"non disponibile"}
$("blind-review-next").onclick=()=>loadBlindReview().catch(e=>notice(e.message));
let todayBusy=false;
const todayVisible=()=>!$("today-page").hidden||(!$("settings-page").hidden&&["mode","organizer","links"].some(n=>!$("setting-"+n).hidden));
async function refreshToday(){
  if(todayBusy||!authenticated||!todayVisible())return;todayBusy=true;
  const epoch=generation;
  try{
    const d=await voiceCall("today");if(epoch!==generation||!authenticated||!todayVisible())return;
    const health=d.autopilot_health;
    const outcome=health?(" · Ultime 24 h: "+health.accepted+" invii accettati, "+health.delivery_evidence+" con prova di consegna, "+health.technical_failures+" errori tecnici, "+health.needs_review+" da valutare"+(health.state==="awaiting_evidence"?" · nessun esito positivo ancora verificato":"")):" · esiti automazione non disponibili";
    $("today-health").textContent=(d.connected?"WhatsApp connesso":"WhatsApp offline")+(d.paused?" · automazione in pausa":"");$("home-summary-title").textContent=d.paused?"Bea è in pausa":d.connected?"Bea è connessa":"WhatsApp non connesso";$("home-summary-detail").textContent=health?`${health.accepted} invii accettati · ${health.delivery_evidence} consegnati · ${health.technical_failures} errori nelle ultime 24 ore`:"Stato delle attività non disponibile";
    await Promise.allSettled([loadFavorites(),call("global_mode").then(renderMode)]);
    void loadV20Goals({background:true});
    const pendingActions=d.pending?.actions||[],invitations=pendingActions.filter(isPendingInvitation),others=pendingActions.filter(p=>!isPendingInvitation(p));
    $("home-pending-count").textContent=String(invitations.length);
    $("invitation-panel").hidden=!invitations.length;
    $("other-proposals-panel").hidden=!others.length;
    const fill=(id,rows,empty)=>$(id).replaceChildren(...(rows.length?rows:[node("p",empty,"muted")]));
    const chatRow=x=>{const c=x.chat||{};const pri=x.decision_attention?.priority==="high"?"Priorità alta · ":"";return row(c.name||"Conversazione",pri+(c.last_message||"Allegato"),action("Apri",async()=>{showPage("messages");await choose(c)}))};
    fill("today-inbox",(d.attention?.reply||[]).map(chatRow),"Nessuna richiesta esplicita nella selezione.");
    fill("today-review",(d.attention?.review||[]).map(chatRow),"Nessun caso incerto nella selezione.");
    $("today-ack").textContent=d.attention?.acknowledgments?d.attention.acknowledgments+" probabili conferme o ringraziamenti, non contrassegnati come letti.":"";
    organizerSettings(d.organizer);
    fill("today-work",(d.work||[]).map(w=>{const el=row(w.data?.title||"Impegno",[{open:"Aperto",waiting:"In attesa",snoozed:"Rinviato",proposed:"Da confermare"}[w.data?.state]||"",w.data?.due_at?"Scadenza: "+new Date(w.data.due_at).toLocaleString("it-IT"):"",w.data?.remind_at?"Promemoria: "+new Date(w.data.remind_at).toLocaleString("it-IT"):""].filter(Boolean).join(" · "));const buttons=node("div",null,"actions");buttons.append(action("Modifica",()=>editWork(w)));const update=async state=>{await call("organizer_work_save",{record_id:w.record_id,changes:{state}});if(editingWork===w.record_id)resetWorkEditor();await refreshToday()};if(w.data?.state==="proposed"){buttons.append(action("Conferma",()=>update("open")),action("Rifiuta",()=>update("skip")))}else{buttons.append(action("Completato",()=>update("done")))}el.append(buttons);return el}),"Nessun impegno aperto registrato.");
    if(d.actual_auto_replies&&Array.isArray(d.actual_auto_replies.items)){renderActualReplies(d.actual_auto_replies.items)}else{$("today-real-replies").replaceChildren(node("p","Registro invii reali non disponibile in questa versione.","muted"));}
    fill("today-decisions",(d.recent_decisions||[]).map(decisionFeedbackRow),"Nessuna attività registrata.");
    fill("today-activity",(state?.notifications||[]).slice(0,6).map(n=>row(n.title||"Attività di Bea",[n.reply_text||n.call_summary||n.reason||n.decision_state||"",n.appointment?.title].filter(Boolean).join(" · ").slice(0,220))),"Nessuna attività recente registrata.");
    fill("today-call-list",(d.calls||[]).map(c=>row(callerName(c),voiceLabels[c.state]||c.state,action("Apri",async()=>{showPage("voice");showVoiceTab("calls");await refreshVoice(false);selectLive(c.id)}))),"Nessuna chiamata registrata.");
    if(!editingProposal){const proposalRow=p=>{
      const el=row(p.proposal?.summary||"Proposta da esaminare",p.state==="approved"?"Approvata · non eseguita":p.state==="unknown"?"Esito da verificare · non ripetere":p.state||"In attesa");
      if(p.proposal?.evidence)el.append(node("small",p.proposal.evidence));
      if(p.state==="pending"||p.state==="approved"){const detail=node("div");el.append(action("Controlla e conferma",()=>executeProposal(p,detail)),detail);if(p.state==="pending")el.append(action("Rifiuta",async()=>{await call("today_proposal_review",{call_id:p.call_id,action_id:p.action_id,decision:"rejected"});await refreshToday()}));}
      return el};fill("today-proposals",invitations.map(proposalRow),"");fill("today-other-proposals",others.map(proposalRow),"");}
    const i=d.integrations||{};fill("today-integrations",[row("Guardian",guardianSummary(d.guardian)),row("Decision API · 30 giorni",d.decision_usage?`${d.decision_usage.requests} richieste · ${d.decision_usage.questions} domande · ${Number(d.decision_usage.estimated_usd||0).toFixed(3)} stimati sui token riportati${d.decision_usage.unknown_usage?" · "+d.decision_usage.unknown_usage+" richieste senza token disponibili":""}`:"Dati non disponibili"),row("Provider · V17",d.provider_usage?.provider_meter?`${d.provider_usage.provider_meter.by_model_kind.reduce((a,v)=>a+v.requests,0)} richieste osservate · ${d.provider_usage.provider_meter.by_model_kind.reduce((a,v)=>a+v.input_tokens,0).toLocaleString("it-IT")} token input · ${d.provider_usage.provider_meter.by_model_kind.reduce((a,v)=>a+v.output_tokens+v.thinking_tokens,0).toLocaleString("it-IT")} output + thinking · ${d.provider_usage.provider_meter.by_model_kind.reduce((a,v)=>a+v.unknown_usage,0)} senza metadati · non è fattura`:"Dati V17 non disponibili"),row("Apprendimento Bea",adaptiveSummary(d.system1,d.adaptive_feedback)),row("Rubrica iCloud",i.contacts?.last_sync?"Sincronizzata":i.contacts?.configured?"Da sincronizzare":"Da configurare"),row("Bark iPhone",i.bark?.enabled?"Attivo":i.bark?.configured?"Da attivare":"Da configurare"),row("Calendario iCloud",i.icloud?.live_verified?"Disponibilità verificata":i.icloud?.credentials_present?"Credenziali presenti · test necessario":"Da collegare"),row("Google Calendar",i.google?.connected?"Collegato":"Non collegato")],"");
  }finally{todayBusy=false}
}
async function openSettingsVoice(tab){if(tab==="calls"){showPage("voice");showVoiceTab("calls");await refreshVoice(true)}else{showPage("settings");await showSettingsArea(tab==="connection"?"links":"voice")}}
$("nav-settings").onclick=()=>manage($("nav-settings"),async()=>{showPage("settings","mode");});
for(const id of ["nav-connections","home-connections","models-connections","openrouter-connect"])$(id).onclick=()=>manage($(id),async()=>{showPage("settings","links");});
$("home-models").onclick=()=>manage($("home-models"),async()=>{showPage("settings","ai");});
$("voice-model-settings").onclick=()=>manage($("voice-model-settings"),async()=>{showPage("settings");await showSettingsArea("ai")});
$("home-mode").onclick=()=>manage($("home-mode"),async()=>{showPage("settings");await showSettingsArea("mode")});
$("home-search").onclick=()=>{showPage("search");$("universal-query").focus()};
$("home-call").onclick=()=>manage($("home-call"),async()=>{await openSettingsVoice("calls");$("voice-recipient").focus()});
$("voice-settings-shortcut").onclick=()=>manage($("voice-settings-shortcut"),()=>openSettingsVoice("routing"));
$("nav-today").onclick=()=>manage($("nav-today"),async()=>{showPage("today");await refreshToday()});
$("today-refresh").onclick=()=>manage($("today-refresh"),refreshToday);
$("today-messages").onclick=()=>{showPage("messages");refresh().catch(e=>notice(e.message))};
$("today-calls").onclick=()=>manage($("today-calls"),async()=>{showPage("voice");showVoiceTab("calls");await refreshVoice(true)});
$("nav-messages").onclick=()=>{showPage("messages");$("chat-back").click?.();clearQr();refresh().catch(e=>notice(e.message))};
$("nav-voice").onclick=()=>manage($("nav-voice"),()=>openSettingsVoice("calls"));

$("voice-refresh").onclick=()=>manage($("voice-refresh"),()=>refreshVoice(false));
$("voice-check").onclick=()=>manage($("voice-check"),async()=>{await voiceCall("voice_preflight");await refreshVoice(true);await refreshPair()});
$("voice-pair").onclick=()=>manage($("voice-pair"),async()=>{renderPair(await voiceCall("voice_pair"));await refreshPair()});
$("voice-enabled").onchange=()=>manage($("voice-enabled"),async()=>{
  try{const s=await voiceCall("voice_save",{changes:{enabled:$("voice-enabled").checked}});renderVoiceSettings(s,true);voiceNotice(s.enabled?"Chiamate abilitate.":"Chiamate disabilitate.")}
  catch(e){$("voice-enabled").checked=!!voiceSettings?.enabled;throw e}
});
submit("voice-budget-form",async()=>{
  const changes={max_seconds:Number($("voice-max").value),ring_seconds:Number($("voice-ring").value),max_daily_seconds:Number($("voice-day").value)*60,max_monthly_seconds:Number($("voice-month").value)*60};
  renderVoiceSettings(await voiceCall("voice_save",{changes}),true);voiceNotice("Limiti salvati.");
});
submit("voice-agent-form",async()=>{
  const model=$("voice-model").value.trim();
  const changes={language:$("voice-language").value,voice:$("voice-name").value,instructions:$("voice-instructions").value,live_model:model===voiceSettings?.model?(voiceSettings?.live_model||""):model};
  renderVoiceSettings(await voiceCall("voice_save",{changes}),true);voiceNotice("Preferenze salvate.");
});
$("voice-recipient").addEventListener("input",()=>{voiceChosen=null;$("voice-candidates").replaceChildren()});
submit("voice-call-form",async()=>{
  if(voiceBusy||!voiceReady(voiceSettings))return;
  if(!$("voice-confirm").checked)throw Error("Autorizza questa chiamata.");
  voiceBusy=true;
  const args={recipient:voiceChosen||$("voice-recipient").value.trim(),objective:$("voice-objective").value.trim(),max_duration_seconds:Number($("voice-duration").value),confirmed:true};
  const fingerprint=JSON.stringify(args);
  if(voicePending&&voicePending.fingerprint!==fingerprint){voiceBusy=false;throw Error("L’esito della richiesta precedente è incerto. Controlla lo storico prima di modificare l’incarico.")}
  if(!voicePending)voicePending={fingerprint,id:crypto.randomUUID()};
  try{
    const d=await voiceCall("voice_start",{...args,request_id:voicePending.id});
    voicePending=null;
    if(d.status==="recipient_unresolved"){renderCandidates(d.candidates);voiceNotice("Nessuna chiamata avviata. Seleziona un contatto.");return}
    $("voice-confirm").checked=false;$("voice-objective").value="";$("voice-candidates").replaceChildren();
    voiceNotice("Richiesta ricevuta. Controlla lo stato nello storico.");
    await refreshVoice(false);
  }catch(e){
    // Owner-facing API validation is an explicit no-call outcome; a transport failure is uncertain.
    if(e.noCall){voicePending=null;voiceNotice(e.message);return}
    voiceNotice("Richiesta non confermata: "+e.message+". Controlla lo storico; un nuovo tentativo identico non duplica la richiesta.");
    const id=voicePending?.id;
    try{
      const data=await voiceCall("voice_overview");
      if(data.calls.some(c=>c.id===id)){voicePending=null;$("voice-confirm").checked=false}
      renderVoiceSettings(data.settings,false);renderCalls(data.calls);
    }catch{}
  }finally{voiceBusy=false;await refreshVoice(false).catch(()=>{})}
});

function renderActualReplies(items){
  const rows=items.map(r=>{
    const name=r.name||"Contatto WhatsApp";
    const title=r.kind==="sticker"?"Sticker":r.kind==="reaction"?"Reazione":"Risposta";
    const el=row(name+" · "+title,[fmt(r.at),r.delivery_verified?"Consegna verificata":"Invio accettato · consegna non verificata",r.model||"Modello non registrato"].join(" · "),action("Apri chat",async()=>{showPage("messages");await choose({jid:r.jid,name})}));
    if(r.reply)el.append(node("p",r.kind==="sticker"?"Sticker inviato":r.reply));return el;
  });
  $("today-real-replies").replaceChildren(...(rows.length?rows:[node("p","Nessuna risposta automatica accettata da WhatsApp registrata.","muted")]));
}
$("today-more-replies").onclick=()=>manage($("today-more-replies"),async()=>{const d=await call("actual_auto_replies");renderActualReplies(d.items||[])});

const SETTING_AREAS=["mode","ai","voice","organizer","links","security"];
let selectedSetting="mode";
async function showSettingsArea(area){
  const next=SETTING_AREAS.includes(area)?area:selectedSetting;
  selectedSetting=next;
  $("nav-connections").classList.toggle("active",next==="links");
  $("nav-connections").setAttribute("aria-pressed",String(next==="links"));
  $("nav-settings").classList.toggle("active",next!=="links");
  $("nav-settings").setAttribute("aria-pressed",String(next!=="links"));
  $("settings-menu").hidden=false;
  for(const name of SETTING_AREAS){
    const active=name===next;
    $("setting-"+name).hidden=!active;
    $("settings-"+name+"-open").classList.toggle("active",active);
    $("settings-"+name+"-open").setAttribute("aria-pressed",String(active));
  }
  if(next!=="links"){clearQr();cancelV18Credential();}
  if(next==="links")await loadV18Connections();
  if(next==="ai"){await loadModelSettings();await loadV18Benchmarks();}else v18BenchmarkStopped=true;
  if(["mode","organizer","links"].includes(next))await refreshToday();
  if(next==="security")await loadAccountSettings();
  if(next==="voice"||next==="links"){await refreshVoice(true);if(next==="links")await refreshPair()}
}
for(const name of SETTING_AREAS)$("settings-"+name+"-open").onclick=()=>manage($("settings-"+name+"-open"),()=>showSettingsArea(name));
for(const id of ["memory-back","search-back"])$(id).onclick=()=>manage($(id),async()=>{showPage("today");await refreshToday()});

let testTurns=[],testGeneration=0,testBusy=false;
function resetBeaTest(){testGeneration++;testTurns=[];testBusy=false;$("bea-test-messages").replaceChildren();$("bea-test-input").value="";$("bea-calendar-result").replaceChildren();$("bea-test-send").disabled=false;}
function testBubble(role,text){const root=$("bea-test-messages");root.append(node("div",text,"test-bubble "+role));root.scrollTop=root.scrollHeight;}
$("home-test-bea").onclick=()=>{$("bea-test-panel").hidden=false;$("bea-test-input").focus();$("bea-test-panel").scrollIntoView?.({block:"start"});};
$("bea-test-close").onclick=()=>{$("bea-test-panel").hidden=true;};
$("bea-test-reset").onclick=resetBeaTest;
function calendarTrace(v){if(!v)return "";return v.verified===true?(v.lesson?"iCloud verificato · lezione":v.school_commitment?"iCloud verificato · scuola":v.busy?"iCloud verificato · impegni":"iCloud verificato · nessun evento rilevato"):"iCloud: lettura incompleta o non disponibile";}
$("bea-calendar-check").onclick=()=>manage($("bea-calendar-check"),async()=>{const epoch=generation,local=testGeneration;const v=await call("calendar_today",{},45000);if(epoch!==generation||local!==testGeneration)return;const root=$("bea-calendar-result");root.replaceChildren(node("p",calendarTrace(v)));for(const c of v.calendars||[])root.append(node("p",(c.name||"Calendario")+": "+(c.verified?c.event_resources+" risorse evento":"lettura non riuscita")));});
submit("bea-test-form",async()=>{if(testBusy)return;const text=$("bea-test-input").value.trim();if(!text)return;testBusy=true;const epoch=generation,local=testGeneration;testTurns.push({role:"contact",text});testBubble("contact",text);$("bea-test-input").value="";try{const d=await call("simulate_bea",{turns:testTurns.slice(-20)},70000);if(epoch!==generation||local!==testGeneration)return;if(d.decision==="reply"&&d.reply){const parts=Array.isArray(d.messages)&&d.messages.length?d.messages:[d.reply];for(const part of parts){testTurns.push({role:"bea",text:part});testBubble("bea",part);}}else testBubble("bea",d.decision==="react"?"Reazione: "+d.reply:d.decision==="sticker"?"Sticker: "+d.reply:d.decision==="skip"?"Nessuna risposta":d.decision==="needs_owner"?"Bea non ha risposto automaticamente":"Azione non eseguita");$("bea-test-messages").append(node("p",[d.model||"Regola locale",decisionReason(d.reason),calendarTrace(d.calendar),"Simulazione · nessun invio"].filter(Boolean).join(" · "),"test-trace"));}catch(e){if(epoch===generation&&local===testGeneration)testBubble("bea","Test non riuscito: "+e.message);}finally{if(local===testGeneration)testBusy=false;}});

let v18InitiativeEpoch=0;
function resetV18Initiatives(){v18InitiativeEpoch++;$("v18-initiative-list").replaceChildren();}
async function loadV18Initiatives(){const epoch=generation,local=++v18InitiativeEpoch;const v=await call("v18_initiatives",{limit:30});if(!authenticated||epoch!==generation||local!==v18InitiativeEpoch)return;const root=$("v18-initiative-list");root.replaceChildren();for(const x of v.candidates||[]){const controls=node("div",null,"actions");controls.append(action("Scarta",async()=>{await call("v18_initiative_dismiss",{confirmed:true,work_id:x.work_id,source_revision:x.source_revision});await loadV18Initiatives();}));root.append(row(x.title||"Sollecito",new Date(x.due_at).toLocaleString("it-IT")+" · "+(x.follow_up_permission_current?"Delega presente":"Delega assente o sospesa")+" · nessun invio",controls));}if(!v.candidates?.length)root.append(node("p","Nessun sollecito rilevato.","muted"));}
$("v18-initiative-refresh").onclick=()=>manage($("v18-initiative-refresh"),loadV18Initiatives);
$("v18-initiative-panel").addEventListener("toggle",()=>{if($("v18-initiative-panel").open&&authenticated)manage(null,loadV18Initiatives);});

let v18Project=null,v18ProjectEpoch=0;
function resetV18Projects(){
 v18ProjectEpoch++;v18Project=null;$("v18-project-form").reset();$("v18-project-list").replaceChildren();$("v18-project-detail").replaceChildren();$("v18-projects-panel").open=false;
 $("v18-slots-result").replaceChildren();$("v18-slots-form").reset();$("v18-slots-inputs").replaceChildren();$("v18-sim-slots").open=false;addV18Slot();
}
async function loadV18Projects(){
 const epoch=generation,local=++v18ProjectEpoch;const v=await call("v18_projects");
 if(!authenticated||epoch!==generation||local!==v18ProjectEpoch)return;
 const root=$("v18-project-list");root.replaceChildren(...(v.projects||[]).map(p=>action(p.data.name,()=>loadV18Project(p.record_id))));
 if(!v.projects?.length)root.append(node("p","Nessun progetto registrato.","muted"));
}
async function loadV18Project(id){
 const epoch=generation,local=++v18ProjectEpoch;const v=await call("v18_project_detail",{project_id:id});
 if(!authenticated||epoch!==generation||local!==v18ProjectEpoch)return;
 v18Project=v.project;$("v18-project-name").value=v.project.data.name;$("v18-project-chats").value=(v.project.data.chat_jids||[]).join("\n");$("v18-project-confirm").checked=false;
 const root=$("v18-project-detail"),c=v.coordination;root.replaceChildren(node("h3",v.project.data.name),node("p","Impegni collegati · nessuna condivisione automatica","muted"));
 for(const w of c.linked_work||[])root.append(row(w.title||"Impegno",[(w.chat_jid||"Locale"),w.state,w.overdue?"Scaduto":""].filter(Boolean).join(" · "),action("Scollega",async()=>{if(v18Project?.record_id!==id)throw Error("Progetto cambiato.");await call("v18_project_work_link",{confirmed:true,work_id:w.record_id,project_id:null,expected_updated_ms:w.updated_ms,expected_data:w.data});await loadV18Project(id);})));
 if(!c.linked_work?.length)root.append(node("p","Nessun impegno collegato.","muted"));
 root.append(node("h3","Collega un impegno"));
 for(const w of c.link_candidates||[])root.append(row(w.data.title,w.chat_jid||"Locale",action("Collega",async()=>{if(v18Project?.record_id!==id)throw Error("Progetto cambiato.");await call("v18_project_work_link",{confirmed:true,work_id:w.record_id,project_id:id,expected_updated_ms:w.updated_ms,expected_data:w.data});await loadV18Project(id);})));
}
$("v18-projects-refresh").onclick=()=>manage($("v18-projects-refresh"),loadV18Projects);
$("v18-project-reset").onclick=()=>{v18ProjectEpoch++;v18Project=null;$("v18-project-form").reset();$("v18-project-detail").replaceChildren();};
$("v18-projects-panel").addEventListener("toggle",()=>{if(authenticated&&$("v18-projects-panel").open)loadV18Projects().catch(e=>notice(e.message));});
submit("v18-project-form",async()=>{const p=v18Project,args={confirmed:$("v18-project-confirm").checked,name:$("v18-project-name").value.trim(),chat_jids:$("v18-project-chats").value.split(/\s+/).filter(Boolean)};if(p)Object.assign(args,{record_id:p.record_id,expected_updated_ms:p.updated_ms,expected_data:p.data});const r=await call("v18_project_save",args);await loadV18Projects();await loadV18Project(r.record_id);notice("Progetto salvato.");});
function addV18Slot(){
 const root=$("v18-slots-inputs");if(root.children.length>=4)return;
 const block=node("div",null,"voice-fields"),a=node("input"),b=node("input");a.type=b.type="datetime-local";a.required=b.required=true;a.setAttribute("aria-label","Inizio appuntamento");b.setAttribute("aria-label","Fine appuntamento");
 const first=node("label","Inizio"),second=node("label","Fine");first.append(a);second.append(b);block.append(first,second,action("Rimuovi",()=>{if(root.children.length>1)block.remove();}));root.append(block);
}
$("v18-slot-add").onclick=addV18Slot;addV18Slot();
submit("v18-slots-form",async()=>{const slots=Array.from($("v18-slots-inputs").children).map(block=>{const [a,b]=block.querySelectorAll("input");if(!a.value||!b.value||new Date(a.value)>=new Date(b.value))throw Error("Intervallo non valido.");return {start:new Date(a.value).toISOString(),end:new Date(b.value).toISOString()};});const epoch=generation;const v=await call("v18_calendar_simulate",{confirmed:true,slots,check_live:$("v18-slots-live").checked},60000);if(!authenticated||epoch!==generation)return;$("v18-slots-result").replaceChildren(...v.slots.map(x=>row(new Date(x.start).toLocaleString("it-IT"),x.overlaps.length?"Conflitto con altro intervallo simulato":x.possible===true?"Libero nei calendari verificati":x.possible===false?"Occupato":"Disponibilità non verificata")));});

let v18Extensions=null,v18ExtensionEpoch=0;
function resetV18Extensions(){v18ExtensionEpoch++;v18Extensions=null;$("v18-extension-form").reset();$("v18-extensions-list").replaceChildren();$("v18-extension-save").disabled=true;$("v18-extensions-panel").open=false;}
async function loadV18Extensions(){
 const epoch=generation,local=++v18ExtensionEpoch;const v=await call("v18_extensions_status");
 if(!authenticated||epoch!==generation||local!==v18ExtensionEpoch)return;
 v18Extensions=v;$("v18-extension-save").disabled=false;
 const root=$("v18-extensions-list");root.replaceChildren(...v.extensions.map(x=>row(x.name,x.description+" · "+x.operation,action("Rimuovi",async()=>{if(v18Extensions!==v)throw Error("Ricarica il registro.");if(!window.confirm("Rimuovere "+x.name+"?"))return;await call("v18_extensions_save",{confirmed:true,expected_revision:v.revision,extensions:v.extensions.filter(r=>r.name!==x.name)});await loadV18Extensions();}))));
 if(!v.extensions.length)root.append(node("p","Nessun comando locale.","muted"));
}
$("v18-extensions-refresh").onclick=()=>manage($("v18-extensions-refresh"),loadV18Extensions);
$("v18-extensions-panel").addEventListener("toggle",()=>{if(authenticated&&$("v18-extensions-panel").open)loadV18Extensions().catch(e=>notice(e.message));});
submit("v18-extension-form",async()=>{const v=v18Extensions;if(!v||!$("v18-extension-confirm").checked)throw Error("Conferma il comando.");const name=$("v18-extension-name").value.trim();const extension={name,description:$("v18-extension-description").value.trim(),operation:$("v18-extension-op").value,fixed_argument:$("v18-extension-arg").value.trim()};await call("v18_extensions_save",{confirmed:true,expected_revision:v.revision,extensions:[...v.extensions,extension]});$("v18-extension-form").reset();await loadV18Extensions();notice("Comando locale registrato.");});

let v20GoalEpoch=0,v20GoalRequest=null,v20GoalOffset=0,v20GoalNext=null;
function resetV20Goals(){v20GoalDraftDirty=false;v20GoalEpoch++;v20GoalRequest=null;v20GoalOffset=0;v20GoalNext=null;$("v20-goals-prev").disabled=$("v20-goals-next").disabled=true;$("v20-goal-form").reset();$("v20-goal-project").replaceChildren(benchmarkOption("","Nessun progetto"));$("v20-goal-list").replaceChildren();$("v20-goal-status").textContent="";}
// Preserve in-progress input and read-only scenario results during polling.
// Explicit user actions still reload the authoritative revision after a write.
let v20GoalDraftDirty=false;
$("v20-goal-list").addEventListener("input",()=>{v20GoalDraftDirty=true;});
$("v20-goal-list").addEventListener("change",()=>{v20GoalDraftDirty=true;});
function goalWorkspaceEditing(){
 const root=$("v20-goal-list");
 return v20GoalDraftDirty||root.contains(document.activeElement)||!!root.querySelector("details[open],button:disabled,.goal-result:not(:empty)");
}
function goalCard(g){
 const el=node("article",null,"goal-card");
 const state={active:"Attivo",paused:"In pausa",completed:"Completato",cancelled:"Annullato"}[g.state]||g.state;
 const steps=g.steps||[],done=steps.filter(s=>s.reviewed).length,terminal=g.state==="completed"||g.state==="cancelled";
 el.append(node("h3",g.objective),node("p",state+" · "+done+"/"+steps.length+" passi verificati"+(!g.source_current?" · Piano da aggiornare":""),"muted"));
 const advice=g.next_action;
 if(advice&&advice.kind!=="none"){
  const labels={refresh_plan:"Aggiorna il piano: le fonti sono cambiate.",resume:"Riprendi l’obiettivo quando sei pronto.",complete:"Tutti i passi sono verificati: puoi completare l’obiettivo."};
  const urgency={overdue:"Scadenza superata",due_within_24h:"Scadenza entro 24 ore",effort_at_risk:"Tempo stimato insufficiente",waiting_review:"Impegno in attesa da verificare",scheduled:"Passo programmato",no_deadline:"Passo senza scadenza"};
  const step=steps.find(s=>s.id===advice.step_id);
  const message=advice.kind==="travel_review"?"Controlla la partenza: entro "+new Date(advice.latest_departure_ms).toLocaleString("it-IT")+" secondo la stima salvata.":advice.kind==="review_step"&&step?(urgency[advice.urgency]||"Prossimo passo")+": "+step.title:labels[advice.kind];
  if(message)el.append(node("p",message,"goal-next-action"));
  if(advice.deadline_inherited===true){
   const target=steps.find(s=>s.id===advice.deadline_step_id);
   if(target)el.append(node("p","Sblocca: "+target.title+(advice.effective_due_at?" · entro "+new Date(advice.effective_due_at).toLocaleString("it-IT"):""),"muted"));
  }
 }
 const controls=node("div",null,"actions");
 const change=async(operation,step_id,extra={})=>{await call("v20_goal_update",{goal_id:g.id,expected_revision:g.revision,operation,step_id,...extra,confirmed:true});await loadV20Goals()};
 if(!terminal&&g.notice&&g.notice.acknowledged_ms==null&&g.notice.key){
  el.append(row("Attenzione richiesta","Avviso locale di Bea",action("Letto",async()=>{
   await call("v20_goal_notice_ack",{goal_id:g.id,expected_revision:g.revision,notice_key:g.notice.key,confirmed:true});await loadV20Goals();
  })));
 }
 if(!terminal){
  const travel=node("details"),summary=node("summary","Spostamento e orario di arrivo");
  const input=(caption,type,value)=>{const label=node("label",caption),field=node("input");field.type=type;field.value=value??"";label.append(field);travel.append(label);return field;};
  travel.append(summary,node("p","Stima manuale, senza GPS o traffico in tempo reale.","muted"));
  const t=g.travel||{};
  const origin=input("Partenza","text",t.origin),destination=input("Destinazione","text",t.destination);
  origin.maxLength=destination.maxLength=160;
  const min=input("Durata minima (minuti)","number",t.min_minutes),max=input("Durata massima (minuti)","number",t.max_minutes);
  for(const field of [min,max]){field.min="1";field.max="1440";field.step="1";}
  const arrival=input("Arrivo entro","datetime-local",t.arrive_by?workLocal(t.arrive_by):"");
  travel.append(action("Salva spostamento",async()=>{
   const low=Number(min.value),high=Number(max.value);
   if(!origin.value.trim()||!destination.value.trim()||!arrival.value||!Number.isInteger(low)||!Number.isInteger(high)||low<1||high>1440||high<low)throw Error("Controlla luoghi, durata e orario di arrivo.");
   await change("set_travel",undefined,{travel:{origin:origin.value.trim(),destination:destination.value.trim(),min_minutes:low,max_minutes:high,arrive_by:new Date(arrival.value).toISOString()}});
  }));
  const library=node("div");
  travel.append(action("Carica stime precedenti",async()=>{
   const v=await call("v20_goal_travel_library",{});library.replaceChildren();
   for(const t of (v.estimates||[]).filter(x=>x.goal_id!==g.id)){
    library.append(row(t.origin+" → "+t.destination,t.min_minutes+"–"+t.max_minutes+" min",action("Usa stima",async()=>{
     if(!arrival.value)throw Error("Indica il nuovo orario di arrivo.");
     await change("copy_travel",undefined,{source_goal_id:t.goal_id,source_revision:t.revision,arrive_by:new Date(arrival.value).toISOString()});
    })));
   }
  }),library);
  if(g.travel){
   const evidence=g.travel_evidence||{};travel.append(node("p",evidence.samples>=3?"Durata osservata: mediana "+evidence.median_minutes+" min, massimo recente "+evidence.conservative_minutes+" min ("+evidence.samples+" viaggi confermati).":"Tempi osservati insufficienti ("+(evidence.samples||0)+"/3).","muted"));
   const actual=input("Durata effettiva del viaggio (minuti)","number","");actual.min="1";actual.max="1440";
   travel.append(action("Registra viaggio effettuato",async()=>{const minutes=Number(actual.value);if(!Number.isInteger(minutes)||minutes<1||minutes>1440)throw Error("Indica la durata effettiva.");await call("v20_goal_travel_observe",{goal_id:g.id,expected_revision:g.revision,minutes,confirmed:true});await loadV20Goals()}),action("Rimuovi spostamento",()=>change("clear_travel")));
  }
  el.append(travel);
 }else if(g.travel){
  el.append(row("Dati dello spostamento conservati","Puoi rimuoverli anche dopo la chiusura",action("Rimuovi spostamento",()=>change("clear_travel"))));
 }
 const dependencies=g.dependencies||[],batchEditors=[];
 const receiptLabel=r=>r.delivery_verified?"Consegna verificata":r.group_member_delivery_observed?"Ricevuta da almeno un membro del gruppo":r.provider_accepted?"Accettata da WhatsApp · consegna non verificata":r.owner_reviewed?"Esito incerto preso in visione · non ripetere":"Esito non confermato · non ripetere";
 const reviewReceipt=r=>!r.provider_accepted&&!r.owner_reviewed&&r.request_id&&r.state==="unknown_no_retry"?action("Presa visione",async()=>{await call("v20_goal_dispatch_ack",{goal_id:g.id,expected_revision:g.revision,request_id:r.request_id,confirmed:true});await loadV20Goals()}):undefined;
 for(const receipt of g.share_receipts||[])el.append(row("Condivisione registrata",receiptLabel(receipt),reviewReceipt(receipt)));
 if(!terminal&&g.source_current&&g.state==="active"&&(g.project_chats||[]).length>0){
  const details=node("details"),out=node("div");details.append(node("summary","Condivisione fra chat"),node("p","Autorizza soltanto titolo e scadenza di un passo per una chat esatta del progetto. Anteprima privata, nessun invio.","muted"));
  const source=node("select"),target=node("select");
  for(const s of steps.filter(s=>s.source_id)){const opt=node("option",s.title);opt.value=s.id;source.append(opt);}
  for(const chat of g.project_chats){const opt=node("option",chat);opt.value=chat;target.append(opt);}
  details.append(source,target,action("Autorizza anteprima per 24 ore",async()=>{
   if(!source.value||!target.value)throw Error("Seleziona passo e chat.");
   if(!window.confirm("Autorizzare questa proiezione per la chat selezionata? Nessun messaggio sarà inviato."))return;
   const v=await call("v20_goal_disclosure_grant",{goal_id:g.id,expected_revision:g.revision,step_id:source.value,recipient:target.value,expires_ms:Date.now()+86_390_000,confirmed:true});
   out.replaceChildren(row(v.projection.title,v.projection.due_at||"Senza scadenza"));await loadV20Goals();
  }),out);
  for(const grant of g.disclosure_grants||[]){
   details.append(row((steps.find(s=>s.id===grant.step_id)?.title||"Passo")+" → "+grant.recipient,grant.active?"Anteprima autorizzata":"Autorizzazione non attiva",action("Revoca",async()=>{await call("v20_goal_disclosure_revoke",{goal_id:g.id,expected_revision:g.revision,step_id:grant.step_id,recipient:grant.recipient,confirmed:true});await loadV20Goals()})));
   if(grant.active)details.append(action("Verifica testo e invia",async()=>{const args={goal_id:g.id,expected_revision:g.revision,step_id:grant.step_id,recipient:grant.recipient};const v=await call("v20_goal_disclosure_preview",args);if(!window.confirm("Inviare a "+grant.recipient+" questo testo esatto?\n"+v.message))return;try{const r=await call("v20_goal_disclosure_send",{...args,message:v.message,confirmed:true},45000);notice(r.outcome?.state==="accepted"?"Condivisione accettata da WhatsApp.":"Esito non confermato: non ripetere.");}finally{await loadV20Goals()}}));
  }
  el.append(details);
 }
 const blocked=s=>dependencies.some(d=>d.step_id===s.id&&!steps.some(p=>p.id===d.requires&&p.reviewed));
 for(const s of steps){
  const label={clarify:"Definizione",review_work:"Impegno",follow_up_review:"Sollecito da valutare",deadline_review:"Scadenza"}[s.kind]||"Verifica";
  const waiting=blocked(s);
  const review=!s.reviewed&&!waiting&&g.source_current&&g.state==="active"?action("Verificato",()=>change("review_step",s.id)):undefined;
  el.append(row(s.title,label+(s.due_at?" · "+new Date(s.due_at).toLocaleString("it-IT"):"")+(s.reviewed?" · Verificato":waiting?" · In attesa dei prerequisiti":""),review));
  const receipt=(g.dispatch_receipts||[]).find(r=>r.step_id===s.id);
  const job=(g.follow_up_jobs||[]).find(j=>j.step_id===s.id);
  if(job?.state==="queued"&&!receipt){
   el.append(row("Sollecito programmato",new Date(job.not_before_ms).toLocaleString("it-IT")+" · valido fino alle "+new Date(job.expires_ms).toLocaleString("it-IT"),action("Annulla invio",async()=>{
    await call("v20_goal_follow_up_cancel",{goal_id:g.id,expected_revision:g.revision,step_id:s.id,confirmed:true});await loadV20Goals();
   })));
  }else if(receipt){
   el.append(row("Sollecito registrato",receiptLabel(receipt),reviewReceipt(receipt)));
  }else if(!terminal&&!waiting&&!s.reviewed&&g.source_current&&g.state==="active"&&g.follow_up_targets?.[s.id]){
   const recipient=g.follow_up_targets[s.id],editor=node("details"),message=node("textarea");
   message.maxLength=5000;message.placeholder="Scrivi il testo da inviare";
   editor.append(node("summary","Invia sollecito"),node("p","Destinatario esatto: "+recipient+" · richiesta delega attiva.","muted"),message,action("Conferma e invia",async()=>{
    const text=message.value.trim();if(!text)throw Error("Inserisci il testo.");
    if(!window.confirm("Inviare questo sollecito al destinatario indicato?"))return;
    try{const r=await call("v20_goal_follow_up_send",{goal_id:g.id,expected_revision:g.revision,step_id:s.id,recipient,message:text,confirmed:true},45000);notice(r.outcome?.state==="accepted"?"Sollecito accettato da WhatsApp.":"Esito non confermato. Non riprovare automaticamente.");}
    finally{await loadV20Goals()}
   }));
   if(g.scheduled_follow_up_enabled){
    const scheduleLabel=node("label","Programma invio"),schedule=node("input");schedule.type="datetime-local";scheduleLabel.append(schedule);
    batchEditors.push({step_id:s.id,recipient,message,schedule});
    editor.append(scheduleLabel,action("Programma",async()=>{
     const text=message.value.trim(),at=new Date(schedule.value).getTime(),now=Date.now();
     if(!text||!Number.isFinite(at)||at<now+60_000||at>now+7*86_400_000)throw Error("Inserisci testo e orario tra un minuto e sette giorni.");
     if(!window.confirm("Autorizzare l’invio di questo testo all’orario indicato?"))return;
     await call("v20_goal_follow_up_schedule",{goal_id:g.id,expected_revision:g.revision,step_id:s.id,recipient,message:text,not_before_ms:at,expires_ms:at+3_600_000,confirmed:true});await loadV20Goals();
    }));
   }
   if(job&&["cancelled","expired","blocked"].includes(job.state))editor.append(node("p",({cancelled:"Programmazione annullata",expired:"Programmazione scaduta",blocked:"Programmazione bloccata dai controlli"})[job.state],"muted"));
   el.append(editor);
  }
 }
 if(!terminal&&g.source_current&&g.state==="active"&&steps.filter(s=>!s.reviewed&&!blocked(s)).length>1){
  const review=node("details"),choices=[];review.append(node("summary","Verifica più passi"));
  for(const s of steps.filter(s=>!s.reviewed&&!blocked(s))){const label=node("label",s.title),box=node("input");box.type="checkbox";label.append(box);review.append(label);choices.push({id:s.id,box});}
  review.append(action("Conferma passi selezionati",async()=>{const ids=choices.filter(x=>x.box.checked).map(x=>x.id);if(!ids.length||ids.length>16)throw Error("Seleziona da 1 a 16 passi.");if(window.confirm("Confermi la verifica dei passi selezionati? Nessun invio esterno."))await change("review_batch",undefined,{step_ids:ids});}));el.append(review);
 }
 if(!terminal&&g.source_current&&g.state==="active"&&(g.executable_work||[]).length){
  const panel=node("details"),choices=[];panel.append(node("summary","Completa impegni nel progetto"),node("p","Aggiorna realmente gli impegni di tua responsabilità. Nessun messaggio esterno.","muted"));
  for(const s of steps.filter(s=>g.executable_work.includes(s.id))){const label=node("label",s.title),box=node("input");box.type="checkbox";label.append(box);panel.append(label);choices.push({id:s.id,box});}
  panel.append(action("Completa selezionati",async()=>{const ids=choices.filter(x=>x.box.checked).map(x=>x.id);if(!ids.length||ids.length>16)throw Error("Seleziona da 1 a 16 impegni.");if(window.confirm("Contrassegnare come conclusi gli impegni selezionati nel progetto?"))await change("execute_work_batch",undefined,{step_ids:ids});}));el.append(panel);
 }
 if(batchEditors.length>1)el.append(action("Programma insieme i solleciti compilati",async()=>{
  const now=Date.now(),actions=batchEditors.filter(e=>e.message.value?.trim()||e.schedule.value).map(e=>{
   const message=e.message.value.trim(),at=new Date(e.schedule.value).getTime();if(!message||!Number.isFinite(at)||at<now+60_000||at>now+7*86_400_000)throw Error("Completa testo e orario di ciascun sollecito.");
   return {step_id:e.step_id,recipient:e.recipient,message,not_before_ms:at,expires_ms:at+3600000};
  });
  if(actions.length<2||actions.length>8)throw Error("Compila da 2 a 8 solleciti indipendenti.");
  if(!window.confirm("Programmare tutti i "+actions.length+" solleciti?"))return;
  await call("v20_goal_follow_up_batch",{goal_id:g.id,expected_revision:g.revision,actions,confirmed:true});await loadV20Goals();
 }));
 if(!terminal&&g.source_current&&steps.length>1){
  const details=node("details"),summary=node("summary","Dipendenze tra passi");
  details.append(summary,node("p","Indica quale passo deve essere verificato prima di un altro.","muted"));
  for(const d of dependencies){
   const dependent=steps.find(s=>s.id===d.step_id),required=steps.find(s=>s.id===d.requires);
   details.append(row(dependent?.title||"Passo", "Prima: "+(required?.title||"Prerequisito"),action("Rimuovi",()=>change("set_dependencies",undefined,{dependencies:dependencies.filter(e=>e.step_id!==d.step_id||e.requires!==d.requires)}))));
  }
  const pick=caption=>{const label=node("label",caption),select=node("select");for(const s of steps){const opt=node("option",s.title);opt.value=s.id;select.append(opt)}label.append(select);details.append(label);return select;};
  const dependent=pick("Passo da sbloccare"),required=pick("Prerequisito");dependent.value=steps[0].id;required.value=steps[1].id;
  details.append(action("Aggiungi dipendenza",async()=>{
   if(!dependent.value||!required.value||dependent.value===required.value||dependencies.some(d=>d.step_id===dependent.value&&d.requires===required.value))throw Error("Scegli due passi distinti e una dipendenza nuova.");
   await change("set_dependencies",undefined,{dependencies:[...dependencies,{step_id:dependent.value,requires:required.value}]});
  }));el.append(details);
 }
 if(!terminal){
  controls.append(action("Aggiorna piano",()=>change("refresh_plan")),action(g.state==="active"?"Pausa":"Riprendi",()=>change(g.state==="active"?"pause":"resume")));
  if(g.source_current&&g.state==="active"&&done===steps.length)controls.append(action("Completa",()=>change("complete")));
  controls.append(action("Annulla",async()=>{if(window.confirm("Annullare questo obiettivo locale?"))await change("cancel")}));
 }
 el.append(controls);
 if(!terminal&&g.source_current){
  const scenario=node("div",null,"goal-scenario"),label=node("label","Se ritardo di"),hours=node("input"),output=node("div",null,"goal-result");
  hours.type="number";hours.min="0";hours.max="168";hours.step="1";hours.value="24";label.append(hours,node("span"," ore"));
  const run=action("Simula",async()=>{
   const delay=Number(hours.value);if(!Number.isInteger(delay)||delay<0||delay>168)throw Error("Indica da 0 a 168 ore.");
   const epoch=generation,local=v20GoalEpoch;
   const x=await call("v20_goal_inspect",{goal_id:g.id,expected_revision:g.revision,delay_hours:delay});
   if(!authenticated||epoch!==generation||local!==v20GoalEpoch)return;
   const s=x.scenario;output.replaceChildren(node("p",s.overdue_now+" già scaduti · "+s.newly_overdue+" ulteriori scadenze senza progressi · "+s.without_deadline+" senza data","muted"));
   for(const a of x.activity||[]){
    const section=node("div",null,"goal-project-activity");
    section.append(row(a.kind==="group"?"Gruppo del progetto":"Chat del progetto",a.observed_messages+" messaggi osservati · "+a.observed_other_senders+" mittenti esterni"+(a.sample_truncated?" · campione limitato":"")));
    const bins=a.activity_by_rolling_day||[];
    if(a.median_observed_turn_gap_ms!=null)section.append(node("p","Intervallo mediano osservato tra turni: "+Math.round(a.median_observed_turn_gap_ms/60000)+" min · non attribuisce risposte a persone.","muted"));
    if(bins.length) section.append(node("p","Ultimi 7 giorni (dal più recente): "+bins.map(d=>d.incoming+d.owner).join(" · ")+" messaggi nel campione","muted"));
    for(const step of a.linked_project_steps||[])section.append(row(step.title,step.reviewed?"Impegno verificato":"Impegno collegato al progetto"));
    if(a.kind==="group"&&a.chat_jid){const groupResult=node("div");section.append(action("Verifica gruppo",async()=>{const v=await call("v20_goal_group_snapshot",{goal_id:g.id,expected_revision:g.revision,group_jid:a.chat_jid});if(!authenticated||epoch!==generation||local!==v20GoalEpoch)return;groupResult.replaceChildren(node("p",v.verified?v.subject+" · "+v.members+" membri · "+v.admins+" amministratori":"Gruppo non verificabile","muted"))}),groupResult);}
    output.append(section);
   }
   for(const link of x.cross_chat_handoffs||[])output.append(row("Passaggio tra conversazioni",(steps.find(t=>t.id===link.prerequisite)?.title||"Prerequisito")+" → "+(steps.find(t=>t.id===link.dependent)?.title||"Passo")+" · "+(link.blocked?"In attesa":"Disponibile")));
   for(const option of s.alternative_schedules||[])output.append(row(option.strategy==="deadline_first"?"Prima le scadenze":"Prima i passi brevi",option.steps.length+" pianificabili · "+option.unscheduled+" senza stima o bloccati · "+option.missed_deadlines+" scadenze mancate"));
   for(const option of s.comparisons||[])output.append(row(option.delay_hours===0?"Ora":"Fra "+option.delay_hours+" ore",option.overdue_steps+" passi scaduti · "+option.ready_steps_with_due_or_inherited_deadline+" prerequisiti o passi urgenti"));
   if(s.blocked_by_dependencies>0)output.append(node("p",s.blocked_by_dependencies+" passi in attesa di prerequisiti","muted"));
   for(const step of s.impacted_steps||[])output.append(row(step.title,"Scadenza nello scenario"));
   if(s.travel){
    const t=s.travel,risk={within_estimate:"Arrivo compatibile con la stima",uncertain:"Arrivo incerto",late_even_best_case:"Ritardo anche nella stima minima"}[t.risk];
    output.append(row(risk||"Stima di viaggio",new Date(t.earliest_arrival_ms).toLocaleString("it-IT")+" – "+new Date(t.latest_arrival_ms).toLocaleString("it-IT")+" · stima manuale"));
   }
  });scenario.append(label,run,output);el.append(scenario);
  if(g.state==="active"){
   const effort=node("details"),summary=node("summary","Stime di lavoro e rischio scadenze");effort.append(summary);
   const forecast=g.effort_forecast||{};effort.append(node("p",forecast.critical_path_minutes==null?"Stime incomplete: durata non determinabile.":"Percorso critico minimo: "+forecast.critical_path_minutes+" min (attività indipendenti in parallelo).","muted"));
   for(const risk of forecast.deadline_risks||[]){if(risk.risk==="late_even_best_case")effort.append(row((g.steps||[]).find(x=>x.id===risk.step_id)?.title||"Passo","Ritardo anche nel caso ideale"));}
   for(const step of (g.steps||[]).filter(x=>!x.reviewed)){
    const input=node("input");input.type="number";input.min="5";input.max="10080";input.value=String(g.effort_minutes?.[step.id]??"");
    const label=node("label",step.title+" · minuti");label.append(input);
    effort.append(label,action("Salva stima",async()=>{const v=input.value===""?null:Number(input.value);if(v!==null&&(!Number.isInteger(v)||v<5||v>10080))throw Error("Indica da 5 a 10080 minuti.");await change("set_effort",step.id,{minutes:v})}));
   }
   el.append(effort);
   const cal=node("div",null,"goal-calendar-plan"),minutes=node("input"),days=node("input"),result=node("div",null,"goal-result");minutes.type=days.type="number";minutes.min="15";minutes.max="480";minutes.value="60";days.min="1";days.max="7";days.value="3";
   const durationLabel=node("label","Durata (minuti)"),horizonLabel=node("label","Orizzonte (giorni)");durationLabel.append(minutes);horizonLabel.append(days);
   const provider=node("select"),providerLabel=node("label","Calendari");for(const [id,title] of [["icloud","iCloud"],["google","Google"],["both","iCloud e Google"]]){const opt=node("option",title);opt.value=id;provider.append(opt)}provider.value="icloud";provider.ariaLabel="Calendari";providerLabel.append(provider);
   cal.append(durationLabel,horizonLabel,providerLabel,action("Cerca finestre in agenda",async()=>{
    const duration_minutes=Number(minutes.value),horizon_days=Number(days.value);if(!Number.isInteger(duration_minutes)||duration_minutes<15||duration_minutes>480||!Number.isInteger(horizon_days)||horizon_days<1||horizon_days>7)throw Error("Controlla durata e orizzonte.");
    const epoch=generation,local=v20GoalEpoch;const v=await call("v20_goal_calendar_plan",{goal_id:g.id,expected_revision:g.revision,duration_minutes,horizon_days,provider:provider.value,confirmed:true});
    if(!authenticated||epoch!==generation||local!==v20GoalEpoch)return;
    result.replaceChildren(node("p",v.verified?"Finestre nei calendari selezionati; nessun appuntamento creato.":"Disponibilità non verificabile: non presumere che sia libero.","muted"));
    for(const item of v.capacity_plan?.steps||[])result.append(row(steps.find(s=>s.id===item.step_id)?.title||"Passo",new Date(item.start_ms).toLocaleString("it-IT")+" – "+new Date(item.end_ms).toLocaleString("it-IT")+(item.deadline_missed?" · oltre scadenza":"")));
    if(v.capacity_plan?.unscheduled>0)result.append(node("p",v.capacity_plan.unscheduled+" passi non collocabili nelle finestre verificate.","muted"));
    for(const slot of v.slots||[])result.append(row(new Date(slot.start_ms).toLocaleString("it-IT"),new Date(slot.end_ms).toLocaleTimeString("it-IT")));
   }),result);el.append(cal);
  }
 }
 return el;
}
async function loadV20Goals({background=false}={}){
 if(background&&goalWorkspaceEditing()){ $("v20-goal-status").textContent="Aggiornamento automatico sospeso durante la modifica o la consultazione. Usa Aggiorna quando hai finito.";return; }
 const epoch=generation,local=++v20GoalEpoch;
 try{
  const [v,p]=await Promise.all([call("v20_goals_list",{offset:v20GoalOffset}),call("v18_projects")]);
  if(!authenticated||epoch!==generation||local!==v20GoalEpoch||(background&&goalWorkspaceEditing()))return;
  const picker=$("v20-goal-project"),selected=picker.value;picker.replaceChildren(benchmarkOption("","Nessun progetto"),...(p.projects||[]).map(x=>benchmarkOption(x.record_id,x.data.name)));picker.value=selected;
  const root=$("v20-goal-list");root.replaceChildren(...(v.goals||[]).map(goalCard));v20GoalDraftDirty=false;if(!v.goals?.length)root.append(node("p","Nessun obiettivo.","muted"));
  v20GoalNext=v.next_offset??null;$("v20-goals-prev").disabled=v20GoalOffset===0;$("v20-goals-next").disabled=v20GoalNext===null;
  $("v20-goal-status").textContent="Pianificazione · "+v.total+" obiettivi · invii solo con autorizzazione esplicita";
 }catch(e){if(epoch===generation&&local===v20GoalEpoch&&(!background||!goalWorkspaceEditing()))$("v20-goal-status").textContent=e.message;}
}
$("v20-goals-refresh").onclick=()=>manage($("v20-goals-refresh"),async()=>{if(v20GoalDraftDirty&&!window.confirm("Aggiornare i dati e scartare le modifiche non salvate?"))return;await loadV20Goals()});
$("v20-operations-refresh").onclick=()=>manage($("v20-operations-refresh"),async()=>{
 const epoch=generation;const v=await call("v20_operational_history",{});if(!authenticated||epoch!==generation)return;
 const box=$("v20-operations-list");box.replaceChildren();
 const rows=v.events||[];box.append(node("p",rows.length+" eventi persistiti · "+(v.crash_tail_not_guaranteed?"Gli ultimi eventi prima di un arresto potrebbero non essere persistiti.":""),"muted"));
 for(const e of rows)box.append(row(e.component+" / "+e.event+" · "+e.code,new Date(e.at).toLocaleString("it-IT")+" · "+e.level+" · "+e.elapsed_ms+" ms · "+e.count));
});
$("v20-goals-prev").onclick=()=>manage($("v20-goals-prev"),async()=>{v20GoalOffset=Math.max(0,v20GoalOffset-10);await loadV20Goals()});
$("v20-goals-next").onclick=()=>manage($("v20-goals-next"),async()=>{if(v20GoalNext===null)return;v20GoalOffset=v20GoalNext;await loadV20Goals()});
submit("v20-goal-form",async()=>{
 const objective=$("v20-goal-objective").value.trim(),project_id=$("v20-goal-project").value||null;
 const signature=JSON.stringify([objective,project_id]);
 if(!v20GoalRequest||v20GoalRequest.signature!==signature)v20GoalRequest={signature,id:crypto.randomUUID()};
 await call("v20_goal_create",{goal_id:v20GoalRequest.id,objective,project_id,confirmed:true});
 v20GoalRequest=null;v20GoalOffset=0;$("v20-goal-form").reset();await loadV20Goals();notice("Piano creato.");
});
let eventStream=null,eventHealthy=false,eventTimer=0,eventTopics=new Set();
function stopEvents(){if(eventStream)eventStream.close();eventStream=null;eventHealthy=false;clearTimeout(eventTimer);eventTimer=0;eventTopics.clear()}
function startEvents(){
  if(!authenticated||document.hidden||eventStream||typeof EventSource==="undefined")return;
  const stream=new EventSource("/api/events?origin="+encodeURIComponent(window.location.origin));
  eventStream=stream;stream.onopen=()=>{if(eventStream===stream)eventHealthy=true};
  stream.onerror=()=>{if(eventStream===stream)eventHealthy=false};
  stream.addEventListener("invalidate",e=>{
    if(eventStream!==stream||!authenticated)return;eventHealthy=true;eventTopics.add(e.data);
    if(eventTimer)return;
    eventTimer=setTimeout(()=>{eventTimer=0;const topics=new Set(eventTopics);eventTopics.clear();
      if(!authenticated||document.hidden)return;
      if(topics.has("incoming")||topics.has("snapshot")||topics.has("connection"))refreshIncoming().catch(()=>{});
      if(topics.has("calls")||topics.has("incoming")||topics.has("snapshot"))refreshLive().catch(()=>{});
      if([...topics].some(t=>t!=="calls"&&t!=="incoming")){refresh().catch(()=>{});refreshToday().catch(()=>{});}
    },300);
  });
}
setInterval(()=>{
  if(!authenticated||$("app").hidden||document.hidden)return;
  startEvents();
  if(!eventHealthy)refreshIncoming().catch(()=>{});
  if(!voiceContextVisible())return;
  if(!$("voice-page").hidden&&!eventHealthy){refreshLive().catch(e=>{$("voice-live-sync").textContent="Aggiornamento non disponibile · "+e.message});}
  if(connectionSettingsVisible()&&Date.now()-lastPairRefresh>4000){lastPairRefresh=Date.now();refreshPair().catch(e=>voiceNotice(e.message));}
},1200);

async function openNotificationRoute(){if(!authenticated)return;const route=window.location.hash.slice(1);if(route==="voice"){showPage("voice");showVoiceTab("calls");await refreshVoice(true)}else if(route==="memory"){showPage("memory");await loadMemory()}else if(route==="native-notices"){showPage("settings");await showSettingsArea("links");$("native-notices").open=true}else{showPage("today");await refreshToday()}}
window.addEventListener("hashchange",()=>{if(authenticated)openNotificationRoute().catch(e=>notice(e.message))});
let passwordConfigured=null,setupSession=false;
let enrollmentCode=/^#setup=([A-Za-z0-9_-]{43})$/.exec(window.location.hash)?.[1]||"";
if(enrollmentCode)history.replaceState(null,"",window.location.pathname+window.location.search);
function renderLoginMode(configured,session=false,passkeyCount=0,passkeysEnabled=false){
  const usable=configured&&passkeysEnabled&&passkeyCount>0&&passkeySupported();
  $("passkey-login").disabled=!usable;
  $("passkey-recover").disabled=!usable;
  $("passkey-login-status").textContent=!configured?"Disponibile dopo la prima configurazione.":!passkeySupported()?"Questo browser non supporta le passkey.":!passkeysEnabled?"Passkey non ancora abilitate sul server.":passkeyCount===0?"Nessuna passkey registrata. Configurala in Impostazioni → Accesso.":"Usa la passkey salvata sul dispositivo.";
  $("recovery-toggle").disabled=!configured;
  passwordConfigured=configured;setupSession=session;
  if(!configured){$("recovery-panel").hidden=true;$("recovery-toggle").setAttribute("aria-expanded","false")}
  if(configured)enrollmentCode="";
  const requireCode=!configured&&!session&&!enrollmentCode;
  $("bootstrap-field").hidden=!requireCode;$("access").required=requireCode;
  $("login-password").autocomplete=configured?"current-password":"new-password";
  $("login-password").minLength=configured?0:4;
  $("login-intro").textContent=configured?"Il tuo spazio privato.":"Primo accesso: crea la tua password personale.";
  $("login-submit").textContent=configured?"Accedi":"Crea password e accedi";
  $("login-note").textContent=configured?"L’accesso rimane valido per 30 giorni su questo dispositivo.":requireCode?"Apri il link di attivazione personale oppure inserisci il codice di attivazione.":"Scegli almeno 4 caratteri, anche un PIN. I PIN funzionano sul dispositivo attivato.";
}
async function refreshLoginMode(){const epoch=generation;try{const d=await call("account_status");if(epoch===generation)renderLoginMode(d.password_configured===true,d.authenticated===true,d.passkey_count||0,d.passkeys_enabled===true)}catch(e){if(epoch===generation){$("login-intro").textContent="Impossibile verificare l’accesso. Riprova.";}}}
async function enterSession(){
  const s=await call("session_status");authenticated=true;updatePrivacyShield();startEvents();$("login").hidden=true;$("app").hidden=$("logout").hidden=$("nav-search").hidden=false;forgetOldAccess();
  showPage("today"); const results=await Promise.allSettled([refresh(),openNotificationRoute(),loadV18Release()]); const errors=results.filter(r=>r.status==="rejected").map(r=>r.reason?.message||"Dati non disponibili"); if(errors.length)notice("Accesso riuscito. Alcuni dati non sono disponibili: "+errors.join(" · "));
  return s;
}
async function signIn(password,access=""){
  generation++;
  $("blind-review").replaceChildren();
  if(passwordConfigured===null){await refreshLoginMode();if(passwordConfigured===null)throw Error("Accesso non disponibile. Riprova.");}
  if(passwordConfigured){await call("session_login",{password},20000)}
  else{const code=enrollmentCode||access||oldAccess();if(!setupSession&&!code)throw Error("Apri il link di attivazione personale o inserisci il codice.");await call("account_setup",{password},20000,code);enrollmentCode="";passwordConfigured=true;forgetOldAccess()}
  $("access").value=$("login-password").value="";await enterSession();
}
$("recovery-toggle").onclick=()=>{
  const visible=$("recovery-panel").hidden;
  $("recovery-panel").hidden=!visible;
  $("recovery-toggle").setAttribute("aria-expanded",String(visible));
  if(visible)$("recovery-code").focus();
};
function recoveryPassword(){
  const password=$("recovery-password").value;
  if(password!==$("recovery-confirm").value)throw Error("Le password non coincidono.");
  if(password.length<4||password.length>256)throw Error("Usa almeno 4 caratteri.");
  return password;
}
async function finishRecovery(){
  $("recovery-code").value=$("recovery-password").value=$("recovery-confirm").value="";
  $("recovery-panel").hidden=true;$("recovery-toggle").setAttribute("aria-expanded","false");
  await enterSession();notice("Accesso recuperato. Controlla le passkey e salva una nuova chiave di recupero in Impostazioni → Accesso.");
}
submit("recovery-form",async()=>{
  const code=$("recovery-code").value.trim(),password=recoveryPassword();
  if(!/^[A-Za-z0-9_-]{43}$/.test(code))throw Error("Inserisci la chiave di recupero già salvata, oppure usa la passkey.");
  await call("account_recover",{password},20000,code);
  await finishRecovery();
});
$("passkey-recover").onclick=()=>manage($("passkey-recover"),async()=>{
  const password=recoveryPassword();
  if(!passkeySupported())throw Error("Passkey non disponibile in questo browser");
  const challenge=await call("passkey_recover_begin");
  const c=await navigator.credentials.get(passkeyOptions(challenge.options,false));
  await call("passkey_recover_finish",{password,challenge_id:challenge.challenge_id,credential:passkeyWire(c,false)},20000);
  await finishRecovery();
});
function clearRecoveryKey(){
  $("recovery-key-value").value="";$("recovery-key-result").hidden=true;$("recovery-key-password").value="";
}
$("recovery-key-hide").onclick=clearRecoveryKey;
submit("recovery-key-form",async()=>{
  const password=$("recovery-key-password").value;
  clearRecoveryKey();
  const result=await call("recovery_key_issue",{password},20000);
  if(!/^[A-Za-z0-9_-]{43}$/.test(result.recovery_key||""))throw Error("Chiave non disponibile");
  $("recovery-key-value").value=result.recovery_key;$("recovery-key-result").hidden=false;
  $("recovery-key-status").textContent="Chiave di recupero attiva. Salvala: non sarà mostrata di nuovo.";
});
// WebAuthn wire data uses base64url; only public credential responses leave the browser.
function passkeySupported(){return window.isSecureContext&&typeof PublicKeyCredential!=="undefined"&&!!navigator.credentials}
function passkeyDecode(s){const base=s.replace(/-/g,"+").replace(/_/g,"/");return Uint8Array.from(atob(base.padEnd(Math.ceil(base.length/4)*4,"=")),c=>c.charCodeAt(0))}
function passkeyEncode(value){const bytes=new Uint8Array(value);let str="";for(let i=0;i<bytes.length;i++)str+=String.fromCharCode(bytes[i]);return btoa(str).replace(/\+/g,"-").replace(/\//g,"_").replace(/=+$/,"")}
function passkeyOptions(options,registration){
  const pk=JSON.parse(JSON.stringify(options.publicKey));
  pk.challenge=passkeyDecode(pk.challenge);
  if(registration){pk.user.id=passkeyDecode(pk.user.id);if(pk.excludeCredentials)pk.excludeCredentials=pk.excludeCredentials.map(c=>({...c,id:passkeyDecode(c.id)}))}
  else if(pk.allowCredentials)pk.allowCredentials=pk.allowCredentials.map(c=>({...c,id:passkeyDecode(c.id)}));
  return {publicKey:pk};
}
function passkeyWire(c,registration){
  if(!c||!c.response)throw Error("Verifica annullata");
  const response={clientDataJSON:passkeyEncode(c.response.clientDataJSON)};
  if(registration){response.attestationObject=passkeyEncode(c.response.attestationObject);response.transports=c.response.getTransports?.()||[]}
  else{response.authenticatorData=passkeyEncode(c.response.authenticatorData);response.signature=passkeyEncode(c.response.signature);response.userHandle=c.response.userHandle?passkeyEncode(c.response.userHandle):null}
  return {id:c.id,rawId:passkeyEncode(c.rawId),type:c.type,response,extensions:c.getClientExtensionResults()};
}
$("passkey-login").onclick=()=>manage($("passkey-login"),async()=>{
  if(!passkeySupported())throw Error("Passkey non disponibile in questo browser");
  const challenge=await call("passkey_login_begin");
  const c=await navigator.credentials.get(passkeyOptions(challenge.options,false));
  await call("passkey_login_finish",{challenge_id:challenge.challenge_id,credential:passkeyWire(c,false)});
  $("login-password").value="";await enterSession();
});
submit("passkey-register-form",async()=>{
  if(!passkeySupported())throw Error("Passkey non disponibile in questo browser");
  const password=$("passkey-current-password").value;
  $("passkey-current-password").value="";
  const challenge=await call("passkey_register_begin",{password},20000);
  const c=await navigator.credentials.create(passkeyOptions(challenge.options,true));
  await call("passkey_register_finish",{challenge_id:challenge.challenge_id,credential:passkeyWire(c,true)});
  await loadAccountSettings();notice("Passkey registrata.");
});
async function loadAccountSettings(){
  const epoch=generation;const d=await call("account_status");if(epoch!==generation||!authenticated)return;
  const configured=d.password_configured===true;
  $("passkey-settings").hidden=false;
  $("passkey-register-form").hidden=!(configured&&d.passkeys_enabled===true&&passkeySupported());
  $("passkey-status").textContent=!configured?"Imposta prima una password.":!passkeySupported()?"Il browser non supporta WebAuthn.":d.passkeys_enabled!==true?"Passkey non ancora abilitate sul server. Puoi continuare a usare la password.":`Passkey registrate: ${d.passkey_count||0}. Puoi usarle per recuperare un PIN dimenticato.`;
  $("current-password-field").hidden=!configured;$("current-password").required=configured;
  $("recovery-key-form").hidden=!configured;
  $("recovery-key-status").textContent=d.recovery_key_configured===true?"Chiave di recupero attiva. Puoi sostituirla se l’hai persa.":"Nessuna chiave di recupero attiva. Creane una e salvala.";
  $("account-status").textContent=configured?"Password personale attiva.":"Imposta una password personale. Non sarà più necessario usare la chiave Railway.";
  $("account-save").textContent=configured?"Cambia password":"Crea password";
}
submit("account-form",async()=>{
  const password=$("new-password").value;if(password!==$("confirm-password").value)throw Error("Le password non coincidono.");
  if(password.length<4)throw Error("Usa almeno 4 caratteri.");
  const d=await call("account_status");
  await call(d.password_configured?"account_change":"account_setup",{password,current_password:$("current-password").value},20000);
  $("current-password").value=$("new-password").value=$("confirm-password").value="";
  stopEvents();startEvents();await loadAccountSettings();notice("Password salvata. Le altre sessioni, le passkey e la precedente chiave di recupero sono state revocate.");
});
async function restoreSession(){
  const attempt=generation;
  try{const d=await call("session_status");if(attempt!==generation)return;if(d.password_configured!==true){renderLoginMode(false,true);return}await enterSession()}
  catch(error){if(attempt!==generation)return;if(error.status!==401)notice(error.message);await refreshLoginMode()}
}
function updatePrivacyShield(){
  const enabled=$("privacy-shield").checked;
  document.documentElement.classList.toggle("privacy-shield-active",authenticated&&enabled&&(document.hidden||!document.hasFocus()));
  $("lock-app").hidden=!authenticated;
}
try{$("privacy-shield").checked=localStorage.getItem("bea_privacy_shield")!=="off"}catch{}
$("privacy-shield").onchange=()=>{try{localStorage.setItem("bea_privacy_shield",$("privacy-shield").checked?"on":"off")}catch{}updatePrivacyShield()};
$("lock-app").onclick=()=>manage($("lock-app"),async()=>{await call("session_logout");clearSession();notice("Bea bloccata. Accedi nuovamente.");});
window.addEventListener("blur",updatePrivacyShield);window.addEventListener("focus",updatePrivacyShield);document.addEventListener("visibilitychange",updatePrivacyShield);
restoreSession().finally(updatePrivacyShield);
setInterval(()=>{if(authenticated&&!$("app").hidden&&!document.hidden){refresh().catch(e=>notice(e.message));refreshToday().catch(e=>notice(e.message));refreshIncoming().catch(()=>{});refreshLive().catch(()=>{});}},30000);
document.addEventListener("visibilitychange",()=>{if(document.hidden){stopEvents();return}if(authenticated&&!$("app").hidden){startEvents();refresh().catch(e=>notice(e.message));refreshToday().catch(()=>{});refreshIncoming().catch(()=>{});refreshLive().catch(()=>{});}});

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/sw.js").catch(() => {});
}

let v18ReleaseRequest=0;
function resetV18Release(){v18ReleaseRequest++;$("v18-release-panel").open=false;$("v18-release-state").textContent="Verifica versione del backend…";$("v18-release-features").replaceChildren();}
async function loadV18Release(){
 const epoch=generation,seq=++v18ReleaseRequest;
 const panel=$("v18-release-panel"),status=$("v18-release-state"),root=$("v18-release-features");
 status.textContent="Verifica versione del backend…";root.replaceChildren();
 try{
  const v=await call("v18_release_status");
  if(epoch!==generation||seq!==v18ReleaseRequest||!authenticated)return;
  if(v.api_version!==18){status.textContent="Interfaccia V18 · backend non compatibile. Le funzioni V18 non sono verificate.";panel.open=true;return;}
  status.textContent="Interfaccia V18 · backend V18 · "+(v.release_ready===true?"qualificato":"sviluppo, qualificazione in corso")+".";
  for(const [name,value] of [["Credenziali",v.vault_ready?"Archivio cifrato disponibile":"Archivio da configurare"],["Budget",v.budget_configured?"Configurato":"Non configurato"],["Memorie",v.memory_free_only?"Solo provider gratuiti":"Percorso Gemini"],["Comandi self-chat",v.self_chat_enabled?"Attivi":"Disattivati"],["Calendario iCloud",v.icloud_verified?"Disponibilità verificata":"Da configurare o verificare"],["Iniziative","Solo proposte, nessun invio autonomo"],["Benchmark",v.benchmark_cases+" casi sintetici disponibili"]]){
   const line=node("p");line.append(node("strong",name+": "),document.createTextNode(value));root.append(line);
  }
  root.append(node("p","La presenza di una funzione non certifica i test live o la disponibilità in produzione.","muted"));
 }catch(e){if(epoch!==generation||seq!==v18ReleaseRequest||!authenticated)return;status.textContent="Interfaccia V18 · backend non verificato o precedente. Nessuna nuova funzionalità è certificata.";panel.open=true;}
}
$("v18-release-refresh").onclick=()=>manage($("v18-release-refresh"),loadV18Release);
