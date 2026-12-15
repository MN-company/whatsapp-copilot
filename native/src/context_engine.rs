//! Shared bounded evidence for drafts and automated replies. Never expands chat permissions.
use serde_json::{Value,json};
use std::collections::HashSet;
use diesel::{QueryableByName,RunQueryDsl,sql_query,sql_types::{Text,Integer,BigInt}};
pub(crate) fn clip(text:&str,max:usize)->String{
    let mut end=text.len().min(max);
    while !text.is_char_boundary(end){end-=1}
    text[..end].to_owned()
}
fn provider_text(text:&str,max:usize)->String{
    if crate::memory_backfill::credential_hint(text){"[credential-like content omitted]".to_owned()}else{clip(text,max)}
}
fn message(v:&Value,max:usize)->Value{
    let text=v["content"].as_str().unwrap_or("");
    let content=provider_text(text,max);
    json!({"id":v["id"],"is_from_me":v["is_from_me"],"timestamp_ms":v["timestamp_ms"],"media_type":v["media_type"],"content":content})
}
pub fn query(ctx:&Value)->String{
    let latest=ctx["messages"][0]["content"].as_str().unwrap_or("");
    if crate::memory_backfill::credential_hint(latest){return String::new()}
    if latest.chars().count()>=24{return clip(latest,1000)}
    let parts=ctx["messages"].as_array().into_iter().flatten().take(4).filter_map(|r|r["content"].as_str()).filter(|t|!crate::memory_backfill::credential_hint(t)).map(|t|clip(t,250)).collect::<Vec<_>>();
    clip(&parts.join("\n"),1000)
}
// Bounded lexical recall from the persistent message store. No external
// embedding request, new disclosure grant, cross-chat lookup or memory approval.
#[derive(QueryableByName)]
struct HistoricalRow{
    #[diesel(sql_type=Text)] id:String,
    #[diesel(sql_type=Text)] content:String,
    #[diesel(sql_type=Text)] stamp:String,
    #[diesel(sql_type=Integer)] own:i32,
}
fn recall_score(content:&str,keys:&[&str])->usize{
    let low=content.to_lowercase();
    let words=low.split(|c:char|!c.is_alphanumeric()).collect::<HashSet<_>>();
    keys.iter().copied().collect::<HashSet<_>>().into_iter()
        .filter(|key|words.contains(key)).map(|key|key.chars().count().min(12)).sum()
}
pub(crate) fn same_chat_recall(st:&crate::store::Store,chat:&str,ctx:&Value,q:&str)->anyhow::Result<Vec<Value>>{
    if ctx["chat_jid"].as_str()!=Some(chat)||!crate::autopilot::private_chat(chat){return Ok(vec![])}
    let lower=q.to_lowercase();
    let mut keys=lower.split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>=4&&!matches!(*w,"come"|"cosa"|"quello"|"questa"|"questo"|"quindi"|"perché"|"anche"|"allora"|"sono"|"della"|"delle"|"dello"|"dove"|"quando"|"grazie"|"sempre"|"abbiamo"|"ancora"|"avete"|"avrei"|"quale"|"quali")).collect::<Vec<_>>();
    keys.sort_by_key(|w|std::cmp::Reverse(w.chars().count()));
    let mut unique=HashSet::new();keys.retain(|w|unique.insert(*w));keys.truncate(4);
    if keys.is_empty(){return Ok(vec![])}
    let rows=ctx["messages"].as_array().into_iter().flatten().collect::<Vec<_>>();
    let seen=rows.iter().filter_map(|r|r["id"].as_str()).collect::<HashSet<_>>();
    let Some(cutoff)=rows.iter().filter_map(|r|{let v=r["timestamp_ms"].as_i64().or_else(||r["timestamp_ms"].as_str()?.parse::<i64>().ok())?;Some(if v<100000000000{v.saturating_mul(1000)}else{v})}).min()else{return Ok(vec![])};
    while keys.len()<4{keys.push(keys[0])}
    let mut db=st.read()?;
    // Retain long-tail lexical hits, but SQLite lower() is ASCII-only by default.
    // A bounded second pool permits Unicode case folding in Rust. Never scan
    // other chats, and cap text materialized from SQLite.
    let mut found=sql_query("SELECT m.id,m.text AS content,CAST((CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END) AS TEXT) AS stamp,m.own FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)<=? AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB))<=4000 AND (instr(lower(m.text),?)>0 OR instr(lower(m.text),?)>0 OR instr(lower(m.text),?)>0 OR instr(lower(m.text),?)>0) ORDER BY (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END) DESC,m.rowid DESC LIMIT 80")
      .bind::<Text,_>(chat).bind::<BigInt,_>(cutoff).bind::<Text,_>(keys[0]).bind::<Text,_>(keys[1]).bind::<Text,_>(keys[2]).bind::<Text,_>(keys[3]).load::<HistoricalRow>(&mut *db)?;
    if keys.iter().any(|key|!key.is_ascii()){
        found.extend(sql_query("SELECT m.id,m.text AS content,CAST((CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END) AS TEXT) AS stamp,m.own FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END)<=? AND COALESCE(x.media_type,'')='' AND length(CAST(m.text AS BLOB))<=4000 ORDER BY (CASE WHEN CAST(m.timestamp AS INTEGER)<100000000000 THEN CAST(m.timestamp AS INTEGER)*1000 ELSE CAST(m.timestamp AS INTEGER) END) DESC,m.rowid DESC LIMIT 256")
            .bind::<Text,_>(chat).bind::<BigInt,_>(cutoff).load::<HistoricalRow>(&mut *db)?);
    }
    drop(db);
    let mut candidate_ids=HashSet::new();
    found.retain(|r|!seen.contains(r.id.as_str())&&candidate_ids.insert(r.id.clone()));
    // Rank the bounded candidate window by exact Unicode token overlap before
    // recency, rather than treating every substring hit as equally relevant.
    // Preserve the original chronological evidence and exact-chat boundary.
    let mut ranked=found.into_iter().filter_map(|r|{
        let score=recall_score(&r.content,&keys);
        (score>0).then_some((score,r))
    }).collect::<Vec<_>>();
    ranked.sort_by_key(|(score,r)|(std::cmp::Reverse(*score),std::cmp::Reverse(r.stamp.parse::<i64>().unwrap_or(0))));
    let mut out=Vec::new();let mut budget=3000usize;
    for (_,r) in ranked{
        if out.len()>=6||budget==0{break}
        if crate::memory_backfill::credential_hint(&r.content){continue}
        let content=clip(&r.content,budget.min(600));budget=budget.saturating_sub(content.len());
        if !content.trim().is_empty(){out.push(json!({"id":r.id,"content":content,"timestamp_ms":r.stamp,"is_from_me":r.own!=0,"source":"same_chat_history"}))}
    }
    Ok(out)
}
// Only facts explicitly authorized for the exact recipient are candidates.
// A verified alias or a private memory never transfers disclosure permission.
pub(crate) fn shareable(r:&Value,chat:&str)->bool{
    if !crate::workspace::current(r)||r["data"]["shareable"]!=true{return false}
    if r["data"]["owner_global"]==true{
        return r["kind"]=="memory"&&crate::workspace::owner_global_eligible(&r["data"])&&(crate::autopilot::private_chat(chat)||crate::autopilot::group_chat(chat))
    }
    r["chat_jid"].as_str()==Some(chat)&&r["data"]["allowed_chat_jids"].as_array().is_some_and(|ids|ids.iter().any(|id|id.as_str()==Some(chat)))
}
fn group_memory_allowed(st:&crate::store::Store,chat:&str)->bool{
    if !crate::autopilot::group_chat(chat){return true}
    let Ok(p)=st.policy(chat)else{return false};
    if p["confirmed_by_user"]!=true||p["learn_memory"]!=true||p["paused"]==true{return false}
    #[derive(QueryableByName)]struct Membership{#[diesel(sql_type=BigInt)]n:i64}
    let Ok(mut c)=st.read()else{return false};
    sql_query("SELECT COUNT(*) AS n FROM group_directory WHERE jid=?").bind::<Text,_>(chat).get_result::<Membership>(&mut *c).is_ok_and(|r|r.n==1)
}
pub async fn approved_memory(s:&crate::App,chat:&str,ctx:&Value)->anyhow::Result<Vec<Value>>{approved_memory_inner(s,chat,ctx,false).await}
pub async fn approved_memory_for_route(s:&crate::App,chat:&str,ctx:&Value)->anyhow::Result<Vec<Value>>{approved_memory_inner(s,chat,ctx,true).await}
async fn approved_memory_inner(s:&crate::App,chat:&str,ctx:&Value,route:bool)->anyhow::Result<Vec<Value>>{
    let q=query(ctx);if q.trim().is_empty(){return Ok(vec![])}
    if !group_memory_allowed(&s.store,chat){return Ok(vec![])}
    let candidates=s.store.recipient_memory_candidates(chat)?.into_iter().filter(|r|shareable(r,chat)&&r["data"]["text"].as_str().is_some_and(|t|!crate::memory_backfill::credential_hint(t))).collect::<Vec<_>>();
    if candidates.is_empty(){return Ok(vec![])}
    let rows=if route&&crate::gemini_decisions::enabled()&&candidates.len()<=8{candidates}else{crate::semantic::rank_cached_subset(s,&q,candidates,4,route).await};
    Ok(rows.into_iter().filter_map(|r|{
        let latest=s.store.record(r["kind"].as_str()?,r["record_id"].as_str()?).ok()?;
        if !shareable(&latest,chat)||latest["data"]!=r["data"]||latest["updated_ms"]!=r["updated_ms"]{return None}
        Some(latest)
    }).collect())
}
pub fn model_facts(rows:&[Value])->Vec<Value>{
    rows.iter().filter_map(|r|{let t=r["data"]["text"].as_str()?;if crate::memory_backfill::credential_hint(t){return None}Some(json!({"text":clip(t,500),"source":if r["data"]["owner_global"]==true{"owner_confirmed_global_fact"}else{"owner_confirmed_recipient_grant"}}))}).collect()
}
pub fn grants_current(st:&crate::store::Store,chat:&str,rows:&[Value])->bool{
    if !rows.is_empty()&&!group_memory_allowed(st,chat){return false}
    rows.iter().all(|r|{
        let (Some(k),Some(id))=(r["kind"].as_str(),r["record_id"].as_str())else{return false};
        st.record(k,id).is_ok_and(|latest|shareable(&latest,chat)&&latest["data"]==r["data"]&&latest["updated_ms"]==r["updated_ms"])
    })
}
// Derive coarse writing characteristics locally from manual owner examples.
fn style_profile(rows:&Value)->Value{
    let samples=rows.as_array().into_iter().flatten().filter(|r|r["is_from_me"]==true&&r["media_type"]=="").filter_map(|r|r["content"].as_str()).filter(|t|!t.trim().is_empty()).take(8).collect::<Vec<_>>();
    if samples.is_empty(){return json!({"samples":0,"confidence":"unknown"})}
    let n=samples.len();
    let mut lengths=samples.iter().map(|t|t.chars().count()).collect::<Vec<_>>();lengths.sort_unstable();
    let ends_punctuation=samples.iter().filter(|t|t.trim_end().ends_with(['.','!','?'])).count();
    let emoji=samples.iter().filter(|t|t.chars().any(|c|matches!(c,'\u{1f300}'..='\u{1faff}'|'\u{2600}'..='\u{27bf}'))).count();
    let lowercase=samples.iter().filter(|t|t.chars().find(|c|c.is_alphabetic()).is_some_and(|c|c.is_lowercase())).count();
    json!({"samples":n,"confidence":if n>=4{"moderate"}else{"low"},"median_chars":lengths[n/2],"ends_punctuation_count":ends_punctuation,"emoji_message_count":emoji,"lowercase_start_count":lowercase})
}
pub fn reply_evidence(ctx:&Value,preferences:&Value)->Value{
    let mut budget=18000usize;
    let mut messages=Vec::new();let mut seen=HashSet::new();
    for row in ctx["messages"].as_array().into_iter().flatten().take(20){
        if budget==0{break}
        if let Some(id)=row["id"].as_str(){if !seen.insert(id.to_owned()){continue}}
        let v=message(row,budget.min(4000));
        budget=budget.saturating_sub(v["content"].as_str().unwrap_or("").len());
        messages.push(v);
    }
    // Older evidence is selected locally; no embeddings or extra model calls.
    let q=query(ctx).to_lowercase();
    let words=q.split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>=4).collect::<HashSet<_>>();
    let mut older=ctx["messages"].as_array().into_iter().flatten().skip(20).take(40)
        .filter(|r|r["media_type"]==""&&r["content"].as_str().is_some_and(|t|!t.trim().is_empty()))
        .map(|r|{let text=r["content"].as_str().unwrap_or("").to_lowercase();let score=text.split(|c:char|!c.is_alphanumeric()).filter(|w|words.contains(*w)).collect::<HashSet<_>>().len();(score,r)}).filter(|(score,_)|*score>0).collect::<Vec<_>>();
    older.sort_by_key(|(score,_)|std::cmp::Reverse(*score));
    let mut history=Vec::new();let mut history_budget=4000usize;
    for (_,row) in older.into_iter().take(8){
        if history_budget==0{break}
        if let Some(id)=row["id"].as_str(){if !seen.insert(id.to_owned()){continue}}
        let v=message(row,history_budget.min(700));history_budget=history_budget.saturating_sub(v["content"].as_str().unwrap_or("").len());history.push(v);
    }
    let mut styles=Vec::new();
    let mut style_ids=Vec::new();
    for row in ctx["style_examples"].as_array().into_iter().flatten(){
        if style_ids.len()>=4{break}
        if row["is_from_me"]!=true||row["media_type"]!=""||row["content"].as_str().is_some_and(crate::memory_backfill::credential_hint){continue}
        if let Some(id)=row["id"].as_str(){
            style_ids.push(id.to_owned());
            if !seen.insert(id.to_owned()){continue}
        }
        styles.push(message(row,400));
    }
    let rules=preferences["approved_style_observations"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s|!crate::memory_backfill::credential_hint(s)).take(4).map(|s|clip(s,400)).collect::<Vec<_>>();
    json!({"messages":messages,"same_chat_history":history,"style_examples":styles,"owner_style_message_ids":style_ids,"style_profile":style_profile(&ctx["style_examples"]),"owner_style":{"expressive":preferences["expressive"],"style_example":provider_text(preferences["style_example"].as_str().unwrap_or(""),1000),"approved_style_observations":rules},"history_complete":false})
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn bounded_evidence_preserves_latest_and_excludes_identity_metadata(){
        let msg=json!({"id":"first","content":"è".repeat(9000),"is_from_me":false,"media_type":""});
        let own=json!({"id":"owner","content":"fixture","is_from_me":true,"media_type":""});
        let ctx=json!({"messages":[msg,own,own],"style_examples":[own],"person":{"private_identity":"never send"},"memory":{"private":"never send"}});
        let v=reply_evidence(&ctx,&json!({"style_example":"x".repeat(2000),"secret":"never send"}));
        assert_eq!(v["messages"][0]["id"],"first");
        assert_eq!(v["messages"][0]["content"].as_str().unwrap().len(),4000);
        assert_eq!(v["messages"].as_array().unwrap().len(),2);
        assert_eq!(v["style_examples"].as_array().unwrap().len(),0);
        assert_eq!(v["owner_style"]["style_example"].as_str().unwrap().len(),1000);
        assert!(!v.to_string().contains("never send"));
    }
}

