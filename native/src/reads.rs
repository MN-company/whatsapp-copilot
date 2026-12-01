//! Bounded native read model. Explicitly preserves unknown evidence.
use crate::store::Store;
use anyhow::{Result,ensure,Context};
use diesel::{RunQueryDsl,sql_query,QueryableByName};
use diesel::sql_types::{Text,Integer,BigInt,Nullable};
use serde::Deserialize;
use serde_json::{Value,json};
use std::collections::HashSet;
#[derive(QueryableByName)]
struct Row{
    #[diesel(sql_type=Text)]chat:String,
    #[diesel(sql_type=Text)]id:String,
    #[diesel(sql_type=Text)]sender:String,
    #[diesel(sql_type=BigInt)]ms:i64,
    #[diesel(sql_type=Integer)]own:i32,
    #[diesel(sql_type=Text)]text:String,
    #[diesel(sql_type=Text)]sender_name:String,
    #[diesel(sql_type=Text)]media_type:String,
    #[diesel(sql_type=Text)]filename:String,
}
impl Row{
    fn value(&self)->Value{
        json!({"chat_jid":self.chat,"id":self.id,"sender":self.sender,"timestamp":chrono::DateTime::from_timestamp_millis(self.ms).map(|v|v.to_rfc3339()),"is_from_me":self.own!=0,"is_group":self.chat.ends_with("@g.us"),"content":self.text,"sender_name":self.sender_name,"media_type":self.media_type,"filename":self.filename,"read_state":"unknown"})
    }
}
const SELECT:&str="SELECT m.chat,m.id,m.sender,CAST(m.timestamp AS INTEGER) AS ms,m.own,m.text,COALESCE(x.sender_name,'') AS sender_name,COALESCE(x.media_type,'') AS media_type,COALESCE(x.filename,'') AS filename FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id";
#[derive(Deserialize,Default)]
#[serde(default,deny_unknown_fields)]
pub struct MessageArgs{chat_jid:Option<String>,query:Option<String>,after:Option<String>,before:Option<String>,sender_phone_number:Option<String>,limit:Option<i32>,page:Option<i32>,include_context:bool,context_before:Option<i32>,context_after:Option<i32>}
fn bounds(x:Option<i32>,default:i32,min:i32,max:i32)->Result<i32>{let v=x.unwrap_or(default);ensure!((min..=max).contains(&v),"invalid bound");Ok(v)}
fn date(s:Option<&str>)->Result<Option<i64>>{s.map(|s|chrono::DateTime::parse_from_rfc3339(s).map(|t|t.timestamp_millis()).context("date must have timezone")).transpose()}
impl Store{
    pub fn query_messages(&self,a:MessageArgs)->Result<Value>{
        let limit=bounds(a.limit,20,1,100)?;let page=bounds(a.page,0,0,10000)?;
        let b=bounds(a.context_before,1,0,20)?;let f=bounds(a.context_after,1,0,20)?;
        ensure!(!a.include_context || limit*(b+f+1)<=200,"context budget exceeded");
        let from=date(a.after.as_deref())?;let to=date(a.before.as_deref())?;
        let rows={
            let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
            sql_query(format!("{SELECT} WHERE (? IS NULL OR m.chat=?) AND (? IS NULL OR instr(lower(m.text),lower(?))>0) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)>?) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)<?) AND (? IS NULL OR m.sender=? OR m.sender=?||'@s.whatsapp.net') ORDER BY ms DESC,m.id DESC,m.chat DESC LIMIT ? OFFSET ?"))
                .bind::<Nullable<Text>,_>(&a.chat_jid).bind::<Nullable<Text>,_>(&a.chat_jid)
                .bind::<Nullable<Text>,_>(&a.query).bind::<Nullable<Text>,_>(&a.query)
                .bind::<Nullable<BigInt>,_>(from).bind::<Nullable<BigInt>,_>(from)
                .bind::<Nullable<BigInt>,_>(to).bind::<Nullable<BigInt>,_>(to)
                .bind::<Nullable<Text>,_>(&a.sender_phone_number).bind::<Nullable<Text>,_>(&a.sender_phone_number).bind::<Nullable<Text>,_>(&a.sender_phone_number)
                .bind::<Integer,_>(limit).bind::<Integer,_>(page*limit).load::<Row>(&mut *c)?
        };
        if !a.include_context{return Ok(json!(rows.iter().map(Row::value).collect::<Vec<_>>()))}
        let mut seen=HashSet::new();let mut result=Vec::new();
        for r in rows{
            let ctx=self.context(&r.id,Some(&r.chat),b,f)?;
            for v in ctx["before"].as_array().into_iter().flatten().chain(std::iter::once(&ctx["message"])).chain(ctx["after"].as_array().into_iter().flatten()){
                let key=(v["chat_jid"].as_str().unwrap_or("").to_owned(),v["id"].as_str().unwrap_or("").to_owned());
                if seen.insert(key){result.push(v.clone());}
            }
        }
        Ok(json!(result))
    }
    pub fn context(&self,id:&str,chat:Option<&str>,before:i32,after:i32)->Result<Value>{
        let b=bounds(Some(before),5,0,100)?;let a=bounds(Some(after),5,0,100)?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let mut found=sql_query(format!("{SELECT} WHERE m.id=? AND (? IS NULL OR m.chat=?) LIMIT 2")).bind::<Text,_>(id).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).load::<Row>(&mut *c)?;
        ensure!(found.len()==1,"message absent or ambiguous");
        let row=found.pop().unwrap();
        let mut older=sql_query(format!("{SELECT} WHERE m.chat=? AND (CAST(m.timestamp AS INTEGER),m.id)<(?,?) ORDER BY ms DESC,m.id DESC LIMIT ?")).bind::<Text,_>(&row.chat).bind::<BigInt,_>(row.ms).bind::<Text,_>(&row.id).bind::<Integer,_>(b).load::<Row>(&mut *c)?;
        older.reverse();
        let newer=sql_query(format!("{SELECT} WHERE m.chat=? AND (CAST(m.timestamp AS INTEGER),m.id)>(?,?) ORDER BY ms,m.id LIMIT ?")).bind::<Text,_>(&row.chat).bind::<BigInt,_>(row.ms).bind::<Text,_>(&row.id).bind::<Integer,_>(a).load::<Row>(&mut *c)?;
        Ok(json!({"message":row.value(),"before":older.iter().map(Row::value).collect::<Vec<_>>(),"after":newer.iter().map(Row::value).collect::<Vec<_>>()}))
    }
    pub fn chats(&self,a:ChatArgs,jid:Option<&str>)->Result<Value>{
        let limit=bounds(a.limit,20,1,100)?;let page=bounds(a.page,0,0,10000)?;
        let order=match a.sort_by.as_deref().unwrap_or("last_active"){"last_active"=>"ms DESC,j.jid","name"=>"lower(COALESCE(n.name,j.jid)),j.jid",_=>anyhow::bail!("invalid sort")};
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("WITH jids AS (SELECT chat AS jid FROM messages UNION SELECT jid FROM chat_names) SELECT j.jid,COALESCE(n.name,j.jid) AS name,CAST(m.timestamp AS INTEGER) AS ms,m.text AS last_message,m.id AS last_message_id,m.sender AS last_sender,m.own AS last_own,COALESCE(x.media_type,'') AS media_type FROM jids j LEFT JOIN chat_names n ON n.jid=j.jid LEFT JOIN messages m ON m.rowid=(SELECT z.rowid FROM messages z WHERE z.chat=j.jid ORDER BY CAST(z.timestamp AS INTEGER) DESC,z.id DESC LIMIT 1) LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE (? IS NULL OR j.jid=?) AND (? IS NULL OR instr(lower(COALESCE(n.name,j.jid)),lower(?))>0 OR instr(j.jid,?)>0) ORDER BY {order} LIMIT ? OFFSET ?"))
            .bind::<Nullable<Text>,_>(jid).bind::<Nullable<Text>,_>(jid).bind::<Nullable<Text>,_>(&a.query).bind::<Nullable<Text>,_>(&a.query).bind::<Nullable<Text>,_>(&a.query).bind::<Integer,_>(limit).bind::<Integer,_>(limit*page).load::<Chat>(&mut *c)?;
        Ok(json!(rows.iter().map(|r|r.value(a.include_last_message.unwrap_or(true))).collect::<Vec<_>>()))
    }
}
#[derive(Deserialize,Default)]
#[serde(default,deny_unknown_fields)]
pub struct ChatArgs{query:Option<String>,limit:Option<i32>,page:Option<i32>,include_last_message:Option<bool>,sort_by:Option<String>}
#[derive(QueryableByName)]
struct Chat{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=Nullable<BigInt>)]ms:Option<i64>,#[diesel(sql_type=Nullable<Text>)]last_message:Option<String>,#[diesel(sql_type=Nullable<Text>)]last_message_id:Option<String>,#[diesel(sql_type=Nullable<Text>)]last_sender:Option<String>,#[diesel(sql_type=Nullable<Integer>)]last_own:Option<i32>,#[diesel(sql_type=Text)]media_type:String}
impl Chat{fn value(&self,include:bool)->Value{let group=self.jid.ends_with("@g.us");json!({"jid":self.jid,"name":self.name,"is_group":group,"chat_type":if group{"group"}else{"individual"},"last_message_time":self.ms.and_then(chrono::DateTime::from_timestamp_millis).map(|v|v.to_rfc3339()),"last_message":if include{self.last_message.as_ref()}else{None},"last_message_id":if include{self.last_message_id.as_ref()}else{None},"last_sender":if include{self.last_sender.as_ref()}else{None},"last_is_from_me":if include{self.last_own.map(|i|i!=0)}else{None},"last_media_type":if include{Some(&self.media_type)}else{None}})}}
#[cfg(test)]mod tests{
use super::*;use crate::store::Message;
#[test]fn indexed_read_and_context(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();
for (id,ts) in [("a","9"),("b","100"),("c","1000")]{s.ingest_meta(Message{chat:"1@s.whatsapp.net".into(),id:id.into(),sender:"1@s.whatsapp.net".into(),timestamp:ts.into(),own:0,text:"Ciao".into()},"Test","image","x.jpg").unwrap();}
let r=s.query_messages(serde_json::from_value(json!({"query":"ciao","limit":2})).unwrap()).unwrap();assert_eq!(r[0]["id"],"c");assert_eq!(r[1]["id"],"b");assert_eq!(r[0]["media_type"],"image");
let r=s.context("b",None,1,1).unwrap();assert_eq!(r["before"][0]["id"],"a");assert_eq!(r["after"][0]["id"],"c");
assert_eq!(s.chats(ChatArgs::default(),None).unwrap()[0]["name"],"Test");}
#[test]fn pause_survives_reopen(){let p=std::env::temp_dir().join(format!("v12-pause-{}.db",std::process::id()));let s=Store::open(&p).unwrap();s.set_pause(true).unwrap();drop(s);let s=Store::open(&p).unwrap();assert!(s.pause().unwrap());drop(s);let _=std::fs::remove_file(p);}
}
