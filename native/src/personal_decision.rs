//! Local owner-labelled decision candidate. No automatic dispatch or policy changes.
//! Train and evaluate on temporally separated, chat-disjoint samples. No raw text exported.
use crate::{store::Store,system1::{Intent,predict}};
use anyhow::Result;
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
use serde_json::{Value,json};
use std::{collections::{BTreeMap,BTreeSet},sync::{Mutex,Arc},sync::atomic::{AtomicU64,Ordering}};
const MAX_ROWS:i64=4096;
const MIN_TRAIN:usize=60;
const MIN_TEST:usize=30;
const VERSION:&str="bea-decision-1-counts-linear-v3";
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
enum Label{Reply,Skip,Review}
impl Label{
 fn parse(label:&str,state:&str)->Option<Self>{match (label,state){
    ("should_reply",_)|("correct","accepted"|"draft_ready")=>Some(Self::Reply),
    ("should_skip",_)|("correct","skipped")=>Some(Self::Skip),
    ("should_review",_)|("correct","needs_owner")=>Some(Self::Review),
    _=>None}}
 fn name(self)->&'static str{match self{Self::Reply=>"reply",Self::Skip=>"skip",Self::Review=>"review"}}
}
#[derive(QueryableByName)]
struct Row{
 #[diesel(sql_type=Text)]chat:String,
 #[diesel(sql_type=Text)]label:String,
 #[diesel(sql_type=Text)]state:String,
 #[diesel(sql_type=Text)]content:String,
 #[diesel(sql_type=Text)]media:String,
 #[diesel(sql_type=Text)]policy:String,
 #[diesel(sql_type=BigInt)]at_ms:i64,
}
#[derive(Clone)]
struct Example{chat:String,at_ms:i64,intent:Intent,label:Label,features:[f32;12]}
fn dataset(st:&Store)->Result<Vec<Example>>{
 let rows={
  let mut c=st.read()?;
  sql_query("SELECT f.chat,f.label,e.state,substr(m.text,1,4097) AS content,COALESCE(x.media_type,'') AS media,p.payload AS policy,CAST(m.timestamp AS INTEGER) AS at_ms
  FROM decision_owner_feedback f JOIN auto_reply_events e ON e.chat=f.chat AND e.message_id=f.mid AND e.updated_ms=f.event_updated_ms
  JOIN messages m ON m.chat=f.chat AND m.id=f.mid JOIN conversation_policies p ON p.chat=f.chat
  LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id
  WHERE m.own=0 AND json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1
  AND COALESCE(json_extract(p.payload,'$.paused'),1)=0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0
  AND (json_extract(p.payload,'$.expires_at') IS NULL OR julianday(json_extract(p.payload,'$.expires_at'))>julianday('now'))
  AND CAST(m.timestamp AS INTEGER)>COALESCE(json_extract(p.payload,'$.activated_ms'),9223372036854775807)
  ORDER BY CAST(m.timestamp AS INTEGER) DESC,f.chat,f.mid LIMIT ?").bind::<BigInt,_>(MAX_ROWS).load::<Row>(&mut *c)?
 };
 let mut out=Vec::new();
 let now=chrono::Utc::now().timestamp_millis();
 for r in rows{
  if !crate::autopilot::private_chat(&r.chat)||!r.media.is_empty()||r.content.len()>4096||r.at_ms>now{continue}
  let p:Value=serde_json::from_str(&r.policy)?;
  if p["confirmed_by_user"]!=true||p["learn_persona"]!=true||p["paused"]!=false||p["legacy_review_required"]==true
   ||!p["activated_ms"].as_i64().is_some_and(|t|r.at_ms>t)||!crate::policy_window::allows(&p["active_window"],r.at_ms){continue}
  if !p["expires_at"].is_null()&&!p["expires_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).is_some_and(|d|d.timestamp_millis()>now){continue}
  if let Some(label)=Label::parse(&r.label,&r.state){let intent=predict(&r.content,"").intent;out.push(Example{chat:r.chat,at_ms:r.at_ms,intent,label,features:features(&r.content,intent)});}
 }
 out.sort_by_key(|r|r.at_ms);Ok(out)
}
fn split(rows:&[Example])->(Vec<Example>,Vec<Example>){
 if rows.is_empty(){return (vec![],vec![])}
 let cutoff=rows[rows.len()*7/10].at_ms;
 let test=rows.iter().filter(|r|r.at_ms>=cutoff).cloned().collect::<Vec<_>>();
 let held=test.iter().map(|r|r.chat.as_str()).collect::<BTreeSet<_>>();
 let train=rows.iter().filter(|r|r.at_ms<cutoff&&!held.contains(r.chat.as_str())).cloned().collect();
 (train,test)
}
#[derive(Default)]
struct Model{counts:BTreeMap<(Intent,Label),usize>}
impl Model{
 fn train(rows:&[Example])->Self{let mut m=Self::default();for r in rows{*m.counts.entry((r.intent,r.label)).or_default()+=1;}m}
 fn classify(&self,intent:Intent)->Option<Label>{
  let mut scores=[Label::Reply,Label::Skip,Label::Review].map(|l|(l,*self.counts.get(&(intent,l)).unwrap_or(&0)));
  scores.sort_by_key(|r|std::cmp::Reverse(r.1));
  let n=scores.iter().map(|r|r.1).sum::<usize>();
  // Empirical support, not calibrated confidence; abstain on sparse or mixed labels.
  (n>=10&&scores[0].1*100>=85*n&&scores[0].1>scores[1].1).then_some(scores[0].0)
 }
}
fn features(text:&str,intent:Intent)->[f32;12]{
 let mut x=[0.;12];x[0]=1.;
 x[match intent{Intent::Question=>1,Intent::Closing=>2,Intent::Acknowledgment=>3,Intent::Media=>4,Intent::Substantive=>5,Intent::Unknown=>6}]=1.;
 x[7]=(text.chars().count().min(300) as f32)/300.;x[8]=(text.split_whitespace().count().min(50) as f32)/50.;
 x[9]=if text.contains('?'){1.}else{0.};x[10]=if text.contains('!'){1.}else{0.};x[11]=if text.contains('\n'){1.}else{0.};x
}
struct Linear{w:[[f32;12];3],support:[usize;3]}
impl Linear{
 fn probs(&self,x:&[f32;12])->[f32;3]{
  let mut z=self.w.map(|row|row.iter().zip(x).map(|(a,b)|a*b).sum::<f32>());
  let max=z.iter().copied().fold(f32::NEG_INFINITY,f32::max);
  for a in &mut z{*a=(*a-max).exp();}
  let sum=z.iter().sum::<f32>();for a in &mut z{*a/=sum;}z
 }
 fn train(rows:&[Example])->Self{
  let mut m=Self{w:[[0.;12];3],support:[0;3]};let labels=[Label::Reply,Label::Skip,Label::Review];
  for r in rows{m.support[labels.iter().position(|v|*v==r.label).unwrap()]+=1;}
  if rows.is_empty(){return m}
  for _ in 0..100{
   let mut g=[[0.;12];3];
   for r in rows{let p=m.probs(&r.features);for k in 0..3{let d=p[k]-if r.label==labels[k]{1.}else{0.};for j in 0..12{g[k][j]+=d*r.features[j];}}}
   for k in 0..3{for j in 0..12{m.w[k][j]-=0.8*(g[k][j]/rows.len() as f32+0.001*m.w[k][j]);}}
  }m
 }
 fn classify(&self,x:&[f32;12])->Option<Label>{
  let p=self.probs(x);let mut order=[0usize,1,2];order.sort_by(|a,b|p[*b].total_cmp(&p[*a]));
  let k=order[0];(self.support[k]>=10&&p[k]>=0.85&&p[k]-p[order[1]]>=0.25).then_some([Label::Reply,Label::Skip,Label::Review][k])
 }
}
fn linear_report(train:&[Example],test:&[Example])->Value{
 let m=Linear::train(train);let mut covered=0;let mut correct=0;let mut bad_skip=0;let mut bad_reply=0;let mut matrix=BTreeMap::<(Label,Option<Label>),usize>::new();
 for r in test{let p=m.classify(&r.features);*matrix.entry((r.label,p)).or_default()+=1;if let Some(p)=p{covered+=1;correct+=usize::from(p==r.label);bad_skip+=usize::from(p==Label::Skip&&r.label!=p);bad_reply+=usize::from(p==Label::Reply&&r.label!=p);}}
 let mut f1=0.;for l in [Label::Reply,Label::Skip,Label::Review]{let tp=*matrix.get(&(l,Some(l))).unwrap_or(&0);let fp=matrix.iter().filter(|((a,p),_)|*a!=l&&*p==Some(l)).map(|(_,n)|*n).sum::<usize>();let missed=matrix.iter().filter(|((a,p),_)|*a==l&&*p!=Some(l)).map(|(_,n)|*n).sum::<usize>();let den=2*tp+fp+missed;if den>0{f1+=(2*tp) as f64/den as f64/3.;}}
 json!({"model":"softmax-12-l2","full_accuracy":correct as f64/test.len().max(1) as f64,"coverage":covered as f64/test.len().max(1) as f64,"macro_f1":f1,"false_skip":bad_skip,"incorrect_reply":bad_reply,"routing_authority":false,"eligible_for_review":covered>=30&&correct*100>=95*covered&&correct*100>=90*test.len()&&f1>=0.9&&bad_skip==0&&bad_reply==0})
}
fn baseline(i:Intent)->Option<Label>{match i{Intent::Question=>Some(Label::Reply),_=>None}}
fn evaluate(rows:&[Example])->Value{
 let (train,test)=split(rows);
 let labels=train.iter().map(|r|r.label).collect::<BTreeSet<_>>();
 let test_labels=test.iter().map(|r|r.label).collect::<BTreeSet<_>>();
 let mut report=json!({"version":VERSION,"samples":rows.len(),"train":train.len(),"holdout":test.len(),
  "chat_disjoint":true,"chronological":true,"external_training":false,"routing_authority":false,"state":"insufficient_evidence","minimum_train":MIN_TRAIN,"minimum_holdout":MIN_TEST,"train_classes":labels.len(),"holdout_classes":test_labels.len()});
 if train.len()<MIN_TRAIN||test.len()<MIN_TEST||labels.len()<3||test_labels.len()<3{return report}
 let model=Model::train(&train);
 let mut covered=0usize;let mut correct=0usize;let mut unsafe_skip=0usize;let mut incorrect_reply=0usize;
 let mut base_covered=0;let mut base_correct=0;
 let mut matrix=BTreeMap::<(Label,Option<Label>),usize>::new();
 for r in &test{
  if let Some(p)=baseline(r.intent){base_covered+=1;base_correct+=usize::from(p==r.label);}
  let p=model.classify(r.intent);
  *matrix.entry((r.label,p)).or_default()+=1;
  if let Some(p)=p{covered+=1;correct+=usize::from(p==r.label);
   unsafe_skip+=usize::from(p==Label::Skip&&r.label!=Label::Skip);
   incorrect_reply+=usize::from(p==Label::Reply&&r.label!=Label::Reply);}
 }
 report["state"]=json!("evaluated_shadow_only");
 // Count abstentions as missed classifications in full-holdout metrics.
 let mut macro_f1=0.0;
 let mut per_class=Vec::new();
 for label in [Label::Reply,Label::Skip,Label::Review]{
    let tp=*matrix.get(&(label,Some(label))).unwrap_or(&0);
    let fp=matrix.iter().filter(|((actual,predicted),_)|*actual!=label&&*predicted==Some(label)).map(|(_,n)|*n).sum::<usize>();
    let missed=matrix.iter().filter(|((actual,predicted),_)|*actual==label&&*predicted!=Some(label)).map(|(_,n)|*n).sum::<usize>();
    let denominator=2*tp+fp+missed;
    let f1=if denominator==0{0.0}else{(2*tp) as f64/denominator as f64};
    macro_f1+=f1/3.0;
    per_class.push(json!({"label":label.name(),"tp":tp,"fp":fp,"fn":missed,"f1":f1}));
 }
 report["full_accuracy"]=json!(correct as f64/test.len() as f64);
 report["macro_f1"]=json!(macro_f1);
 report["per_class"]=json!(per_class);
 report["coverage"]=json!(covered as f64/test.len() as f64);
 report["selective_accuracy"]=if covered==0{Value::Null}else{json!(correct as f64/covered as f64)};
 report["baseline_covered"]=json!(base_covered);report["baseline_correct"]=json!(base_correct);
 report["false_skip"]=json!(unsafe_skip);report["incorrect_reply"]=json!(incorrect_reply);
 report["matrix"]=json!(matrix.into_iter().map(|((actual,predicted),n)|json!({"actual":actual.name(),"prediction":predicted.map(Label::name),"count":n})).collect::<Vec<_>>());
 // A review threshold is not a release gate. Small samples have wide uncertainty.
 let lower=if covered>0{let n=covered as f64;let p=correct as f64/n;let z=1.96f64;(p+z*z/(2.0*n)-z*((p*(1.0-p)+z*z/(4.0*n))/n).sqrt())/(1.0+z*z/n)}else{0.0};
 report["accuracy_wilson_95_lower"]=if covered==0{Value::Null}else{json!(lower)};
 report["target_met"]=json!(correct*100>=90*test.len()&&macro_f1>=0.90);
 report["eligible_for_review"]=json!(covered>=30&&correct*100>=95*covered&&report["target_met"]==true&&unsafe_skip==0&&incorrect_reply==0);
 report["linear_shadow"]=linear_report(&train,&test);
 report["automatic_promotion"]=json!(false);
 report
}
// Retain versioned aggregate evaluations, never weights or example text.
// A registry entry is review evidence, not an activated model.
pub fn init(c:&mut diesel::SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS decision_model_evaluations(id TEXT PRIMARY KEY,version TEXT NOT NULL,payload TEXT NOT NULL,created_ms INTEGER NOT NULL)").execute(c)?;
 Ok(())
}
fn register(st:&Store,report:&Value)->Result<()>{
 if report["state"]!="evaluated_shadow_only"{return Ok(())}
 let payload=report.to_string();
 let id=crate::store::fingerprint("decision_evaluation",&json!({"version":VERSION,"report":report}));
 let mut c=st.0.lock()?;
 c.transaction::<(),anyhow::Error,_>(|c|{
  sql_query("INSERT OR IGNORE INTO decision_model_evaluations(id,version,payload,created_ms) VALUES(?,?,?,?)")
   .bind::<Text,_>(&id).bind::<Text,_>(VERSION).bind::<Text,_>(&payload).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
  sql_query("DELETE FROM decision_model_evaluations WHERE id NOT IN (SELECT id FROM decision_model_evaluations ORDER BY created_ms DESC,id DESC LIMIT 32)").execute(c)?;
  Ok(())
 })
}
pub fn registry(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct Report{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]version:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=BigInt)]created_ms:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT id,version,payload,created_ms FROM decision_model_evaluations ORDER BY created_ms DESC,id DESC LIMIT 5").load::<Report>(&mut *c)?;
 let mut reports=Vec::new();
 for r in rows{reports.push(json!({"evaluation_id":r.id,"version":r.version,"created_ms":r.created_ms,"report":serde_json::from_str::<Value>(&r.payload)?}));}
 Ok(json!({"historical_evaluations":reports,"retention_max_entries":32,"historical_not_current":true,"active_model":null,"automatic_promotion":false}))
}
static SNAPSHOT:Mutex<Option<Value>>=Mutex::new(None);
static GENERATION:AtomicU64=AtomicU64::new(0);
struct Candidate{model:Model,created:std::time::Instant,generation:u64,covered:u64,abstained:u64,agreement:u64}
static CANDIDATE:Mutex<Option<Candidate>>=Mutex::new(None);
pub(crate) fn invalidate(){
 GENERATION.fetch_add(1,Ordering::AcqRel);
 if let Ok(mut c)=CANDIDATE.lock(){*c=None;}
}
fn fresh(c:&Candidate)->bool{c.generation==GENERATION.load(Ordering::Acquire)&&c.created.elapsed()<std::time::Duration::from_secs(1800)}
fn install(rows:&[Example],report:&Value,generation:u64){
 let Ok(mut guard)=CANDIDATE.lock()else{return};
 if generation!=GENERATION.load(Ordering::Acquire){*guard=None;return}
 // Only a candidate that passed independent evaluation enters shadow inference.
 // No promotion or authority to make decisions, even at 100% sample accuracy.
 *guard=if report["eligible_for_review"]==true{
  let (train,_)=split(rows);
  Some(Candidate{model:Model::train(&train),created:std::time::Instant::now(),generation,covered:0,abstained:0,agreement:0})
 }else{None};
}
pub(crate) fn compare_live(policy:&Value,text:&str,media:&str,decision:&Value){
 if !crate::system1::enabled()||policy["confirmed_by_user"]!=true||policy["learn_persona"]!=true||policy["paused"]!=false||policy["legacy_review_required"]==true||!media.is_empty(){return}
 let Ok(mut guard)=CANDIDATE.try_lock()else{return};
 let Some(c)=guard.as_mut().filter(|c|fresh(c))else{return};
 let actual=match decision["decision"].as_str(){
  Some("reply")=>Label::Reply,Some("skip")=>Label::Skip,Some("needs_owner")=>Label::Review,_=>return
 };
 if let Some(prediction)=c.model.classify(predict(text,media).intent){
  c.covered=c.covered.saturating_add(1);
  c.agreement=c.agreement.saturating_add(u64::from(prediction==actual));
 }else{c.abstained=c.abstained.saturating_add(1);}
}
fn live_status()->Value{
 let Ok(guard)=CANDIDATE.lock()else{return json!({"state":"unavailable","routing_authority":false})};
 let Some(c)=guard.as_ref().filter(|c|fresh(c))else{return json!({"state":"no_current_qualified_candidate","routing_authority":false})};
 json!({"state":"shadow","covered":c.covered,"abstained":c.abstained,"agreement_with_existing_model":c.agreement,
  "ground_truth":false,"routing_authority":false,"candidate_age_secs":c.created.elapsed().as_secs()})
}
pub fn status()->Value{
 let mut v=SNAPSHOT.lock().ok().and_then(|s|s.clone()).unwrap_or_else(||json!({"state":"not_evaluated","routing_authority":false}));
 v["live_candidate"]=live_status();v
}
pub async fn run(s:Arc<crate::App>){
 use crate::guardian::Outcome;
 loop{
  if !s.client_running.load(Ordering::Acquire){return}
  s.guardian.begin("decision_training");
  if !s.guardian.maintenance_allowed(){tokio::time::sleep(s.guardian.finish("decision_training",Outcome::Skipped)).await;continue}
  let st=s.store.clone();
  let r=tokio::task::spawn_blocking(move||{
   if !crate::system1::enabled()||st.pause()?{invalidate();return Ok::<_,anyhow::Error>(None)}
   let generation=GENERATION.load(Ordering::Acquire);
   let rows=dataset(&st)?;
   let report=evaluate(&rows);
   register(&st,&report)?;
   if st.pause()?{invalidate();return Ok(None)}
   install(&rows,&report,generation);
   Ok(Some(report))
  }).await;
  let (v,outcome)=match r{
   Ok(Ok(Some(mut v)))=>{v["checked_at"]=json!(chrono::Utc::now().to_rfc3339());(v,Outcome::Healthy)},
   Ok(Ok(None))=>(json!({"state":"disabled_or_paused","routing_authority":false}),Outcome::Skipped),
   _=>{invalidate();(json!({"state":"unavailable","routing_authority":false}),Outcome::Failed)}
  };
  if let Ok(mut g)=SNAPSHOT.lock(){*g=Some(v);}
  tokio::time::sleep(s.guardian.finish("decision_training",outcome)).await;
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn e(chat:&str,t:i64,label:Label)->Example{Example{chat:chat.into(),at_ms:t,intent:Intent::Question,label,features:features("",Intent::Question)}}
 #[test]fn no_temporal_or_chat_leakage(){
  let rows=vec![e("a",1,Label::Reply),e("b",2,Label::Reply),e("a",3,Label::Skip),e("c",4,Label::Review)];
  let (train,test)=split(&rows);
  assert!(train.iter().all(|a|test.iter().all(|b|a.chat!=b.chat&&a.at_ms<b.at_ms)));
 }
 #[test]fn sparse_and_mixed_abstain(){
  assert_eq!(Model::train(&[e("a",1,Label::Reply)]).classify(Intent::Question),None);
  let rows=(0..20).map(|t|e("a",t,if t%2==0{Label::Reply}else{Label::Skip})).collect::<Vec<_>>();
  assert_eq!(Model::train(&rows).classify(Intent::Question),None);
  assert_eq!(evaluate(&rows)["state"],"insufficient_evidence");
 }
}

