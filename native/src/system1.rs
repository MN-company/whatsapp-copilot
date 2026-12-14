//! Advisory classifier and bounded asynchronous evaluation. Never authorizes actions.
use serde_json::{Value,json};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
use std::{sync::{Mutex,atomic::{AtomicU64,Ordering::Relaxed},Arc},collections::BTreeMap,time::Duration};

pub const VERSION:&str="s1-rules-baseline-2";
const MAX_PENDING:usize=512;
const FLUSH_SECONDS:u64=30;
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum Intent { Question, Closing, Acknowledgment, Media, Substantive, Unknown }
impl Intent {
    pub(crate) fn label(self)->&'static str { match self {
        Self::Question=>"question",Self::Closing=>"closing",Self::Acknowledgment=>"acknowledgment",
        Self::Media=>"media",Self::Substantive=>"substantive",Self::Unknown=>"unknown"
    }}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
enum Proposal { Skip, Review, Reaction, Sticker, Text, Other }
impl Proposal {
    fn from_decision(v:&Value)->Self{match v["decision"].as_str(){
        Some("skip")=>Self::Skip,Some("needs_owner")=>Self::Review,Some("react")=>Self::Reaction,
        Some("sticker")=>Self::Sticker,Some("reply")=>Self::Text,_=>Self::Other
    }}
    fn label(self)->&'static str{match self{Self::Skip=>"skip",Self::Review=>"needs_owner",Self::Reaction=>"reaction",Self::Sticker=>"sticker",Self::Text=>"text",Self::Other=>"other"}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Prediction { pub intent:Intent }
pub fn predict(text:&str,media:&str)->Prediction{
    let p=|intent|Prediction{intent};
    if !media.is_empty(){return p(Intent::Media)}
    if text.len()>4096{return p(Intent::Unknown)}
    let lower=text.to_lowercase();
    let mut words=lower.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty());
    let Some(first)=words.next()else{return p(Intent::Unknown)};
    let count=1+words.clone().count();
    // Interrogative cues are not a calibrated prediction of reply necessity.
    if text.contains('?')||matches!(first,"quando"|"dove"|"come"|"perché"|"perche"|"quanto"|"quale"|"chi"|"cosa"|"what"|"where"|"when"|"why"|"how"){
        return p(Intent::Question)
    }
    // Normalize punctuation only for very short phrases; avoid needless allocation.
    if count<=3{
        let joined=std::iter::once(first).chain(words.by_ref()).collect::<Vec<_>>().join(" ");
        if matches!(joined.as_str(),"a presto"|"buonanotte"|"notte"|"ci sentiamo"|"a domani"|"good night"|"see you"){
            return p(Intent::Closing)
        }
        if matches!(joined.as_str(),"ok"|"okay"|"va bene"|"grazie"|"grazie mille"|"perfetto"|"capito"|"thanks"|"thank you"){
            return p(Intent::Acknowledgment)
        }
    }
    if count>=4{return p(Intent::Substantive)}
    p(Intent::Unknown)
}
// The deterministic intent helper remains usable; learned shadow training is retired.
pub fn enabled()->bool{false}
#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
struct Sample{intent:Intent,proposal:Proposal}
type Batch=BTreeMap<Sample,u64>;
#[derive(Default)]
struct Metrics{labels:BTreeMap<Intent,u64>,pending:Batch,pending_n:usize,compared:u64}
static METRICS:Mutex<Option<Metrics>>=Mutex::new(None);
static DROPPED:AtomicU64=AtomicU64::new(0);
static FLUSH_FAILED:AtomicU64=AtomicU64::new(0);
static FLUSH_CONFIRMED:AtomicU64=AtomicU64::new(0);