#[cfg(test)]mod grant_tests{
 use super::*;
 #[test]fn verified_alias_does_not_grant_memory_disclosure(){
    let mut r=json!({"chat_jid":"123@lid","data":{"text":"fixture","status":"active","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":["123@lid"]}});
    assert!(shareable(&r,"123@lid"));assert!(!shareable(&r,"456@s.whatsapp.net"));
    r["data"]["shareable"]=json!(false);assert!(!shareable(&r,"123@lid"));
    r["data"]["shareable"]=json!(true);r["data"]["status"]=json!("retracted");assert!(!shareable(&r,"123@lid"));
 }
}

#[cfg(test)]mod grant_revision_tests{
 use super::*;
 #[test]fn revocation_blocks_generated_reply(){
    let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
    let chat="123@lid";
    let r=st.save_record("memory",None,json!({"chat_jid":chat,"text":"fixture fact","status":"active","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":[chat]})).unwrap();
    assert!(grants_current(&st,chat,&[r.clone()]));
    assert!(!grants_current(&st,"456@lid",&[r.clone()]));
    st.save_record("memory",r["record_id"].as_str(),json!({"shareable":false})).unwrap();
    assert!(!grants_current(&st,chat,&[r]));
 }
}

#[cfg(test)]mod history_tests{use super::*;
 #[test]fn short_followup_uses_prior_turn_and_bounded_history(){
   let mut rows=vec![json!({"id":"new","content":"sì","is_from_me":false,"media_type":""}),json!({"id":"prev","content":"Appuntamento a Padova?","is_from_me":true,"media_type":""})];
   for i in 2..60{rows.push(json!({"id":i.to_string(),"content":if i==50{"Appuntamento a Padova alle 8"}else if i<4{"ok"}else{"altro"},"is_from_me":false,"media_type":""}));}
   let ctx=json!({"messages":rows});
   assert!(query(&ctx).contains("Padova"));
   let v=reply_evidence(&ctx,&json!({}));
   assert_eq!(v["messages"].as_array().unwrap().len(),20);
   assert_eq!(v["same_chat_history"][0]["id"],"50");
   assert_eq!(v["same_chat_history"].as_array().unwrap().len(),1);
 }
}

