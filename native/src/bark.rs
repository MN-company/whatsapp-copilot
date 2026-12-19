//! Owner-only Bark transport. Fixed application namespace, bounded previews,
//! exact source references and no implicit Alarm Bridge command execution.
use crate::{App,store::Store};
use anyhow::{Result,ensure,Context};
use serde_json::{json,Value};
use std::{sync::Arc,time::{Duration,Instant},collections::HashMap};
use reqwest::Client;
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection};
use diesel::sql_types::{Text,BigInt};
const ROOT:&str="https://whatsapp-copilot-console.vercel.app/";
fn key()->Option<String>{crate::credentials::var("WACOPILOT_BARK_DEVICE_KEY").ok().filter(|k|valid_key(k))}
fn valid_key(k:&str)->bool{(8..=256).contains(&k.len())&&k.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
fn clip(s:&str,n:usize)->String{
    let s=s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out=s.chars().filter(|c|!c.is_control()).take(n).collect::<String>();
    if s.chars().count()>n{out.push('…');}out
}
struct Notice{kind:&'static str,title:&'static str,subtitle:String,body:String,route:&'static str,urgent:bool}
impl Notice{
    fn payload(&self,key:&str)->Value{
        // Never put external/user-controlled content in title, group or URL.
        // Alarm Bridge matches its own ALARM_BRIDGE title, not this namespace.
        json!({"device_key":key,"title":format!("WACOPILOT · {}",self.title),"subtitle":clip(&self.subtitle,80),"body":clip(&self.body,430),"group":format!("WaCopilot · {}",self.kind),"level":if self.urgent{"timeSensitive"}else{"active"},"sound":"minuet","url":format!("{ROOT}#{}",self.route),"isArchive":0})
    }
}
fn reason_label(r:&str)->&'static str{match r{
    "provider_auth"=>"Autenticazione Gemini non valida","provider_rate_limit"=>"Limite richieste Gemini","provider_configuration"=>"Configurazione Gemini non valida","provider_timeout"=>"Gemini non ha risposto in tempo","provider_transport"=>"Connessione Gemini fallita","provider_output_limit"=>"Risposta Gemini troncata","provider_empty_output"=>"Risposta Gemini vuota","provider_invalid_json"|"provider_invalid_decision"=>"Risposta Gemini non valida","provider_budget"=>"Budget Gemini esaurito","provider_unavailable"=>"Gemini indisponibile","provider_safety_block"=>"Blocco di sicurezza Gemini","media_download_failed"=>"Allegato non scaricabile","media_timeout"=>"Allegato: tempo massimo superato","media_provider_failed"=>"Interpretazione allegato fallita","media_permission_disabled"=>"Allegati disattivati","media_provider_disabled"=>"Provider allegati disattivato","media_unsupported_mime"=>"Formato allegato non supportato","media_size_limit"=>"Allegato troppo grande","document_extraction_failed"=>"Documento non leggibile","media_unavailable"=>"Allegato non disponibile","context_changed"=>"Conversazione cambiata","policy_changed"=>"Autorizzazioni cambiate","memory_grant_changed"=>"Autorizzazione memoria cambiata","owner_decision_required"=>"Serve una tua decisione","outside_scope"=>"Fuori ambito autorizzato","routing_safety"=>"Verifica di sicurezza preliminare","route_owner_choice"=>"Classificatore richiede intervento","route_uncertain"=>"Classificazione senza esito","generation_abstained"=>"Generazione senza risposta utilizzabile","visual_selection_unverified"=>"Risposta visiva non verificata","review_support_unverified"=>"Risposta non sufficientemente verificata","review_quality_uncertain"=>"Qualità della risposta incerta","review_quality_low"=>"Risposta non abbastanza pertinente","uncertain"=>"Informazioni insufficienti","ingestion_not_observed"=>"Messaggio non ancora acquisito","persistent_queue_full"=>"Coda temporaneamente piena","action_not_approved"=>"Azione non autorizzata","unsupported_message_type"=>"Tipo di messaggio non supportato",_=>"Controlla il registro di Bea"
}}
fn media_label(t:&str)->&'static str{match t{"image"=>"Foto","audio"|"voice"|"ptt"=>"Vocale","video"=>"Video","document"=>"Documento","sticker"=>"Sticker",_=>"Messaggio"}}
fn auto_notice(name:&str,state:&str,reason:&str,media:&str,incoming:&str,reply:&str,previews:bool)->Notice{
    let(title,kind,body)=match state{
        "accepted"=>("Risposta accettata","Risposte",format!("{} · WhatsApp ha accettato l’invio. Consegna non ancora verificata.",media_label(media))),
        "draft_ready"=>("Bozza da confermare","Decisioni",format!("{} · Bea ha preparato una risposta, non ancora inviata.",media_label(media))),
        "needs_owner"=>("Serve una decisione","Decisioni",format!("{} · {}. Nessun invio confermato.",media_label(media),reason_label(reason))),
        "unknown_no_retry"=>("Esito invio incerto","Errori","L’esito dell’invio non è noto. Nessun reinvio automatico.".into()),
        _=>("Automazione non completata","Errori",format!("{} · {}. Apri il registro per verificare.",media_label(media),reason_label(reason)))
    };
    let mut body=body;
    if previews{
        // Make the outcome intelligible on the lock screen; never imply delivery
        // from the provider's acceptance receipt. Previews remain owner-controlled.
        if !reply.trim().is_empty(){
            let excerpt=clip(reply,140);
            if state=="accepted"{
                body=format!("Risposta: «{excerpt}». WhatsApp ha accettato l’invio; consegna non verificata.");
            }else if state=="draft_ready"{
                body=format!("Bozza: «{excerpt}»; non ancora inviata.");
            }else{
                body.push_str(&format!(" | Proposta: {excerpt}"));
            }
        }
        // The incoming message adds context when the owner must decide;
        // repeating it on every successful send makes routine alerts noisy.
        if !incoming.trim().is_empty()&&matches!(state,"draft_ready"|"needs_owner"){
            body.push_str(&format!(" | Ricevuto: {}",clip(incoming,120)));
        }
    }
    Notice{kind,title,subtitle:name.into(),body,route:"today",urgent:false}
}
fn accepted(status:u16,v:&Value)->bool{(200..300).contains(&status)&&v["code"].as_i64()==Some(200)}
fn explicit_rejection(status:u16,v:&Value)->bool{let code=v["code"].as_i64().unwrap_or(0);((400..500).contains(&status)||(200..300).contains(&status))&&(400..500).contains(&code)}
async fn deliver(client:&Client,notice:&Notice)->Result<()>{
    let key=key().context("Bark not configured")?;
    let r=client.post("https://api.day.app/push").json(&notice.payload(&key)).send().await.map_err(|_|anyhow::anyhow!("Bark request failed"))?;
    let status=r.status().as_u16();let mut r=r;let mut data=Vec::new();
    while let Some(c)=r.chunk().await.map_err(|_|anyhow::anyhow!("Bark response failed"))?{ensure!(data.len()+c.len()<=16384,"Bark response limit");data.extend_from_slice(&c);}
    let v:Value=serde_json::from_slice(&data).map_err(|_|anyhow::anyhow!("Bark response invalid"))?;
    if accepted(status,&v){return Ok(())}
    // 5xx and malformed/ambiguous results cannot justify duplicate dispatch.
    if explicit_rejection(status,&v){anyhow::bail!("Bark provider rejected")}
    anyhow::bail!("Bark outcome unknown")
}
fn http()->Result<Client>{Ok(Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(2)).timeout(Duration::from_secs(5)).build()?)}
fn enabled(st:&Store)->bool{key().is_some()&&st.dash_setting("bark_enabled").is_ok_and(|v|v==true)}
fn previews(st:&Store)->bool{st.dash_setting("bark_previews").is_ok_and(|v|v==true)}
pub(crate) fn init(c:&mut diesel::SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS bark_delivery(seq INTEGER PRIMARY KEY,state TEXT NOT NULL,attempts INTEGER NOT NULL,next_ms INTEGER NOT NULL,updated_ms INTEGER NOT NULL)").execute(c)?;Ok(())
}
#[derive(QueryableByName)]struct Delivery{#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]attempts:i64,#[diesel(sql_type=BigInt)]next_ms:i64}
#[derive(QueryableByName)]struct DeliveryCount{#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]n:i64}
pub fn status(st:&Store)->Value{json!({"configured":key().is_some(),"enabled":enabled(st),"previews":previews(st),"namespace":"WACOPILOT","alarm_bridge_title":"ALARM_BRIDGE","last_result":st.dash_setting("bark_last_result").unwrap_or(Value::Null),"journal":st.bark_journal().unwrap_or(Value::Null),"device_delivery_verified":false})}
pub async fn invoke(s:&App,action:&str,a:&Value)->Result<Value>{
    match action{
        "bark_status"=>Ok(status(&s.store)),
        "bark_save"=>{let enabled=a["enabled"].as_bool().context("enabled required")?;ensure!(!enabled||key().is_some(),"Bark key missing in server configuration");if enabled&&!s.store.dash_setting("bark_enabled").is_ok_and(|v|v==true){s.store.bark_checkpoint(s.store.bark_cursor()?)?;}s.store.dash_save("bark_enabled",&json!(enabled))?;if let Some(p)=a["previews"].as_bool(){s.store.dash_save("bark_previews",&json!(p))?;}Ok(status(&s.store))}
        "bark_test"=>{ensure!(key().is_some(),"Bark not configured");let n=Notice{kind:"Test",title:"Test notifiche",subtitle:"Canale WaCopilot".into(),body:"Notifica di prova. Nessun comando sveglia, nessun invio WhatsApp.".into(),route:"today",urgent:false};let r=deliver(&http()?,&n).await;let v=json!({"at":chrono::Utc::now().timestamp(),"kind":"test","provider_accepted":r.is_ok(),"device_delivery_verified":false});s.store.dash_save("bark_last_result",&v)?;Ok(v)}
        _=>anyhow::bail!("unknown Bark operation")
    }
}
#[derive(QueryableByName)]struct Event{#[diesel(sql_type=BigInt)]seq:i64,#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]record_id:String,#[diesel(sql_type=Text)]state:String}
#[derive(QueryableByName)]struct StrRow{#[diesel(sql_type=Text)]value:String}
#[derive(QueryableByName)]struct Number{#[diesel(sql_type=BigInt)]value:i64}
#[derive(QueryableByName)]struct AutoRow{#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]reason:String,#[diesel(sql_type=Text)]reply:String,#[diesel(sql_type=Text)]media:String,#[diesel(sql_type=Text)]incoming:String}
impl Store{
    fn bark_cursor(&self)->Result<i64>{let mut c=self.read()?;Ok(sql_query("SELECT COALESCE(MAX(seq),0) AS value FROM activity").get_result::<Number>(&mut *c)?.value)}
    // A restart must not discard live notifications awaiting dispatch. First
    // activation starts at the current cursor, never replays old chat history.
    fn bark_resume(&self)->Result<i64>{
        // A crash after a durable claim is ambiguous, not permission to resend.
        {let mut c=self.0.lock()?;sql_query("UPDATE bark_delivery SET state=\'unknown\',updated_ms=CAST(unixepoch()*1000 AS INTEGER) WHERE state=\'claimed\'").execute(&mut *c)?;}
        if let Some(seq)=self.dash_setting("bark_delivery_cursor")?.as_i64().filter(|v|*v>=0){return Ok(seq)}
        let seq=self.bark_cursor()?;self.bark_checkpoint(seq)?;Ok(seq)
    }
    fn bark_checkpoint(&self,seq:i64)->Result<()>{self.dash_save("bark_delivery_cursor",&json!(seq))?;Ok(())}
    fn bark_events(&self,after:i64)->Result<Vec<Event>>{let mut c=self.read()?;Ok(sql_query("SELECT seq,kind,record_id,state FROM activity WHERE seq>? AND (created_ms>? OR (kind='memory' AND state='observation_pending_review')) AND (kind IN ('bark_auto','bark_call','bark_proposal','bark_guardian') OR kind='notification' AND state IN ('reminder_ready','daily_digest_ready') OR kind='memory' AND state='observation_pending_review' OR kind='work' AND state='proposal_pending_review') ORDER BY seq LIMIT 20").bind::<BigInt,_>(after).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()-600_000).load::<Event>(&mut *c)?)}
    fn bark_journal(&self)->Result<Value>{
        let mut c=self.read()?;let rows=sql_query("SELECT state,COUNT(*) AS n FROM bark_delivery GROUP BY state ORDER BY state").load::<DeliveryCount>(&mut *c)?;
        Ok(json!({"durable_outcomes":rows.into_iter().map(|r|(r.state,json!(r.n))).collect::<serde_json::Map<String,Value>>(),"unknown_retry":false}))
    }
    fn bark_recover_expired(&self,now:i64)->Result<()>{
        let mut c=self.0.lock()?;sql_query("UPDATE bark_delivery SET state='unknown',updated_ms=? WHERE state='claimed' AND updated_ms<=?").bind::<BigInt,_>(now).bind::<BigInt,_>(now-60_000).execute(&mut *c)?;
        sql_query("UPDATE bark_delivery SET state='rejected',updated_ms=? WHERE state='retry' AND EXISTS(SELECT 1 FROM activity a WHERE a.seq=bark_delivery.seq AND a.kind<>'memory' AND a.created_ms<=?)").bind::<BigInt,_>(now).bind::<BigInt,_>(now-600_000).execute(&mut *c)?;Ok(())
    }
    fn bark_delivery(&self,seq:i64)->Result<Option<Delivery>>{
        let mut c=self.read()?;Ok(sql_query("SELECT state,attempts,next_ms FROM bark_delivery WHERE seq=?").bind::<BigInt,_>(seq).load::<Delivery>(&mut *c)?.pop())
    }
    fn bark_claim(&self,seq:i64,now:i64)->Result<Option<i64>>{
        let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
         let n=sql_query("INSERT INTO bark_delivery(seq,state,attempts,next_ms,updated_ms) VALUES(?,'claimed',1,0,?) ON CONFLICT(seq) DO UPDATE SET state='claimed',attempts=attempts+1,next_ms=0,updated_ms=excluded.updated_ms WHERE state='retry' AND next_ms<=excluded.updated_ms AND attempts<3").bind::<BigInt,_>(seq).bind::<BigInt,_>(now).execute(c)?;
         if n!=1{return Ok(None)}
         Ok(Some(sql_query("SELECT attempts AS value FROM bark_delivery WHERE seq=?").bind::<BigInt,_>(seq).get_result::<Number>(c)?.value))
        })
    }
    fn bark_finish(&self,seq:i64,state:&str,now:i64)->Result<()>{
        ensure!(matches!(state,"accepted"|"rejected"|"unknown"|"retry"),"invalid Bark outcome");
        let mut c=self.0.lock()?;let n=sql_query("UPDATE bark_delivery SET state=?,next_ms=?,updated_ms=? WHERE seq=? AND state='claimed'").bind::<Text,_>(state).bind::<BigInt,_>(if state=="retry"{now+10_000}else{0}).bind::<BigInt,_>(now).bind::<BigInt,_>(seq).execute(&mut *c)?;
        ensure!(n==1,"missing notification claim");Ok(())
    }
    fn bark_name(&self,chat:&str)->String{
        if chat.is_empty(){return "Bea".into()}
        let name=(||->Result<String>{let mut c=self.read()?;let a=sql_query("SELECT name AS value FROM saved_contacts WHERE jid=? UNION ALL SELECT name AS value FROM chat_names WHERE jid=? LIMIT 2").bind::<Text,_>(chat).bind::<Text,_>(chat).load::<StrRow>(&mut *c)?;Ok(a.into_iter().find(|r|!r.value.trim().is_empty()&&!r.value.contains('@')&&!r.value.chars().all(|c|c.is_ascii_digit()||c=='+'||c==' ')).map(|r|clip(&r.value,64)).unwrap_or_else(||"Contatto WhatsApp".into()))})();
        name.unwrap_or_else(|_|"Contatto WhatsApp".into())
    }
    fn bark_notice(&self,e:&Event,preview:bool)->Result<Option<Notice>>{
        let n=match e.kind.as_str(){
            "bark_guardian"=>{
                let component=match e.record_id.as_str(){
                    "runtime"=>"Runtime Bea","goal_repair"=>"Riparazione obiettivi","queue_repair"=>"Riparazione coda","goal_dispatch"=>"Esecuzione obiettivi","extension_registry"=>"Registro estensioni","integration_registry"=>"Integrazioni","efficiency"=>"Prestazioni","operational_log"=>"Registro operativo","calendar_adapter_health"=>"Adattatore calendario","external_recovery_point"=>"Ripristino esterno","proactive_shadow"=>"Suggerimenti proattivi","group_directory"=>"Directory gruppi","backup_local"=>"Backup locale","backup_external"=>"Backup esterno","icloud_contacts"=>"Rubrica iCloud","calendar_availability"=>"Calendario iCloud","memory_backfill"=>"Memoria storica","memory_consolidation"=>"Consolidamento memorie","semantic_index"=>"Indice semantico","style_training"=>"Profilo di scrittura","adaptive_feedback"=>"Apprendimento","learning_queue"=>"Coda apprendimento","functional:autopilot_job_errors"=>"Errori Autopilot","functional:autopilot_jobs_dropped"=>"Job Autopilot persi","functional:autopilot_queue_expired"=>"Scadenze coda Autopilot",_=>return Ok(None)
                };
                match e.state.as_str(){
                    "attention"=>Notice{kind:"Guardian",title:"Anomalia rilevata",subtitle:component.into(),body:"Guardian sta verificando o tentando il recupero. Apri Bea per lo stato effettivo.".into(),route:"today",urgent:true},
                    "healthy"=>Notice{kind:"Guardian",title:"Ripristino verificato",subtitle:component.into(),body:"Il controllo successivo ha confermato il ripristino del componente.".into(),route:"today",urgent:false},
                    _=>return Ok(None)
                }
            }
            "bark_auto"=>{
                let v:Value=serde_json::from_str(&e.record_id)?;let chat=v["chat"].as_str().context("chat")?;let id=v["id"].as_str().context("message")?;
                let row={let mut c=self.read()?;sql_query("SELECT e.state,e.reason,e.reply,COALESCE(mm.media_type,'') AS media,COALESCE(m.text,'') AS incoming FROM auto_reply_events e LEFT JOIN messages m ON m.chat=e.chat AND m.id=e.message_id LEFT JOIN message_meta mm ON mm.chat=e.chat AND mm.id=e.message_id WHERE e.chat=? AND e.message_id=?").bind::<Text,_>(chat).bind::<Text,_>(id).load::<AutoRow>(&mut *c)?.pop()};
                let Some(r)=row else{return Ok(None)};if r.state!=e.state{return Ok(None)}
                let mut n=auto_notice(&self.bark_name(chat),&r.state,&r.reason,&r.media,&r.incoming,&r.reply,preview);
                // Reuse the routing judgment, never suppress failure or owner-review notices.
                if crate::gemini_decisions::enabled()&&r.state=="needs_owner"{
                    if let Ok(v)=crate::gemini_decisions::attention(self,chat,id){n.urgent=v["interrupt"]==true&&v["priority"]=="high";}
                }
                n
            }
            "bark_call"=>{
                let Some(r)=self.calls(Some(&e.record_id),1)?.pop()else{return Ok(None)};
                let secs=r.ended_ms.unwrap_or(r.created_ms).saturating_sub(r.created_ms).max(0)/1000;
                let pending=self.call_proposals(&r.call_id)?.iter().filter(|v|v["state"]=="pending"||v["state"]=="approved").count();
                Notice{kind:"Chiamate",title:"Chiamata terminata",subtitle:self.bark_name(&r.peer),body:format!("{} · Durata {} min {} s · {} · {} proposte da valutare.",if r.direction=="inbound"{"In entrata"}else{"In uscita"},secs/60,secs%60,if r.media_connected!=0{"Audio connesso"}else{"Audio non verificato"},pending),route:"voice",urgent:false}
            }
            "bark_proposal"=>{
                let v:Value=serde_json::from_str(&e.record_id)?;let call=v["call"].as_str().context("call")?;let id=v["id"].as_str().context("action")?;
                let Some(p)=self.call_proposals(call)?.into_iter().find(|p|p["action_id"]==id&&p["state"]=="pending")else{return Ok(None)};
                let name=self.calls(Some(call),1)?.first().map(|r|self.bark_name(&r.peer)).unwrap_or_else(||"Bea".into());
                let kind=match p["proposal"]["kind"].as_str(){Some("calendar")=>"Appuntamento",Some("message")=>"Messaggio",_=>"Promemoria"};
                let mut body=format!("{kind} proposto durante la chiamata. Nessuna azione esterna eseguita.");
                if preview{if let Some(t)=p["proposal"]["summary"].as_str(){body.push_str(&format!(" | {}",clip(t,180)));}}
                Notice{kind:"Decisioni",title:"Proposta da confermare",subtitle:name,body,route:"today",urgent:false}
            }
            "notification"|"memory"|"work"=>{
                let r=self.record(&e.kind,&e.record_id)?;let d=&r["data"];let name=self.bark_name(r["chat_jid"].as_str().unwrap_or(""));
                if e.state=="observation_pending_review"{
                    if d["confirmed_by_user"]==true||d["status"]!="active"{return Ok(None)}
                    let mut body=if d["profile_section"]=="communication_rules"{"Nuova osservazione sul tuo stile, da confermare."}else{"Nuova memoria proposta, da confermare."}.to_owned();
                    if preview{if let Some(t)=d["text"].as_str(){body.push_str(&format!(" | {}",clip(t,180)));}}
                    Notice{kind:"Memoria",title:"Nuova osservazione",subtitle:name,body,route:"memory",urgent:false}
                }else if e.state=="proposal_pending_review"{
                    if d["state"]!="proposed"{return Ok(None)}
                    let mut body="Bea ha individuato un possibile impegno nella conversazione. Da confermare.".to_owned();
                    if preview{if let Some(t)=d["title"].as_str(){body.push_str(&format!(" | {}",clip(t,180)));}}
                    Notice{kind:"Decisioni",title:"Impegno da confermare",subtitle:name,body,route:"today",urgent:false}
                }else if e.state=="reminder_ready"{
                    if d["state"]=="read"{return Ok(None)}
                    let mut body="È il momento di un impegno programmato.".to_owned();
                    if let Some(t)=d["due_at"].as_str().and_then(|t|chrono::DateTime::parse_from_rfc3339(t).ok()){body.push_str(&format!(" Scadenza: {}.",t.format("%d/%m %H:%M")));}
                    if preview{if let Some(t)=d["title"].as_str(){body.push_str(&format!(" | {}",clip(t,180)));}}
                    Notice{kind:"Promemoria",title:"Promemoria",subtitle:name,body,route:"today",urgent:true}
                }else{Notice{kind:"Riepiloghi",title:"Riepilogo quotidiano",subtitle:d["local_day"].as_str().unwrap_or("").into(),body:"Il riepilogo delle attività di Bea è disponibile nella dashboard.".into(),route:"today",urgent:false}}
            }
            _=>return Ok(None)
        };Ok(Some(n))
    }
}
pub async fn run(s:Arc<App>){
    let Ok(client)=http()else{return};let mut last=0i64;
    let mut seen=HashMap::<String,Instant>::new();let mut was_enabled=false;
    loop{
        tokio::time::sleep(Duration::from_secs(2)).await;
        if !s.client_running.load(std::sync::atomic::Ordering::Acquire){return}
        seen.retain(|_,at|at.elapsed()<Duration::from_secs(90));
        if !enabled(&s.store){was_enabled=false;continue}
        if !was_enabled{let Ok(cursor)=s.store.bark_resume()else{continue};last=cursor;was_enabled=true;}
        let offers=s.offers.lock().ok().map(|o|o.iter().filter(|(_,(_,at))|at.elapsed()<Duration::from_secs(15)).map(|(id,(call,_))|(id.clone(),call.from.to_string())).collect::<Vec<_>>()).unwrap_or_default();
        let notice=if let Some((id,chat))=offers.into_iter().find(|(id,_)|!seen.contains_key(id)&&seen.len()<128){
            seen.insert(id,Instant::now());Some((None,Notice{kind:"Chiamate",title:"Chiamata in arrivo",subtitle:s.store.bark_name(&chat),body:"Chiamata WhatsApp in entrata. Apri per vedere le opzioni.".into(),route:"voice",urgent:true}))
        }else{
            if s.store.bark_recover_expired(chrono::Utc::now().timestamp_millis()).is_err(){continue}
            let Ok(events)=s.store.bark_events(last)else{continue};
            let mut selected=None;
            for e in events{
                match s.store.bark_delivery(e.seq){
                    Ok(Some(d)) if matches!(d.state.as_str(),"accepted"|"rejected"|"unknown")=>{if s.store.bark_checkpoint(e.seq).is_err(){break}last=e.seq;continue},
                    Ok(Some(d)) if d.state=="claimed"||d.next_ms>chrono::Utc::now().timestamp_millis()=>break,
                    Ok(_)=>{},Err(_)=>break
                }
                match s.store.bark_notice(&e,previews(&s.store)){
                    Ok(Some(n))=>{selected=Some((Some(e.seq),n));break},
                    Ok(None)=>{if s.store.bark_checkpoint(e.seq).is_err(){break}last=e.seq;},
                    Err(_)=>{break}
                }
            }
            selected
        };
        if let Some((seq,n))=notice{
            // Persist each claim and its outcome. Only explicit rejection can retry.
            // A restart after a claim records unknown; it never duplicates a possibly delivered notice.
            let now=chrono::Utc::now().timestamp_millis();
            let attempts=if let Some(id)=seq{match s.store.bark_claim(id,now){Ok(Some(n))=>n,_=>continue}}else{1};
            let r=deliver(&client,&n).await;
            let rejected=r.as_ref().err().is_some_and(|e|e.to_string()=="Bark provider rejected");
            let retrying=seq.is_some()&&rejected&&attempts<3;
            let outcome=if r.is_ok(){"accepted"}else if retrying{"retry"}else if rejected{"rejected"}else{"unknown"};
            if let Some(id)=seq{
                if s.store.bark_finish(id,outcome,chrono::Utc::now().timestamp_millis()).is_err(){continue}
                if !retrying&&s.store.bark_checkpoint(id).is_ok(){last=id;}
            }
            let _=s.store.dash_save("bark_last_result",&json!({"at":chrono::Utc::now().timestamp(),"kind":n.kind,"provider_accepted":r.is_ok(),"device_delivery_verified":false,"attempt":attempts,"retrying":retrying,"outcome":if retrying{"rejected"}else{outcome}}));
        }
    }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn separated_namespace_and_preview_control(){
    let n=auto_notice("ALARM_BRIDGE","accepted","","image","private incoming","private reply",false);
    let v=n.payload("fixture_key");assert_eq!(v["title"],"WACOPILOT · Risposta accettata");assert!(!v["title"].as_str().unwrap().contains("ALARM_BRIDGE"));assert!(!v["body"].as_str().unwrap().contains("private"));assert_eq!(v["url"],format!("{ROOT}#today"));assert_eq!(v["level"],"active");assert!(v.get("autoCopy").is_none());assert!(v.get("call").is_none());
    let p=auto_notice("Test","draft_ready","","audio","private incoming","private reply",true).payload("fixture_key");assert!(p["body"].as_str().unwrap().contains("private reply"));assert!(p["body"].as_str().unwrap().contains("non ancora inviata"));assert!(!accepted(200,&json!({"code":400})));assert!(accepted(200,&json!({"code":200})));
 }
 #[test]fn exact_source_event_does_not_mix_chats(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let chat="123@lid";let other="456@lid";
    st.record_contact(chat,"Primo").unwrap();st.record_contact(other,"Secondo").unwrap();
    let before=st.bark_cursor().unwrap();let at=chrono::Utc::now().timestamp_millis();
    {let mut c=st.0.lock().unwrap();
      for (j,reply) in [(chat,"prima risposta"),(other,"seconda risposta")]{
        sql_query("INSERT INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,'same','accepted',?,'remote','',?,?)").bind::<Text,_>(j).bind::<Text,_>(reply).bind::<BigInt,_>(at).bind::<BigInt,_>(at).execute(&mut *c).unwrap();
      }
      sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('bark_auto',?,'accepted',?)").bind::<Text,_>(json!({"chat":chat,"id":"same"}).to_string()).bind::<BigInt,_>(at).execute(&mut *c).unwrap();
    }
    let events=st.bark_events(before).unwrap();assert_eq!(events.len(),1);
    let p=st.bark_notice(&events[0],true).unwrap().unwrap().payload("fixture_key");assert_eq!(p["subtitle"],"Primo");assert!(p["body"].as_str().unwrap().contains("prima risposta"));assert!(!p["body"].as_str().unwrap().contains("seconda risposta"));
    assert!(st.bark_events(events[0].seq).unwrap().is_empty());
 }
 #[test]fn successful_send_prioritizes_useful_reply_and_never_claims_delivery(){
    let n=auto_notice("Contatto","accepted","","","messaggio sensibile","Va bene, ci vediamo alle 19",true).payload("fixture_key");
    let b=n["body"].as_str().unwrap();
    assert!(b.starts_with("Risposta: «Va bene, ci vediamo alle 19»"));
    assert!(b.contains("consegna non verificata"));
    assert!(!b.contains("messaggio sensibile"));
    let hidden=auto_notice("Contatto","accepted","","","messaggio sensibile","risposta sensibile",false).payload("fixture_key");
    assert!(!hidden["body"].as_str().unwrap().contains("sensibile"));
    let review=auto_notice("Contatto","needs_owner","review_support_unverified","","richiesta verificabile","bozza",true).payload("fixture_key");
    assert!(review["body"].as_str().unwrap().contains("Risposta non sufficientemente verificata"));
    assert!(review["body"].as_str().unwrap().contains("richiesta verificabile"));
 }
 #[test]fn v20_guardian_alerts_are_not_silently_discarded(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    for (component,label) in [
        ("goal_repair","Riparazione obiettivi"),
        ("queue_repair","Riparazione coda"),
        ("goal_dispatch","Esecuzione obiettivi"),
        ("extension_registry","Registro estensioni"),
        ("integration_registry","Integrazioni"),
        ("efficiency","Prestazioni"),
        ("operational_log","Registro operativo"),
        ("calendar_adapter_health","Adattatore calendario"),
        ("external_recovery_point","Ripristino esterno"),
        ("proactive_shadow","Suggerimenti proattivi"),
    ]{
        let event=Event{seq:1,kind:"bark_guardian".into(),record_id:component.into(),state:"attention".into()};
        let notice=st.bark_notice(&event,false).unwrap().expect("Guardian incident must reach owner");
        let p=notice.payload("fixture_key");
        assert_eq!(p["subtitle"],label);
        assert_eq!(p["level"],"timeSensitive");
        assert!(!p["body"].as_str().unwrap().contains('@'));
    }
    let unknown=Event{seq:2,kind:"bark_guardian".into(),record_id:"unregistered".into(),state:"attention".into()};
    assert!(st.bark_notice(&unknown,false).unwrap().is_none());
 }
 #[test]fn technical_failure_never_claims_delivery(){
    let v=auto_notice("Test","failed_no_retry","provider_timeout","video","","",false).payload("fixture_key");assert!(v["body"].as_str().unwrap().contains("Gemini non ha risposto"));assert!(!v["title"].as_str().unwrap().contains("accettata"));
 }
}

