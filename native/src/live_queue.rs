//! Durable live-input queue. Only the authenticated live observer enqueues.
/// Pending input can resume within the freshness window. Claimed work is never replayed.
use crate::{store::Store,autopilot::Job};
use anyhow::{Result,ensure};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt};
use serde_json::{Value,json};
use std::collections::HashSet;
const DEBOUNCE_MS:i64=15_000;
fn adaptive_enabled()->bool{std::env::var("V17_ADAPTIVE_DEBOUNCE").as_deref()==Ok("1")}
fn quiet_delay(text:&str,count:i64,media:&str)->i64{if !media.is_empty()||count!=1||crate::memory_backfill::credential_hint(text){return DEBOUNCE_MS}let t=text.trim();if t.ends_with('?')&&t.split_whitespace().count()>=5{5000}else{DEBOUNCE_MS}}
pub const FRESH_MS:i64=300_000;
// Rolling, per-chat handover. Never mutate the owner's permanent automation policy.
pub const OWNER_QUIET_MS:i64=180_000;
// Passive reads get a bounded pause; an actual owner message retains the full handover.
const OWNER_READ_QUIET_MS:i64=90_000;
fn now()->i64{chrono::Utc::now().timestamp_millis()}
#[derive(QueryableByName)]struct Entry{#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=BigInt)]timestamp_ms:i64,#[diesel(sql_type=BigInt)]queued_ms:i64}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
fn decision(c:&mut SqliteConnection,chat:&str,id:&str,state:&str,reason:&str,t:i64)->Result<bool>{
    Ok(sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,?,?,'','',?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<Text,_>(state).bind::<Text,_>(reason).bind::<BigInt,_>(t).bind::<BigInt,_>(t).execute(c)?==1)
}
#[derive(QueryableByName)]struct Hold{#[diesel(sql_type=BigInt)]until_ms:i64}
pub(crate) fn owner_hold_until(c:&mut SqliteConnection,chat:&str,t:i64)->Result<i64>{
    // Own-message echoes may precede the dispatch receipt. Until provenance is
    // resolved we err on the side of waiting, never replying over the owner.
    let row=sql_query("SELECT COALESCE(MAX(MIN(x.ms,?) + CASE WHEN x.id LIKE 'owner-read-%' THEN ? ELSE ? END),0) AS until_ms FROM (SELECT id,observed_ms AS ms FROM live_owner_activity WHERE chat=? AND observed_ms>? UNION ALL SELECT id,CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END AS ms FROM messages WHERE chat=? AND own=1 AND CAST(timestamp AS INTEGER)>=?) x WHERE x.ms>? AND x.ms<=? AND NOT EXISTS(SELECT 1 FROM dispatch d WHERE d.remote_id=x.id AND d.request_id LIKE 'auto-%' AND d.remote_id<>'') AND NOT EXISTS(SELECT 1 FROM auto_reply_events e WHERE e.chat=? AND e.remote=x.id AND e.remote<>'')")
        .bind::<BigInt,_>(t).bind::<BigInt,_>(OWNER_READ_QUIET_MS).bind::<BigInt,_>(OWNER_QUIET_MS)
        .bind::<Text,_>(chat).bind::<BigInt,_>(t-OWNER_QUIET_MS).bind::<Text,_>(chat).bind::<BigInt,_>((t-OWNER_QUIET_MS)/1000).bind::<BigInt,_>(t-OWNER_QUIET_MS).bind::<BigInt,_>(t+5000).bind::<Text,_>(chat).get_result::<Hold>(c)?;
    let explicit=sql_query("SELECT COALESCE(MAX(until_ms),0) AS until_ms FROM v18_command_hold WHERE chat=? AND until_ms>?").bind::<Text,_>(chat).bind::<BigInt,_>(t).get_result::<Hold>(c)?.until_ms;
    Ok(explicit.max(if row.until_ms>t{row.until_ms}else{0}))
}
pub fn init(c:&mut SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS v18_command_hold(chat TEXT PRIMARY KEY,until_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("DELETE FROM v18_command_hold WHERE until_ms<=CAST(unixepoch()*1000 AS INTEGER)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS live_owner_activity(chat TEXT NOT NULL,id TEXT NOT NULL,observed_ms INTEGER NOT NULL,PRIMARY KEY(chat,id))").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS live_owner_activity_recent ON live_owner_activity(chat,observed_ms DESC)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS dispatch_auto_remote ON dispatch(remote_id) WHERE remote_id<>''").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS live_jobs(chat TEXT NOT NULL,id TEXT NOT NULL,timestamp_ms INTEGER NOT NULL,queued_ms INTEGER NOT NULL,state TEXT NOT NULL DEFAULT 'queued',PRIMARY KEY(chat,id))").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS live_jobs_state ON live_jobs(state,queued_ms,chat)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS live_jobs_chat ON live_jobs(chat,state,timestamp_ms,queued_ms)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_live_jobs_expiry ON live_jobs(timestamp_ms) WHERE state='queued'").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS live_group_targets(chat TEXT NOT NULL,id TEXT NOT NULL,timestamp_ms INTEGER NOT NULL,PRIMARY KEY(chat,id))").execute(c)?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) SELECT chat,id,'unknown_no_retry','','','restart_after_claim',queued_ms,? FROM live_jobs WHERE state='claimed'").bind::<BigInt,_>(now()).execute(c)?;
        sql_query("DELETE FROM live_jobs WHERE state='claimed'").execute(c)?;Ok(())
    })
}
fn cleanup_queued(c:&mut SqliteConnection,t:i64)->Result<(usize,usize,usize)>{
            // Coalesce only provably older expired inputs, retaining the newest
            // unresolved input per chat as an actual expiry even if disconnected.
            // Do not guess same-timestamp ordering without persisted message evidence.
            let superseded=sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) SELECT j.chat,j.id,'superseded','','','coalesced_newer_input',j.queued_ms,? FROM live_jobs j WHERE j.state='queued' AND j.timestamp_ms<=? AND EXISTS(SELECT 1 FROM live_jobs k WHERE k.chat=j.chat AND k.state='queued' AND k.timestamp_ms>j.timestamp_ms)").bind::<BigInt,_>(t).bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
            sql_query("DELETE FROM live_jobs WHERE state='queued' AND timestamp_ms<=? AND EXISTS(SELECT 1 FROM auto_reply_events e WHERE e.chat=live_jobs.chat AND e.message_id=live_jobs.id AND e.state='superseded' AND e.reason='coalesced_newer_input')").bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
            // A confirmed outgoing message after the input means the latest target
            // has changed. A read receipt or mere typing is NOT a reply.
            let handled=sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) SELECT j.chat,j.id,'handled_outgoing','','','newer_message_or_owner_reply',j.queued_ms,? FROM live_jobs j WHERE j.state='queued' AND j.timestamp_ms<=? AND EXISTS(SELECT 1 FROM messages m WHERE m.chat=j.chat AND m.own=1 AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)>j.timestamp_ms AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)<=? AND NOT EXISTS(SELECT 1 FROM dispatch d WHERE d.remote_id=m.id AND d.request_id LIKE 'auto-%') AND NOT EXISTS(SELECT 1 FROM auto_reply_events e WHERE e.chat=j.chat AND e.remote=m.id AND e.remote<>''))").bind::<BigInt,_>(t).bind::<BigInt,_>(t-FRESH_MS).bind::<BigInt,_>(t).execute(c)?;
            sql_query("DELETE FROM live_jobs WHERE state='queued' AND timestamp_ms<=? AND EXISTS(SELECT 1 FROM auto_reply_events e WHERE e.chat=live_jobs.chat AND e.message_id=live_jobs.id AND e.state='handled_outgoing' AND e.reason='newer_message_or_owner_reply')").bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
            let expired=sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) SELECT chat,id,'expired','','','expired_in_queue',queued_ms,? FROM live_jobs WHERE state='queued' AND timestamp_ms<=?").bind::<BigInt,_>(t).bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
            sql_query("DELETE FROM live_jobs WHERE state='queued' AND timestamp_ms<=?").bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
    Ok((expired,superseded,handled))
}
impl Store{
    // Guardian performs only the existing safe cleanup, not queue claiming.
    pub(crate) fn guardian_reconcile_queue(&self)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let t=now();
        let result=c.transaction::<_,anyhow::Error,_>(|c|{
            let (expired,superseded,handled)=cleanup_queued(c,t)?;
            let details=json!({"expired":expired,"superseded":superseded,"handled_by_outgoing":handled,"claimed":0});
            crate::guardian::record_repair(c,"live_queue_cleanup",expired+superseded+handled,&details,t)?;
            Ok(details)
        })?;
        drop(c);
        if ["expired","superseded","handled_by_outgoing"].iter().any(|k|result[*k].as_u64().unwrap_or(0)>0){crate::events::publish("decisions");}
        Ok(result)
    }
    pub fn observe_owner_activity(&self,chat:&str,id:&str,stamp:i64)->Result<()>{
        let t=now();
        if !(crate::autopilot::private_chat(chat)||crate::autopilot::group_chat(chat))||id.is_empty()||stamp<t-OWNER_QUIET_MS||stamp>t+5000{return Ok(())}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("DELETE FROM live_owner_activity WHERE observed_ms<=?").bind::<BigInt,_>(t-OWNER_QUIET_MS).execute(&mut *c)?;
        sql_query("INSERT OR IGNORE INTO live_owner_activity(chat,id,observed_ms) VALUES(?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<BigInt,_>(stamp.min(t)).execute(&mut *c)?;
        Ok(())
    }
    pub fn observe_owner_read(&self,chat:&str,stamp:i64)->Result<()>{
        // A live read on a linked owner device gives the owner time to answer.
        // Never treat offline/history read state as a fresh activity.
        let t=now();
        if stamp<t-15_000||stamp>t+5000{return Ok(())}
        self.observe_owner_activity(chat,&format!("owner-read-{stamp}"),stamp)
    }
    pub fn owner_hold(&self,chat:&str)->Result<i64>{let mut c=self.read()?;owner_hold_until(&mut *c,chat,now())}
    pub fn enqueue_live(&self,j:&Job)->Result<bool>{self.enqueue_verified(j,false)}
    pub(crate) fn enqueue_group_live(&self,j:&Job)->Result<bool>{self.enqueue_verified(j,true)}
    pub(crate) fn group_target_verified(&self,j:&Job)->Result<bool>{
        let mut c=self.read()?;
        Ok(sql_query("SELECT COUNT(*) AS n FROM live_group_targets t JOIN group_directory g ON g.jid=t.chat JOIN live_jobs q ON q.chat=t.chat AND q.id=t.id AND q.timestamp_ms=t.timestamp_ms WHERE t.chat=? AND t.id=? AND t.timestamp_ms=? AND q.state='claimed'").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).bind::<BigInt,_>(j.timestamp_ms).get_result::<Count>(&mut *c)?.n==1)
    }
    pub(crate) fn group_quote_is_owner(&self,chat:&str,id:&str)->Result<bool>{let mut c=self.read()?;Ok(sql_query("SELECT COUNT(*) AS n FROM messages WHERE chat=? AND id=? AND own=1").bind::<Text,_>(chat).bind::<Text,_>(id).get_result::<Count>(&mut *c)?.n==1)}
    fn enqueue_verified(&self,j:&Job,directed_group:bool)->Result<bool>{
        if directed_group!=crate::autopilot::group_chat(&j.chat)||(!directed_group&&!crate::autopilot::private_chat(&j.chat)){return Ok(false)}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let (queued,decision_changed)=c.transaction::<(bool,bool),anyhow::Error,_>(|c|{
            if sql_query("SELECT COUNT(*) AS n FROM auto_reply_events WHERE chat=? AND message_id=?").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).get_result::<Count>(c)?.n>0{return Ok((false,false))}
            // A redelivery of an existing input is not a new job, even at capacity.
            // Otherwise a queue-full decision can suppress the already queued input.
            if sql_query("SELECT COUNT(*) AS n FROM live_jobs WHERE chat=? AND id=?").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).get_result::<Count>(c)?.n>0{return Ok((false,false))}
            let t=now();
            if directed_group{
                let policy=crate::assistant::policy(c,&j.chat)?;
                if !crate::autopilot::eligible(&policy,j)||sql_query("SELECT COUNT(*) AS n FROM group_directory WHERE jid=?").bind::<Text,_>(&j.chat).get_result::<Count>(c)?.n!=1{return Ok((false,false))}
                sql_query("DELETE FROM live_group_targets WHERE timestamp_ms<=? OR NOT EXISTS(SELECT 1 FROM live_jobs q WHERE q.chat=live_group_targets.chat AND q.id=live_group_targets.id)").bind::<BigInt,_>(t-FRESH_MS).execute(c)?;
            }
            let pending=sql_query("SELECT COUNT(*) AS n FROM live_jobs").get_result::<Count>(c)?.n;
            if pending>=2048{let changed=decision(c,&j.chat,&j.id,"blocked_before_dispatch","persistent_queue_full",t)?;return Ok((false,changed))}
            let n=sql_query("INSERT OR IGNORE INTO live_jobs(chat,id,timestamp_ms,queued_ms) VALUES(?,?,?,?)").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).bind::<BigInt,_>(j.timestamp_ms).bind::<BigInt,_>(t).execute(c)?;
            if n==1&&directed_group{sql_query("INSERT OR REPLACE INTO live_group_targets(chat,id,timestamp_ms) VALUES(?,?,?)").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).bind::<BigInt,_>(j.timestamp_ms).execute(c)?;}
            Ok((n==1,false))
        })?;
        drop(c);
        if decision_changed{crate::events::publish("decisions");}
        Ok(queued)
    }
    pub fn queue_claim(&self,active:&HashSet<String>,limit:usize,ready:bool)->Result<Vec<Job>>{
        // Read-only admission: no write transaction while idle, disconnected,
        // waiting for quiet time, or all eligible chats are owner-held.
        // Expiry always proceeds independently of provider capacity.
        {
            let mut r=self.read()?;let t=now();
            let expired=sql_query("SELECT EXISTS(SELECT 1 FROM live_jobs INDEXED BY v20_live_jobs_expiry WHERE state='queued' AND timestamp_ms<=?) AS n").bind::<BigInt,_>(t-FRESH_MS).get_result::<Count>(&mut *r)?.n!=0;
            if !expired{
                if !ready||limit==0{return Ok(vec![])}
                #[derive(QueryableByName)]struct Candidate{#[diesel(sql_type=Text)]chat:String}
                let rows=sql_query("SELECT j.chat FROM live_jobs j WHERE j.state='queued' GROUP BY j.chat HAVING MAX(j.queued_ms)<=? AND NOT EXISTS(SELECT 1 FROM live_jobs k WHERE k.chat=j.chat AND k.state='claimed')").bind::<BigInt,_>(t-if adaptive_enabled(){5000}else{DEBOUNCE_MS}).load::<Candidate>(&mut *r)?;
                let mut possible=false;
                for row in rows{if !active.contains(&row.chat)&&owner_hold_until(&mut *r,&row.chat,t)?<=t{possible=true;break}}
                if !possible{return Ok(vec![])}
            }
        }
        // All positive admission observations are rechecked under the writer;
        // the read-only fast path can delay a claim, never authorize one.
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let (rows,changed)=c.transaction::<(Vec<Job>,bool),anyhow::Error,_>(|c|{
            let t=now();
            let (expired,superseded,handled)=cleanup_queued(c,t)?;
            if !ready||limit==0{return Ok((vec![],expired>0||superseded>0||handled>0))}
            // Latest per chat after quiet window. Never discard work from a different chat.
            let rows=sql_query("SELECT j.chat,j.id,j.timestamp_ms,j.queued_ms FROM live_jobs j WHERE j.state='queued' AND NOT EXISTS(SELECT 1 FROM live_jobs claimed WHERE claimed.chat=j.chat AND claimed.state='claimed') AND NOT EXISTS(SELECT 1 FROM live_jobs k WHERE k.chat=j.chat AND k.state='queued' AND (k.timestamp_ms>j.timestamp_ms OR (k.timestamp_ms=j.timestamp_ms AND (COALESCE((SELECT rowid FROM messages WHERE chat=k.chat AND id=k.id),0)>COALESCE((SELECT rowid FROM messages WHERE chat=j.chat AND id=j.id),0) OR (COALESCE((SELECT rowid FROM messages WHERE chat=k.chat AND id=k.id),0)=COALESCE((SELECT rowid FROM messages WHERE chat=j.chat AND id=j.id),0) AND (k.queued_ms>j.queued_ms OR (k.queued_ms=j.queued_ms AND k.id>j.id))))))) AND (SELECT MAX(k.queued_ms) FROM live_jobs k WHERE k.chat=j.chat AND k.state='queued')<=? ORDER BY j.timestamp_ms,j.queued_ms,j.chat LIMIT 2048").bind::<BigInt,_>(t-if adaptive_enabled(){5000}else{DEBOUNCE_MS}).load::<Entry>(c)?;
            let mut out=Vec::new();let mut changed=expired>0||superseded>0||handled>0;
            for row in rows.into_iter().filter(|r|!active.contains(&r.chat)){
                if out.len()>=limit{break}
                // Keep the latest incoming input queued during the owner's activity;
                // regular freshness and latest-target checks still apply on resume.
                if owner_hold_until(c,&row.chat,t)?>t{continue}
                if adaptive_enabled(){
                    #[derive(QueryableByName)]struct Input{#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=Text)]media:String,#[diesel(sql_type=BigInt)]n:i64}
                    let input=sql_query("SELECT COALESCE(m.text,'') AS content,COALESCE(x.media_type,'') AS media,(SELECT COUNT(*) FROM live_jobs k WHERE k.chat=? AND k.state='queued') AS n FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.id=?").bind::<Text,_>(&row.chat).bind::<Text,_>(&row.chat).bind::<Text,_>(&row.id).load::<Input>(c)?.pop();
                    let delay=if crate::autopilot::private_chat(&row.chat){input.map(|v|quiet_delay(&v.content,v.n,&v.media)).unwrap_or(DEBOUNCE_MS)}else{DEBOUNCE_MS};
                    let last=sql_query("SELECT COALESCE(MAX(queued_ms),0) AS n FROM live_jobs WHERE chat=? AND state='queued'").bind::<Text,_>(&row.chat).get_result::<Count>(c)?.n;
                    if last>t-delay{continue}
                }
                // Record coalesced inputs, never claim they were answered.
                let coalesced=sql_query("INSERT OR IGNORE INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) SELECT chat,id,'superseded','','','coalesced_newer_input',queued_ms,? FROM live_jobs WHERE chat=? AND state='queued' AND id!=?").bind::<BigInt,_>(t).bind::<Text,_>(&row.chat).bind::<Text,_>(&row.id).execute(c)?;
                changed|=coalesced>0;
                sql_query("DELETE FROM live_jobs WHERE chat=? AND state='queued' AND id!=?").bind::<Text,_>(&row.chat).bind::<Text,_>(&row.id).execute(c)?;
                sql_query("UPDATE live_jobs SET state='claimed' WHERE chat=? AND id=? AND state='queued'").bind::<Text,_>(&row.chat).bind::<Text,_>(&row.id).execute(c)?;
                super::telemetry::QUEUE_DELAY.observe_us(t.saturating_sub(row.queued_ms).max(0) as u64*1000);
                out.push(Job{chat:row.chat,id:row.id,timestamp_ms:row.timestamp_ms});
            }Ok((out,changed))
        })?;
        drop(c);
        if changed{crate::events::publish("decisions");}
        Ok(rows)
    }
    pub fn queue_finish(&self,j:&Job)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let changed=c.transaction::<bool,anyhow::Error,_>(|c|{
            let inserted=decision(c,&j.chat,&j.id,"failed_no_retry","missing_terminal_decision",now())?;
            let updated=sql_query("UPDATE auto_reply_events SET state='unknown_no_retry',reason='interrupted_processing',updated_ms=? WHERE chat=? AND message_id=? AND state='processing'").bind::<BigInt,_>(now()).bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).execute(c)?;
            sql_query("DELETE FROM live_jobs WHERE chat=? AND id=?").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).execute(c)?;
            sql_query("DELETE FROM live_group_targets WHERE chat=? AND id=?").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).execute(c)?;
            Ok(inserted||updated>0)
        })?;
        drop(c);
        if changed{crate::events::publish("decisions");}
        Ok(())
    }
    pub fn queue_status(&self)->Result<Value>{
        let mut c=self.read()?;
        let n=sql_query("SELECT COUNT(*) AS n FROM live_jobs WHERE state='queued'").get_result::<Count>(&mut *c)?.n;
        let active=sql_query("SELECT COUNT(*) AS n FROM live_jobs WHERE state='claimed'").get_result::<Count>(&mut *c)?.n;
        let expired=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events WHERE reason='expired_in_queue'").get_result::<Count>(&mut *c)?.n;
        let success=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events WHERE state IN ('accepted','draft_ready')").get_result::<Count>(&mut *c)?.n;
        // Use the latest queued input per chat. Old superseded messages do not predict a missed reply.
        let t=now();
        let expired_hour=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events WHERE reason='expired_in_queue' AND updated_ms>=? AND updated_ms<=?").bind::<BigInt,_>(t-3_600_000).bind::<BigInt,_>(t).get_result::<Count>(&mut *c)?.n;
        let expired_day=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events WHERE reason='expired_in_queue' AND updated_ms>=? AND updated_ms<=?").bind::<BigInt,_>(t-86_400_000).bind::<BigInt,_>(t).get_result::<Count>(&mut *c)?.n;
        let latest_min=sql_query("SELECT COALESCE(MIN(latest),0) AS n FROM (SELECT MAX(timestamp_ms) AS latest FROM live_jobs WHERE state='queued' GROUP BY chat)").get_result::<Count>(&mut *c)?.n;
        let risk=sql_query("SELECT COUNT(*) AS n FROM (SELECT MAX(timestamp_ms) AS latest FROM live_jobs WHERE state='queued' GROUP BY chat) WHERE latest<=?").bind::<BigInt,_>(t-FRESH_MS*4/5).get_result::<Count>(&mut *c)?.n;
        let oldest=if latest_min>0{Some(t.saturating_sub(latest_min).max(0))}else{None};
        Ok(json!({"pending":n,"claimed":active,"expired_total":expired,"expired_last_hour":expired_hour,"expired_last_24h":expired_day,"successful_terminal_total":success,"latest_input_oldest_age_ms":oldest,"chats_near_deadline":risk,"deadline_warning_ms":FRESH_MS*4/5,"debounce_ms":DEBOUNCE_MS,"adaptive_debounce":adaptive_enabled(),"adaptive_question_ms":5000,"freshness_ms":FRESH_MS,"owner_quiet_ms":OWNER_QUIET_MS,"owner_read_quiet_ms":OWNER_READ_QUIET_MS,"persistent":true}))
    }
}
#[cfg(test)]mod tests{use super::*;#[test]fn queue_is_durable_and_coalesces_without_dispatch(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let t=now()-1000;let a=Job{chat:"111@lid".into(),id:"a".into(),timestamp_ms:t};let b=Job{chat:a.chat.clone(),id:"b".into(),timestamp_ms:t+1};assert!(st.enqueue_live(&a).unwrap());assert!(!st.enqueue_live(&a).unwrap());assert!(st.enqueue_live(&b).unwrap());assert!(st.queue_claim(&HashSet::new(),1,false).unwrap().is_empty());{let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();}let r=st.queue_claim(&HashSet::new(),1,true).unwrap();assert_eq!(r.len(),1);assert_eq!(r[0].id,"b");assert_eq!(st.reply_events(&a.chat,10).unwrap()["events"][0]["state"],"superseded");st.queue_finish(&b).unwrap();assert_eq!(st.queue_status().unwrap()["pending"],0);}}