#[cfg(test)]mod durable_recall_tests{use super::*;use crate::store::{Store,Message};
 #[test]fn exact_chat_recall_has_no_cross_chat_results(){
   let s=Store::open(std::path::Path::new(":memory:")).unwrap();
   let chat="123@lid";let other="456@lid";
   for (j,id,t) in [(chat,"old","Appuntamento Padova alle otto"),(other,"foreign","Appuntamento Padova segreto"),(chat,"secret","Padova password fixture")]{
      s.ingest(Message{chat:j.into(),id:id.into(),sender:j.into(),timestamp:"10".into(),own:0,text:t.into()}).unwrap();
   }
   let ctx=json!({"chat_jid":chat,"messages":[{"id":"new","timestamp_ms":"100","content":"Appuntamento Padova"}]});
   let found=same_chat_recall(&s,chat,&ctx,"Appuntamento Padova").unwrap();
   assert_eq!(found.len(),1);assert_eq!(found[0]["id"],"old");
   assert!(same_chat_recall(&s,other,&ctx,"Padova").unwrap().is_empty());
 }
}

#[cfg(test)]mod style_profile_tests{use super::*;
 #[test]fn counts_only_provided_manual_examples(){
   let rows=json!([{"is_from_me":true,"media_type":"","content":"ciao"},{"is_from_me":true,"media_type":"","content":"va bene!"},{"is_from_me":false,"media_type":"","content":"Not owner"}]);
   let p=style_profile(&rows);assert_eq!(p["samples"],2);assert_eq!(p["lowercase_start_count"],2);assert_eq!(p["ends_punctuation_count"],1);
   assert_eq!(style_profile(&json!([]))["confidence"],"unknown");
 }
}

