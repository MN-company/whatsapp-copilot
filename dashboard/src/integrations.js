function renderIntegrations(b,c){
  $("bark-status").textContent=b.configured?(b.last_result?.provider_accepted?"Ultima richiesta accettata da Bark · consegna da verificare":"Pronto · prova consigliata"):"Configura la chiave Bark in Railway";
  $("bark-previews").checked=!!b.previews;$("bark-previews").disabled=!b.configured;$("bark-enabled").checked=!!b.enabled;$("bark-enabled").disabled=!b.configured;$("bark-test").disabled=!b.configured;
  $("icloud-contacts-status").textContent=c.syncing?"Sincronizzazione in corso…":!c.configured?"Configura account e password app iCloud in Railway":c.last_result?.ok===false?"Ultima sincronizzazione non riuscita":c.last_sync?c.count+" numeri · "+fmt(c.last_sync):"Pronto per la prima sincronizzazione";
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