// One prediction per observed turn, independent of the model's eventual proposal.
pub fn observe(text:&str,media:&str)->Option<Prediction>{
    if !enabled(){return None}
    let p=predict(text,media);
    if let Ok(mut guard)=METRICS.try_lock(){
        let m=guard.get_or_insert_with(Metrics::default);
        *m.labels.entry(p.intent).or_default()+=1;
        Some(p)
    }else{DROPPED.fetch_add(1,Relaxed);None}
}
// No SQLite, network, recipient ID or raw text on the hot path.
// One final proposal per successfully observed turn; not delivery or ground truth.
pub fn compare(prediction:Option<Prediction>,decision:&Value){
    let Some(p)=prediction else{return};
    if let Ok(mut guard)=METRICS.try_lock(){
        let m=guard.get_or_insert_with(Metrics::default);
        if m.pending_n<MAX_PENDING{
            *m.pending.entry(Sample{intent:p.intent,proposal:Proposal::from_decision(decision)}).or_default()+=1;
            m.pending_n+=1;
            m.compared+=1;
            return
        }
    }
    DROPPED.fetch_add(1,Relaxed);
}
fn drain()->Batch{
    let Ok(mut guard)=METRICS.lock()else{return Batch::new()};
    let m=guard.get_or_insert_with(Metrics::default);
    m.pending_n=0;
    std::mem::take(&mut m.pending)
}
fn persist(st:&crate::store::Store,day:&str,batch:&Batch)->anyhow::Result<()>{
    let mut c=st.0.lock()?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        for (sample,n) in batch{
            sql_query("INSERT INTO system1_comparisons(day,version,intent,proposal,n) VALUES(?,?,?,?,?) ON CONFLICT(day,version,intent,proposal) DO UPDATE SET n=n+excluded.n")
                .bind::<Text,_>(day).bind::<Text,_>(VERSION).bind::<Text,_>(sample.intent.label()).bind::<Text,_>(sample.proposal.label()).bind::<BigInt,_>(*n as i64).execute(c)?;
        }
        sql_query("DELETE FROM system1_comparisons WHERE day < date('now','-30 days')").execute(c)?;
        Ok(())
    })
}
pub async fn run(s:Arc<crate::App>){
    use crate::guardian::Outcome;
    let mut delay=Duration::from_secs(FLUSH_SECONDS);
    loop{
        tokio::time::sleep(delay).await;
        if !s.client_running.load(std::sync::atomic::Ordering::Acquire){return}
        s.guardian.begin("system1_metrics");
        let outcome=if !enabled(){Outcome::Skipped}else{
            let batch=drain();
            if batch.is_empty(){Outcome::Skipped}else{
                let n=batch.values().sum::<u64>();
                let day=chrono::Utc::now().format("%Y-%m-%d").to_string();
                let st=s.store.clone();
                let result=tokio::task::spawn_blocking(move||persist(&st,&day,&batch)).await;
                // Never replay an ambiguous commit. On the next cycle, only new
                // observations may be flushed. Loss remains explicitly counted.
                if matches!(result,Ok(Ok(()))){
                    FLUSH_CONFIRMED.fetch_add(n,Relaxed);Outcome::Healthy
                }else{FLUSH_FAILED.fetch_add(n,Relaxed);Outcome::Failed}
            }
        };
        delay=s.guardian.finish("system1_metrics",outcome);
    }
}
pub fn comparison_status(st:&crate::store::Store)->anyhow::Result<Value>{
    #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]intent:String,#[diesel(sql_type=Text)]proposal:String,#[diesel(sql_type=BigInt)]n:i64}
    let cutoff=(chrono::Utc::now()-chrono::Duration::days(6)).format("%Y-%m-%d").to_string();
    let mut c=st.read()?;
    let rows=sql_query("SELECT intent,proposal,SUM(n) AS n FROM system1_comparisons WHERE day>=? AND version=? GROUP BY intent,proposal ORDER BY intent,proposal")
      .bind::<Text,_>(cutoff).bind::<Text,_>(VERSION).load::<Row>(&mut *c)?;
    drop(c);
    Ok(json!({"window":"7_utc_calendar_days_by_flush_date","ground_truth":false,"dispatch_verified":false,
       "samples":rows.iter().map(|r|r.n).sum::<i64>(),"matrix":rows.into_iter().map(|r|json!({"intent":r.intent,"model_proposal":r.proposal,"n":r.n})).collect::<Vec<_>>()}))
}
pub fn init(c:&mut diesel::SqliteConnection)->anyhow::Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS system1_comparisons(day TEXT NOT NULL,version TEXT NOT NULL,intent TEXT NOT NULL,proposal TEXT NOT NULL,n INTEGER NOT NULL,PRIMARY KEY(day,version,intent,proposal))").execute(c)?;
    Ok(())
}
pub fn status()->Value{
    let (labels,pending,compared)=METRICS.lock().ok().and_then(|g|g.as_ref().map(|m|{
        let labels=m.labels.iter().map(|(i,n)|(i.label().to_owned(),json!(n))).collect::<serde_json::Map<String,Value>>();
        (labels,m.pending_n,m.compared)
    })).unwrap_or_default();
    let observed=labels.values().filter_map(Value::as_u64).sum::<u64>();
    json!({"version":VERSION,"mode":if enabled(){"shadow"}else{"disabled"},
      "kind":"heuristic_baseline","trained_model":false,"calibrated":false,"dispatch_authority":false,
      "routing_abstained":observed,"external_requests":0,"counter_scope":"current_process","observed":observed,
      "observed_model_comparisons":compared,"pending_comparisons":pending,"persisted_this_process":FLUSH_CONFIRMED.load(Relaxed),"dropped_metric_events":DROPPED.load(Relaxed),
      "lost_or_unconfirmed_flush_samples":FLUSH_FAILED.load(Relaxed),"labels":labels})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn questions_override_acknowledgment(){
        assert_eq!(predict("ok ma quando?", "").intent,Intent::Question);
        assert_eq!(predict("dove ci troviamo", "").intent,Intent::Question);
    }
    #[test]fn ambiguous_closing_is_only_a_label(){
        assert_eq!(predict("a domani","").intent,Intent::Closing);
        assert_eq!(predict("grazie!", "").intent,Intent::Acknowledgment);
        assert_eq!(predict("ciao","").intent,Intent::Unknown);
    }
    #[test]fn media_and_empty(){
        assert_eq!(predict("ok","audio").intent,Intent::Media);
        assert_eq!(predict("🙂","").intent,Intent::Unknown);
        assert_eq!(predict(&"x".repeat(4097),"").intent,Intent::Unknown);
    }
    #[test]fn persistent_batch_adds_counts_and_separates_labels(){
        let s=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
        let day=chrono::Utc::now().format("%Y-%m-%d").to_string();
        let batch=Batch::from([(Sample{intent:Intent::Question,proposal:Proposal::Skip},2),(Sample{intent:Intent::Question,proposal:Proposal::Text},1)]);
        persist(&s,&day,&batch).unwrap();
        persist(&s,&day,&batch).unwrap();
        let v=comparison_status(&s).unwrap();
        assert_eq!(v["samples"],6);
        assert_eq!(v["ground_truth"],false);
        assert_eq!(v["matrix"].as_array().unwrap().len(),2);
        assert_eq!(v["matrix"][0]["n"],4);
    }
}