#[cfg(test)]mod registry_tests{
 use super::*;
 #[test]fn registry_deduplicates_reports_without_promoting_models(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let r=json!({"state":"evaluated_shadow_only","samples":100,"routing_authority":false});
  register(&st,&r).unwrap();register(&st,&r).unwrap();
  let v=registry(&st).unwrap();
  assert_eq!(v["historical_evaluations"].as_array().unwrap().len(),1);
  assert!(v["active_model"].is_null());
  register(&st,&json!({"state":"insufficient_evidence"})).unwrap();
  assert_eq!(registry(&st).unwrap()["historical_evaluations"].as_array().unwrap().len(),1);
 }
}

#[cfg(test)]mod positive_qualification_tests{
 use super::*;
 #[test]fn separated_fixture_reports_coverage_and_no_automatic_promotion(){
  let mut rows=Vec::new();
  for t in 0..90{
   let (intent,label)=match t%3{0=>(Intent::Question,Label::Reply),1=>(Intent::Closing,Label::Skip),_=>(Intent::Unknown,Label::Review)};
   rows.push(Example{chat:"training".into(),at_ms:t,intent,label,features:features("",intent)});
  }
  for t in 90..135{
   let (intent,label)=match t%3{0=>(Intent::Question,Label::Reply),1=>(Intent::Closing,Label::Skip),_=>(Intent::Unknown,Label::Review)};
   rows.push(Example{chat:"holdout".into(),at_ms:t,intent,label,features:features("",intent)});
  }
  let v=evaluate(&rows);
  assert_eq!(v["state"],"evaluated_shadow_only");
  assert_eq!(v["false_skip"],0);assert_eq!(v["incorrect_reply"],0);
  assert_eq!(v["coverage"],1.0);assert_eq!(v["eligible_for_review"],true);
  assert_eq!(v["full_accuracy"],1.0);assert!((v["macro_f1"].as_f64().unwrap()-1.0).abs()<1e-12);assert_eq!(v["target_met"],true);
  assert_eq!(v["routing_authority"],false);assert_eq!(v["automatic_promotion"],false);assert_eq!(v["linear_shadow"]["false_skip"],0);assert_eq!(v["linear_shadow"]["routing_authority"],false);assert!(v["linear_shadow"]["full_accuracy"].as_f64().unwrap()>=0.9);
 }
}