#[cfg(test)]
mod resilience_tests {
    use super::*;
    fn job(chat:&str,id:&str,t:i64)->Job {
        Job{chat:chat.into(),id:id.into(),timestamp_ms:t}
    }
    fn quiet(st:&Store) {
        let mut c=st.0.lock().unwrap();
        sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();
    }
    #[test]
    fn saturated_queue_preserves_existing_input() {
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let t=now()-1000;
        let existing=job("111@lid","original",t);
        assert!(st.enqueue_live(&existing).unwrap());
        {
            let mut c=st.0.lock().unwrap();
            sql_query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<2047) INSERT INTO live_jobs(chat,id,timestamp_ms,queued_ms) SELECT '222@lid',CAST(n AS TEXT),?,? FROM seq")
                .bind::<BigInt,_>(t).bind::<BigInt,_>(t).execute(&mut *c).unwrap();
        }
        assert_eq!(st.queue_status().unwrap()["pending"],2048);
        assert!(!st.enqueue_live(&existing).unwrap());
        assert_eq!(st.reply_events(&existing.chat,10).unwrap()["events"].as_array().unwrap().len(),0);
        let fresh=job("333@lid","new",t);
        assert!(!st.enqueue_live(&fresh).unwrap());
        assert_eq!(st.reply_events(&fresh.chat,10).unwrap()["events"][0]["reason"],"persistent_queue_full");
        quiet(&st);
        let mut blocked=HashSet::new();blocked.insert("222@lid".to_string());
        let claimed=st.queue_claim(&blocked,1,true).unwrap();
        assert_eq!(claimed.len(),1);assert_eq!(claimed[0].id,"original");
    }
    #[test]
    fn distinct_chats_progress_while_active_chat_waits() {
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let t=now()-1000;
        let a=job("111@lid","a",t);
        let b=job("222@lid","b",t);
        let c=job("333@lid","c",t);
        for j in [&a,&b,&c] {assert!(st.enqueue_live(j).unwrap());}
        quiet(&st);
        let mut active=HashSet::new();active.insert(a.chat.clone());
        let rows=st.queue_claim(&active,2,true).unwrap();
        assert_eq!(rows.len(),2);
        assert!(rows.iter().any(|j|j.chat==b.chat));
        assert!(rows.iter().any(|j|j.chat==c.chat));
        assert_eq!(st.queue_status().unwrap()["pending"],1);
        assert_eq!(st.queue_status().unwrap()["claimed"],2);
        for j in rows {st.queue_finish(&j).unwrap();}
        let rows=st.queue_claim(&HashSet::new(),1,true).unwrap();
        assert_eq!(rows[0].id,a.id);
    }
    #[test]
    fn durable_claim_blocks_same_chat_even_without_in_memory_tracking() {
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let t=now()-1000;
        let a=job("111@lid","first",t);
        let b=job("111@lid","second",t+1);
        assert!(st.enqueue_live(&a).unwrap());quiet(&st);
        assert_eq!(st.queue_claim(&HashSet::new(),1,true).unwrap()[0].id,a.id);
        assert!(st.enqueue_live(&b).unwrap());quiet(&st);
        assert!(st.queue_claim(&HashSet::new(),1,true).unwrap().is_empty());
        st.queue_finish(&a).unwrap();
        assert_eq!(st.queue_claim(&HashSet::new(),1,true).unwrap()[0].id,b.id);
    }
    #[test]
    fn expired_input_is_terminal_even_when_disconnected() {
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let a=job("111@lid","expired",now()-FRESH_MS-1000);
        assert!(st.enqueue_live(&a).unwrap());
        assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
        assert_eq!(st.queue_status().unwrap()["pending"],0);
        assert_eq!(st.reply_events(&a.chat,10).unwrap()["events"][0]["state"],"expired");
        assert!(!st.enqueue_live(&a).unwrap());
    }
    #[test]
    fn restart_preserves_pending_but_never_replays_claimed() {
        let root=std::env::temp_dir().join(format!("v14-live-queue-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        let path=root.join("fixture.sqlite");
        let t=now()-1000;
        let a=job("111@lid","claimed",t);
        let b=job("222@lid","pending",t);
        {
            let st=Store::open(&path).unwrap();
            assert!(st.enqueue_live(&a).unwrap());
            assert!(st.enqueue_live(&b).unwrap());
            quiet(&st);
            let mut blocked=HashSet::new();blocked.insert(b.chat.clone());
            assert_eq!(st.queue_claim(&blocked,1,true).unwrap()[0].id,a.id);
        }
        {
            let st=Store::open(&path).unwrap();
            assert_eq!(st.reply_events(&a.chat,10).unwrap()["events"][0]["state"],"unknown_no_retry");
            assert!(!st.enqueue_live(&a).unwrap());
            let rows=st.queue_claim(&HashSet::new(),2,true).unwrap();
            assert_eq!(rows.len(),1);assert_eq!(rows[0].id,b.id);
            st.queue_finish(&b).unwrap();
            assert_eq!(st.queue_status().unwrap()["claimed"],0);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]mod ordering_tests{
 use super::*;
 #[test]fn same_second_queue_and_snapshot_agree(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let t=now()-1000;let chat="123@lid";
    for id in ["z_first","a_second"]{
      st.ingest(crate::store::Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:t.to_string(),own:0,text:"fixture".into()}).unwrap();
      assert!(st.enqueue_live(&Job{chat:chat.into(),id:id.into(),timestamp_ms:t}).unwrap());
    }
    {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();}
    let rows=st.queue_claim(&HashSet::new(),1,true).unwrap();assert_eq!(rows[0].id,"a_second");
    assert_eq!(st.conversation(chat,20).unwrap()["reply_to"],"a_second");
 }
}

#[cfg(test)]mod passive_read_handover_tests{use super::*;
#[test]fn passive_read_resumes_at_ninety_seconds_but_manual_message_keeps_three_minutes(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";let stamp=now();
 st.observe_owner_read(chat,stamp).unwrap();
 {let mut c=st.read().unwrap();assert!(owner_hold_until(&mut c,chat,stamp+OWNER_READ_QUIET_MS-1).unwrap()>stamp+OWNER_READ_QUIET_MS-1);
 assert_eq!(owner_hold_until(&mut c,chat,stamp+OWNER_READ_QUIET_MS+1).unwrap(),0);}
 st.observe_owner_activity(chat,"manual",stamp).unwrap();
 {let mut c=st.read().unwrap();assert_eq!(owner_hold_until(&mut c,chat,stamp+OWNER_READ_QUIET_MS+1).unwrap(),stamp+OWNER_QUIET_MS);
 assert_eq!(owner_hold_until(&mut c,chat,stamp+OWNER_QUIET_MS+1).unwrap(),0);}
}
}
#[cfg(test)]mod owner_handover_tests{
 use super::*;
 #[test]fn owner_activity_is_per_chat_and_expires_and_excludes_ai(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let t=now();let chat="123@lid";let other="456@lid";
  st.observe_owner_activity(chat,"manual",t).unwrap();
  assert!(st.owner_hold(chat).unwrap()>t);
  assert_eq!(st.owner_hold(other).unwrap(),0);
  let a=Job{chat:chat.into(),id:"in".into(),timestamp_ms:t};let b=Job{chat:other.into(),id:"other".into(),timestamp_ms:t};
  st.enqueue_live(&a).unwrap();st.enqueue_live(&b).unwrap();
  {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();}
  let claimed=st.queue_claim(&HashSet::new(),2,true).unwrap();assert_eq!(claimed.len(),1);assert_eq!(claimed[0].chat,other);
  {let mut c=st.0.lock().unwrap();assert_eq!(owner_hold_until(&mut *c,chat,t+OWNER_QUIET_MS+1).unwrap(),0);sql_query("UPDATE live_owner_activity SET observed_ms=observed_ms-181000").execute(&mut *c).unwrap();}
  let resumed=st.queue_claim(&HashSet::new(),2,true).unwrap();assert_eq!(resumed.len(),1);assert_eq!(resumed[0].chat,chat);
  st.observe_owner_activity(chat,"bot",t).unwrap();assert!(st.owner_hold(chat).unwrap()>t);
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO dispatch(request_id,state,remote_id) VALUES('auto-fixture','accepted','bot')").execute(&mut *c).unwrap();}
  assert_eq!(st.owner_hold(chat).unwrap(),0);
 }
}


