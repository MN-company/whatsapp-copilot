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
