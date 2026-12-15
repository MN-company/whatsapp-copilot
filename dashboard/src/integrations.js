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
