//! Owner-response evidence for adaptive evaluation. No training export or policy mutation.
use crate::store::Store;
use anyhow::{Context,Result,ensure};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
use serde_json::{Value,json};

pub fn init(c:&mut diesel::SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS decision_owner_feedback(chat TEXT NOT NULL,mid TEXT NOT NULL,event_updated_ms INTEGER NOT NULL,label TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(chat,mid))").execute(c)?;
    // Blind evaluations are separate from live few-shot feedback and never sent to a provider.
    sql_query("CREATE TABLE IF NOT EXISTS v17_blind_review(chat TEXT NOT NULL,mid TEXT NOT NULL,revision TEXT NOT NULL,label TEXT NOT NULL,expected_reply TEXT NOT NULL,observed_state TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(chat,mid))").execute(c)?;
    sql_query("CREATE TRIGGER IF NOT EXISTS v17_blind_review_source_revision AFTER UPDATE ON messages WHEN OLD.text IS NOT NEW.text OR OLD.sender IS NOT NEW.sender OR OLD.own IS NOT NEW.own OR OLD.timestamp IS NOT NEW.timestamp OR OLD.chat IS NOT NEW.chat OR OLD.id IS NOT NEW.id BEGIN DELETE FROM v17_blind_review WHERE chat=OLD.chat AND mid=OLD.id; END").execute(c)?;
    sql_query("CREATE TRIGGER IF NOT EXISTS v17_blind_review_source_delete AFTER DELETE ON messages BEGIN DELETE FROM v17_blind_review WHERE chat=OLD.chat AND mid=OLD.id; END").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v17_blind_predictions(chat TEXT NOT NULL,mid TEXT NOT NULL,revision TEXT NOT NULL,engine_revision TEXT NOT NULL,actual_state TEXT NOT NULL,reply TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(chat,mid,revision,engine_revision))").execute(c)?;
    sql_query("CREATE TRIGGER IF NOT EXISTS v17_blind_prediction_delete AFTER DELETE ON v17_blind_review BEGIN DELETE FROM v17_blind_predictions WHERE chat=OLD.chat AND mid=OLD.mid; END").execute(c)?;
    // A label describes the original incoming evidence, not a later edit.
    sql_query("CREATE TRIGGER IF NOT EXISTS v17_feedback_source_revision AFTER UPDATE ON messages WHEN OLD.text IS NOT NEW.text OR OLD.sender IS NOT NEW.sender OR OLD.own IS NOT NEW.own OR OLD.timestamp IS NOT NEW.timestamp OR OLD.chat IS NOT NEW.chat OR OLD.id IS NOT NEW.id BEGIN DELETE FROM decision_owner_feedback WHERE chat=OLD.chat AND mid=OLD.id; END").execute(c)?;
    sql_query("CREATE TRIGGER IF NOT EXISTS v17_feedback_source_delete AFTER DELETE ON messages BEGIN DELETE FROM decision_owner_feedback WHERE chat=OLD.chat AND mid=OLD.id; END").execute(c)?;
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
            let found=sql_query("SELECT COUNT(*) AS n FROM auto_reply_events e JOIN messages m ON m.chat=e.chat AND m.id=e.message_id WHERE e.chat=? AND e.message_id=? AND e.updated_ms=? AND e.state IN ('accepted','draft_ready','needs_owner','skipped') AND m.own=0 AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)>?")
                .bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<BigInt,_>(revision).bind::<BigInt,_>(p["activated_ms"].as_i64().unwrap_or(i64::MAX)).get_result::<Found>(c)?;
            ensure!(found.n==1,"feedback target changed");
            sql_query("INSERT INTO decision_owner_feedback(chat,mid,event_updated_ms,label,updated_ms) VALUES(?,?,?,?,?) ON CONFLICT(chat,mid) DO UPDATE SET event_updated_ms=excluded.event_updated_ms,label=excluded.label,updated_ms=excluded.updated_ms")
                .bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<BigInt,_>(revision).bind::<Text,_>(label).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
        }
        Ok(json!({"recorded":label!="remove","removed":label=="remove","policy_changed":false,"message_sent":false}))
    });
    drop(c);
    result
}
/// Explicit, revision-bound corrections become few-shot decision evidence.
pub(crate) fn decision_examples(st:&Store,chat:&str,policy:&Value)->Result<Vec<Value>>{
 if !crate::autopilot::private_chat(chat)||policy["confirmed_by_user"]!=true||policy["learn_persona"]!=true||policy["paused"]!=false||policy["legacy_review_required"]==true{return Ok(vec![])}
 let now=chrono::Utc::now().timestamp_millis();
 if !crate::policy_window::allows(&policy["active_window"],now)||(!policy["expires_at"].is_null()&&!policy["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>now)){return Ok(vec![])}
 #[derive(QueryableByName)]struct Example{#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]source_ms:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT m.text AS content,f.label,e.state,(CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END) AS source_ms FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms JOIN messages m ON m.chat=f.chat AND m.id=f.mid LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE f.chat=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB))<=4000 AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)>? AND f.label IN ('should_reply','should_skip','should_review','correct') ORDER BY f.updated_ms DESC LIMIT 12")
  .bind::<Text,_>(chat).bind::<BigInt,_>(policy["activated_ms"].as_i64().unwrap_or(i64::MAX)).load::<Example>(&mut *c)?;
 Ok(rows.into_iter().filter(|r|!r.content.trim().is_empty()&&!crate::memory_backfill::secret_hint(&r.content)&&crate::policy_window::allows(&policy["active_window"],r.source_ms)).map(|r|json!({"incoming_example":crate::context_engine::clip(&r.content,400),"owner_label":r.label,"previous_state":r.state})).collect())
}
pub fn label_counts(st:&Store)->Result<Value>{
    #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=BigInt)]n:i64}
    let mut c=st.read()?;
    let rows=sql_query("SELECT f.label,COUNT(*) AS n FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms JOIN messages m ON m.chat=f.chat AND m.id=f.mid JOIN conversation_policies p ON p.chat=f.chat WHERE json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1 AND COALESCE(json_extract(p.payload,'$.paused'),1)=0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 AND (json_extract(p.payload,'$.expires_at') IS NULL OR julianday(json_extract(p.payload,'$.expires_at'))>julianday('now')) AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)>COALESCE(json_extract(p.payload,'$.activated_ms'),9223372036854775807) GROUP BY f.label").load::<Row>(&mut *c)?;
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
            if st.pause()?{return Ok::<_,anyhow::Error>(None)}
            owner_outcome_report(&st).map(Some)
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

fn outcome_index(state:&str)->Option<usize>{match state{"accepted"|"draft_ready"=>Some(0),"skipped"=>Some(1),"needs_owner"=>Some(2),_=>None}}
fn expected_index(label:&str,actual:usize)->Option<usize>{match label{"correct"=>Some(actual),"should_reply"=>Some(0),"should_skip"=>Some(1),"should_review"=>Some(2),_=>None}}
fn outcome_metrics(matrix:[[u64;3];3])->Value{
 let n: u64=matrix.iter().flatten().sum();let correct:u64=(0..3).map(|i|matrix[i][i]).sum();
 let per_class=(0..3).map(|i|{let support:u64=matrix[i].iter().sum();let predicted:u64=(0..3).map(|j|matrix[j][i]).sum();let f1=(support+predicted>0).then(||2.0*matrix[i][i] as f64/(support+predicted) as f64);json!({"label":(["reply","skip","review"][i]),"support":support,"predicted":predicted,"f1":f1})}).collect::<Vec<_>>();
 let covered=per_class.iter().all(|v|v["support"].as_u64().unwrap_or(0)>0);
 let macro_f1=covered.then(||per_class.iter().map(|v|v["f1"].as_f64().unwrap_or(0.0)).sum::<f64>()/3.0);
 json!({"samples":n,"correct":correct,"accuracy":(n>0).then(||correct as f64/n as f64),"macro_f1":macro_f1,"matrix_expected_rows_actual_columns":matrix,"per_class":per_class,"all_classes_represented":covered,"false_skips":matrix[0][1]+matrix[2][1],"scope":"explicit_owner_feedback_on_observed_outcomes","ground_truth":"owner_reported","representative_holdout":false,"independent_benchmark_passed":false,"local_training":false,"target_samples":200})
}
pub(crate) fn owner_outcome_report(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct Reviewed{#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]policy:String,#[diesel(sql_type=BigInt)]at_ms:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT f.label,e.state,p.payload AS policy,CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END AS at_ms FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms JOIN messages m ON m.chat=f.chat AND m.id=f.mid JOIN conversation_policies p ON p.chat=f.chat WHERE m.own=0 AND json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1 AND COALESCE(json_extract(p.payload,'$.paused'),1)=0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 ORDER BY f.updated_ms DESC LIMIT 4096").load::<Reviewed>(&mut *c)?;
 let mut matrix=[[0u64;3];3];let now=chrono::Utc::now().timestamp_millis();
 for r in rows{
  let p:Value=serde_json::from_str(&r.policy)?;
  if !p["activated_ms"].as_i64().is_some_and(|t|r.at_ms>t)||r.at_ms>now||!crate::policy_window::allows(&p["active_window"],r.at_ms){continue}
  if !p["expires_at"].is_null()&&!p["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>now){continue}
  if let Some(actual)=outcome_index(&r.state){if let Some(expected)=expected_index(&r.label,actual){matrix[expected][actual]+=1;}}
 }
 Ok(outcome_metrics(matrix))
}
#[cfg(test)]mod v17_outcome_metrics_tests{
 use super::*;
 #[test]fn no_samples_and_missing_classes_are_not_a_pass(){let r=outcome_metrics([[0;3];3]);assert!(r["accuracy"].is_null());assert!(r["macro_f1"].is_null());assert_eq!(r["independent_benchmark_passed"],false);let r=outcome_metrics([[200,0,0],[0,0,0],[0,0,0]]);assert_eq!(r["accuracy"],1.0);assert!(r["macro_f1"].is_null());}
 #[test]fn reviewed_outcome_confusion_and_false_skip(){let r=outcome_metrics([[80,10,10],[0,50,0],[0,5,45]]);assert_eq!(r["samples"],200);assert_eq!(r["correct"],175);assert_eq!(r["accuracy"],0.875);assert_eq!(r["false_skips"],15);assert_eq!(r["independent_benchmark_passed"],false);assert_eq!(expected_index("should_reply",1),Some(0));assert_eq!(expected_index("correct",2),Some(2));assert_eq!(outcome_index("unknown_no_retry"),None);}
}

#[cfg(test)]mod v17_feedback_revision_tests{
 use super::*;
 #[test]fn seconds_source_can_be_reviewed_and_edit_invalidates_label(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";let t=chrono::Utc::now().timestamp_millis();
  st.ingest(crate::store::Message{chat:chat.into(),id:"a".into(),sender:chat.into(),timestamp:((t-1000)/1000).to_string(),own:0,text:"fixture".into()}).unwrap();
  let p=json!({"confirmed_by_user":true,"learn_persona":true,"paused":false,"activated_ms":t-5000});
  {let mut c=st.0.lock().unwrap();
   sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?)").bind::<Text,_>(chat).bind::<Text,_>(p.to_string()).execute(&mut *c).unwrap();
   sql_query("INSERT INTO auto_reply_events(chat,message_id,state,reply,remote,reason,created_ms,updated_ms) VALUES(?,'a','skipped','','','no_response_needed',?,?)").bind::<Text,_>(chat).bind::<BigInt,_>(t).bind::<BigInt,_>(t).execute(&mut *c).unwrap();}
  save(&st,chat,"a",t,"should_reply").unwrap();assert_eq!(label_counts(&st).unwrap()["explicit_owner_labels"],1);
  assert_eq!(decision_examples(&st,chat,&p).unwrap().len(),1);
  {let mut c=st.0.lock().unwrap();sql_query("UPDATE messages SET text='revised' WHERE chat='123@lid' AND id='a'").execute(&mut *c).unwrap();}
  assert_eq!(label_counts(&st).unwrap()["explicit_owner_labels"],0);assert!(decision_examples(&st,chat,&p).unwrap().is_empty());
 }
}

#[derive(QueryableByName)]struct BlindSource{#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]mid:String,#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=BigInt)]at_ms:i64,#[diesel(sql_type=BigInt)]row_id:i64}
#[derive(QueryableByName)]struct BlindTurn{#[diesel(sql_type=Text)]mid:String,#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=diesel::sql_types::Integer)]own:i32,#[diesel(sql_type=BigInt)]at_ms:i64}
#[derive(QueryableByName)]struct BlindObserved{#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]updated_ms:i64}
const BLIND_STAMP:&str="(CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)";
fn blind_allowed(c:&mut diesel::SqliteConnection,chat:&str)->Result<bool>{
 let p=crate::assistant::policy(c,chat)?;
 Ok(crate::autopilot::private_chat(chat)&&p["learn_persona"]!=false&&p["legacy_review_required"]!=true)
}
fn blind_observed(c:&mut diesel::SqliteConnection,chat:&str,mid:&str)->Result<Option<BlindObserved>>{
 Ok(sql_query("SELECT state,updated_ms FROM auto_reply_events WHERE chat=? AND message_id=? AND (state IN ('accepted','draft_ready') OR (state='skipped' AND reason='no_response_needed') OR (state='needs_owner' AND reason IN ('uncertain','owner_decision_required','routing_safety','route_owner_choice','route_uncertain','generation_abstained','review_support_unverified','review_quality_uncertain','review_quality_low','credential_like_input','credential_like_output','visual_selection_unverified')))").bind::<Text,_>(chat).bind::<Text,_>(mid).load::<BlindObserved>(c)?.pop())
}
fn blind_context(c:&mut diesel::SqliteConnection,r:&BlindSource)->Result<(Vec<Value>,String,Option<BlindObserved>)>{
 let mut turns=sql_query(format!("SELECT m.id AS mid,m.text AS content,m.own,{BLIND_STAMP} AS at_ms FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND ({BLIND_STAMP}<? OR ({BLIND_STAMP}=? AND m.rowid<?)) AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 4000 ORDER BY {BLIND_STAMP} DESC,m.rowid DESC LIMIT 6"))
  .bind::<Text,_>(&r.chat).bind::<BigInt,_>(r.at_ms).bind::<BigInt,_>(r.at_ms).bind::<BigInt,_>(r.row_id).load::<BlindTurn>(c)?;
 turns.reverse();
 let context=turns.into_iter().map(|t|json!({"mid":t.mid,"role":if t.own==0{"contact"}else{"prior_outgoing"},"text":if crate::memory_backfill::secret_hint(&t.content){"[omesso]".into()}else{crate::context_engine::clip(&t.content,1000)},"at_ms":t.at_ms})).collect::<Vec<_>>();
 let observed=blind_observed(c,&r.chat,&r.mid)?;
 let revision=crate::store::fingerprint("v17_blind_review",&json!({"chat":r.chat,"mid":r.mid,"at":r.at_ms,"text":r.content,"context":context,"observed_revision":observed.as_ref().map(|v|v.updated_ms)}));
 Ok((context,revision,observed))
}
pub fn blind_next(st:&Store)->Result<Value>{
 let mut c=st.read()?;
 // Prioritize observed decisions, then historical messages. Only prior turns
 // are returned; neither the actual answer nor Bea's decision appears here.
 let rows=sql_query(format!("SELECT m.chat,m.id AS mid,m.text AS content,{BLIND_STAMP} AS at_ms,m.rowid AS row_id FROM messages m LEFT JOIN conversation_policies p ON p.chat=m.chat LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id LEFT JOIN auto_reply_events e ON e.chat=m.chat AND e.message_id=m.id WHERE m.own=0 AND (m.chat LIKE '%@lid' OR m.chat LIKE '%@s.whatsapp.net') AND COALESCE(json_extract(p.payload,'$.learn_persona'),1)<>0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 2000 AND NOT EXISTS(SELECT 1 FROM v17_blind_review b WHERE b.chat=m.chat AND b.mid=m.id) ORDER BY CASE WHEN e.state IN ('accepted','draft_ready') OR (e.state='skipped' AND e.reason='no_response_needed') OR (e.state='needs_owner' AND e.reason IN ('uncertain','owner_decision_required','routing_safety','route_owner_choice','route_uncertain','generation_abstained','review_support_unverified','review_quality_uncertain','review_quality_low','credential_like_input','credential_like_output','visual_selection_unverified')) THEN 0 ELSE 1 END,{BLIND_STAMP} DESC,m.rowid DESC LIMIT 128")).load::<BlindSource>(&mut *c)?;
 for r in rows{
  if crate::memory_backfill::secret_hint(&r.content)||!blind_allowed(&mut *c,&r.chat)?{continue}
  let (context,revision,_)=blind_context(&mut *c,&r)?;
  return Ok(json!({"case":{"jid":r.chat,"mid":r.mid,"revision":revision,"incoming":r.content,"context":context,"at_ms":r.at_ms},"blind":true,"sent":false}))
 }
 Ok(json!({"case":Value::Null,"blind":true,"sent":false}))
}
pub fn blind_save(st:&Store,chat:&str,mid:&str,revision:&str,label:&str,expected_reply:&str)->Result<Value>{
 ensure!(matches!(label,"reply"|"skip"|"review")&&expected_reply.len()<=4000&&(label=="reply"||expected_reply.trim().is_empty()),"invalid blind label");
 ensure!(!crate::memory_backfill::secret_hint(expected_reply),"sensitive reply is not a review fixture");
 let mut c=st.0.lock()?;
 c.transaction::<Value,anyhow::Error,_>(|c|{
  ensure!(blind_allowed(c,chat)?,"blind review not authorized");
  let r=sql_query(format!("SELECT m.chat,m.id AS mid,m.text AS content,{BLIND_STAMP} AS at_ms,m.rowid AS row_id FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.id=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 2000")).bind::<Text,_>(chat).bind::<Text,_>(mid).get_result::<BlindSource>(c)?;
  ensure!(!crate::memory_backfill::secret_hint(&r.content),"sensitive source");
  let (_,actual_revision,observed)=blind_context(c,&r)?;
  ensure!(revision==actual_revision,"blind case changed");
  let observed_state=observed.as_ref().map(|v|v.state.as_str()).unwrap_or("not_evaluated");
  let n=sql_query("INSERT OR IGNORE INTO v17_blind_review(chat,mid,revision,label,expected_reply,observed_state,created_ms) VALUES(?,?,?,?,?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<Text,_>(revision).bind::<Text,_>(label).bind::<Text,_>(expected_reply.trim()).bind::<Text,_>(observed_state).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
  ensure!(n==1,"case already labeled");
  // Only after the label is committed, reveal the next known manual answer.
  let following=sql_query(format!("SELECT m.id AS mid,m.text AS content,m.own,{BLIND_STAMP} AS at_ms FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND ({BLIND_STAMP}>? OR ({BLIND_STAMP}=? AND m.rowid>?)) AND COALESCE(x.media_type,'')='' ORDER BY {BLIND_STAMP},m.rowid LIMIT 1"))
    .bind::<Text,_>(chat).bind::<BigInt,_>(r.at_ms).bind::<BigInt,_>(r.at_ms).bind::<BigInt,_>(r.row_id).load::<BlindTurn>(c)?.pop();
  let manual=if let Some(v)=following.filter(|v|v.own==1&&!crate::memory_backfill::secret_hint(&v.content)){
   #[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
   let found=sql_query("SELECT (EXISTS(SELECT 1 FROM dispatch WHERE remote_id=?) OR EXISTS(SELECT 1 FROM auto_reply_events WHERE chat=? AND remote=?)) AS n").bind::<Text,_>(&v.mid).bind::<Text,_>(chat).bind::<Text,_>(&v.mid).get_result::<Count>(c)?.n;
   if found==0{Some(crate::context_engine::clip(&v.content,1000))}else{None}
  }else{None};
  Ok(json!({"saved":true,"observed_state":observed_state,"following_manual_candidate":manual,"sent":false,"training":false}))
 })
}
pub fn blind_metrics(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct BlindCount{#[diesel(sql_type=Text)]label:String,#[diesel(sql_type=Text)]observed_state:String,#[diesel(sql_type=BigInt)]n:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT b.label,b.observed_state,COUNT(*) AS n FROM v17_blind_review b LEFT JOIN conversation_policies p ON p.chat=b.chat WHERE COALESCE(json_extract(p.payload,'$.learn_persona'),1)<>0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 GROUP BY b.label,b.observed_state").load::<BlindCount>(&mut *c)?;
 let mut matrix=[[0u64;3];3];let mut total=0u64;
 for r in rows{total+=r.n as u64;if let Some(actual)=outcome_index(&r.observed_state){if let Some(expected)=["reply","skip","review"].iter().position(|v|*v==r.label.as_str()){matrix[expected][actual]+=r.n as u64;}}}
 let mut report=outcome_metrics(matrix);report["scope"]=json!("owner_blind_review_observed_outcomes");report["labeled_total"]=json!(total);report["unscored_historical"]=json!(total.saturating_sub(report["samples"].as_u64().unwrap_or(0)));report["independent_benchmark_passed"]=json!(false);
 let rev=blind_engine_revision();
 let simulated=sql_query("SELECT b.label,p.actual_state AS observed_state,COUNT(*) AS n FROM v17_blind_predictions p JOIN v17_blind_review b ON b.chat=p.chat AND b.mid=p.mid AND b.revision=p.revision LEFT JOIN conversation_policies g ON g.chat=b.chat WHERE p.engine_revision=? AND COALESCE(json_extract(g.payload,'$.learn_persona'),1)<>0 AND COALESCE(json_extract(g.payload,'$.legacy_review_required'),0)=0 GROUP BY b.label,p.actual_state").bind::<Text,_>(&rev).load::<BlindCount>(&mut *c)?;
 let mut sim=[[0u64;3];3];
 for r in simulated{if let Some(actual)=outcome_index(&r.observed_state){if let Some(expected)=["reply","skip","review"].iter().position(|v|*v==r.label.as_str()){sim[expected][actual]+=r.n as u64;}}}
 let mut sr=outcome_metrics(sim);sr["scope"]=json!("owner_labeled_historical_text_sandbox");sr["engine_revision"]=json!(rev);sr["engine_revision_verified"]=json!(rev.len()==40&&rev.bytes().all(|b|b.is_ascii_hexdigit()));sr["calendar_available"]=json!(false);sr["live_account_parity_verified"]=json!(false);
 report["current_engine_sandbox"]=sr;Ok(report)
}
fn blind_engine_revision()->String{
 std::env::var("RAILWAY_GIT_COMMIT_SHA").ok().or_else(||option_env!("WACOPILOT_BUILD_REVISION").map(str::to_owned)).filter(|v|v.len()==40&&v.bytes().all(|b|b.is_ascii_hexdigit())).unwrap_or_else(||format!("unverified:{}",env!("CARGO_PKG_VERSION")))
}
#[derive(QueryableByName)]struct StoredBlind{#[diesel(sql_type=Text)]revision:String}
#[derive(QueryableByName)]struct BlindPrediction{#[diesel(sql_type=Text)]actual_state:String,#[diesel(sql_type=Text)]reply:String}
fn blind_eval_input(st:&Store,chat:&str,mid:&str,revision:&str)->Result<(Value,String)>{
 let mut c=st.read()?;
 ensure!(blind_allowed(&mut *c,chat)?,"blind review not authorized");
 let stored=sql_query("SELECT revision FROM v17_blind_review WHERE chat=? AND mid=?").bind::<Text,_>(chat).bind::<Text,_>(mid).get_result::<StoredBlind>(&mut *c)?;
 ensure!(stored.revision==revision,"blind label changed");
 let r=sql_query(format!("SELECT m.chat,m.id AS mid,m.text AS content,{BLIND_STAMP} AS at_ms,m.rowid AS row_id FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.id=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 2000")).bind::<Text,_>(chat).bind::<Text,_>(mid).get_result::<BlindSource>(&mut *c)?;
 ensure!(!crate::memory_backfill::secret_hint(&r.content),"sensitive source");
 let (ctx,actual_revision,_)=blind_context(&mut *c,&r)?;
 ensure!(actual_revision==revision,"blind case changed");
 let mut turns=ctx.into_iter().filter(|v|v["text"]!="[omesso]").map(|v|json!({"role":if v["role"]=="contact"{"contact"}else{"bea"},"text":v["text"]})).collect::<Vec<_>>();
 turns.push(json!({"role":"contact","text":r.content}));
 let date=chrono::DateTime::from_timestamp_millis(r.at_ms).context("invalid case date")?.with_timezone(&chrono_tz::Europe::Rome).date_naive().to_string();
 Ok((json!({"turns":turns}),date))
}
pub async fn blind_evaluate(s:&crate::App,chat:&str,mid:&str,revision:&str)->Result<Value>{
 ensure!(!s.store.pause()?,"AI paused");
 let rev=blind_engine_revision();
 let (input,date)=blind_eval_input(&s.store,chat,mid,revision)?;
 let prior={let mut c=s.store.read()?;sql_query("SELECT actual_state,reply FROM v17_blind_predictions WHERE chat=? AND mid=? AND revision=? AND engine_revision=?").bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<Text,_>(revision).bind::<Text,_>(&rev).load::<BlindPrediction>(&mut *c)?.pop()};
 if let Some(p)=prior{return Ok(json!({"observed_state":p.actual_state,"reply":p.reply,"cached":true,"sent":false,"engine_revision":rev}))}
 // The input contains only pre-answer context. The owner label, expected reply,
 // subsequent messages and real calendar never reach this simulation.
 let result=crate::autopilot::simulate_historical(s,&input,&date).await?;
 ensure!(result["simulation"]==true&&result["sent"]==false,"invalid simulation result");
 let actual=match result["decision"].as_str(){Some("reply"|"react"|"sticker")=>"accepted",Some("skip")=>"skipped",Some("needs_owner")=>"needs_owner",_=>anyhow::bail!("invalid simulation decision")};
 let reply=result["reply"].as_str().unwrap_or("");
 ensure!(!crate::memory_backfill::credential_hint(reply)&&!s.store.pause()?,"review result not retained");
 let _=blind_eval_input(&s.store,chat,mid,revision)?;
 let mut c=s.store.0.lock()?;
 c.transaction::<(),anyhow::Error,_>(|c|{
  ensure!(blind_allowed(c,chat)?,"blind review not authorized");
  let stored=sql_query("SELECT revision FROM v17_blind_review WHERE chat=? AND mid=?").bind::<Text,_>(chat).bind::<Text,_>(mid).get_result::<StoredBlind>(c)?;
  ensure!(stored.revision==revision,"blind label changed");
  sql_query("INSERT OR IGNORE INTO v17_blind_predictions(chat,mid,revision,engine_revision,actual_state,reply,created_ms) VALUES(?,?,?,?,?,?,?)").bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<Text,_>(revision).bind::<Text,_>(&rev).bind::<Text,_>(actual).bind::<Text,_>(reply).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
  Ok(())
 })?;
 Ok(json!({"observed_state":actual,"reply":reply,"cached":false,"sent":false,"engine_revision":rev}))
}
#[cfg(test)]mod v17_blind_tests{use super::*;
 #[test]fn blind_case_hides_next_reply_and_records_owner_choice(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";let now=chrono::Utc::now().timestamp_millis();
  for (id,own,at,text) in [("incoming",0,now-2000,"domanda fittizia"),("answer",1,now-1000,"risposta nascosta")]{
   st.ingest(crate::store::Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:at.to_string(),own,text:text.into()}).unwrap();
  }
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?)").bind::<Text,_>(chat).bind::<Text,_>(json!({"learn_persona":true,"confirmed_by_user":true,"paused":false,"activated_ms":now-3000}).to_string()).execute(&mut *c).unwrap();}
  let n=blind_next(&st).unwrap();assert!(!n.to_string().contains("risposta nascosta"));let x=&n["case"];assert_eq!(x["mid"],"incoming");
  assert!(blind_save(&st,chat,"incoming","wrong","reply","test").is_err());
  let result=blind_save(&st,chat,"incoming",x["revision"].as_str().unwrap(),"reply","test").unwrap();assert_eq!(result["following_manual_candidate"],"risposta nascosta");
  assert_eq!(blind_metrics(&st).unwrap()["labeled_total"],1);assert_eq!(blind_metrics(&st).unwrap()["samples"],0);
  let (input,_)=blind_eval_input(&st,chat,"incoming",x["revision"].as_str().unwrap()).unwrap();
  assert!(!input.to_string().contains("risposta nascosta"));assert!(!input.to_string().contains("expected_reply"));
  assert_eq!(input["turns"][0]["text"],"domanda fittizia");
  assert!(blind_next(&st).unwrap()["case"].is_null());
 }
}