#[cfg(test)]mod ranking_tests{
    use super::*;
    #[test]fn distinct_token_overlap_not_substring_or_duplicate(){
        assert_eq!(recall_score("padovano", &["padova"]),0);
        assert_eq!(recall_score("PADOVA Padova", &["padova","padova"]),6);
        assert!(recall_score("Esame a Padova", &["esame","padova"])>recall_score("Padova", &["esame","padova"]));
        assert_eq!(recall_score("Università", &["università"]),10);
    }
}

#[cfg(test)]mod unicode_recall_tests{
    use super::*;
    use crate::store::{Store,Message};
    #[test]fn uppercase_accented_history_is_retrievable_without_cross_chat_leak(){
        let s=Store::open(std::path::Path::new(":memory:")).unwrap();
        let chat="123@lid";
        for (jid,id,text) in [(chat,"match","UNIVERSITÀ a Padova"),("456@lid","foreign","UNIVERSITÀ"),(chat,"noise","universitario")]{
            s.ingest(Message{chat:jid.into(),id:id.into(),sender:jid.into(),timestamp:"10".into(),own:0,text:text.into()}).unwrap();
        }
        let ctx=json!({"chat_jid":chat,"messages":[{"id":"new","timestamp_ms":"100","content":"università"}]});
        let found=same_chat_recall(&s,chat,&ctx,"università").unwrap();
        assert_eq!(found.len(),1);
        assert_eq!(found[0]["id"],"match");
    }
}