#[cfg(test)]
mod guardian_finalization_tests {
    use super::*;
    #[test]
    fn repeat_local_finalization_never_requeues_or_overwrites_terminal_outcome(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let j=Job{chat:"111@lid".into(),id:"interrupted".into(),timestamp_ms:now()-1000};
        assert!(st.enqueue_live(&j).unwrap());
        {
            let mut c=st.0.lock().unwrap();
            sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();
            sql_query("INSERT INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,?,'processing','','','',?,?)")
                .bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).bind::<BigInt,_>(now()).bind::<BigInt,_>(now()).execute(&mut *c).unwrap();
        }
        let rows=st.queue_claim(&HashSet::new(),1,true).unwrap();
        assert_eq!(rows.len(),1);
        st.queue_finish(&j).unwrap();
        st.queue_finish(&j).unwrap();
        assert_eq!(st.queue_status().unwrap()["claimed"],0);
        let events=st.reply_events(&j.chat,10).unwrap();
        assert_eq!(events["events"].as_array().unwrap().len(),1);
        assert_eq!(events["events"][0]["state"],"unknown_no_retry");
        assert!(!st.enqueue_live(&j).unwrap());
    }
}

#[cfg(test)]mod expiry_coalescing_tests{
 use super::*;
 #[test]fn expired_predecessor_with_fresh_successor_is_superseded_without_dispatch(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let t=now();
  let a=Job{chat:"111@lid".into(),id:"old".into(),timestamp_ms:t-FRESH_MS-1000};
  let b=Job{chat:a.chat.clone(),id:"fresh".into(),timestamp_ms:t};
  let c=Job{chat:"222@lid".into(),id:"alone".into(),timestamp_ms:a.timestamp_ms};
  assert!(st.enqueue_live(&a).unwrap());assert!(st.enqueue_live(&b).unwrap());assert!(st.enqueue_live(&c).unwrap());
  assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
  assert_eq!(st.reply_events(&a.chat,10).unwrap()["events"][0]["state"],"superseded");
  assert_eq!(st.reply_events(&c.chat,10).unwrap()["events"][0]["state"],"expired");
  assert_eq!(st.queue_status().unwrap()["pending"],1);
  assert_eq!(st.queue_status().unwrap()["expired_total"],1);
 }
}

