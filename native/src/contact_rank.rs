//! Shared local contact ranking. Name relevance and relationship evidence are not identity proof.
use crate::store::Store;
use anyhow::Result;
use diesel::{RunQueryDsl,sql_query,QueryableByName};
use diesel::sql_types::Text;
use serde_json::{Value,json};
use std::collections::BTreeSet;
pub fn key(s:&str)->String{
    s.to_lowercase().chars().map(|c|match c{'à'|'á'|'â'|'ä'=>'a','è'|'é'|'ê'|'ë'=>'e','ì'|'í'|'î'|'ï'=>'i','ò'|'ó'|'ô'|'ö'=>'o','ù'|'ú'|'û'|'ü'=>'u',_=>c}).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn terms(q:&str)->Vec<String>{
    let q=key(q);let mut out=vec![q.clone()];let (first,suffix)=q.split_once(' ').unwrap_or((&q,""));
    let names:&[&str]=match first{
        "filo"|"fili"=>&["filippo"],"ale"=>&["alessandro","alessandra","alessio","alessia"],"fra"=>&["francesco","francesca"],"fede"=>&["federico","federica"],"michi"=>&["michele","michela"],"giuli"=>&["giulia","giulio","giuliano","giuliana"],"teo"|"matty"=>&["matteo","mattia"],"lollo"=>&["lorenzo"],"simo"=>&["simone","simona"],"dani"=>&["daniele","daniela"],"anto"=>&["antonio","antonella","antonia"],"manu"=>&["manuela","emanuele","emanuela"],"gabo"|"gabri"=>&["gabriele","gabriella"],"cami"=>&["camilla","camillo"],_=>&[]};
    out.extend(names.iter().map(|s|if suffix.is_empty(){s.to_string()}else{format!("{s} {suffix}")}));out
}
fn strings<'a>(r:&'a Value)->impl Iterator<Item=&'a str>{
    [r["name"].as_str(),r["nickname"].as_str()].into_iter().flatten().chain(r["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str))
}
pub fn confirmed_alias(r:&Value,q:&str)->bool{
    r["alias_confirmed"]==true&&r["aliases"].as_array().is_some_and(|a|a.iter().any(|v|v.as_str().is_some_and(|s|key(s)==q)))
}
pub fn lexical(r:&Value,q:&str,terms:&[String])->(i64,&'static str){
    if confirmed_alias(r,q){return (1000,"confirmed_alias")}
    if r["jid"].as_str().is_some_and(|s|key(s)==q||(q.bytes().all(|b|b.is_ascii_digit())&&s.strip_suffix("@s.whatsapp.net")==Some(q))){return (1000,"exact_id")}
    let mut best=(0,"no_match");
    for s in strings(r){let name=key(s);let words=name.split_whitespace().collect::<Vec<_>>();let first=words.first().copied().unwrap_or("");
        let candidate=if name==q{(100,"exact_name")}else if words.contains(&q){(85,"name_token")}else if terms.iter().skip(1).any(|t|name==*t||first==t.as_str()||name.starts_with(&format!("{t} "))){(77,"nickname_expansion")}else if q.chars().count()>=3&&first.starts_with(q){(57,"name_prefix")}else if name.contains(q){(40,"substring")}else{(0,"no_match")};
        if candidate.0>best.0{best=candidate}
    }best
}
fn identities(row:&Value)->Vec<String>{row["verified_identities"].as_array().map(|a|a.iter().filter_map(|x|x.as_str().map(str::to_owned)).collect::<Vec<_>>()).filter(|v|!v.is_empty()).unwrap_or_else(||vec![row["jid"].as_str().unwrap_or("").to_owned()])}
fn relationship(stats:&std::collections::HashMap<String,super::people::Stats>,ids:&[String])->(i64,i64,i64,i64,String){
    let(mut last,mut recent,mut outgoing,mut total)=(0,0i64,0i64,0i64);let mut preferred=ids.first().cloned().unwrap_or_default();
    for j in ids{if let Some(t)=stats.get(j){if t.last_ms>last{last=t.last_ms;preferred=j.clone()}recent+=t.recent;outgoing+=t.outgoing;total+=t.total;}}
    (last,recent,outgoing,total,preferred)
}
pub fn activity_score(last:i64,recent:i64,outgoing:i64,now:i64)->i64{
    let days=if last>0{(now-last).max(0)/86400000}else{i64::MAX};
    let recency=match days{0..=2=>48,3..=7=>36,8..=30=>24,31..=90=>12,91..=180=>4,_=>0};
    recency+recent.min(20)+outgoing.min(10)*2
}
fn context_score(st:&Store,ids:&[String],hint:Option<&str>)->Result<i64>{
    let Some(hint)=hint else{return Ok(0)};
    let words=key(hint).split_whitespace().map(|x|x.trim_matches(|c:char|!c.is_alphanumeric())).filter(|x|x.chars().count()>=4&&!matches!(*x,"scrivi"|"manda"|"messaggio"|"chiama"|"contatto"|"whatsapp"|"rispondi"|"perche"|"quello"|"quella"|"persona"|"questo"|"questa"|"della"|"dello")).take(8).map(str::to_owned).collect::<BTreeSet<_>>();
    if words.is_empty(){return Ok(0)}
    #[derive(QueryableByName)]struct Recent{#[diesel(sql_type=Text)]text:String}
    let mut c=st.read().map_err(|_|anyhow::anyhow!("contact store unavailable"))?;
    let mut found=BTreeSet::new();
    for j in ids{let rows=sql_query("SELECT text FROM messages WHERE chat=? ORDER BY CAST(timestamp AS INTEGER) DESC LIMIT 25").bind::<Text,_>(j).load::<Recent>(&mut *c)?;
        for r in rows{let text=key(&r.text.chars().take(1000).collect::<String>());for w in &words{if text.split(|c:char|!c.is_alphanumeric()).any(|x|x==w.as_str()){found.insert(w.clone());}}}
    }Ok((found.len() as i64*5).min(20))
}
pub fn rank(st:&Store,rows:&mut Vec<Value>,q:&str,hint:Option<&str>)->Result<()>{
    let q=key(q);let terms=terms(&q);let now=chrono::Utc::now().timestamp_millis();let graph=st.graph_clues(hint)?;
    let all=rows.iter().flat_map(identities).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    let stats=st.activity_batch(&all,now)?;
    for row in rows.iter_mut(){
        let ids=identities(row);
        let (last,recent,outgoing,total,preferred)=relationship(&stats,&ids);
        let linked=ids.iter().filter_map(|j|graph.get(j)).flatten().cloned().collect::<BTreeSet<_>>();let context=context_score(st,&ids,hint)?+if linked.is_empty(){0}else{30};let (base,reason)=if q.is_empty(){if context>0{(1,"context_only")}else{(0,"no_match")}}else{lexical(row,&q,&terms)};
        row["match_reason"]=json!(reason);row["name_score"]=json!(base);row["linked_projects"]=json!(linked);row["context_score"]=json!(context);row["rank_score"]=json!(base+activity_score(last,recent,outgoing,now)+context);
        row["relationship_evidence"]=json!({"last_interaction_ms":if last>0{Some(last)}else{None},"messages_30d":recent,"owner_messages_30d":outgoing,"observed_messages":total,"history_complete":false});
        row["preferred_chat_jid"]=json!(preferred);
    }
    rows.retain(|r|r["name_score"].as_i64().unwrap_or(0)>0);
    rows.sort_by(|a,b|b["rank_score"].as_i64().cmp(&a["rank_score"].as_i64()).then_with(||b["relationship_evidence"]["last_interaction_ms"].as_i64().cmp(&a["relationship_evidence"]["last_interaction_ms"].as_i64())).then_with(||a["jid"].as_str().cmp(&b["jid"].as_str())));Ok(())
}
pub fn collect(st:&Store,q:&str)->Result<(Vec<Value>,bool)>{
    let mut rows=Vec::new();let mut seen=BTreeSet::new();let mut truncated=false;
    let mut queries=terms(q);let raw=q.trim().to_owned();if !queries.iter().any(|t|t==&raw){queries.push(raw)}
    for term in queries{let matches=st.contacts(Some(&term),101)?;truncated|=matches.len()>=101;
        for row in matches{if let Some(j)=row["jid"].as_str(){if seen.insert(j.to_owned()){rows.push(row)}}}
    } if rows.len()>300{truncated=true;rows.truncate(300)}Ok((rows,truncated))
}
pub fn choose(rows:&mut Vec<Value>,q:&str,truncated:bool)->bool{
    // An owner-confirmed alias takes precedence, but collisions never auto-select.
    // A full name must match exactly; a substring or inferred diminutive only ranks suggestions.
    let q=key(q);if truncated||q.is_empty(){return false}
    let aliases=rows.iter().filter(|r|confirmed_alias(r,&q)).cloned().collect::<Vec<_>>();
    if !aliases.is_empty(){*rows=aliases;return rows.len()==1&&rows[0]["identity_verified"]==true}
    if q.split_whitespace().count()>=2{
        let exact=rows.iter().filter(|r|r["name"].as_str().is_some_and(|n|key(n)==q)).cloned().collect::<Vec<_>>();
        if !exact.is_empty(){*rows=exact;return rows.len()==1&&rows[0]["identity_verified"]==true}
    }
    rows.len()==1&&rows[0]["identity_verified"]==true&&matches!(rows[0]["match_reason"].as_str(),Some("exact_name"|"exact_id"))
}
#[cfg(test)]mod tests{use super::*;
#[test]fn nickname_and_recent_activity_outweigh_stale_substring(){let q="filo";let t=terms(q);let now=500*86400000i64;let a=json!({"name":"Filippo Fixture"});let b=json!({"name":"filogando"});assert_eq!(lexical(&a,q,&t),(77,"nickname_expansion"));assert!(lexical(&a,q,&t).0+activity_score(now-86400000,12,6,now)>lexical(&b,q,&t).0+activity_score(now-365*86400000,0,0,now));}
#[test]fn recommendation_is_not_authority(){let mut r=vec![json!({"name":"Filippo Fixture","identity_verified":true,"match_reason":"nickname_expansion","rank_score":150})];assert!(!choose(&mut r,"filo",false));r[0]["aliases"]=json!(["Filo"]);r[0]["alias_confirmed"]=json!(true);assert!(choose(&mut r,"filo",false));r.push(r[0].clone());assert!(!choose(&mut r,"filo",false));}
#[test]fn exact_names_and_truncation(){let mut r=vec![json!({"name":"Filippo Fixture","identity_verified":true,"match_reason":"exact_name"}),json!({"name":"Other Filippo Fixture","identity_verified":true,"match_reason":"substring"})];assert!(!choose(&mut r,"Filippo Fixture",true));assert!(choose(&mut r,"Filippo Fixture",false));assert_eq!(r.len(),1);}
}

#[cfg(test)]mod database_tests{use super::*;use crate::store::Message;
 #[test]fn relationship_evidence_merges_only_verified_ids(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let now=chrono::Utc::now().timestamp_millis();for (j,id,ts,own) in [("111@s.whatsapp.net","a",now-10000,1),("222@lid","b",now-1000,0),("333@s.whatsapp.net","c",now-365*86400000,1)]{st.ingest(Message{chat:j.into(),id:id.into(),sender:j.into(),timestamp:ts.to_string(),own,text:"fixture sport palestra".into()}).unwrap();}
 let mut rows=vec![json!({"jid":"111@s.whatsapp.net","name":"Filippo Fixture","verified_identities":["111@s.whatsapp.net","222@lid"],"identity_verified":true}),json!({"jid":"333@s.whatsapp.net","name":"filogando","identity_verified":true})];rank(&st,&mut rows,"filo",Some("palestra")).unwrap();assert_eq!(rows[0]["jid"],"111@s.whatsapp.net");assert_eq!(rows[0]["preferred_chat_jid"],"222@lid");assert_eq!(rows[0]["relationship_evidence"]["messages_30d"],2);assert_eq!(rows[0]["context_score"],5);assert!(!choose(&mut rows,"filo",false));}
}
