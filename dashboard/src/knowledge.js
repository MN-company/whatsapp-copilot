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