#[cfg(test)]mod deadline_risk_tests{
 use super::*;
 #[test]fn only_latest_per_chat_contributes_to_deadline_risk(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let t=now();
  for (chat,id,age) in [("111@lid","old",290000),("111@lid","new",1000),("222@lid","risk",260000)]{
   assert!(st.enqueue_live(&Job{chat:chat.into(),id:id.into(),timestamp_ms:t-age}).unwrap());
  }
  let q=st.queue_status().unwrap();
  assert_eq!(q["chats_near_deadline"],1);
  assert!(q["latest_input_oldest_age_ms"].as_i64().unwrap()>=260000);
 }
}

#[cfg(test)]mod expiry_evidence_tests{
 use super::*;
 fn j(chat:&str,id:&str,t:i64)->Job{Job{chat:chat.into(),id:id.into(),timestamp_ms:t}}
 #[test]fn expired_burst_counts_latest_unresolved_only(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let t=now()-FRESH_MS-10000;
    for x in [j("111@lid","one",t),j("111@lid","two",t+1000),j("111@lid","three",t+2000),j("222@lid","other",t)]{assert!(st.enqueue_live(&x).unwrap());}
    assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
    assert_eq!(st.queue_status().unwrap()["expired_total"],2);
    let e=st.reply_events("111@lid",10).unwrap();
    assert_eq!(e["events"].as_array().unwrap().iter().filter(|v|v["state"]=="superseded").count(),2);
 }
 #[test]fn newer_manual_outgoing_is_evidence_but_read_or_ai_is_not(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let t=now()-FRESH_MS-10000;
    for (chat,id) in [("111@lid","manual"),("222@lid","bot"),("333@lid","read")]{assert!(st.enqueue_live(&j(chat,id,t)).unwrap());}
    for (chat,id) in [("111@lid","manual-out"),("222@lid","bot-out")]{st.ingest(crate::store::Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:(t+1000).to_string(),own:1,text:"fixture".into()}).unwrap();}
    {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO dispatch(request_id,state,remote_id) VALUES('auto-fixture','accepted','bot-out')").execute(&mut *c).unwrap();}
    st.observe_owner_read("333@lid",now()).unwrap();
    assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
    assert_eq!(st.reply_events("111@lid",10).unwrap()["events"][0]["state"],"handled_outgoing");
    assert_eq!(st.reply_events("222@lid",10).unwrap()["events"][0]["state"],"expired");
    assert_eq!(st.reply_events("333@lid",10).unwrap()["events"][0]["state"],"expired");
    assert_eq!(st.queue_status().unwrap()["expired_total"],2);
 }
}

