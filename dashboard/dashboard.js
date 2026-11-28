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
const labels = {sent:"Inviato",queued:"In coda",analyzing:"In elaborazione",dispatching:"Invio in corso",unknown_no_retry:"Invio da verificare",exception:"Errore",expired:"Scaduto",superseded:"Superato da un messaggio successivo",covered:"Gestito nella stessa risposta",handled_outgoing:"Già risposto",media_failed:"Media non elaborato",media_ready:"Media analizzato",cancelled_policy_changed:"Interrotto da impostazioni",stale:"Contesto cambiato",no_reply:"Nessuna risposta necessaria",needs_owner:"Serve la tua decisione",blocked:"Fuori dalle autorizzazioni"};
const label = value => labels[value] || value || "—";
let authenticated = false;
function oldAccess(){try{return sessionStorage.getItem("copilot_access")||""}catch{return ""}}
function forgetOldAccess(){try{sessionStorage.removeItem("copilot_access")}catch{}}
let selected, state, generation = 0, currentTab="activity", refreshing=false, renderingIssues=false;
function notice(text) { $("notice").hidden = !text; $("notice").textContent = text || ""; }
function clearSession() {
  resetVoice();
  generation++; authenticated = false; selected = state = null; forgetOldAccess();
  $("access").value = "";
  for (const id of ["contacts","results","issues","events","history-results","metrics","system-metrics"]) $(id).replaceChildren();
  for (const id of ["name","scope","memory","source","example","history-query","before"]) $(id).value="";
  $("connection").hidden=true; $("empty-chat").hidden=false; $("issues-panel").hidden=true; $("show-issues").setAttribute("aria-expanded","false");
  $("app").hidden = $("details").hidden = $("logout").hidden = true; $("login").hidden = false;
}
async function call(action, extra = {}, timeout = 30000, access = "") {
  const version = generation;
  const headers={"Content-Type":"application/json"};
  if(access)headers.Authorization="Bearer "+access;
  const r = await fetch(endpoint, {method:"POST", headers, credentials:"same-origin", cache:"no-store",
    body:JSON.stringify({action,...extra}), signal:AbortSignal.timeout(timeout)});
  if (version !== generation) throw new Error("Sessione terminata");
  if (r.status === 401) { if(action!=="session_login")clearSession(); throw new Error(action==="session_login"?"Chiave di accesso non valida.":"Sessione scaduta. Accedi nuovamente."); }
  const data = await r.json();
  if (!r.ok) throw new Error(data.error || "Operazione non disponibile.");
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
function contactButton(c) {
  const b=node("button",null,"contact");b.type="button";
  if(selected?.jid===c.jid) {b.classList.add("selected");b.setAttribute("aria-current","true");}
  const name=c.name||"Contatto", avatar=node("span",name.trim().split(/\s+/).slice(0,2).map(s=>s[0]?.toUpperCase()).join("")||"C","avatar");
  avatar.setAttribute("aria-hidden","true");
  const active=c.mode==="automatic"&&!c.paused&&!state?.paused;
  const trouble=["unknown_no_retry","exception","media_failed","expired","needs_owner","blocked"].includes(c.latest?.state);
  const info=node("div");info.append(node("strong",name),node("small",trouble?label(c.latest.state):active?"Automatica":c.mode?"In pausa o manuale":"Da configurare"));
  b.append(avatar,info,node("span",null,"dot "+(trouble?"warn":active?"good":"")));
  b.onclick=()=>manage(b,()=>choose(c));return b;
}
function showStatus(d) {
  state=d;
  if(selected){const latest=d.contacts.find(c=>c.jid===selected.jid);if(latest){Object.assign(selected,latest);showChatState();}}
  $("app").hidden=$("logout").hidden=$("connection").hidden=false;$("login").hidden=true;
  $("updated").textContent="Aggiornato "+fmt(Date.now()/1000);
  $("connection").textContent=d.whatsapp?"WhatsApp connesso":"WhatsApp offline";
  $("connection").className="connection "+(d.whatsapp?"good":"warn");
  $("pause").textContent=d.paused?"Riprendi automazione":"Pausa automazione";
  const active=d.contacts.filter(c=>c.mode==="automatic"&&!c.paused).length;
  $("metrics").replaceChildren(metric("Automazione",d.paused?"In pausa":"Attiva",d.paused?"warn":"good"),metric("Chat automatiche",String(d.paused?0:active),""));
  $("issue-count").textContent=String(d.issues?.length||0);$("issue-count").className=d.issues?.length?"warn":"";
  $("chat-count").textContent=String(d.contacts.length);
  const gemini=d.gemini,backup=d.backup;
  $("system-state").textContent=(!d.whatsapp||gemini?.ok===false||backup?.ok===false)?"Da verificare":"";
  $("system-metrics").replaceChildren(metric("WhatsApp",d.whatsapp?"Connesso":"Disconnesso",d.whatsapp?"good":"warn"),metric("Gemini",gemini?(gemini.ok?"Ultimo test OK":"Errore"):"Non verificato",gemini?.ok?"good":"warn"),metric("Backup",backup?(backup.ok?fmt(backup.at):"Errore"):"Non verificato",backup?.ok?"good":"warn"));
  if(!d.whatsapp)notice("WhatsApp è disconnesso. Le risposte automatiche potrebbero non partire.");
  const sorted=[...d.contacts].sort((a,b)=>(b.latest?.at||0)-(a.latest?.at||0));
  $("contacts").replaceChildren(...sorted.map(contactButton));
  if(!sorted.length)$("contacts").append(node("p","Cerca un contatto per iniziare.","muted"));
}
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
  const reason = reasons[last?.reason] || last?.reason;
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
      steps.append(node("li", label(step.state) + " · " + fmt(step.at) + elapsed));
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
  try{showStatus(await call("status"));if(!$("issues-panel").hidden)await loadIssues();if(selected&&currentTab==="activity")await events();}
  finally{refreshing=false;}
}
async function choose(c) {
  selected=c;
  $("details").hidden=false; $("empty-chat").hidden=true;
  $("detail-title").textContent=c.name||"Contatto";showChatState();showTab(c.mode?"activity":"settings");
  $("contacts").querySelectorAll(".contact").forEach(b=>b.classList.remove("selected"));
  if(state)showStatus(state);
  $("scope").value=c.scope || "";
  $("media").checked=!!c.media;
  $("example").value="";
  $("history-results").replaceChildren();
  $("events").replaceChildren();
  if(window.matchMedia("(max-width:720px)").matches)$("details").scrollIntoView({block:"start"});
  $("agent-prefs").hidden=true;
  const prefs = await call("agent_preferences",{jid:c.jid});
  if (selected !== c) return;
  $("memory").value=prefs.memory?.text || ""; $("source").value=prefs.memory?.source || "";
  $("expressive").checked=prefs.expressive; c.test=prefs.test; $("agent-prefs").hidden=false;
  await events();
}
async function events() {
  const c = selected;
  const list = await call("reply_feed", {jid:c.jid});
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
  $(id).onsubmit=e=>{e.preventDefault(); manage(e.submitter,callback);};
}
submit("login-form",async()=>{
  await signIn($("access").value.trim());
});
$("logout").onclick=()=>manage($("logout"),async()=>{await call("session_logout");clearSession();notice("");});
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
    return contactButton({...c,name:c.name||"Contatto •"+x.chat_jid.split("@")[0].slice(-4)});
  }));
  if (!unique.length) $("results").append(node("p","Nessun contatto trovato.","muted"));
});
submit("settings",async()=>{
  const c=selected;
  if (!$("scope").value.trim()) throw new Error("Indica l’ambito delle risposte.");
  await call("settings",{jid:c.jid,media:$("media").checked,changes:{mode:"automatic",paused:false,scope:$("scope").value,allow_freeform:true,confirmed_by_user:true}});
  await refresh();showTab("activity");await events();notice("Impostazioni salvate per "+c.name+".");
});
$("pause-chat").onclick=()=>manage($("pause-chat"),async()=>{await call("settings",{jid:selected.jid,changes:{paused:true}});await refresh();});
submit("agent-prefs",async()=>{await call("save_agent_preferences",{jid:selected.jid,memory:$("memory").value,source:$("source").value,expressive:$("expressive").checked});notice("Preferenze salvate.");});
$("start-test").onclick=()=>manage($("start-test"),async()=>{const c=selected;await call("start_test",{jid:c.jid});await choose(c);});
submit("style",async()=>{await call("style",{jid:selected.jid,example:$("example").value});notice("Esempio salvato.");});
submit("history",async()=>{
  const c=selected, before=$("before").value;
  const list=await call("history",{jid:c.jid,query:$("history-query").value,before:before||null});
  if (selected!==c) return;
  $("history-results").replaceChildren(...list.map(m=>row(m.content||("["+m.media_type+"]"),
    new Date(m.timestamp).toLocaleString("it-IT",{timeZone:"Europe/Rome"})+(m.is_from_me?" · Tu":"")+" · ID "+m.id)));
  if (!list.length) $("history-results").append(node("p","Nessun risultato sincronizzato.","muted"));
});
$("probe").onclick=()=>manage($("probe"),async()=>{const r=await call("probe");await refresh();notice(r.ok?"Gemini ha risposto.":r.error||"Verifica già in corso.");});
$("backup").onclick=()=>manage($("backup"),async()=>{const r=await call("backup",{},90000);await refresh();notice(r.ok?"Backup verificato: "+r.databases+" database.":r.error||"Backup già in corso.");});

