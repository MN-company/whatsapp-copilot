//! Bounded streaming history materialization. No historical event can trigger autopilot.
use crate::store::{Store,Message};
use anyhow::{Result,ensure,Context};
use diesel::{RunQueryDsl,sql_query,QueryableByName};
use diesel::sql_types::{Text,BigInt};
use serde_json::{Value,json};
use std::sync::{Arc,atomic::{AtomicU64,Ordering}};
use whatsapp_rust::{prelude::*,wacore::types::events::LazyHistorySync};
pub struct Job{pub event:Arc<Event>,pub own_pn:Option<String>,pub own_lid:Option<String>}
fn valid_chat(j:&str)->bool{j.parse::<Jid>().is_ok()&&["@s.whatsapp.net","@lid","@g.us"].iter().any(|suffix|j.ends_with(suffix))}
fn materialize(s:&Store,c:&wa::Conversation,pn:Option<&str>,lid:Option<&str>)->Result<(i64,i64)>{
    let chat=c.id.as_str();
    if !valid_chat(chat)||c.ephemeral_expiration.unwrap_or(0)>0{return Ok((0,c.messages.len() as i64))}
    let mut processed=0;let mut skipped=0;
    for row in &c.messages{
        let record=(||->Option<(Message,String,&'static str,String,&wa::Message)>{
            let w=row.message.as_option()?;
            if w.ephemeral_duration.unwrap_or(0)>0||w.revoke_message_timestamp.unwrap_or(0)>0{return None}
            let key=w.key.as_option()?;let body=w.message.as_option()?;
            if key.remote_jid.as_deref().is_some_and(|j|j!=chat)||body.is_view_once()||body.is_ephemeral(){return None}
            let id=key.id.as_deref()?.to_owned();if id.is_empty()||id.len()>256{return None}
            let own=key.from_me?;
            let sender=if own{pn.or(lid)?}else if chat.ends_with("@g.us"){key.participant.as_deref().or(w.participant.as_deref())?}else{chat};
            if !valid_chat(sender){return None}
            let ms=w.message_timestamp?.checked_mul(1000)?;if ms==0||ms>i64::MAX as u64{return None}
            let b=body.get_base_message();
            if b.protocol_message.is_set(){return None}
            let (media,filename)=if b.image_message.is_set(){("image",String::new())}else if b.video_message.is_set(){("video",String::new())}else if b.audio_message.is_set(){("audio",String::new())}else if let Some(d)=b.document_message.as_option(){("document",d.file_name.clone().unwrap_or_default())}else if b.sticker_message.is_set(){("sticker",String::new())}else{("",String::new())};
            let text=body.text_content().or_else(||body.get_caption()).unwrap_or_default().to_owned();
            if text.len()>128_000{return None}
            Some((Message{chat:chat.to_owned(),sender:sender.to_owned(),id,timestamp:ms.to_string(),own:i32::from(own),text},w.push_name.clone().unwrap_or_default(),media,filename,body))
        })();
        if let Some((m,name,kind,file,body))=record{
            let id=m.id.clone();let sender=m.sender.clone();let ts=m.timestamp.parse::<i64>()?;
            s.ingest_meta(m,&name,kind,&file)?;
            if let Some(d)=super::media::descriptor(body){s.save_descriptor(chat,&id,&d)?;}
            s.capture_poll(body,chat,&id,&sender,ts)?;
            processed+=1;
        }else{skipped+=1}
    }
    Ok((processed,skipped))
}
fn ingest(s:&Store,h:&LazyHistorySync,pn:Option<&str>,lid:Option<&str>)->Result<(i64,i64)>{
    // One streaming worker; capped inflated payload and bounded conversation count.
    ensure!(h.decompressed_size()<=64*1024*1024,"history payload limit");
    let mut stream=h.stream();let mut processed=0;let mut skipped=0;let mut conversations=0;
    while let Some(c)=stream.next_conversation()?{
        conversations+=1;ensure!(conversations<=20_000,"history conversation limit");
        let (p,k)=materialize(s,&c,pn,lid)?;processed+=p;skipped+=k;
    }
    skipped+=stream.skipped_conversations() as i64;
    let _=stream.remainder()?;
    Ok((processed,skipped))
}
impl Store{
    fn record_history(&self,p:i64,k:i64,status:&str)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO history_ingest(processed,skipped,status,created_ms) VALUES(?,?,?,?)").bind::<BigInt,_>(p).bind::<BigInt,_>(k).bind::<Text,_>(status).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(&mut *c)?;
        sql_query("DELETE FROM history_ingest WHERE seq NOT IN (SELECT seq FROM history_ingest ORDER BY seq DESC LIMIT 100)").execute(&mut *c)?;Ok(())
    }
    pub fn history_status(&self)->Result<Value>{
        #[derive(QueryableByName)]struct Row{#[diesel(sql_type=BigInt)]processed:i64,#[diesel(sql_type=BigInt)]skipped:i64,#[diesel(sql_type=Text)]status:String,#[diesel(sql_type=BigInt)]created_ms:i64}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT processed,skipped,status,created_ms FROM history_ingest ORDER BY seq DESC LIMIT 1").load::<Row>(&mut *c)?;
        Ok(rows.first().map(|r|json!({"processed":r.processed,"skipped":r.skipped,"status":r.status,"created_ms":r.created_ms,"history_complete":false})).unwrap_or_else(||json!({"status":"not_observed","history_complete":false})))
    }
}
pub async fn run(store:Arc<Store>,errors:Arc<AtomicU64>,mut rx:tokio::sync::mpsc::Receiver<Job>){
    while let Some(job)=rx.recv().await{
        let st=store.clone();
        let r=tokio::task::spawn_blocking(move||{
            let Event::HistorySync(h)=&*job.event else{return Ok::<(),anyhow::Error>(())};
            match ingest(&st,h,job.own_pn.as_deref(),job.own_lid.as_deref()){
                Ok((p,k))=>st.record_history(p,k,"materialized_partial"),
                Err(e)=>{let _=st.record_history(0,0,"partial_or_failed");Err(e)}
            }
        }).await;
        if !matches!(r,Ok(Ok(()))){errors.fetch_add(1,Ordering::Relaxed);}
    }
}
#[cfg(test)]mod tests{use super::*;use whatsapp_rust::protobuf::MessageField;
#[test]fn history_caption_and_privacy(){
    let s=Store::open(std::path::Path::new(":memory:")).unwrap();
    let mut c=wa::Conversation::default();c.id="1@s.whatsapp.net".into();
    let mut k=wa::MessageKey::default();k.id=Some("msg".into());k.remote_jid=Some(c.id.clone());k.from_me=Some(false);
    let mut msg=wa::Message::default();msg.conversation=Some("ciao".into());
    let mut w=wa::WebMessageInfo::default();w.key=MessageField::some(k);w.message=MessageField::some(msg);w.message_timestamp=Some(1796030000);
    let mut h=wa::HistorySyncMsg::default();h.message=MessageField::some(w.clone());c.messages.push(h);
    w.ephemeral_duration=Some(60);let mut h=wa::HistorySyncMsg::default();h.message=MessageField::some(w);c.messages.push(h);
    assert_eq!(materialize(&s,&c,None,None).unwrap(),(1,1));
    assert_eq!(materialize(&s,&c,None,None).unwrap(),(1,1));
    assert_eq!(s.counts().unwrap().0,1);
}}