// Owner-visible historical replay is separate from the blinded V17 benchmark.
// Source snapshots include only the selected chat and messages preceding the
// inbound turn. No observed answer, live calendar, external tools or memory.
pub fn replay_cases(st:&Store,chat:&str,limit:i64)->Result<Value>{
 ensure!(crate::autopilot::private_chat(chat)&&(1..=12).contains(&limit),"private chat and valid limit required");
 let mut c=st.read()?;ensure!(blind_allowed(&mut *c,chat)?,"historical replay not authorized");
 let rows=sql_query(format!("SELECT m.chat,m.id AS mid,m.text AS content,{BLIND_STAMP} AS at_ms,m.rowid AS row_id FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 2000 ORDER BY {BLIND_STAMP} DESC,m.rowid DESC LIMIT 100")).bind::<Text,_>(chat).load::<BlindSource>(&mut *c)?;
 let mut cases=vec![];
 for r in rows{
  if crate::memory_backfill::secret_hint(&r.content){continue}
  let (_,revision,_)=blind_context(&mut *c,&r)?;
  cases.push(json!({"mid":r.mid,"revision":revision,"incoming":r.content,"at_ms":r.at_ms}));
  if cases.len()>=limit as usize{break}
 }
 Ok(json!({"cases":cases,"scope":"selected_private_chat","history_complete":false,"external_actions_executed":false}))
}
fn replay_input(st:&Store,chat:&str,mid:&str,revision:&str,policy_revision:&str)->Result<(Value,String,Value,Value)>{
 let mut c=st.read()?;ensure!(blind_allowed(&mut *c,chat)?,"historical replay not authorized");
 let policy=crate::assistant::policy(&mut *c,chat)?;
 ensure!(crate::assistant::hash(&policy)==policy_revision,"policy revision changed");
 let r=sql_query(format!("SELECT m.chat,m.id AS mid,m.text AS content,{BLIND_STAMP} AS at_ms,m.rowid AS row_id FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.id=? AND m.own=0 AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB)) BETWEEN 1 AND 2000")).bind::<Text,_>(chat).bind::<Text,_>(mid).get_result::<BlindSource>(&mut *c)?;
 ensure!(!crate::memory_backfill::secret_hint(&r.content),"sensitive source");
 let (ctx,actual,_)=blind_context(&mut *c,&r)?;ensure!(actual==revision,"historical case changed");
 let mut turns=ctx.into_iter().filter(|v|v["text"]!="[omesso]").map(|v|json!({"role":if v["role"]=="contact"{"contact"}else{"bea"},"text":v["text"]})).collect::<Vec<_>>();
 turns.push(json!({"role":"contact","text":r.content}));
 let date=chrono::DateTime::from_timestamp_millis(r.at_ms).context("invalid case date")?.with_timezone(&chrono_tz::Europe::Rome).date_naive().to_string();
 let meta=json!({"mid":mid,"at_ms":r.at_ms});
 Ok((json!({"turns":turns}),date,policy,meta))
}
pub async fn replay_evaluate(s:&crate::App,chat:&str,mid:&str,revision:&str,policy_revision:&str,delegations:&Value)->Result<Value>{
 ensure!(!s.store.pause()?,"AI paused");
 let (input,date,policy,meta)=replay_input(&s.store,chat,mid,revision,policy_revision)?;
 let preview=crate::permission_engine::preview(&s.store,chat,delegations,policy_revision,chrono::Utc::now().timestamp_millis())?;
 let result=crate::autopilot::simulate_historical_policy(s,&input,&date,&policy).await?;
 ensure!(result["simulation"]==true&&result["sent"]==false,"invalid simulation result");
 let _=replay_input(&s.store,chat,mid,revision,policy_revision)?;
 ensure!(!s.store.pause()?,"AI paused");
 let text=result["reply"].as_str().unwrap_or("");
 ensure!(!crate::memory_backfill::credential_hint(text),"sensitive simulated output");
 Ok(json!({"case":meta,"decision":result["decision"],"hypothetical_reply":text,"reason":result["reason"],"proposed_capabilities":preview["actions"],"calendar_available":false,"external_actions_executed":false,"permissions_saved":false,"historical_reactive_replay":true,"autonomous_actions_simulated":false,"policy_comparison_scope":"current reactive policy plus proposed capability checks","provider_calls":result["provider_calls"]}))
}
#[cfg(test)]mod replay_tests{use super::*;#[test]fn replay_only_prior_turns_and_exact_chat(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";for(j,id,t,own,text)in [(chat,"prior","1700000000",1,"prior fixture"),(chat,"target","1700000001",0,"incoming fixture"),(chat,"later","1700000002",1,"future answer fixture"),("456@lid","foreign","1700000000",0,"foreign fixture")]{st.ingest(crate::store::Message{chat:j.into(),id:id.into(),sender:j.into(),timestamp:t.into(),own,text:text.into()}).unwrap();}let cases=replay_cases(&st,chat,5).unwrap();let x=&cases["cases"][0];assert_eq!(x["mid"],"target");let rev=crate::assistant::hash(&st.policy(chat).unwrap());let (input,_,_,_)=replay_input(&st,chat,"target",x["revision"].as_str().unwrap(),&rev).unwrap();assert!(input.to_string().contains("prior fixture"));assert!(!input.to_string().contains("future answer fixture"));assert!(!input.to_string().contains("foreign fixture"));assert!(replay_input(&st,chat,"target",x["revision"].as_str().unwrap(),"bad").is_err());assert!(replay_cases(&st,"123@g.us",5).is_err());}}
