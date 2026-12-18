use anyhow::Result;
use diesel::{Connection, RunQueryDsl, SqliteConnection, sql_query, QueryableByName};
use diesel::sql_types::{Text, Integer, BigInt};
use serde::Serialize;
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use anyhow::ensure;
use diesel::sql_types::Nullable;
use std::path::Path;
use crate::telemetry::{TrackedConnection,TrackedGuard,ReadPool};

pub struct Store(pub(crate) TrackedConnection,ReadPool,pub(crate) crate::catalog_cache::CatalogCache);

// Optional per-connection page-cache budget in KiB. Preserve SQLite defaults
// unless explicitly configured; negative PRAGMA cache_size is measured in KiB.
fn cache_budget(raw:Option<&str>)->Option<u32>{
    raw.and_then(|v|v.parse::<u32>().ok()).filter(|n|(256..=16384).contains(n))
}
fn configure_cache(c:&mut SqliteConnection,budget:Option<u32>)->Result<()>{
    if let Some(kib)=budget{sql_query(format!("PRAGMA cache_size=-{kib}")).execute(c)?;}
    Ok(())
}
#[cfg(test)]
#[test]
fn cache_budget_is_bounded(){
    assert_eq!(cache_budget(Some("512")),Some(512));
    for raw in [None,Some("0"),Some("255"),Some("16385"),Some("-512"),Some("bad")]{assert_eq!(cache_budget(raw),None);}
    let mut c=SqliteConnection::establish(":memory:").unwrap();
    configure_cache(&mut c,Some(512)).unwrap();
    #[derive(QueryableByName)]struct Cache{#[diesel(sql_type=Integer)]cache_size:i32}
    let actual=sql_query("PRAGMA cache_size").get_result::<Cache>(&mut c).unwrap();
    assert_eq!(actual.cache_size,-512);
}
#[derive(QueryableByName)]struct Binding{#[diesel(sql_type=Text)]fingerprint:String}
pub fn fingerprint(op:&str,args:&Value)->String{format!("{:x}",Sha256::digest(json!({"operation":op,"arguments":args}).to_string().as_bytes()))}
fn check_binding(c:&mut SqliteConnection,id:&str,fp:&str)->Result<()>{
    let rows=sql_query("SELECT fingerprint FROM dispatch_bindings WHERE request_id=?").bind::<Text,_>(id).load::<Binding>(c)?;
    ensure!(rows.first().is_some_and(|b|b.fingerprint==fp),"request ID already used for a different or unverifiable operation");Ok(())
}
pub(crate) fn claim_bound(c:&mut SqliteConnection,id:&str,fp:&str)->Result<bool>{
    let n=sql_query("INSERT OR IGNORE INTO dispatch(request_id,state) VALUES(?,'dispatching')").bind::<Text,_>(id).execute(c)?;
    if n==0{check_binding(c,id,fp)?;return Ok(false)}
    sql_query("INSERT INTO dispatch_bindings(request_id,fingerprint) VALUES(?,?)").bind::<Text,_>(id).bind::<Text,_>(fp).execute(c)?;Ok(true)
}
#[derive(QueryableByName, Serialize, utoipa::ToSchema)]
pub struct Message {
    #[diesel(sql_type = Text)] pub chat: String,
    #[diesel(sql_type = Text)] pub id: String,
    #[diesel(sql_type = Text)] pub sender: String,
    #[diesel(sql_type = Text)] pub timestamp: String,
    #[diesel(sql_type = Integer)] pub own: i32,
    #[diesel(sql_type = Text)] pub text: String,
}
#[derive(QueryableByName, Serialize)]
pub struct Dispatch {
    #[diesel(sql_type = Text)] pub request_id: String,
    #[diesel(sql_type = Text)] pub state: String,
    #[diesel(sql_type = Text)] pub remote_id: String,
}
#[derive(QueryableByName)]
struct Counts { #[diesel(sql_type = BigInt)] messages:i64, #[diesel(sql_type = BigInt)] chats:i64 }
impl Store {
    pub(crate) fn read(&self)->Result<TrackedGuard<'_>>{self.1.lock(&self.0)}
    pub(crate) fn read_pool_size(&self)->usize{self.1.size()}
    pub fn counts(&self)->Result<(i64,i64)>{
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let a=sql_query("SELECT COUNT(*) AS messages,COUNT(DISTINCT chat) AS chats FROM messages").get_result::<Counts>(&mut *c)?;
        Ok((a.messages,a.chats))
    }
    pub fn open(path: &Path) -> Result<Self> {
        let mut c = SqliteConnection::establish(path.to_str().ok_or_else(||anyhow::anyhow!("invalid path"))?)?;
        sql_query("PRAGMA journal_mode=WAL").execute(&mut c)?;
        sql_query("PRAGMA synchronous=FULL").execute(&mut c)?;
        sql_query("PRAGMA busy_timeout=5000").execute(&mut c)?;
        let cache=cache_budget(std::env::var("V15_SQLITE_CACHE_KIB").ok().as_deref());
        configure_cache(&mut c,cache)?;
        sql_query("CREATE TABLE IF NOT EXISTS messages(chat TEXT NOT NULL,id TEXT NOT NULL,sender TEXT NOT NULL,timestamp TEXT NOT NULL,own INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS messages_recent ON messages(chat,timestamp DESC)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS messages_numeric_recent ON messages(chat,CAST(timestamp AS INTEGER) DESC,id DESC)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS v17_messages_chronology ON messages(chat,(CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END) DESC,id DESC)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS dispatch(request_id TEXT PRIMARY KEY,state TEXT NOT NULL,remote_id TEXT NOT NULL DEFAULT '')").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS dispatch_bindings(request_id TEXT PRIMARY KEY,fingerprint TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS message_meta(chat TEXT NOT NULL,id TEXT NOT NULL,sender_name TEXT NOT NULL DEFAULT '',media_type TEXT NOT NULL DEFAULT '',filename TEXT NOT NULL DEFAULT '',PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS chat_names(jid TEXT PRIMARY KEY,name TEXT NOT NULL)").execute(&mut c)?;
        crate::reads::init_group_directory(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY,value TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS calls(call_id TEXT PRIMARY KEY,peer TEXT NOT NULL,direction TEXT NOT NULL,ai INTEGER NOT NULL,state TEXT NOT NULL,created_ms INTEGER NOT NULL,ended_ms INTEGER,media_connected INTEGER NOT NULL DEFAULT 0)").execute(&mut c)?;
        sql_query("UPDATE calls SET state='interrupted_on_restart',ended_ms=CAST(unixepoch()*1000 AS INTEGER) WHERE ended_ms IS NULL").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS nicknames(jid TEXT PRIMARY KEY,nickname TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS media_refs(chat TEXT NOT NULL,id TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS uploads(id TEXT PRIMARY KEY,filename TEXT NOT NULL,data BLOB NOT NULL,expires_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS conversation_tasks(chat TEXT PRIMARY KEY,message_id TEXT NOT NULL,state TEXT NOT NULL,note TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS conversation_policies(chat TEXT PRIMARY KEY,payload TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS drafts(id TEXT PRIMARY KEY,chat TEXT NOT NULL,target TEXT NOT NULL,fp TEXT NOT NULL,text TEXT NOT NULL,upload_id TEXT NOT NULL,state TEXT NOT NULL,expires_ms INTEGER NOT NULL,remote TEXT NOT NULL)").execute(&mut c)?;
        sql_query("UPDATE drafts SET state='unknown_no_retry' WHERE state='dispatching'").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS reply_claims(chat TEXT NOT NULL,target TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(chat,target))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS activity(seq INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT NOT NULL,record_id TEXT NOT NULL,state TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS records(kind TEXT NOT NULL,id TEXT NOT NULL,chat TEXT NOT NULL,payload TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(kind,id))").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS records_chat ON records(kind,chat,updated_ms DESC)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS record_versions(seq INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT NOT NULL,id TEXT NOT NULL,payload TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS versions_record ON record_versions(kind,id,seq DESC)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS documents(chat TEXT NOT NULL,id TEXT NOT NULL,filename TEXT NOT NULL,text TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS media_interpretations(chat TEXT NOT NULL,id TEXT NOT NULL,analysis TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS polls(chat TEXT NOT NULL,id TEXT NOT NULL,creator TEXT NOT NULL,question TEXT NOT NULL,options TEXT NOT NULL,secret BLOB NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS poll_votes(chat TEXT NOT NULL,poll_id TEXT NOT NULL,event_id TEXT NOT NULL,voter TEXT NOT NULL,ts INTEGER NOT NULL,payload BLOB NOT NULL,iv BLOB NOT NULL,PRIMARY KEY(chat,poll_id,event_id))").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS poll_votes_order ON poll_votes(chat,poll_id,ts,event_id)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS read_evidence(chat TEXT PRIMARY KEY,read INTEGER NOT NULL,evidence_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS read_ranges(chat TEXT PRIMARY KEY,read INTEGER NOT NULL,evidence_ms INTEGER NOT NULL,last_message_id TEXT NOT NULL,range_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS history_ingest(seq INTEGER PRIMARY KEY AUTOINCREMENT,processed INTEGER NOT NULL,skipped INTEGER NOT NULL,status TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS call_proposals(call_id TEXT NOT NULL,action_id TEXT NOT NULL,payload TEXT NOT NULL,state TEXT NOT NULL,external_id TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(call_id,action_id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS action_execution_payloads(call_id TEXT NOT NULL,action_id TEXT NOT NULL,fingerprint TEXT NOT NULL,payload TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(call_id,action_id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS action_transitions(seq INTEGER PRIMARY KEY AUTOINCREMENT,call_id TEXT NOT NULL,action_id TEXT NOT NULL,from_state TEXT NOT NULL,to_state TEXT NOT NULL,external_id TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("INSERT INTO action_transitions(call_id,action_id,from_state,to_state,external_id,created_ms) SELECT call_id,action_id,'processing','unknown','',CAST(unixepoch()*1000 AS INTEGER) FROM call_proposals WHERE state='processing'").execute(&mut c)?;
        sql_query("UPDATE call_proposals SET state='unknown' WHERE state='processing'").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS auto_reply_events(chat TEXT NOT NULL,message_id TEXT NOT NULL,state TEXT NOT NULL,reply TEXT NOT NULL,remote TEXT NOT NULL,reason TEXT NOT NULL,created_ms INTEGER NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(chat,message_id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS auto_model_attempts(seq INTEGER PRIMARY KEY AUTOINCREMENT,chat TEXT NOT NULL,mid TEXT NOT NULL,model TEXT NOT NULL,attempt INTEGER NOT NULL,latency_ms INTEGER NOT NULL,result TEXT NOT NULL,at_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS auto_model_attempts_source ON auto_model_attempts(chat,mid,seq DESC)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS auto_reply_events_recent ON auto_reply_events(chat,updated_ms DESC)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS auto_reply_events_state_recent ON auto_reply_events(state,updated_ms DESC)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS v20_latency_samples(seq INTEGER PRIMARY KEY AUTOINCREMENT,queue_ms INTEGER NOT NULL,processing_ms INTEGER NOT NULL,total_ms INTEGER NOT NULL,at_ms INTEGER NOT NULL,state TEXT NOT NULL)").execute(&mut c)?;
        sql_query("UPDATE auto_reply_events SET state='unknown_no_retry',reason='restart_during_processing' WHERE state='processing'").execute(&mut c)?;
        // A crash mid-dispatch is ambiguous. Never automatically repeat a WhatsApp write.
        sql_query("UPDATE dispatch SET state='unknown_no_retry' WHERE state='dispatching'").execute(&mut c)?;
        crate::live_queue::init(&mut c)?;
        crate::guardian::init(&mut c)?;
        crate::ops_log::init(&mut c)?;
        crate::adaptive_feedback::init(&mut c)?;
        crate::memory_backfill::init(&mut c)?;
        crate::bark::init(&mut c)?;
        crate::gemini_decisions::init(&mut c)?;
        crate::provider_budget::init(&mut c)?;
        crate::cost_ledger::init(&mut c)?;
        crate::contact_profile::init(&mut c)?;
        crate::self_context::init(&mut c)?;
        crate::credentials::init(&mut c)?;
        crate::calendar::init(&mut c)?;
        crate::proactive::init(&mut c)?;
        crate::goals::init(&mut c)?;
        crate::command_engine::init(&mut c)?;
        crate::model_benchmark::init(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS organizer_events(id TEXT PRIMARY KEY,state TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS organizer_reminder_seen(work_id TEXT NOT NULL,remind_at TEXT NOT NULL,PRIMARY KEY(work_id,remind_at))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS learning_events(chat TEXT NOT NULL,id TEXT NOT NULL,state TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c)?;
        sql_query("UPDATE learning_events SET state='interrupted_no_retry' WHERE state='claimed'").execute(&mut c)?;
        crate::learning::init_queue(&mut c)?;
        crate::style_training::init(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS memory_vectors(kind TEXT NOT NULL,id TEXT NOT NULL,model TEXT NOT NULL,hash TEXT NOT NULL,vector BLOB NOT NULL,PRIMARY KEY(kind,id))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS provider_usage(day TEXT NOT NULL,kind TEXT NOT NULL,requests INTEGER NOT NULL,PRIMARY KEY(day,kind))").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS call_transcript(seq INTEGER PRIMARY KEY AUTOINCREMENT,call_id TEXT NOT NULL,speaker TEXT NOT NULL,text TEXT NOT NULL,at_ms INTEGER NOT NULL)").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS transcript_call ON call_transcript(call_id,seq)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS call_summaries(call_id TEXT PRIMARY KEY,payload TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS message_receipts(chat TEXT NOT NULL,id TEXT NOT NULL,actor TEXT NOT NULL,stage INTEGER NOT NULL,at_ms INTEGER NOT NULL,PRIMARY KEY(chat,id,actor))").execute(&mut c)?;
        sql_query("CREATE INDEX IF NOT EXISTS receipt_id ON message_receipts(id)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS saved_contacts(jid TEXT PRIMARY KEY,name TEXT NOT NULL)").execute(&mut c)?;
        sql_query("CREATE TABLE IF NOT EXISTS sticker_library(id TEXT PRIMARY KEY,data BLOB NOT NULL,metadata TEXT NOT NULL,model TEXT NOT NULL,vector BLOB,updated_ms INTEGER NOT NULL)").execute(&mut c)?;
        crate::people::init(&mut c)?;
        crate::webhook::init(&mut c)?;
        crate::integrators::init(&mut c)?;
        crate::dashboard::session_table(&mut c)?;
        crate::assistant::apply_media_default(&mut c,crate::assistant::media_default(),chrono::Utc::now().timestamp_millis())?;
        crate::assistant::apply_learning_defaults(&mut c,std::env::var("V14_LEARNING_DEFAULT").as_deref()==Ok("1"),chrono::Utc::now().timestamp_millis())?;
        let mut readers=Vec::new();
        if path!=Path::new(":memory:"){
            let n=std::env::var("V14_SQLITE_READERS").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(2).min(4);
            for _ in 0..n{let mut r=SqliteConnection::establish(path.to_str().ok_or_else(||anyhow::anyhow!("invalid path"))?)?;sql_query("PRAGMA query_only=ON").execute(&mut r)?;sql_query("PRAGMA busy_timeout=5000").execute(&mut r)?;configure_cache(&mut r,cache)?;readers.push(TrackedConnection::new(r,true));}
        }
        Ok(Self(TrackedConnection::new(c,false),ReadPool::new(readers),crate::catalog_cache::CatalogCache::new()))
    }
    pub fn ingest(&self,m: Message)->Result<()> {
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO messages(chat,id,sender,timestamp,own,text) VALUES(?,?,?,?,?,?) ON CONFLICT(chat,id) DO NOTHING")
            .bind::<Text,_>(m.chat).bind::<Text,_>(m.id).bind::<Text,_>(m.sender).bind::<Text,_>(m.timestamp).bind::<Integer,_>(m.own).bind::<Text,_>(m.text).execute(&mut *c)?;
        crate::events::publish("messages");Ok(())
    }
    pub fn recent(&self,chat:&str,limit:i32)->Result<Vec<Message>> {
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT chat,id,sender,timestamp,own,text FROM messages WHERE chat=? ORDER BY (CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END) DESC,id DESC LIMIT ?")
            .bind::<Text,_>(chat).bind::<Integer,_>(limit.clamp(1,100)).load(&mut *c)?)
    }
    pub fn claim_bound(&self,id:&str,fingerprint:&str)->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<bool,anyhow::Error,_>(|c|claim_bound(c,id,fingerprint))
    }
    pub fn replay(&self,id:&str,fingerprint:&str)->Result<Option<Value>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT request_id,state,remote_id FROM dispatch WHERE request_id=?").bind::<Text,_>(id).load::<Dispatch>(&mut *c)?;
        if let Some(d)=rows.first(){check_binding(&mut c,id,fingerprint)?;Ok(Some(json!({"duplicate":true,"state":d.state,"message_id":d.remote_id,"dispatch":d,"retry_unknown":false,"delivery_verified":false})))}
        else{Ok(None)}
    }
    #[cfg(test)]pub fn claim(&self,id:&str)->Result<bool> {
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("INSERT OR IGNORE INTO dispatch(request_id,state) VALUES(?,'dispatching')").bind::<Text,_>(id).execute(&mut *c)?==1)
    }
    pub fn finish(&self,id:&str,state:&str,remote_id:&str)->Result<()> {
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let n=sql_query("UPDATE dispatch SET state=?,remote_id=? WHERE request_id=? AND state='dispatching'")
            .bind::<Text,_>(state).bind::<Text,_>(remote_id).bind::<Text,_>(id).execute(&mut *c)?;
        ensure!(n==1,"dispatch not in progress");Ok(())
    }
    pub fn dispatch(&self,id:&str)->Result<Option<Dispatch>> {
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT request_id,state,remote_id FROM dispatch WHERE request_id=?").bind::<Text,_>(id).load::<Dispatch>(&mut *c)?.pop())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn no_duplicate_dispatch_or_ingest() {
        let db=Store::open(Path::new(":memory:")).unwrap();
        assert!(db.claim("a").unwrap());assert!(!db.claim("a").unwrap());
        db.finish("a","sent","remote").unwrap();
        assert_eq!(db.dispatch("a").unwrap().unwrap().state,"sent");
        for _ in 0..2 {db.ingest(Message{chat:"c".into(),id:"i".into(),sender:"s".into(),timestamp:"t".into(),own:0,text:"hello".into()}).unwrap();}
        assert_eq!(db.recent("c",100).unwrap().len(),1);
    }
}

#[derive(QueryableByName,Serialize)]
pub struct CallRecord {
    #[diesel(sql_type=Text)]pub call_id:String,
    #[diesel(sql_type=Text)]pub peer:String,
    #[diesel(sql_type=Text)]pub direction:String,
    #[diesel(sql_type=Integer)]pub ai:i32,
    #[diesel(sql_type=Text)]pub state:String,
    #[diesel(sql_type=BigInt)]pub created_ms:i64,
    #[diesel(sql_type=Nullable<BigInt>)]pub ended_ms:Option<i64>,
    #[diesel(sql_type=Integer)]pub media_connected:i32,
}
#[derive(QueryableByName)]struct Setting{#[diesel(sql_type=Text)]value:String}
impl Store{
    pub fn pause(&self)->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT value FROM settings WHERE key='outbound_pause'").load::<Setting>(&mut *c)?.first().is_some_and(|s|s.value=="1"))
    }
    pub fn set_pause(&self,paused:bool)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO settings(key,value) VALUES('outbound_pause',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind::<Text,_>(if paused{"1"}else{"0"}).execute(&mut *c)?;crate::events::publish("policy");Ok(())
    }
    pub fn ingest_meta(&self,m:Message,name:&str,media:&str,filename:&str)->Result<()>{
        self.ingest_meta_event(m,name,media,filename,false)
    }
    pub(crate) fn ingest_meta_event(&self,m:Message,name:&str,media:&str,filename:&str,live_inbound:bool)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<_,diesel::result::Error,_>(|c|{
            let inserted=sql_query("INSERT INTO messages(chat,id,sender,timestamp,own,text) VALUES(?,?,?,?,?,?) ON CONFLICT(chat,id) DO NOTHING")
                .bind::<Text,_>(&m.chat).bind::<Text,_>(&m.id).bind::<Text,_>(&m.sender).bind::<Text,_>(&m.timestamp).bind::<Integer,_>(m.own).bind::<Text,_>(&m.text).execute(c)?;
            if inserted==1&&live_inbound&&m.own==0{crate::webhook::enqueue_live(c,&m.chat,&m.id)?;}
            sql_query("INSERT INTO message_meta(chat,id,sender_name,media_type,filename) VALUES(?,?,?,?,?) ON CONFLICT(chat,id) DO NOTHING")
                .bind::<Text,_>(&m.chat).bind::<Text,_>(&m.id).bind::<Text,_>(name).bind::<Text,_>(media).bind::<Text,_>(filename).execute(c)?;
            if !name.is_empty() && m.own==0 && !m.chat.ends_with("@g.us") && m.sender==m.chat {
                sql_query("INSERT INTO chat_names(jid,name) VALUES(?,?) ON CONFLICT(jid) DO UPDATE SET name=excluded.name").bind::<Text,_>(&m.chat).bind::<Text,_>(name).execute(c)?;
            }
            Ok(())
        })?;crate::events::publish("messages");Ok(())
    }
    pub fn new_call(&self,id:&str,peer:&str,direction:&str,ai:bool)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO calls(call_id,peer,direction,ai,state,created_ms) VALUES(?,?,?,?,?,?)").bind::<Text,_>(id).bind::<Text,_>(peer).bind::<Text,_>(direction).bind::<Integer,_>(i32::from(ai)).bind::<Text,_>(if direction=="inbound"{"accepted"}else{"offer_sent"}).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(&mut *c)?;crate::events::publish("calls");Ok(())
    }
    pub fn call_media(&self,id:&str)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("UPDATE calls SET media_connected=1,state='media_ready' WHERE call_id=? AND ended_ms IS NULL").bind::<Text,_>(id).execute(&mut *c)?;crate::events::publish("calls");Ok(())
    }
    pub fn finish_call(&self,id:&str,media:bool,state:&str)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<(),anyhow::Error,_>(|c|{
            let t=chrono::Utc::now().timestamp_millis();
            let changed=sql_query("UPDATE calls SET media_connected=MAX(media_connected,?),state=?,ended_ms=? WHERE call_id=? AND ended_ms IS NULL").bind::<Integer,_>(i32::from(media)).bind::<Text,_>(state).bind::<BigInt,_>(t).bind::<Text,_>(id).execute(c)?;
            if changed==1{sql_query("INSERT INTO activity(kind,record_id,state,created_ms) SELECT 'bark_call',call_id,?,? FROM calls WHERE call_id=? AND ai=1").bind::<Text,_>(state).bind::<BigInt,_>(t).bind::<Text,_>(id).execute(c)?;}Ok(())
        })?;
        drop(c);crate::events::publish("calls");Ok(())
    }
    pub fn calls(&self,id:Option<&str>,limit:i32)->Result<Vec<CallRecord>>{
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT call_id,peer,direction,ai,state,created_ms,ended_ms,media_connected FROM calls WHERE (? IS NULL OR call_id=?) ORDER BY created_ms DESC LIMIT ?")
            .bind::<Nullable<Text>,_>(id).bind::<Nullable<Text>,_>(id).bind::<Integer,_>(limit.clamp(1,100)).load(&mut *c)?)
    }
}

#[cfg(test)]mod dispatch_binding_tests{use super::*;
#[test]fn stable_id_cannot_cross_recipient_or_operation(){
    let s=Store::open(Path::new(":memory:")).unwrap();
    let a=fingerprint("send",&json!({"recipient":"1","text":"hello"}));
    let b=fingerprint("send",&json!({"recipient":"2","text":"hello"}));
    assert!(s.claim_bound("fixture",&a).unwrap());
    assert!(!s.claim_bound("fixture",&a).unwrap());
    assert!(s.claim_bound("fixture",&b).is_err());
    assert!(s.replay("fixture",&b).is_err());
    s.finish("fixture","accepted","remote").unwrap();
    assert_eq!(s.replay("fixture",&a).unwrap().unwrap()["message_id"],"remote");
    assert!(s.finish("fixture","unknown_no_retry","").is_err());
    assert!(s.claim("legacy").unwrap());assert!(s.claim_bound("legacy",&a).is_err());
}}

#[derive(QueryableByName)]struct ReceiptRow{#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]actor:String,#[diesel(sql_type=Integer)]stage:i32,#[diesel(sql_type=BigInt)]at_ms:i64}
impl Store{
    pub(crate) fn record_receipt(&self,chat:&str,id:&str,actor:&str,stage:i32,at:i64)->Result<()>{
        if !(2..=4).contains(&stage)||id.is_empty()||actor.is_empty(){return Ok(())}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO message_receipts(chat,id,actor,stage,at_ms) VALUES(?,?,?,?,?) ON CONFLICT(chat,id,actor) DO UPDATE SET stage=excluded.stage,at_ms=MAX(at_ms,excluded.at_ms) WHERE excluded.stage>=stage").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<Text,_>(actor).bind::<Integer,_>(stage).bind::<BigInt,_>(at).execute(&mut *c)?;Ok(())
    }
    pub(crate) fn receipts(&self,id:&str)->Result<Value>{
        if id.is_empty(){return Ok(json!([]))}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let r=sql_query("SELECT chat,actor,stage,at_ms FROM message_receipts WHERE id=? LIMIT 200").bind::<Text,_>(id).load::<ReceiptRow>(&mut *c)?;
        Ok(json!(r.into_iter().map(|r|json!({"chat_jid":r.chat,"actor":r.actor,"stage":r.stage,"at_ms":r.at_ms})).collect::<Vec<_>>()))
    }
    pub(crate) fn record_contact(&self,j:&str,name:&str)->Result<()>{
        ensure!(name.len()<=256&&!name.is_empty(),"invalid name");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO saved_contacts(jid,name) VALUES(?,?) ON CONFLICT(jid) DO UPDATE SET name=excluded.name").bind::<Text,_>(j).bind::<Text,_>(name).execute(&mut *c)?;Ok(())
    }
}

impl Store{pub(crate) fn remove_contact_book(&self,j:&str)->Result<()>{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;sql_query("DELETE FROM saved_contacts WHERE jid=?").bind::<Text,_>(j).execute(&mut *c)?;Ok(())}}

#[cfg(test)]
mod migration_tests;
