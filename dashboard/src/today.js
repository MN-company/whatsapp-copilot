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
  if(!s||s.mode!=="shadow")return "Valutazione decisionale non attiva";
  if(!f||f.state!=="evaluated")return "Modalità osservazione · valutazione in attesa";
  return "Modalità osservazione · "+(f.observed_owner_followups||0)+" risposte manuali da valutare · nessuna modifica automatica delle regole";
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
$("nav-settings").onclick=()=>manage($("nav-settings"),async()=>{showPage("settings");});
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
  $("settings-menu").hidden=false;
  for(const name of SETTING_AREAS){
    const active=name===next;
    $("setting-"+name).hidden=!active;
    $("settings-"+name+"-open").classList.toggle("active",active);
    $("settings-"+name+"-open").setAttribute("aria-pressed",String(active));
  }
  if(next!=="links")clearQr();
  if(next==="ai")await loadModelSettings();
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
