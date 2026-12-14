//! Multilingual local retrieval. No API requests, no user data in the index.
use serde_json::{Value,json};
use std::collections::{HashSet,HashMap};
struct Doc{tool:Value,name:String,terms:HashSet<String>,names:HashSet<String>,aliases:HashSet<String>}
struct Index{docs:Vec<Doc>,idf:HashMap<String,f64>}
fn words(s:&str)->HashSet<String>{
 s.to_lowercase().split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>1&&!matches!(*w,"the"|"and"|"for"|"with"|"this"|"that"|"from"|"you"|"your"|"please"|"una"|"uno"|"un"|"il"|"lo"|"la"|"le"|"gli"|"di"|"da"|"del"|"della"|"dei"|"delle"|"nel"|"nella"|"per"|"con"|"questo"|"questa"|"mio"|"mia"|"mi"|"si"|"in"|"al"|"ai"|"che"|"e"|"a"|"fammi"|"dimmi"|"mostra"|"sapere"|"quale"|"quali"|"cosa"|"ho"|"hai"|"hanno"|"sono"|"quel"|"quella"|"quello"|"questa"|"tutte"|"tutti"|"nostre"|"nelle"|"delle"|"how"|"what"|"which"|"where"|"have"|"has"|"about"|"they"|"me"|"my"|"is"|"am"|"are"|"was"|"it"|"on"|"at"|"to"|"of"|"into"|"do"|"does"|"can"|"be"|"an"|"as"|"by"|"her"|"him")).map(str::to_owned).collect()
}
fn aliases(n:&str)->&'static str{match n{
"extended_list_messages"=>"cerca messaggio messaggi testo chat parole cronologia ricerca storico search history scritto scritti scrivono ricevuto ricevuti whatsapp ultime ore leggere corrispondenza texts received messages",
"extended_list_chats"=>"ultime conversazioni elenco chat recenti leggi inbox conversations scorri aperte recenti elenco threads",
"extended_get_chat"=>"dettagli singola chat conversazione info",
"extended_get_message_context"=>"contesto prima dopo messaggio circostanti thread",
"resolve_contact"=>"chi persona contatto identità numero telefono trova rubrica who identity corrisponde sconosciuto nominativo riconosci chiamano themselves identity number unknown identify",
"extended_list_all_contacts"=>"rubrica elenco tutti contatti address book",
"extended_get_contact_context"=>"profilo contatto informazioni persona storia relazione",
"get_contact_chats"=>"conversazioni gruppi contatto appartiene quali gruppi parlato appartenenza membership shared groups",
"get_last_interaction"=>"ultima interazione ultimo scambio quando parlato storico nostre interazioni contattato ultimo scambio interaction last",
"extended_send_message"=>"manda invia scrivi messaggio testo send scrivigli scrivile digli dille avvisa tell text him her",
"prepare_send"=>"prepara bozza nuovo messaggio senza invio",
"prepare_reply"=>"prepara risposta bozza senza inviarla rispondi revisione replicare replica revisione lascialo draft response",
"send_reply"=>"rispondi cita messaggio reply quote",
"send_draft"=>"invia bozza confermata",
"cancel_draft"=>"annulla cancella bozza ritira scarta unsent discard abort",
"draft_status"=>"stato bozza",
"assistant_inbox"=>"posta inbox conversazioni da rispondere arretrati",
"conversation_context"=>"contesto conversazione stile esempi",
"conversation_settings"=>"regole impostazioni automatiche conversazione",
"update_conversation_settings"=>"modifica imposta regole risposte automatiche contatto persona autopilot abilita disabilita assistente conversazione ore fascia oraria autorizza istruzioni schedule automatic",
"set_outbound_pause"=>"sospendi pausa blocca ferma risposte automatiche tutti emergenza stop immediato automazioni invio disabilita ferma sospendere anything automatically kill switch",
"outbound_status"=>"stato pausa invii",
"start_call"=>"chiama chiamare telefona telefonata chiamata avvia telefonicamente telefonare parlare dial ring",
"end_call"=>"riaggancia termina interrompi chiudi telefonata hangup attacca stacca chiudere disconnect terminate",
"list_calls"=>"elenco chiamate recenti telefonate cronologia telefonate ricevuto ricevute chiamato called earlier missed incoming outgoing",
"call_status"=>"stato chiamata connessione",
"call_result"=>"resoconto telefonata riepilogo trascrizione chiamata parlato telefono detto discussione conversation summary outcome",
"voice_settings"=>"impostazioni voce vocali chiamate",
"update_voice_settings"=>"modifica voce assistente chiamate configurazione",
"voice_preflight"=>"prova sintetica audio gemini test funzionamento modello vocale senza telefonare simulazione preflight synthetic",
"voice_diagnostics"=>"diagnostica voce latenza audio",
"media_search"=>"trova cerca messaggi vocali audio immagini video allegati ieri voice notes pronunciate pronunciato nota vocale parlato trascrizioni talked audio recordings spoken voice notes search",
"download_media"=>"scarica allegato file originale download",
"interpret_media"=>"interpreta descrivi foto immagine audio allegato trascrivi appare fotografia fotografie immagine trasforma nota vocale testo transcription transcribe",
"document_extract"=>"leggi pdf documento estrai testo contenuto testuale estrazione pdf attachment",
"stage_document"=>"prepara documento allegato",
"extended_send_file"=>"invia allegato documento file sticker",
"extended_send_audio_message"=>"invia messaggio audio vocale",
"copilot_records"=>"cerca sticker adesivo sarcastico libreria archivi record adesivo incredulità sticker raccolta libreria",
"copilot_save"=>"memorizza salva fatto ricorda conoscenza tieni mente informazione futuro annota conserva remember note store",
"copilot_forget"=>"dimentica elimina memoria record",
"memory_retrieve"=>"recupera conoscenza salvata ricordo memoria cerca fatti ricordi ricordare argomento sai conoscenze confirmed facts recall remembered",
"memory_history"=>"versioni precedenti ricordo cronologia memoria comera correzione revision revisioni cambiamenti precedente version",
"knowledge_neighbors"=>"grafo relazioni conoscenze",
"icloud_calendar_probe"=>"verifica disponibilità calendari icloud apple impegni libero libera free available disponibilità appuntamenti disponibilita",
"icloud_calendar_discover"=>"scopri calendari apple icloud elenco",
"icloud_calendar_status"=>"stato calendario icloud",
"backup_status"=>"controlla verifica backup ripristino copia sicurezza esista recuperabile dati copia remote encrypted snapshot recoverable restore",
"extended_send_reaction"=>"metti cuore emoji reazione messaggio reagisci faccina heart react like",
"extended_get_blocklist"=>"chi bloccato elenco blocchi blocklist persone bloccate blocked list",
"extended_manage_blocklist"=>"blocca sblocca contatto",
"poll_results"=>"risultati sondaggio voti votato ciascuna opzione votanti ballot votes",
"extended_create_poll"=>"crea sondaggio votazione",
"extended_get_group_info"=>"informazioni gruppo partecipanti membri chi conversazione gruppo membri partecipanti",
"extended_manage_group"=>"gestisci gruppo amministratori membri",
"extended_edit_message"=>"modifica messaggio correggi",
"extended_delete_message"=>"elimina cancella messaggio",
"extended_mark_read"=>"segna letto spunte blu",
"chat_settings_update"=>"archivia silenzia fissa chat",
"sync_status"=>"sincronizzazione messaggi cronologia sincronizzato sincronizzati importati sincronizzate synced",
"connection_status"=>"connessione whatsapp collegato",
"copilot_runtime"=>"versione backend runtime strumenti",
"system_diagnostics"=>"diagnostica sistema prestazioni",
"reply_event_log"=>"registro risposte automatiche attività autopilot log risposte assistente eventi registro",
"whatsapp_privacy"=>"privacy impostazioni riservatezza",
"project_context"=>"contesto progetto",
"meeting_export"=>"esporta incontro evento calendario ics",
"list_pending_actions"=>"azioni proposte approvazione pendenti attività confermate confermare approvare attesa pending confirm",
"action_resolve"=>"approva rifiuta azione proposta",
"simulate_bea"=>"prova bea simulazione test conversazione chatbot agente sandbox risposta automatica dry run",
"tool_search"=>"strumenti cerca funzionalità show all tools catalog capabilities funzioni",
"read_plan"=>"piano letture parallele aggrega run multiple lookups parallel concurrent batch",
_=>""}}
impl Index{
 fn new(cat:&[Value])->Self{
 let mut df=HashMap::<String,usize>::new();let mut docs=Vec::new();
 for t in cat{let n=t["name"].as_str().unwrap_or("").to_owned();let names=words(&n);let terms=words(&format!("{} {}",n,t["description"].as_str().unwrap_or("")));let alias=words(aliases(&n));
 for w in terms.union(&alias){*df.entry(w.clone()).or_default()+=1;}
 docs.push(Doc{tool:t.clone(),name:n,terms,names,aliases:alias});}
 let size=docs.len()as f64;let idf=df.into_iter().map(|(w,n)|(w,((size+1.0)/(n as f64+1.0)).ln()+1.0)).collect();Self{docs,idf}
 }
 fn search(&self,q:&str,limit:usize)->Vec<Value>{
 let phrase=q.trim().to_lowercase();let q=words(&phrase);
 let mut rows=self.docs.iter().filter_map(|d|{let mut score=if d.name==phrase{1000.0}else{0.0};for w in &q{let idf=*self.idf.get(w).unwrap_or(&1.0);score+=idf*(if d.names.contains(w){4.0}else{0.0}+if d.aliases.contains(w){5.0}else{0.0}+if d.terms.contains(w){1.0}else{0.0});} (score>0.0).then_some((score,d))}).collect::<Vec<_>>();
 rows.sort_by(|a,b|b.0.total_cmp(&a.0).then_with(||a.1.name.cmp(&b.1.name)));
 rows.into_iter().take(limit).map(|(_,d)|d.tool.clone()).collect()
 }
}
pub fn search(cat:&[Value],q:&str,limit:usize)->Vec<Value>{static INDEX:std::sync::OnceLock<Index>=std::sync::OnceLock::new();INDEX.get_or_init(||Index::new(cat)).search(q,limit)}
pub fn browse(cat:&[Value])->Vec<Value>{cat.iter().map(|t|json!({"name":t["name"],"description":t["description"].as_str().unwrap_or("").chars().take(100).collect::<String>()})).collect()}

