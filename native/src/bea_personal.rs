//! Local, opt-in style supervision from observed historical replies. Never a dispatch model.
//! No external API, no raw text or weights in reports. Known automated messages excluded;
//! unrecorded automation cannot be ruled out. Evaluation is chat-disjoint and chronological.
use anyhow::{Result,Context,ensure};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt,Integer}};
use serde_json::{Value,json};
use std::collections::{BTreeSet,BTreeMap};
const VERSION:&str="bea-personal-experiment-v3-primary-style";
const BASE_DIM:usize=12;
const DIM:usize=65536;
const H:usize=32;
const K:usize=7; // length 3, initial lowercase 2, emoji 2
const MAX_ROWS:i64=20_000;
const MIN_TRAIN:usize=300;
const MIN_EVAL:usize=60;
const GROUPS:&[(usize,usize)]=&[(0,3),(3,5),(5,7)];
#[derive(QueryableByName)]
struct Row{
 #[diesel(sql_type=Text)] chat:String,
 #[diesel(sql_type=BigInt)] ts:i64,
 #[diesel(sql_type=Text)] incoming:String,
 #[diesel(sql_type=Text)] response:String,
 #[diesel(sql_type=Text)] previous:String,
 #[diesel(sql_type=Integer)] previous_own:i32,
}
#[derive(Clone)]
struct Example{chat:u64,ts:i64,f:Vec<usize>,y:[usize;3],signature:u64,base:[f32;BASE_DIM],semantic:Vec<f32>}
fn h64(s:&str)->u64{let mut h=14695981039346656037u64;for b in s.bytes(){h=(h^u64::from(b)).wrapping_mul(1099511628211);}h}
fn bucket(s:&str)->usize{h64(s) as usize%DIM}
fn safe(t:&str)->bool{
 if t.trim().is_empty()||t.len()>1600||!t.chars().any(|c|c.is_alphabetic()){return false}
 let lower=t.to_lowercase();
 if ["password","passcode","codice di verifica","verification code","otp","pin code","iban","api key","api_key","secret key","token segreto","https://","http://","www.","@","-----begin","private key","codice fiscale","numero di carta","diagnosi","referto","cartella clinica"].iter().any(|k|lower.contains(k)){return false}
 let mut digits=0;for c in t.chars(){if c.is_ascii_digit(){digits+=1;if digits>=6{return false}}else if !matches!(c,' '|'-'|'.'){digits=0}}
 true
}
fn emoji(t:&str)->bool{t.chars().any(|c|matches!(c,'\u{1f300}'..='\u{1faff}'|'\u{2600}'..='\u{27bf}'))}
fn targets(t:&str)->[usize;3]{
 let n=t.trim().chars().count();
 [if n<=12{0}else if n<=60{1}else{2},usize::from(t.chars().find(|c|c.is_alphabetic()).is_some_and(|c|c.is_lowercase())),usize::from(emoji(t))]
}
fn featurize(t:&str,previous:&str,own:bool)->Vec<usize>{
 let mut out=BTreeSet::new();out.insert(bucket("bias"));
 for (role,text) in [("now",t),("prior",previous)]{
  if !safe(text){continue}
  let l=text.to_lowercase();let a=l.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).take(49).collect::<Vec<_>>();
  if a.len()>48{continue}
  let n=text.chars().count();out.insert(bucket(&format!("{role}:len:{}",if n<=12{0}else if n<=60{1}else if n<=150{2}else{3})));
  if text.contains('?'){out.insert(bucket(&format!("{role}:question")));}
  if text.contains('!'){out.insert(bucket(&format!("{role}:exclamation")));}
  if emoji(text){out.insert(bucket(&format!("{role}:emoji")));}
  for (i,w) in a.iter().enumerate(){
   if w.chars().any(|c|c.is_numeric()){continue}
   out.insert(bucket(&format!("{role}:w:{w}")));
   if i==0{out.insert(bucket(&format!("{role}:first:{w}")));}
   let chars=format!("^{w}$").chars().collect::<Vec<_>>();
   for n in 2..=3{for gram in chars.windows(n){out.insert(bucket(&format!("{role}:c:{}",gram.iter().collect::<String>())));}}
   if let Some(next)=a.get(i+1).filter(|s|!s.chars().any(|c|c.is_numeric())){out.insert(bucket(&format!("{role}:b:{w} {next}")));}
  }
 }
 if !previous.is_empty(){out.insert(bucket(if own{"prior_owner"}else{"prior_contact"}));}
 out.into_iter().collect()
}
fn frozen_features(t:&str,previous:&str,own:bool)->[f32;BASE_DIM]{
 let mut v=[0.;BASE_DIM];
 if let Some(p)=crate::bea_micro::frozen_scores(t){v[..5].copy_from_slice(&p);v[10]=1.;}
 if !previous.is_empty(){if let Some(p)=crate::bea_context::frozen_scores(previous,t,own){v[5..10].copy_from_slice(&p);v[11]=1.;}}
 v
}
fn dataset(c:&mut diesel::SqliteConnection,as_of:i64,encoder:Option<&crate::bea_semantic::Encoder>)->Result<(Vec<Example>,usize)>{
 // Global opt-in is the explicit CLI flag. Existing per-chat policies can narrow that grant.
 // Do not filter away interleaving messages before computing adjacency.
 let rows=sql_query("WITH timeline AS (
 SELECT m.chat,m.id,m.text,m.own,CAST(m.timestamp AS INTEGER) AS ts,m.rowid AS rid,
 COALESCE(x.media_type,'') AS media,
 CASE WHEN m.own=1 AND (EXISTS(SELECT 1 FROM dispatch d WHERE d.remote_id=m.id AND d.remote_id<>'') OR EXISTS(SELECT 1 FROM auto_reply_events a WHERE a.chat=m.chat AND a.remote=m.id AND a.remote<>'')) THEN 1 ELSE 0 END AS automated
 FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id
 LEFT JOIN conversation_policies p ON p.chat=m.chat
 WHERE (m.chat LIKE '%@lid' OR m.chat LIKE '%@s.whatsapp.net')
 AND (p.chat IS NULL OR (json_valid(p.payload) AND json_extract(p.payload,'$.confirmed_by_user')=1 AND json_extract(p.payload,'$.learn_persona')=1 AND COALESCE(json_extract(p.payload,'$.paused'),1)=0 AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0 AND (json_extract(p.payload,'$.expires_at') IS NULL OR julianday(json_extract(p.payload,'$.expires_at'))>julianday('now'))))
 ), paired AS (
 SELECT *,LAG(text,1,'') OVER w AS incoming,LAG(own,1,1) OVER w AS incoming_own,LAG(media,1,'') OVER w AS incoming_media,LAG(ts,1,0) OVER w AS incoming_ts,
 LAG(text,2,'') OVER w AS previous,LAG(own,2,0) OVER w AS previous_own,LAG(media,2,'') OVER w AS previous_media,LAG(ts,2,0) OVER w AS previous_ts,LAG(automated,2,1) OVER w AS previous_automated
 FROM timeline WINDOW w AS (PARTITION BY chat ORDER BY ts,rid)
 )
 SELECT chat,ts,incoming,text AS response,CASE WHEN previous_media='' AND previous_automated=0 AND incoming_ts>previous_ts AND incoming_ts-previous_ts<=1800000 THEN previous ELSE '' END AS previous,previous_own
 FROM paired WHERE own=1 AND automated=0 AND media='' AND incoming_own=0 AND incoming_media='' AND ts>incoming_ts AND ts-incoming_ts<=1800000
 AND ts<=? ORDER BY ts DESC,chat,rid LIMIT ?").bind::<BigInt,_>(as_of).bind::<BigInt,_>(MAX_ROWS).load::<Row>(c)?;
 let examined=rows.len();let mut result=Vec::new();
 for r in rows{
  if !crate::autopilot::private_chat(&r.chat)||!safe(&r.incoming)||!safe(&r.response)||r.ts<=0||r.ts>chrono::Utc::now().timestamp_millis(){continue}
  let previous=if safe(&r.previous){r.previous.as_str()}else{""};
  let f=featurize(&r.incoming,previous,r.previous_own==1);
  if f.len()<2{continue}
  let signature=h64(&format!("{}\x1f{}\x1f{}",r.previous_own,previous.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase(),r.incoming.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()));
  let base=frozen_features(&r.incoming,previous,r.previous_own==1);
  let semantic=match encoder{Some(e)=>e.features(&r.incoming,previous,r.previous_own==1)?,None=>vec![]};
  result.push(Example{chat:h64(&r.chat),ts:r.ts,f,y:targets(&r.response),signature,base,semantic});
 }
 result.sort_by_key(|r|r.ts);
 Ok((result,examined))
}
fn partition(mut rows:Vec<Example>)->[Vec<Example>;3]{
 rows.sort_by_key(|r|(r.ts,r.chat,r.signature));
 let mut out:[Vec<Example>;3]=std::array::from_fn(|_|Vec::new());
 if rows.is_empty(){return out}
 let a=rows[rows.len()*6/10].ts;let b=rows[rows.len()*8/10].ts;
 // A day of embargo around each chronological boundary; no overlapping turns.
 let embargo=86_400_000i64;
 let mut seen=BTreeSet::new();
 for r in rows{
  let group=r.chat%5;
  let p=if group>=2&&r.ts<a.saturating_sub(embargo){0}else if group==1&&r.ts>=a.saturating_add(embargo)&&r.ts<b.saturating_sub(embargo){1}else if group==0&&r.ts>=b.saturating_add(embargo){2}else{continue};
  if seen.insert(r.signature){out[p].push(r);}
 }
 out
}
// Fit frequency filter on training chats only: rare lexical features cannot enter weights.
fn vocabulary(train:&[Example])->Vec<bool>{
 let mut first=vec![None;DIM];let mut second=vec![None;DIM];let mut keep=vec![false;DIM];
 for r in train{for &i in &r.f{
  if keep[i]||first[i]==Some(r.chat)||second[i]==Some(r.chat){continue}
  if first[i].is_none(){first[i]=Some(r.chat)}else if second[i].is_none(){second[i]=Some(r.chat)}else{keep[i]=true}
 }}
 keep[bucket("bias")]=true;keep
}
fn probabilities(mut logits:[f32;K])->[f32;K]{
 for &(a,b) in GROUPS{
  let max=logits[a..b].iter().copied().fold(f32::NEG_INFINITY,f32::max);
  let mut total=0.;for x in &mut logits[a..b]{*x=(*x-max).exp();total+=*x}
  for x in &mut logits[a..b]{*x/=total}
 }logits
}
fn gradient(p:[f32;K],y:[usize;3])->[f32;K]{
 let mut g=p.map(|x|-x);
 for (i,&(a,_)) in GROUPS.iter().enumerate(){g[a+y[i]]+=1.;}
 g
}
trait Predictor{fn predict(&self,r:&Example)->[f32;K];fn parameters(&self)->usize;}
struct Prior([f32;K]);
impl Prior{fn fit(rows:&[Example])->Self{let mut a=[1.;K];for r in rows{for (i,&(s,_)) in GROUPS.iter().enumerate(){a[s+r.y[i]]+=1.}}for &(s,e) in GROUPS{let n=a[s..e].iter().sum::<f32>();for x in &mut a[s..e]{*x/=n}}Self(a)}}
impl Predictor for Prior{fn predict(&self,_:&Example)->[f32;K]{self.0}fn parameters(&self)->usize{K}}
// Frozen v3 baseline: only a 91-parameter style readout is fitted; no intent/context weights changed.
struct FrozenV3{w:[[f32;BASE_DIM];K],b:[f32;K]}
impl Predictor for FrozenV3{
 fn predict(&self,r:&Example)->[f32;K]{probabilities(std::array::from_fn(|k|self.b[k]+(0..BASE_DIM).map(|j|self.w[k][j]*r.base[j]).sum::<f32>()))}
 fn parameters(&self)->usize{crate::bea_micro::parameter_count()+crate::bea_context::parameter_count()+K*(BASE_DIM+1)}
}
impl FrozenV3{
 fn fit(rows:&[Example])->Self{
  let mut m=Self{w:[[0.;BASE_DIM];K],b:[0.;K]};
  for epoch in 0..30{let lr=0.05/(1.+epoch as f32*0.08);for j in 0..rows.len(){
   let r=&rows[(j+epoch*13)%rows.len()];let g=gradient(m.predict(r),r.y);
   for k in 0..K{m.b[k]+=lr*g[k];for i in 0..BASE_DIM{m.w[k][i]=m.w[k][i]*0.9999+lr*g[k]*r.base[i];}}
  }}m
 }
}
#[derive(Clone)]
struct Micro{w:Vec<f32>,b:[f32;K]}
impl Predictor for Micro{
 fn predict(&self,r:&Example)->[f32;K]{
  let f=&r.f;
  let norm=(f.len().max(1) as f32).sqrt();
  probabilities(std::array::from_fn(|k|self.b[k]+f.iter().map(|&i|self.w[k*DIM+i]).sum::<f32>()/norm))
 }
 fn parameters(&self)->usize{self.w.len()+K}
}
impl Micro{
 fn fit(rows:&[Example],validation:&[Example])->(Self,usize){let mut m=Self{w:vec![0.;K*DIM],b:[0.;K]};
  let mut best=m.clone();let mut best_loss=f64::INFINITY;let mut best_epoch=0;
  for epoch in 0..24{let lr=0.10/(1.+epoch as f32*0.1);for j in 0..rows.len(){
   let r=&rows[(j+epoch*17)%rows.len()];let g=gradient(m.predict(r),r.y);let norm=(r.f.len().max(1) as f32).sqrt();
   for k in 0..K{m.b[k]+=lr*g[k]*0.1;for &i in &r.f{let w=&mut m.w[k*DIM+i];*w=*w*0.9999+lr*g[k]/norm}}
  }
   let loss=validation_loss(&m,validation);
   if loss<best_loss-0.0001{best_loss=loss;best=m.clone();best_epoch=epoch+1;}else if epoch+1>=best_epoch+4{break;}
  }(best,best_epoch)
 }
}
#[derive(Clone)]
struct Large{embedding:Vec<f32>,out:Vec<f32>,bias:[f32;K]}
impl Large{
 fn forward(&self,f:&[usize])->([f32;H],[f32;K]){
  let norm=(f.len().max(1) as f32).sqrt();let mut h=[0.;H];
  for &i in f{for (j,v) in h.iter_mut().enumerate(){*v+=self.embedding[i*H+j]/norm}}
  h=h.map(f32::tanh);
  let p=probabilities(std::array::from_fn(|k|self.bias[k]+h.iter().enumerate().map(|(j,&v)|v*self.out[k*H+j]).sum::<f32>()));
  (h,p)
 }
 fn fit(rows:&[Example],validation:&[Example])->(Self,usize){
  let mut seed=1234567u32;let mut rand=||{seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);((seed as f64/4294967296.) as f32-0.5)*0.1};
  let mut m=Self{embedding:(0..DIM*H).map(|_|rand()).collect(),out:(0..K*H).map(|_|rand()).collect(),bias:[0.;K]};
  let mut best=m.clone();let mut best_loss=f64::INFINITY;let mut best_epoch=0;
  for epoch in 0..24{let lr=0.035/(1.+epoch as f32*0.12);for n in 0..rows.len(){
   let r=&rows[(n+epoch*19)%rows.len()];let(h,p)=m.forward(&r.f);let g=gradient(p,r.y);
   let dh:[f32;H]=std::array::from_fn(|j|(1.-h[j]*h[j])*(0..K).map(|k|g[k]*m.out[k*H+j]).sum::<f32>());
   for k in 0..K{m.bias[k]+=lr*g[k]*0.1;for j in 0..H{let w=&mut m.out[k*H+j];*w=*w*0.9999+lr*g[k]*h[j];}}
   let norm=(r.f.len().max(1) as f32).sqrt();
   for &i in &r.f{for j in 0..H{let v=&mut m.embedding[i*H+j];*v=*v*0.99999+lr*dh[j]/norm;}}
  }
   let loss=validation_loss(&m,validation);
   if loss<best_loss-0.0001{best_loss=loss;best=m.clone();best_epoch=epoch+1;}else if epoch+1>=best_epoch+4{break;}
  }(best,best_epoch)
 }
}
impl Predictor for Large{fn predict(&self,r:&Example)->[f32;K]{self.forward(&r.f).1}fn parameters(&self)->usize{self.embedding.len()+self.out.len()+K}}
// Frozen semantic encoder, small regularized multi-task readout. Fit only on train.
#[derive(Clone)]
struct Semantic{w:Vec<f32>,b:[f32;K],dim:usize,fusion:bool}
impl Semantic{
 fn features(&self,r:&Example)->Vec<f32>{
  let mut f=r.semantic.clone();
  if self.fusion{f.extend(r.base)}
  f
 }
 fn fit(rows:&[Example],validation:&[Example],fusion:bool)->(Self,usize){
  let dim=crate::bea_semantic::FEATURE_DIM+if fusion{BASE_DIM}else{0};
  let mut m=Self{w:vec![0.;dim*K],b:[0.;K],dim,fusion};
  let mut best=m.clone();let mut best_loss=f64::INFINITY;let mut best_epoch=0;
  for epoch in 0..40{
   let lr=0.035/(1.+epoch as f32*0.06);
   for j in 0..rows.len(){
    let r=&rows[(j+epoch*13)%rows.len()];
    let g=gradient(m.predict(r),r.y);let f=m.features(r);
    for k in 0..K{
     m.b[k]+=lr*g[k]*0.1;
     for (i,&x) in f.iter().enumerate(){let v=&mut m.w[k*dim+i];*v=*v*(1.-lr*0.06)+lr*g[k]*x;}
    }
   }
   let loss=validation_loss(&m,validation);
   if loss<best_loss-0.0001{best_loss=loss;best=m.clone();best_epoch=epoch+1;}else if epoch+1>=best_epoch+4{break}
  }
  (best,best_epoch)
 }
}
impl Predictor for Semantic{
 fn predict(&self,r:&Example)->[f32;K]{
  let f=self.features(r);
  probabilities(std::array::from_fn(|k|self.b[k]+f.iter().enumerate().map(|(i,&x)|x*self.w[k*self.dim+i]).sum::<f32>()))
 }
 // Readout only; shared frozen encoder size is reported separately.
 fn parameters(&self)->usize{self.w.len()+K}
}