#[cfg(test)]mod deadline_priority_tests{
 use super::*;
 #[test]fn earlier_deadline_precedes_older_enqueue_across_chats(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let t=now();
  let first=Job{chat:"111@lid".into(),id:"first".into(),timestamp_ms:t-2000};
  let urgent=Job{chat:"222@lid".into(),id:"urgent".into(),timestamp_ms:t-FRESH_MS+30000};
  assert!(st.enqueue_live(&first).unwrap());assert!(st.enqueue_live(&urgent).unwrap());
  {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();
   sql_query("UPDATE live_jobs SET queued_ms=queued_ms-1000 WHERE id='first'").execute(&mut *c).unwrap();}
  let rows=st.queue_claim(&HashSet::new(),1,true).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].id,"urgent");
 }
}

#[cfg(test)]mod group_queue_tests{use super::*;
#[test]fn group_queue_requires_verified_ingress_and_durable_exact_target(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let t=now();let j=Job{chat:"123@g.us".into(),id:"a".into(),timestamp_ms:t};assert!(!st.enqueue_live(&j).unwrap());assert!(!st.enqueue_group_live(&j).unwrap());{let mut c=st.0.lock().unwrap();sql_query("INSERT INTO group_directory(jid,subject) VALUES('123@g.us','fixture')").execute(&mut *c).unwrap();sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?)").bind::<Text,_>(&j.chat).bind::<Text,_>(json!({"mode":"automatic","scope":crate::autopilot::GROUP_SCOPE,"allow_freeform":true,"confirmed_by_user":true,"paused":false,"activated_ms":t-1000}).to_string()).execute(&mut *c).unwrap();}assert!(st.enqueue_group_live(&j).unwrap());assert!(!st.group_target_verified(&j).unwrap());{let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();}assert_eq!(st.queue_claim(&HashSet::new(),1,true).unwrap().len(),1);assert!(st.group_target_verified(&j).unwrap());st.queue_finish(&j).unwrap();assert!(!st.group_target_verified(&j).unwrap());}}

