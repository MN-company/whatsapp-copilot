//! Local analytics and cached voice-transcript retrieval. Never downloads or invokes AI.
use crate::store::Store;
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName};
use diesel::sql_types::{Text,BigInt,Nullable};
#[derive(QueryableByName)]struct VoiceHit{#[diesel(sql_type=Text)]chat_jid:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]sender:String,#[diesel(sql_type=Text)]transcript:String,#[diesel(sql_type=BigInt)]ms:i64}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]outgoing:i64}
#[derive(QueryableByName)]struct Day{#[diesel(sql_type=Text)]day:String,#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]outgoing:i64}
#[derive(QueryableByName)]struct Chat{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]outgoing:i64}
fn exact(v:&str)->Result<String>{let s=crate::normalize_recipient(v).map_err(|_|anyhow::anyhow!("invalid chat"))?;let j:whatsapp_rust::Jid=s.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;Ok(j.to_string())}
fn query_terms(q:&str)->Result<Vec<String>>{ensure!(q.len()<=256,"query limit");let mut words=q.to_lowercase().split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).map(str::to_owned).collect::<Vec<_>>();words.sort();words.dedup();ensure!((1..=12).contains(&words.len()),"query words");Ok(words)}
impl Store{
 pub(crate) fn search_voice_transcripts(&self,a:&Value)->Result<Value>{
    let words=query_terms(a["query"].as_str().context("transcript query required")?)?;
    let encoded=json!(words).to_string();let chat=a["chat_jid"].as_str().map(exact).transpose()?;
    let sender=a["sender"].as_str().map(exact).transpose()?;
    let date=|k:&str|->Result<Option<i64>>{a[k].as_str().map(|s|chrono::DateTime::parse_from_rfc3339(s).map(|d|d.timestamp_millis()).context("date must have timezone")).transpose()};
    let from=date("after")?;let to=date("before")?;
    let limit=a["limit"].as_i64().unwrap_or(20);let page=a["page"].as_i64().unwrap_or(0);ensure!((1..=50).contains(&limit)&&(0..=1000).contains(&page),"invalid page");
    ensure!(a["filename"].is_null()&&a["media_types"].as_array().is_none_or(|v|v.iter().all(|x|matches!(x.as_str(),Some("audio"|"voice"|"ptt")))),"transcript search is voice-only");
    let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    let rows=sql_query("SELECT a.chat AS chat_jid,a.id,m.sender,a.analysis AS transcript,CAST(m.timestamp AS INTEGER) AS ms FROM media_interpretations a JOIN message_meta x ON x.chat=a.chat AND x.id=a.id JOIN messages m ON m.chat=a.chat AND m.id=a.id WHERE x.media_type IN ('audio','voice','ptt') AND (? IS NULL OR a.chat=?) AND (? IS NULL OR m.sender=?) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)>?) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)<?) AND NOT EXISTS (SELECT 1 FROM json_each(?) WHERE instr(lower(a.analysis),lower(value))=0) ORDER BY ms DESC,a.id DESC LIMIT ? OFFSET ?")
      .bind::<Nullable<Text>,_>(chat.as_deref()).bind::<Nullable<Text>,_>(chat.as_deref()).bind::<Nullable<Text>,_>(sender.as_deref()).bind::<Nullable<Text>,_>(sender.as_deref()).bind::<Nullable<BigInt>,_>(from).bind::<Nullable<BigInt>,_>(from).bind::<Nullable<BigInt>,_>(to).bind::<Nullable<BigInt>,_>(to).bind::<Text,_>(&encoded).bind::<BigInt,_>(limit+1).bind::<BigInt,_>(limit*page).load::<VoiceHit>(&mut *c)?;
    let more=rows.len()>limit as usize;
    Ok(json!({"messages":rows.into_iter().take(limit as usize).map(|r|json!({"chat_jid":r.chat_jid,"id":r.id,"sender":r.sender,"timestamp_ms":r.ms,"media_type":"audio","transcript_preview":r.transcript.chars().take(500).collect::<String>(),"transcription_unverified":true})).collect::<Vec<_>>(),"page":page,"has_more":more,"history_complete":false,"cached_transcripts_only":true,"provider_requests":0}))
 }
 pub(crate) fn conversation_analytics(&self,a:&Value)->Result<Value>{
    let days=a["days"].as_i64().unwrap_or(7);ensure!((1..=90).contains(&days),"invalid period");
    let chat=a["chat_jid"].as_str().map(exact).transpose()?;
    let now=chrono::Utc::now().timestamp_millis();let since=now-days*86_400_000;
    let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    let counts=sql_query("SELECT COUNT(*) AS total,COALESCE(SUM(CASE WHEN own<>0 THEN 1 ELSE 0 END),0) AS outgoing FROM messages WHERE CAST(timestamp AS INTEGER)>=? AND CAST(timestamp AS INTEGER)<=? AND (? IS NULL OR chat=?)").bind::<BigInt,_>(since).bind::<BigInt,_>(now).bind::<Nullable<Text>,_>(chat.as_deref()).bind::<Nullable<Text>,_>(chat.as_deref()).get_result::<Count>(&mut *c)?;
    let by_day=sql_query("SELECT date(CAST(timestamp AS INTEGER)/1000,'unixepoch') AS day,COUNT(*) AS total,SUM(CASE WHEN own<>0 THEN 1 ELSE 0 END) AS outgoing FROM messages WHERE CAST(timestamp AS INTEGER)>=? AND CAST(timestamp AS INTEGER)<=? AND (? IS NULL OR chat=?) GROUP BY day ORDER BY day").bind::<BigInt,_>(since).bind::<BigInt,_>(now).bind::<Nullable<Text>,_>(chat.as_deref()).bind::<Nullable<Text>,_>(chat.as_deref()).load::<Day>(&mut *c)?;
    let chats=sql_query("SELECT m.chat AS jid,COALESCE(n.name,m.chat) AS name,COUNT(*) AS total,SUM(CASE WHEN m.own<>0 THEN 1 ELSE 0 END) AS outgoing FROM messages m LEFT JOIN chat_names n ON n.jid=m.chat WHERE CAST(m.timestamp AS INTEGER)>=? AND CAST(m.timestamp AS INTEGER)<=? AND (? IS NULL OR m.chat=?) GROUP BY m.chat ORDER BY total DESC,m.chat LIMIT 20").bind::<BigInt,_>(since).bind::<BigInt,_>(now).bind::<Nullable<Text>,_>(chat.as_deref()).bind::<Nullable<Text>,_>(chat.as_deref()).load::<Chat>(&mut *c)?;
    Ok(json!({"days":days,"since_ms":since,"until_ms":now,"total":counts.total,"outgoing":counts.outgoing,"incoming":counts.total-counts.outgoing,"by_day_utc":by_day.iter().map(|d|json!({"day":d.day,"total":d.total,"outgoing":d.outgoing})).collect::<Vec<_>>(),"top_chats":chats.iter().map(|d|json!({"chat_jid":d.jid,"name":d.name,"total":d.total,"outgoing":d.outgoing})).collect::<Vec<_>>(),"history_complete":false,"local_observed_only":true}))
 }
}
#[cfg(test)]mod tests{use super::*;use crate::store::Message;
#[test]fn voice_search_only_matches_cached_audio(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@s.whatsapp.net";for(id,kind)in [("a","audio"),("b","image")]{s.ingest_meta(Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:chrono::Utc::now().timestamp_millis().to_string(),own:0,text:"".into()},"",kind,"").unwrap();let mut c=s.0.lock().unwrap();sql_query("INSERT INTO media_interpretations(chat,id,analysis,updated_ms) VALUES(?,?,?,0)").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<Text,_>("riunione domani mattina").execute(&mut *c).unwrap();}
let r=s.search_voice_transcripts(&json!({"query":"mattina riunione"})).unwrap();assert_eq!(r["messages"].as_array().unwrap().len(),1);assert_eq!(r["messages"][0]["id"],"a");assert_eq!(r["provider_requests"],0);}
#[test]fn analytics_scoped_and_counted(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();for(i,chat)in ["123@s.whatsapp.net","456@s.whatsapp.net"].iter().enumerate(){s.ingest(Message{chat:chat.to_string(),id:i.to_string(),sender:chat.to_string(),timestamp:chrono::Utc::now().timestamp_millis().to_string(),own:0,text:"private".into()}).unwrap();}
let r=s.conversation_analytics(&json!({"days":1,"chat_jid":"123@s.whatsapp.net"})).unwrap();assert_eq!(r["total"],1);assert_eq!(r["incoming"],1);assert!(!r.to_string().contains("\"private\""));}
}