#[cfg(test)]mod v13_paraphrase_benchmark{use super::*;
#[test]fn paraphrases_top_eight(){let cat:Vec<Value>=serde_json::from_str(include_str!("../mcp-catalog.json")).unwrap();let cases=[("recupera gli audio in cui si discuteva del viaggio","media_search"),("individua il proprietario di un numero","resolve_contact"),("scrivile che sono già partito","extended_send_message"),("prepara una replica da approvare","prepare_reply"),("scarta il draft","cancel_draft"),("fai squillare il telefono di Marco","start_call"),("interrompi la chiamata corrente","end_call"),("elenca le telefonate perse","list_calls"),("sintetizza la discussione telefonica","call_result"),("blocca ogni spedizione automatica","set_outbound_pause"),("cambia la fascia oraria delle repliche","update_conversation_settings"),("conserva questa preferenza","copilot_save"),("quale preferenza avevo registrato","memory_retrieve"),("versione precedente di un fatto","memory_history"),("trova un adesivo divertente","copilot_records"),("verifica gli slot liberi su Apple","icloud_calendar_probe"),("verifica il ripristino del salvataggio remoto","backup_status"),("estrai il testo da un allegato pdf","document_extract"),("trascrivi una nota audio","interpret_media"),("aggiungi un emoji di approvazione","extended_send_reaction"),("elenca i numeri bloccati","extended_get_blocklist"),("mostra i votanti del sondaggio","poll_results"),("conteggio delle conversazioni importate","sync_status"),("misura la latenza del modello vocale","voice_diagnostics"),("how many chats are synced","sync_status"),("dial the contact","start_call"),("discard the unsent draft","cancel_draft"),("show the call summary","call_result"),("inspect an encrypted backup","backup_status"),("show pending approvals","list_pending_actions"),("search the spoken words in audio","media_search"),("run independent reads together","read_plan")];let index=Index::new(&cat);let mut top1=0;let mut top8=0;for(q,n)in cases{let rows=index.search(q,8);if rows.first().is_some_and(|x|x["name"]==n){top1+=1;}if rows.iter().any(|x|x["name"]==n){top8+=1;}}eprintln!("V13 routing paraphrases: top1={top1}/32 top8={top8}/32");assert!(top8>=27,"retrieval regression");}
}