#[cfg(test)]mod v17_debounce_tests{use super::*;#[test]fn only_standalone_full_questions_accelerate(){assert_eq!(quiet_delay("a che ora ci vediamo domani?",1,""),5000);assert_eq!(quiet_delay("a che ora ci vediamo domani?",2,""),DEBOUNCE_MS);assert_eq!(quiet_delay("a che ora ci vediamo domani?",1,"audio"),DEBOUNCE_MS);assert_eq!(quiet_delay("ma quindi",1,""),DEBOUNCE_MS);assert_eq!(quiet_delay("qual è il tuo password di accesso?",1,""),DEBOUNCE_MS);assert_eq!(quiet_delay("a che ora ci vediamo domani?",0,""),DEBOUNCE_MS);}}

#[cfg(test)]mod v17_queue_stress_tests{
 use super::*;
 #[test]fn hundred_chat_coalescing_disconnect_owner_hold_and_restart_sequences(){
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("queue.sqlite");let t=now();
  {
   let st=Store::open(&path).unwrap();
   for i in 0..100{
    let chat=format!("{}@lid",10000+i);let ts=if i%4==2{t-FRESH_MS-3000}else{t-1000};
    for k in 0..2{
     let j=Job{chat:chat.clone(),id:format!("m{k}"),timestamp_ms:ts+k};
     assert!(st.enqueue_live(&j).unwrap());assert!(!st.enqueue_live(&j).unwrap());
    }
    if i%4==1{st.observe_owner_activity(&chat,"owner",t).unwrap();}
   }
   {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET queued_ms=queued_ms-16000").execute(&mut *c).unwrap();}
   assert!(st.queue_claim(&HashSet::new(),100,false).unwrap().is_empty());
   let claimed=st.queue_claim(&HashSet::new(),100,true).unwrap();assert_eq!(claimed.len(),50);
   assert!(claimed.iter().all(|j|j.id=="m1"));
   assert!(st.queue_claim(&HashSet::new(),100,true).unwrap().is_empty());
   for j in claimed{let n=j.chat.trim_end_matches("@lid").parse::<i32>().unwrap()-10000;if n%4==0{st.queue_finish(&j).unwrap();}}
   assert_eq!(st.queue_status().unwrap()["claimed"],25);
  }
  {
   let st=Store::open(&path).unwrap();
   assert_eq!(st.queue_status().unwrap()["claimed"],0);
   assert!(st.queue_claim(&HashSet::new(),100,true).unwrap().is_empty());
   for i in 0..100{
    let chat=format!("{}@lid",10000+i);let v=st.reply_events(&chat,10).unwrap();
    if i%4==3{assert!(v["events"].as_array().unwrap().iter().any(|e|e["state"]=="unknown_no_retry"));}
    if i%4==2{assert!(v["events"].as_array().unwrap().iter().any(|e|e["state"]=="expired"));}
    if i%4!=1{assert!(!st.enqueue_live(&Job{chat,id:"m1".into(),timestamp_ms:t-999}).unwrap());}
   }
   {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_owner_activity SET observed_ms=observed_ms-?").bind::<BigInt,_>(OWNER_QUIET_MS+1000).execute(&mut *c).unwrap();}
   let rows=st.queue_claim(&HashSet::new(),100,true).unwrap();assert_eq!(rows.len(),25);assert!(rows.iter().all(|j|j.id=="m1"));
   for j in rows{st.queue_finish(&j).unwrap();}
   assert_eq!(st.queue_status().unwrap()["pending"],0);assert_eq!(st.queue_status().unwrap()["claimed"],0);
   let mut c=st.read().unwrap();assert_eq!(sql_query("SELECT COUNT(*) AS n FROM auto_reply_events").get_result::<Count>(&mut *c).unwrap().n,200);
   assert_eq!(sql_query("SELECT COUNT(*) AS n FROM dispatch").get_result::<Count>(&mut *c).unwrap().n,0);
  }
 }
}

