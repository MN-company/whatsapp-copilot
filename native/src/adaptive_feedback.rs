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
