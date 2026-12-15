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