impl Store{
 pub(crate) fn command_hold(&self,chat:&str,until:i64)->Result<()>{
  ensure!(crate::autopilot::private_chat(chat)||crate::autopilot::group_chat(chat),"invalid chat");
  ensure!(until==0||(until>now()&&until<=now()+86_400_000),"invalid pause duration");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   if until==0{sql_query("DELETE FROM v18_command_hold WHERE chat=?").bind::<Text,_>(chat).execute(c)?;}else{sql_query("INSERT INTO v18_command_hold(chat,until_ms) VALUES(?,?) ON CONFLICT(chat) DO UPDATE SET until_ms=excluded.until_ms").bind::<Text,_>(chat).bind::<BigInt,_>(until).execute(c)?;}
   sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('conversation_policy',?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(if until==0{"command_hold_cleared"}else{"command_hold_set"}).bind::<BigInt,_>(now()).execute(c)?;Ok(())
  })?;crate::events::publish("policy");Ok(())
 }
}
#[cfg(test)]mod explicit_hold_tests{use super::*;#[test]fn explicit_hold_exact_chat_expiry_and_clear(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";let t=now();st.command_hold(chat,t+60000).unwrap();assert_eq!(st.owner_hold(chat).unwrap(),t+60000);assert_eq!(st.owner_hold("456@lid").unwrap(),0);{let mut c=st.0.lock().unwrap();assert_eq!(owner_hold_until(&mut c,chat,t+60001).unwrap(),0);}st.command_hold(chat,0).unwrap();assert_eq!(st.owner_hold(chat).unwrap(),0);}}