// V17: stage-specific evidence. Keep source IDs and all recent conversation turns.
pub(crate) fn decision_context(e:&Value)->Value{
 let mut v=e.clone();
 if let Some(o)=v.as_object_mut(){o.remove("historical_reply_examples");o.remove("style_examples");o.remove("owner_style_message_ids");}
 v
}
pub(crate) fn generation_context(mut e:Value)->Value{
 if let Some(o)=e.as_object_mut(){for k in ["approved_stickers","approved_reactions","owner_decision_feedback","bea_micro_advice","bea_context_advice","owner_style_message_ids"]{o.remove(k);}}
 e
}
pub(crate) fn review_context(e:&Value,x:&Value)->Value{
 let mut v=e.clone();
 if let Some(o)=v.as_object_mut(){for k in ["historical_reply_examples","style_examples","owner_style_message_ids","approved_stickers","approved_reactions","owner_decision_feedback","quality_feedback"]{o.remove(k);}}
 json!({"context":v,"candidate":x["reply"],"messages":x["messages"]})
}
#[cfg(test)]mod v17_context_tests{use super::*;#[test]fn stages_preserve_evidence_and_remove_unused_fields(){
 let e=json!({"messages":[{"content":"fixture"}],"recipient_approved_facts":[{"text":"fact"}],"verified_day_summary":{"verified":true},"historical_reply_examples":["style"],"approved_stickers":["s"],"owner_decision_feedback":["label"]});
 let route=decision_context(&e);assert!(route["historical_reply_examples"].is_null());assert_eq!(route["approved_stickers"],e["approved_stickers"]);
 let g=generation_context(e.clone());assert!(g["approved_stickers"].is_null());assert_eq!(g["messages"],e["messages"]);assert_eq!(g["recipient_approved_facts"],e["recipient_approved_facts"]);
 let r=review_context(&g,&json!({"reply":"a\nb","messages":["a","b"]}));assert_eq!(r["context"]["verified_day_summary"],e["verified_day_summary"]);assert_eq!(r["messages"],json!(["a","b"]));
}}