#[cfg(test)]mod cursor_tests{use super::*;
 #[test]fn notification_cursor_survives_worker_restart(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let initial=st.bark_resume().unwrap();
    st.bark_checkpoint(initial+3).unwrap();
    assert_eq!(st.bark_resume().unwrap(),initial+3);
 }
}

#[cfg(test)]mod durable_delivery_tests{
 use super::*;
 #[test]fn fifty_restart_rejection_and_unknown_sequences_are_durable(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  for i in 1..=50i64{
   assert_eq!(st.bark_claim(i,1000).unwrap(),Some(1));
   assert_eq!(st.bark_claim(i,1000).unwrap(),None);
   match i%4{
    0=>{st.bark_finish(i,"accepted",1001).unwrap();assert_eq!(st.bark_claim(i,100_000).unwrap(),None);}
    1=>{st.bark_resume().unwrap();assert_eq!(st.bark_delivery(i).unwrap().unwrap().state,"unknown");assert_eq!(st.bark_claim(i,100_000).unwrap(),None);}
    2=>{st.bark_finish(i,"retry",1001).unwrap();st.bark_resume().unwrap();assert_eq!(st.bark_claim(i,11000).unwrap(),None);assert_eq!(st.bark_claim(i,11001).unwrap(),Some(2));st.bark_finish(i,"retry",11002).unwrap();assert_eq!(st.bark_claim(i,21002).unwrap(),Some(3));st.bark_finish(i,"rejected",21003).unwrap();assert_eq!(st.bark_claim(i,100_000).unwrap(),None);}
    _=>{st.bark_finish(i,"unknown",1001).unwrap();assert_eq!(st.bark_claim(i,100_000).unwrap(),None);}
   }
  }
  let j=st.bark_journal().unwrap();assert_eq!(j["durable_outcomes"]["accepted"],12);assert_eq!(j["durable_outcomes"]["rejected"],13);assert_eq!(j["durable_outcomes"]["unknown"],25);
 }
 #[test]fn ambiguous_provider_errors_are_not_retried(){assert!(explicit_rejection(429,&json!({"code":429})));assert!(explicit_rejection(200,&json!({"code":400})));assert!(!explicit_rejection(503,&json!({"code":503})));assert!(!explicit_rejection(200,&json!({"code":500})));assert!(!explicit_rejection(400,&json!({})));}
 #[test]fn pending_memory_event_survives_old_notification_window(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('memory','fixture','observation_pending_review',1),('bark_call','fixture','ended',1)").execute(&mut *c).unwrap();}
  let events=st.bark_events(0).unwrap();assert_eq!(events.len(),1);assert_eq!(events[0].kind,"memory");
 }
}
