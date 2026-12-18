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