fn validation_loss(m:&dyn Predictor,rows:&[Example])->f64{
 let mut sum=0.;for r in rows{let p=m.predict(r);for (i,&(a,_)) in GROUPS.iter().enumerate(){sum-=f64::from(p[a+r.y[i]].max(1e-8)).ln();}}
 sum/(rows.len().max(1)*GROUPS.len()) as f64
}
fn evaluate(m:&dyn Predictor,rows:&[Example])->Value{
 let mut matrices=[[[0usize;3];3];3];let mut nll=[0f64;3];let mut covered=[0usize;3];let mut selected=[0usize;3];let mut ece_n=[[0usize;10];3];let mut ece_sum=[[0f64;10];3];let mut ece_correct=[[0usize;10];3];
 let started=std::time::Instant::now();let mut times=Vec::with_capacity(rows.len());
 for r in rows{
  let t=std::time::Instant::now();let p=m.predict(r);times.push(t.elapsed().as_nanos());
  for (i,&(a,b)) in GROUPS.iter().enumerate(){
   let (guess,score)=p[a..b].iter().copied().enumerate().max_by(|a,b|a.1.total_cmp(&b.1)).unwrap();
   matrices[i][r.y[i]][guess]+=1;nll[i]-=f64::from(p[a+r.y[i]].max(1e-8)).ln();
   if score>=0.8{covered[i]+=1;selected[i]+=usize::from(guess==r.y[i]);}
   let bin=((score*10.) as usize).min(9);ece_n[i][bin]+=1;ece_sum[i][bin]+=f64::from(score);ece_correct[i][bin]+=usize::from(guess==r.y[i]);
  }
 }
 let n=rows.len().max(1) as f64;
 let tasks=GROUPS.iter().enumerate().map(|(i,&(a,b))|{
  let k=b-a;let cm=&matrices[i];let correct=(0..k).map(|j|cm[j][j]).sum::<usize>();
  let f1=(0..k).map(|j|{let denom=(0..k).map(|x|cm[j][x]+cm[x][j]).sum::<usize>();if denom==0{0.}else{2.*cm[j][j] as f64/denom as f64}}).sum::<f64>()/k as f64;
  let ece=(0..10).map(|j|(ece_sum[i][j]-ece_correct[i][j] as f64).abs()).sum::<f64>()/n;
  json!({"task":(["length","lowercase_start","emoji"][i]),"accuracy":correct as f64/n,"macro_f1":f1,"nll":nll[i]/n,"ece_10_bins":ece,"coverage":covered[i] as f64/n,"selected_accuracy":if covered[i]==0{None}else{Some(selected[i] as f64/covered[i] as f64)},"confusion":cm})
 }).collect::<Vec<_>>();
 times.sort_unstable();let p95=times.get(times.len().saturating_sub(1)*95/100).copied();
 json!({"parameters":m.parameters(),"weight_bytes_fp32":m.parameters()*4,"examples":rows.len(),"tasks":tasks,"mean_macro_f1":tasks.iter().filter_map(|t|t["macro_f1"].as_f64()).sum::<f64>()/3.,"p95_inference_ns":p95,"elapsed_ms":started.elapsed().as_millis()})
}
fn quality_floor(rows:&[Example],min:usize)->bool{
 rows.len()>=min&&rows.iter().map(|r|r.chat).collect::<BTreeSet<_>>().len()>=3&&GROUPS[..2].iter().enumerate().all(|(i,&(a,b))|(0..b-a).all(|k|rows.iter().filter(|r|r.y[i]==k).count()>=5))
}
fn train(rows:Vec<Example>,examined:usize,as_of:i64,evaluate_oos:bool,encoder_identity:Option<Value>)->Value{
 let [mut tr,mut va,mut te]=partition(rows);let mut report=json!({"version":VERSION,"examined_pairs":examined,"train":tr.len(),"validation":va.len(),"test":te.len(),"train_chats":tr.iter().map(|r|r.chat).collect::<BTreeSet<_>>().len(),"validation_chats":va.iter().map(|r|r.chat).collect::<BTreeSet<_>>().len(),"test_chats":te.iter().map(|r|r.chat).collect::<BTreeSet<_>>().len(),"history_complete":false,"known_automated_excluded":true,"unrecorded_automation_possible":true,"chat_disjoint":true,"chronological":true,"raw_text_persisted":false,"external_training":false,"weights_persisted":false,"dispatch_authority":false,"state":"insufficient_evidence","snapshot_as_of_ms":as_of,"test_locked":!evaluate_oos,"embargo_hours":24,"primary_baseline":"bea-micro-v3-frozen","oos_reuse_prevention":"operator_must_reserve_fresh_final_test_after_inspection"});
 report["semantic_encoder"]=encoder_identity.clone().unwrap_or(Value::Null);
 report["primary_selection_tasks"]=json!(["length","lowercase_start"]);
 report["emoji_exploratory_only"]=json!(true);
 report["production_qualified"]=json!(false);
 report["minimum_train"]=json!(MIN_TRAIN);report["minimum_eval"]=json!(MIN_EVAL);
 if !quality_floor(&tr,MIN_TRAIN)||!quality_floor(&va,MIN_EVAL){return report}
 // Do not inspect final labels during validation-only runs.
 let oos_ready=evaluate_oos&&quality_floor(&te,MIN_EVAL);
 let keep=vocabulary(&tr);for rows in [&mut tr,&mut va,&mut te]{for r in rows{r.f.retain(|&i|keep[i]);}}
 let started=std::time::Instant::now();
 let prior=Prior::fit(&tr);let frozen=FrozenV3::fit(&tr);let (micro,micro_epoch)=Micro::fit(&tr,&va);let (large,large_epoch)=Large::fit(&tr,&va);
 let pv=evaluate(&prior,&va);let fv=evaluate(&frozen,&va);let mv=evaluate(&micro,&va);let lv=evaluate(&large,&va);
 let score=|r:&Value|r["tasks"].as_array().map(|t|t.iter().take(2).map(|v|v["macro_f1"].as_f64().unwrap_or(0.)).sum::<f64>()/2.).unwrap_or(0.);
 let semantic=if encoder_identity.is_some(){Some(Semantic::fit(&tr,&va,false))}else{None};
 let fusion=if encoder_identity.is_some(){Some(Semantic::fit(&tr,&va,true))}else{None};
 let sv=semantic.as_ref().map(|(m,_)|evaluate(m,&va));
 let hv=fusion.as_ref().map(|(m,_)|evaluate(m,&va));
 let floor=score(&fv).max(score(&pv));
 let (mut selected,mut candidate):(&str,&dyn Predictor)=if score(&lv)>floor+0.01&&score(&lv)>score(&mv)+0.01{("bea-large",&large)}else if score(&mv)>floor+0.01{("bea-micro-personal",&micro)}else{("bea-micro-v3-frozen",&frozen)};
 let mut best=match selected{"bea-large"=>score(&lv),"bea-micro-personal"=>score(&mv),_=>score(&fv)}.max(floor);
 for (name,model,metrics) in [("bea-semantic",semantic.as_ref(),sv.as_ref()),("bea-semantic-fusion",fusion.as_ref(),hv.as_ref())]{
  if let (Some((m,_)),Some(v))=(model,metrics){if score(v)>best+0.01{selected=name;candidate=m;best=score(v);}}
 }
 // Candidate selection is fixed before any test predictions. Do not rank candidates by test.
 let test=if oos_ready{let pt=evaluate(&prior,&te);let ft=evaluate(&frozen,&te);let ct=evaluate(candidate,&te);json!({"prior":pt,"bea_micro_v3_frozen":ft,"selected_candidate":ct})}else{Value::Null};
 report["state"]=json!(if oos_ready{"evaluated_experiment_only"}else if evaluate_oos{"insufficient_oos_evidence"}else{"validation_only_oos_locked"});report["active_feature_buckets"]=json!(keep.iter().filter(|&&v|v).count());report["fit_and_evaluation_ms"]=json!(started.elapsed().as_millis());
 report["training_primary_macro_f1"]=json!({"prior":score(&evaluate(&prior,&tr)),"bea_micro_v3_frozen":score(&evaluate(&frozen,&tr)),"bea_micro_personal":score(&evaluate(&micro,&tr)),"bea_large":score(&evaluate(&large,&tr)),"bea_semantic":semantic.as_ref().map(|(m,_)|score(&evaluate(m,&tr))),"bea_semantic_fusion":fusion.as_ref().map(|(m,_)|score(&evaluate(m,&tr)))});
 report["validation_primary_macro_f1"]=json!({"prior":score(&pv),"bea_micro_v3_frozen":score(&fv),"bea_micro_personal":score(&mv),"bea_large":score(&lv),"bea_semantic":sv.as_ref().map(score),"bea_semantic_fusion":hv.as_ref().map(score)});
 report["validation"]=json!({"prior":pv,"bea_micro_v3_frozen":fv,"bea_micro_personal":mv,"bea_large":lv,"bea_semantic":sv,"bea_semantic_fusion":hv});
 report["semantic_readout_only_parameter_counts"]=json!(true);
 report["semantic_early_stop"]=json!({"encoder_only":semantic.as_ref().map(|(_,e)|*e),"fusion":fusion.as_ref().map(|(_,e)|*e),"maximum_epochs":40,"patience":4});
 report["test"]=test;
 report["early_stopping"]=json!({"validation_only":true,"patience_epochs":4,"maximum_epochs":24,"micro_best_epoch":micro_epoch,"large_best_epoch":large_epoch});
 report["latency_scope"]=json!("head_inference_on_precomputed_features; frozen_backbone_and_tokenization_excluded");
 report["primary_baseline"]=json!("bea-micro-v3-frozen");report["baseline_readout_parameters"]=json!(K*(BASE_DIM+1));report["test_used_for_selection"]=json!(false);report["input_deduplication_across_partitions"]=json!(true);report["test_labels_examined"]=json!(oos_ready);report["test_targets_materialized"]=json!(true);report["intent_accuracy_not_measured"]=json!(true);
 report["selected_by_validation"]=json!(selected);report["automatic_promotion"]=json!(false);report["embargo_hours"]=json!(24);report
}
pub fn cli()->Result<()>{
 ensure!(std::env::args().nth(2).as_deref()==Some("--confirm-local-training"),"explicit --confirm-local-training required");
 let root=std::path::PathBuf::from(std::env::var("V12_STATE_DIR").context("V12_STATE_DIR required")?).canonicalize()?;
 let path=root.join("copilot-rust.db");ensure!(path.is_file(),"existing copilot database required");
 let mut c=diesel::SqliteConnection::establish(path.to_str().context("database path")?)?;
 sql_query("PRAGMA query_only=ON").execute(&mut c)?;
 sql_query("PRAGMA busy_timeout=2000").execute(&mut c)?;
 #[derive(QueryableByName)]struct Setting{#[diesel(sql_type=Text)] value:String}
 let settings=sql_query("SELECT value FROM settings WHERE key='dashboard:historical_style_enabled' OR key='historical_style_enabled'").load::<Setting>(&mut c)?;
 ensure!(!settings.iter().any(|s|s.value=="false"),"historical style disabled");
 let args=std::env::args().skip(3).collect::<Vec<_>>();
 let evaluate_oos=args.iter().any(|a|a=="--evaluate-oos");
 let now=chrono::Utc::now().timestamp_millis();
 let as_of_arg=args.iter().find_map(|s|s.strip_prefix("--as-of-ms="));
 ensure!(!evaluate_oos||as_of_arg.is_some(),"OOS requires a fixed --as-of-ms snapshot");
 let as_of=as_of_arg.map(str::parse::<i64>).transpose()?.unwrap_or(now);
 ensure!(as_of>0&&as_of<=now,"invalid snapshot timestamp");
 let encoder=crate::bea_semantic::Encoder::from_env()?;
 let identity=encoder.as_ref().map(|e|e.identity.clone());
 let(rows,examined)=dataset(&mut c,as_of,encoder.as_ref())?;drop(c);drop(encoder);
 println!("{}",train(rows,examined,as_of,evaluate_oos,identity));Ok(())
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn no_cross_chat_or_time_leakage(){
  let rows=(0..100).map(|i|Example{chat:i%10,ts:i as i64*172_800_000,f:vec![1,2],y:[i as usize%3,0,1],signature:i,base:[0.;BASE_DIM],semantic:vec![]}).collect();
  let [a,b,c]=partition(rows);
  assert!(!a.is_empty()&&!b.is_empty()&&!c.is_empty());
  for x in &a{for y in b.iter().chain(&c){assert_ne!(x.chat,y.chat);assert!(y.ts-x.ts>=172_800_000)}}
  for x in &b{for y in &c{assert_ne!(x.chat,y.chat);assert!(y.ts-x.ts>=172_800_000)}}
 }
 #[test]fn feature_frequency_and_privacy(){
  assert!(!safe("password fixture"));assert!(!safe("codice di verifica fixture"));assert!(!safe("https://example.test"));
  let rows=(0..3).map(|i|Example{chat:i,ts:i as i64,f:vec![1,2+i as usize],y:[0,1,0],signature:i,base:[0.;BASE_DIM],semantic:vec![]}).collect::<Vec<_>>();
  let v=vocabulary(&rows);assert!(v[1]);assert!(!v[2]);
 }
 #[test]fn semantic_readout_learns_frozen_vectors(){
  let rows=(0..180).map(|i|{
   let y=i as usize%3;let mut f=vec![0.;crate::bea_semantic::FEATURE_DIM];f[y]=4.;
   Example{chat:i%10,ts:i as i64*172_800_000,f:vec![],y:[y,y%2,y%2],signature:i,base:[0.;BASE_DIM],semantic:f}
  }).collect::<Vec<_>>();
  let a=rows.iter().filter(|r|r.chat>=4).cloned().collect::<Vec<_>>();
  let b=rows.iter().filter(|r|r.chat<4).cloned().collect::<Vec<_>>();
  for fusion in [false,true]{
   let (m,epoch)=Semantic::fit(&a,&b,fusion);assert!(epoch>0&&epoch<=40);
   assert_eq!(m.parameters(),if fusion{3738}else{3654});
   assert!(evaluate(&m,&b)["mean_macro_f1"].as_f64().unwrap()>0.9);
  }
 }
 #[test]fn trainable_heads_and_probability_bounds(){
  let rows=(0..90).map(|i|{let y=i as usize%3;Example{chat:i%5,ts:i as i64,f:vec![1+y,5+y],y:[y,y%2,y%2],signature:i,base:[0.;BASE_DIM],semantic:vec![]}}).collect::<Vec<_>>();
  let (micro,_)=Micro::fit(&rows,&rows);let (large,_)=Large::fit(&rows,&rows);let frozen=FrozenV3::fit(&rows);
  assert_eq!(frozen.parameters(),crate::bea_micro::parameter_count()+crate::bea_context::parameter_count()+91);
  assert_eq!(micro.parameters(),458759);assert_eq!(large.parameters(),2097383);
  for m in [&micro as &dyn Predictor,&large as &dyn Predictor]{
   for r in &rows{let p=m.predict(r);assert!(p.iter().all(|v|v.is_finite()&&*v>=0.&&*v<=1.));for &(a,b) in GROUPS{assert!((p[a..b].iter().sum::<f32>()-1.).abs()<1e-5)}}
   let report=evaluate(m,&rows);assert!(report["mean_macro_f1"].as_f64().unwrap()>0.6);
  }
 }
}