#[cfg(test)]mod guardian_queue_repair_tests{
    use super::*;
    #[test]fn cleanup_never_claims_fresh_jobs_or_replays_claimed_jobs(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let t=now();
        {let mut c=st.0.lock().unwrap();
        for (chat,id,stamp,state) in [("111@lid","expired",t-FRESH_MS-1000,"queued"),("222@lid","fresh",t-1000,"queued"),("333@lid","claimed",t-FRESH_MS-1000,"claimed")]{
            sql_query("INSERT INTO live_jobs(chat,id,timestamp_ms,queued_ms,state) VALUES(?,?,?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<BigInt,_>(stamp).bind::<BigInt,_>(stamp).bind::<Text,_>(state).execute(&mut *c).unwrap();
        }}
        assert_eq!(st.guardian_reconcile_queue().unwrap()["expired"],1);
        assert_eq!(st.guardian_reconcile_queue().unwrap()["expired"],0);
        let q=st.queue_status().unwrap();assert_eq!(q["pending"],1);assert_eq!(q["claimed"],1);
        let journal=crate::guardian::journal_status(&st).unwrap();
        assert_eq!(journal["recent_repairs"].as_array().unwrap().len(),1);
        assert_eq!(journal["recent_repairs"][0]["kind"],"live_queue_cleanup");
    }
}

#[cfg(test)]mod v20_poll_tests{use super::*;
 #[test]fn idle_or_blocked_poll_never_claims_but_expiry_still_runs(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let t=now();
  let j=Job{chat:"111@lid".into(),id:"poll-fixture".into(),timestamp_ms:t};
  assert!(st.enqueue_live(&j).unwrap());
  assert!(st.queue_claim(&HashSet::new(),1,true).unwrap().is_empty());
  assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
  {let mut c=st.0.lock().unwrap();sql_query("UPDATE live_jobs SET timestamp_ms=?,queued_ms=? WHERE id='poll-fixture'").bind::<BigInt,_>(t-FRESH_MS-1).bind::<BigInt,_>(t-FRESH_MS-1).execute(&mut *c).unwrap();}
  assert!(st.queue_claim(&HashSet::new(),0,false).unwrap().is_empty());
  assert_eq!(st.queue_status().unwrap()["pending"],0);
 }
}
