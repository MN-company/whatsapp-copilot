//! Owner-response evidence for adaptive evaluation. No training export or policy mutation.
use crate::store::Store;
use anyhow::{Result,ensure};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
use serde_json::{Value,json};
use std::collections::BTreeMap;

const WINDOW_MS:i64=7*86_400_000;
const MAX_ROWS:i64=512;
#[derive(QueryableByName)]
struct Pair {
    #[diesel(sql_type=Text)] chat:String,
    #[diesel(sql_type=Text)] state:String,
    #[diesel(sql_type=Text)] reason:String,
    #[diesel(sql_type=Text)] content:String,
    #[diesel(sql_type=Text)] media:String,
    #[diesel(sql_type=BigInt)] source_ms:i64,
    #[diesel(sql_type=BigInt)] owner_ms:i64,
}
// Only the immediately following message is considered. Absence of a reply is
// NOT a negative training label. Exclude known dispatches and ambiguous ties.
fn pairs(st:&Store,t:i64)->Result<Vec<Pair>>{
    let mut c=st.read()?;
    Ok(sql_query("WITH eligible AS (
      SELECT e.chat,e.message_id,e.state,e.reason,substr(m.text,1,4097) AS content,COALESCE(x.media_type,'') AS media,CAST(m.timestamp AS INTEGER) AS source_ms
      FROM auto_reply_events e JOIN messages m ON m.chat=e.chat AND m.id=e.message_id
      JOIN conversation_policies p ON p.chat=e.chat
      LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id
      WHERE e.created_ms>=? AND m.own=0 AND e.state IN ('skipped','needs_owner','handled_outgoing','draft_ready')
      AND json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1
      AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0
      AND COALESCE(json_extract(p.payload,'$.paused'),1)=0
      AND CAST(m.timestamp AS INTEGER)>COALESCE(json_extract(p.payload,'$.activated_ms'),9223372036854775807)
      ORDER BY e.created_ms DESC LIMIT ?
    ), paired AS (
      SELECT e.*, (SELECT n.rowid FROM messages n WHERE n.chat=e.chat AND CAST(n.timestamp AS INTEGER)>e.source_ms
      ORDER BY CAST(n.timestamp AS INTEGER),n.rowid LIMIT 1) AS next_row
      FROM eligible e
    )
    SELECT e.chat,e.state,e.reason,e.content,e.media,e.source_ms,CAST(n.timestamp AS INTEGER) AS owner_ms
    FROM paired e JOIN messages n ON n.rowid=e.next_row
    LEFT JOIN message_meta x ON x.chat=n.chat AND x.id=n.id
    WHERE n.own=1 AND n.text<>'' AND COALESCE(x.media_type,'')=''
    AND CAST(n.timestamp AS INTEGER)<=e.source_ms+300000
    AND NOT EXISTS(SELECT 1 FROM messages z WHERE z.chat=e.chat AND z.id<>n.id AND CAST(z.timestamp AS INTEGER)=CAST(n.timestamp AS INTEGER))
    AND NOT EXISTS(SELECT 1 FROM messages z WHERE z.chat=e.chat AND z.id<>e.message_id AND CAST(z.timestamp AS INTEGER)=e.source_ms)
    AND NOT EXISTS(SELECT 1 FROM dispatch d WHERE d.remote_id=n.id AND d.remote_id<>'')
    AND NOT EXISTS(SELECT 1 FROM auto_reply_events a WHERE a.chat=n.chat AND a.remote=n.id AND a.remote<>'')")
        .bind::<BigInt,_>(t-WINDOW_MS).bind::<BigInt,_>(MAX_ROWS).load::<Pair>(&mut *c)?)
}
fn evaluate(st:&Store)->Result<Value>{
    let t=chrono::Utc::now().timestamp_millis();
    let mut counts=BTreeMap::<(String,String),u64>::new();
    let mut total=0u64;
    let mut skipped_questions=0u64;
    for p in pairs(st,t)?{
        if !crate::autopilot::private_chat(&p.chat)||p.owner_ms>t||p.owner_ms<=p.source_ms{continue}
        let policy=st.policy(&p.chat)?;
        if policy["confirmed_by_user"]!=true||policy["learn_persona"]!=true||policy["paused"]!=false||policy["legacy_review_required"]==true{continue}
        if !policy["expires_at"].is_null()&&!policy["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>t){continue}
        if !crate::policy_window::allows(&policy["active_window"],p.source_ms){continue}
        let intent=crate::system1::predict(&p.content,&p.media).intent;
        if p.state=="skipped"&&p.reason=="no_response_needed"&&intent==crate::system1::Intent::Question{skipped_questions+=1;}
        *counts.entry((intent.label().to_owned(),p.state)).or_default()+=1;
        total+=1;
    }
    Ok(json!({"window_days":7,"candidate_limit":MAX_ROWS,"observed_owner_followups":total,
        "question_skip_review_candidates":skipped_questions,"ground_truth":false,"silence_used_as_label":false,
        "policy_updates":false,"external_training":false,"rows":counts.into_iter().map(|((intent,state),n)|json!({"intent":intent,"previous_state":state,"count":n})).collect::<Vec<_>>()}))
}
pub fn init(c:&mut diesel::SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS decision_owner_feedback(chat TEXT NOT NULL,mid TEXT NOT NULL,event_updated_ms INTEGER NOT NULL,label TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(chat,mid))").execute(c)?;
    Ok(())
}
pub fn save(st:&Store,chat:&str,mid:&str,revision:i64,label:&str)->Result<Value>{
    ensure!(crate::autopilot::private_chat(chat)&&!mid.is_empty()&&mid.len()<=256,"invalid feedback target");
    ensure!(matches!(label,"correct"|"should_reply"|"should_skip"|"should_review"|"remove"),"invalid feedback label");
    let mut c=st.0.lock()?;
    let result=c.transaction::<Value,anyhow::Error,_>(|c|{
        if label=="remove"{
            sql_query("DELETE FROM decision_owner_feedback WHERE chat=? AND mid=? AND event_updated_ms=?").bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<BigInt,_>(revision).execute(c)?;
        }else{
            let p=crate::assistant::policy(c,chat)?;
            ensure!(p["confirmed_by_user"]==true&&p["learn_persona"]==true&&p["paused"]==false&&p["legacy_review_required"]!=true,"feedback learning not authorized");
            ensure!(p["expires_at"].is_null()||p["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>chrono::Utc::now().timestamp_millis()),"feedback learning not authorized");
            #[derive(QueryableByName)]struct Found{#[diesel(sql_type=BigInt)]n:i64}
            let found=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events e JOIN messages m ON m.chat=e.chat AND m.id=e.message_id WHERE e.chat=? AND e.message_id=? AND e.updated_ms=? AND e.state IN ('accepted','draft_ready','needs_owner','skipped') AND m.own=0 AND CAST(m.timestamp AS INTEGER)>?")
                .bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<BigInt,_>(revision).bind::<BigInt,_>(p["activated_ms"].as_i64().unwrap_or(i64::MAX)).get_result::<Found>(c)?;
            ensure!(found.n==1,"feedback target changed");
            sql_query("INSERT INTO decision_owner_feedback(chat,mid,event_updated_ms,label,updated_ms) VALUES(?,?,?,?,?) ON CONFLICT(chat,mid) DO UPDATE SET event_updated_ms=excluded.event_updated_ms,label=excluded.label,updated_ms=excluded.updated_ms")
                .bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<BigInt,_>(revision).bind::<Text,_>(label).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
        }
        Ok(json!({"recorded":label!="remove","removed":label=="remove","policy_changed":false,"message_sent":false}))
    });
    drop(c);
    if result.is_ok(){crate::personal_decision::invalidate();}
    result
}
/// Explicit, revision-bound corrections become few-shot decision evidence.
pub(crate) fn decision_examples(st:&Store,chat:&str,policy:&Value)->Result<Vec<Value>>{
 if !crate::autopilot::private_chat(chat)||policy["confirmed_by_user"]!=true||policy["learn_persona"]!=true||policy["paused"]!=false||policy["legacy_review_required"]==true{return Ok(vec![])}
 let now=chrono::Utc::now().timestamp_millis();
 if !crate::policy_window::allows(&policy["active_window"],now)||(!policy["expires_at"].is_null()&&!policy["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>now)){return Ok(vec![])}
 #[derive(QueryableByName)]struct Example{#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]source_ms:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT substr(m.text,1,400) AS content,f.label,e.state,CAST(m.timestamp AS INTEGER) AS source_ms FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms JOIN messages m ON m.chat=f.chat AND m.id=f.mid LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE f.chat=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND CAST(m.timestamp AS INTEGER)>? AND f.label IN ('should_reply','should_skip','should_review','correct') ORDER BY f.updated_ms DESC LIMIT 12")
  .bind::<Text,_>(chat).bind::<BigInt,_>(policy["activated_ms"].as_i64().unwrap_or(i64::MAX)).load::<Example>(&mut *c)?;
 Ok(rows.into_iter().filter(|r|!r.content.trim().is_empty()&&!crate::memory_backfill::secret_hint(&r.content)&&crate::policy_window::allows(&policy["active_window"],r.source_ms)).map(|r|json!({"incoming_example":r.content,"owner_label":r.label,"previous_state":r.state})).collect())
}
pub fn label_counts(st:&Store)->Result<Value>{
    #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=BigInt)]n:i64}
    let mut c=st.read()?;
    let rows=sql_query("SELECT f.label,COUNT(*) AS n FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms JOIN messages m ON m.chat=f.chat AND m.id=f.mid JOIN conversation_policies p ON p.chat=f.chat WHERE json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1 AND COALESCE(json_extract(p.payload,'$.paused'),1)=0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 AND (json_extract(p.payload,'$.expires_at') IS NULL OR julianday(json_extract(p.payload,'$.expires_at'))>julianday('now')) AND CAST(m.timestamp AS INTEGER)>COALESCE(json_extract(p.payload,'$.activated_ms'),9223372036854775807) GROUP BY f.label").load::<Row>(&mut *c)?;
    Ok(json!({"explicit_owner_labels":rows.iter().map(|r|r.n).sum::<i64>(),"counts":rows.into_iter().map(|r|(r.label,json!(r.n))).collect::<serde_json::Map<String,Value>>(),"training_activated":false}))
}
pub fn status()->Value{
    SNAPSHOT.lock().map(|g|g.clone().unwrap_or_else(||json!({"state":"not_evaluated","ground_truth":false}))).unwrap_or_else(|_|json!({"state":"unavailable"}))
}
static SNAPSHOT:std::sync::Mutex<Option<Value>>=std::sync::Mutex::new(None);
pub async fn run(s:std::sync::Arc<crate::App>){
    use crate::guardian::Outcome;
    use std::sync::atomic::Ordering;
    loop{
        if !s.client_running.load(Ordering::Acquire){return}
        s.guardian.begin("adaptive_feedback");
        if !s.guardian.maintenance_allowed(){tokio::time::sleep(s.guardian.finish("adaptive_feedback",Outcome::Skipped)).await;continue}
        let st=s.store.clone();
        let result=tokio::task::spawn_blocking(move||{
            if !crate::system1::enabled()||st.pause()?{return Ok::<_,anyhow::Error>(None)}
            evaluate(&st).map(Some)
        }).await;
        let (snapshot,outcome)=match result{
            Ok(Ok(Some(mut v)))=>{v["state"]=json!("evaluated");v["checked_at"]=json!(chrono::Utc::now().to_rfc3339());(v,Outcome::Healthy)},
            Ok(Ok(None))=>(json!({"state":"disabled_or_paused","ground_truth":false}),Outcome::Skipped),
            _=>(json!({"state":"unavailable","ground_truth":false}),Outcome::Failed)
        };
        if let Ok(mut g)=SNAPSHOT.lock(){*g=Some(snapshot);}
        let delay=s.guardian.finish("adaptive_feedback",outcome);
        tokio::time::sleep(delay).await;
    }
}
#[cfg(test)]mod tests{
    use super::*;
    use crate::store::Message;
    #[test]fn owner_followup_is_evidence_not_a_negative_label_for_silence(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let chat="123@lid";let t=chrono::Utc::now().timestamp_millis();
        for (id,own,offset,txt) in [("a",0,-9000,"quando arrivi?"),("b",1,-8000,"domani"),("c",0,-7000,"grazie"),("d",0,-6000,"ciao")]{
            st.ingest(Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:(t+offset).to_string(),own,text:txt.into()}).unwrap();
        }
        let mut c=st.0.lock().unwrap();
        let p=json!({"confirmed_by_user":true,"learn_persona":true,"paused":false,"activated_ms":t-20000});
        sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?)").bind::<Text,_>(chat).bind::<Text,_>(p.to_string()).execute(&mut *c).unwrap();
        for id in ["a","c"]{
            sql_query("INSERT INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,?,'skipped','','','no_response_needed',?,?)").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<BigInt,_>(t-5000).bind::<BigInt,_>(t-5000).execute(&mut *c).unwrap();
        }
        drop(c);
        let v=evaluate(&st).unwrap();
        assert_eq!(v["observed_owner_followups"],1);assert_eq!(v["question_skip_review_candidates"],1);assert_eq!(v["ground_truth"],false);
    }
}

#[cfg(test)]mod explicit_feedback_tests{
 use super::*;
 #[test]fn feedback_requires_matching_revision_and_is_reversible(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let chat="123@lid";let t=chrono::Utc::now().timestamp_millis();
    st.ingest(crate::store::Message{chat:chat.into(),id:"a".into(),sender:chat.into(),timestamp:(t-1000).to_string(),own:0,text:"fixture".into()}).unwrap();
    let mut c=st.0.lock().unwrap();
    let p=json!({"confirmed_by_user":true,"learn_persona":true,"paused":false,"activated_ms":t-2000});
    sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?)").bind::<Text,_>(chat).bind::<Text,_>(p.to_string()).execute(&mut *c).unwrap();
    sql_query("INSERT INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,'a','skipped','','','no_response_needed',?,?)").bind::<Text,_>(chat).bind::<BigInt,_>(t).bind::<BigInt,_>(t).execute(&mut *c).unwrap();
    drop(c);
    assert!(save(&st,chat,"a",t-1,"should_reply").is_err());
    assert!(save(&st,"456@lid","a",t,"should_reply").is_err());
    assert_eq!(save(&st,chat,"a",t,"should_reply").unwrap()["message_sent"],false);
    save(&st,chat,"a",t,"correct").unwrap();
    assert_eq!(label_counts(&st).unwrap()["explicit_owner_labels"],1);
    save(&st,chat,"a",t,"remove").unwrap();
    assert_eq!(label_counts(&st).unwrap()["explicit_owner_labels"],0);
 }
}