let voiceSettings=null, voiceView="calls", voiceBusy=false, voiceLoading=false, pairLoading=false, qrUrl=null, voicePending=null, voiceChosen=null;
const voiceLabels={queued:"In coda",initializing:"Connessione",dialing:"Chiamata in avvio",ringing:"Squilla",connected:"In corso",completed:"Completata",ended:"Terminata",failed:"Errore",no_answer:"Nessuna risposta",rejected:"Rifiutata",cancelled:"Interrotta",unknown_no_retry:"Esito incerto"};
const voiceActive=new Set(["queued","initializing","dialing","ringing","connected"]);
const voiceReady=s=>!!(s?.enabled&&s?.paired&&s?.worker_installed&&s?.gemini?.ok);
const failureLabel=r=>({oom_kill:"Memoria insufficiente",voip_stack_error:"Stack VoIP non pronto",model_unavailable:"Modello Live non disponibile",setup_rejected:"Setup Gemini rifiutato",auth_denied:"Accesso Gemini negato",quota:"Quota Gemini esaurita",audio_timeout:"Nessun audio ricevuto",requires_qr:"Sessione scaduta",timeout:"Tempo di avvio scaduto",worker_killed:"Worker terminato"}[r]||r||"Da verificare");
const voiceMinutes=sec=>new Intl.NumberFormat("it-IT",{maximumFractionDigits:1}).format((sec||0)/60)+" min";
function voiceNotice(text){$("voice-message").textContent=text||"";$("voice-message").hidden=!text}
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
  clearQr();voiceSettings=null;voicePending=null;voiceChosen=null;voiceBusy=false;
  for(const id of ["voice-recipient","voice-objective","voice-instructions"])$(id).value="";
  $("voice-confirm").checked=false;
  for(const id of ["voice-candidates","voice-history","voice-connections","voice-usage"])$(id).replaceChildren();
  $("voice-pair-status").textContent="";voiceNotice("");
  showPage("messages");
}
function showPage(name){
  const messages=name==="messages";
  $("messages-page").hidden=!messages;$("voice-page").hidden=messages;
  for(const n of ["messages","voice"]){$("nav-"+n).classList.toggle("active",name===n);$("nav-"+n).setAttribute("aria-pressed",String(name===n))}
}
function showVoiceTab(tab){
  voiceView=tab;
  for(const n of ["calls","agent","connection","budget"]){
    $("voice-"+n).hidden=n!==tab;
    $("voice-tab-"+n).classList.toggle("active",n===tab);
    $("voice-tab-"+n).setAttribute("aria-pressed",String(n===tab));
  }
  if(tab!=="connection")clearQr();
}
function renderVoiceSettings(s,fill){
  voiceSettings=s;
  $("voice-state").textContent=voiceReady(s)?"Chiamate abilitate":s.paired&&s.gemini?.ok?"Pronto · in pausa":s.saved_auth?"WhatsApp collegato · "+(s.pairing_active?"verifica in corso":"motore da verificare"):"Da collegare";
  $("voice-state").className="voice-state "+(voiceReady(s)?"good":"");
  $("voice-enabled").checked=!!s.enabled;
  $("voice-enabled").disabled=!s.enabled&&!(s.paired&&s.worker_installed&&s.gemini?.ok);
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
function renderCalls(calls){
  const parent=$("voice-history");
  const items=calls.map(c=>{
    const item=node("article",null,"voice-record"),top=node("div",null,"voice-record-top"),meta=node("div");
    const contact=state?.contacts?.find(x=>x.jid===c.recipient);
    meta.append(node("strong",contact?.name||"Contatto •"+String(c.recipient||"").split("@")[0].slice(-4)),node("small",fmt(c.created)));
    const status=node("span",voiceLabels[c.state]||c.state,"voice-record-state"+(c.state==="completed"?" good":""));
    top.append(meta,status);item.append(top,node("p",c.objective||""));
    if(c.summary)item.append(node("p",c.summary,"voice-summary"));
    for(const proposal of c.proposed_actions||[]){
      const box=node("div",null,"attachment");box.append(node("strong","Proposta per ChatGPT · non eseguita"),node("p",proposal.title),node("small",[proposal.details,proposal.start,proposal.end,(proposal.participants||[]).join(", ")].filter(Boolean).join(" · ")));item.append(box);
    }
    if(voiceActive.has(c.state)){
      item.append(action("Interrompi chiamata",async()=>{await voiceCall("voice_end",{call_id:c.id});await refreshVoice(false)}));
    }else if(c.state==="unknown_no_retry")item.append(node("small","Non richiamare senza verificare l’esito.","warn"));
    return item;
  });
  parent.replaceChildren(...items);
  if(calls.some(c=>voiceActive.has(c.state)))$("voice-dial").disabled=true;
  if(!items.length){const empty=node("div",null,"voice-empty");empty.append(node("h3","Nessuna chiamata"),node("p","Gli esiti delle chiamate compariranno qui.","muted"));parent.append(empty)}
}
async function refreshVoice(fill=false){
  if(voiceLoading)return;
  voiceLoading=true;
  try{
    const d=await voiceCall("voice_overview");
    if($("voice-page").hidden||!authenticated)return;
    renderVoiceSettings(d.settings,fill||!voiceSettings);renderCalls(d.calls);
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
    parent.append(action((c.name||c.whatsapp_name||"Contatto")+" · •"+c.chat_jid.split("@")[0].slice(-4),()=>selectCandidate(c)));
  }
}
function renderPair(d){
  if($("voice-page").hidden||voiceView!=="connection")return;
  $("voice-pair").disabled=d.pairing||d.paired||voiceSettings?.gemini?.status==="checking";
  $("voice-pair-status").textContent=d.paired?"Motore VoIP verificato.":d.pairing?(d.saved_auth?"Sessione salvata; verifica del motore: "+(d.stage||"avvio"):"In attesa di scansione."):d.failed?(d.saved_auth?"WhatsApp collegato. Motore: "+failureLabel(d.reason):"Abbinamento non riuscito. Genera un nuovo QR."):"";
  clearQr();
  if(d.qr&&d.pairing&&!d.paired){
    qrUrl=URL.createObjectURL(new Blob([Uint8Array.from(atob(d.qr),x=>x.charCodeAt(0))],{type:"image/png"}));
    $("voice-qr").src=qrUrl;$("voice-qr-area").hidden=false;
  }
}
async function refreshPair(){
  if(pairLoading||voiceView!=="connection"||$("voice-page").hidden||!authenticated)return;
  pairLoading=true;
  try{
    const d=await voiceCall("voice_pair_status");
    renderPair(d);
    await refreshVoice(false);
  }finally{pairLoading=false}
}
$("nav-messages").onclick=()=>{showPage("messages");clearQr()};
$("nav-voice").onclick=()=>manage($("nav-voice"),async()=>{showPage("voice");await refreshVoice(true);if(voiceView==="connection")await refreshPair()});
for(const tab of ["calls","agent","connection","budget"]){
  $("voice-tab-"+tab).onclick=()=>manage($("voice-tab-"+tab),async()=>{showVoiceTab(tab);await refreshVoice(true);if(tab==="connection")await refreshPair()});
}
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
setInterval(()=>{
  if(!authenticated||$("app").hidden||$("voice-page").hidden||document.hidden)return;
  if(voiceView==="calls")refreshVoice(false).catch(e=>voiceNotice(e.message));
  if(voiceView==="connection")refreshPair().catch(e=>voiceNotice(e.message));
},4000);

async function signIn(access){
  await call("session_login",{},15000,access);
  $("access").value="";forgetOldAccess();
  // Verify that the cookie was actually retained, not merely issued.
  await call("session_status");authenticated=true;await refresh();
}
async function restoreSession(){
  const old=oldAccess();
  try{await call("session_status");authenticated=true;forgetOldAccess();await refresh();}
  catch(error){
    if(old&&!authenticated){try{await signIn(old);return}catch(e){notice(e.message);return}}
    if(!authenticated)notice(error.message);
  }
}
restoreSession();
setInterval(()=>{if(authenticated&&!$("app").hidden&&!document.hidden&&$("voice-page").hidden)refresh().catch(e=>notice(e.message));},30000);
document.addEventListener("visibilitychange",()=>{if(authenticated&&!document.hidden&&!$("app").hidden)refresh().catch(e=>notice(e.message));});

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/sw.js").catch(() => {});
}