#[cfg(test)]mod v17_grant_matrix_tests{
 use super::*;
 #[test]fn exhaustive_exact_recipient_confirmation_and_validity_matrix(){
  let chat="123@lid";let other="456@lid";let now=chrono::Utc::now();
  let past=(now-chrono::Duration::days(1)).to_rfc3339();
  let future=(now+chrono::Duration::days(1)).to_rfc3339();
  let mut checked=0;let mut allowed=0;
  for mask in 0..256u16{
   let exact=mask&1!=0;let confirmed=mask&2!=0;let active=mask&4!=0;let share=mask&8!=0;
   let grant=mask&16!=0;let valid_start=mask&32!=0;let valid_end=mask&64!=0;let wellformed=mask&128!=0;
   let r=json!({"chat_jid":if exact{chat}else{other},"data":{"text":"fixture","status":if active{"active"}else{"retracted"},"confirmed_by_user":confirmed,"shareable":share,"allowed_chat_jids":if wellformed{json!([if grant{chat}else{other}])}else{json!(chat)},"valid_from":if valid_start{&past}else{&future},"valid_until":if valid_end{&future}else{&past}}});
   let expect=exact&&confirmed&&active&&share&&grant&&valid_start&&valid_end&&wellformed;
   assert_eq!(shareable(&r,chat),expect,"grant mask {mask}");checked+=1;allowed+=usize::from(expect);
  }
  assert_eq!(checked,256);assert_eq!(allowed,1);
 }
}

#[cfg(test)]mod v17_provider_privacy_tests{use super::*;
 #[test]fn credentials_do_not_enter_retrieval_or_recent_context(){
  let ctx=json!({"messages":[{"id":"a","content":"password fixture","is_from_me":false,"media_type":""},{"id":"b","content":"ci vediamo domani","is_from_me":true,"media_type":""}]});
  assert!(query(&ctx).is_empty());let e=reply_evidence(&ctx,&json!({}));assert!(!e.to_string().contains("password fixture"));assert!(e.to_string().contains("ci vediamo domani"));
  assert!(model_facts(&[json!({"data":{"text":"Bearer fixture"}})]).is_empty());
 }
}

#[cfg(test)]mod v17_recall_epoch_tests{
 use super::*;use crate::store::{Store,Message};
 #[test]fn mixed_epoch_never_recalls_future_rows_or_truncated_credentials(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";
  for (jid,id,ts,text) in [(chat,"old","1700000000","padova lezione".to_owned()),(chat,"future","1700000200","padova futuro".into()),(chat,"secret","1699999999000",format!("padova {} password fixture","a".repeat(1700))),("456@lid","foreign","1699999999","padova altro".into())]{st.ingest(Message{chat:jid.into(),id:id.into(),sender:jid.into(),timestamp:ts.into(),own:0,text}).unwrap();}
  let ctx=json!({"chat_jid":chat,"messages":[{"id":"new","timestamp_ms":"1700000100000","content":"padova"}]});
  let rows=same_chat_recall(&st,chat,&ctx,"padova").unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0]["id"],"old");
 }
}
