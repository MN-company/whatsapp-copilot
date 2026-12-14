//! Derived personal identity and activity index; no permissions are inherited.
/// Contact names alone never establish an identity link.
use crate::store::Store;
use anyhow::{Result,ensure};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt};
use serde_json::{Value,json};
use std::collections::HashMap;
use sha2::{Sha256,Digest};
pub fn person_id(pn:&str)->String{format!("person-{:x}",Sha256::digest(pn.as_bytes()))}
pub fn init(c:&mut SqliteConnection)->Result<()>{
    c.transaction::<(),anyhow::Error,_>(|c|{
        sql_query("CREATE TABLE IF NOT EXISTS people(person_id TEXT PRIMARY KEY,pn TEXT NOT NULL UNIQUE,lid TEXT NOT NULL UNIQUE,verified_at_ms INTEGER NOT NULL)").execute(c)?;
        sql_query("CREATE TABLE IF NOT EXISTS contact_activity(chat TEXT NOT NULL,day INTEGER NOT NULL,last_ms INTEGER NOT NULL,total INTEGER NOT NULL,own INTEGER NOT NULL,PRIMARY KEY(chat,day))").execute(c)?;
        #[derive(QueryableByName)]struct Flag{#[diesel(sql_type=Text)]value:String}
        if sql_query("SELECT value FROM settings WHERE key='v14_contact_activity_v1'").load::<Flag>(c)?.is_empty(){
            sql_query("DELETE FROM contact_activity").execute(c)?;
            sql_query("INSERT INTO contact_activity(chat,day,last_ms,total,own) SELECT chat,CAST(timestamp AS INTEGER)/86400000,MAX(CAST(timestamp AS INTEGER)),COUNT(*),SUM(CASE WHEN own=1 THEN 1 ELSE 0 END) FROM messages WHERE chat LIKE '%@s.whatsapp.net' OR chat LIKE '%@lid' GROUP BY chat,CAST(timestamp AS INTEGER)/86400000").execute(c)?;
            sql_query("INSERT INTO settings(key,value) VALUES('v14_contact_activity_v1','1')").execute(c)?;
        }
        sql_query("CREATE TRIGGER IF NOT EXISTS contact_activity_insert AFTER INSERT ON messages WHEN NEW.chat LIKE '%@s.whatsapp.net' OR NEW.chat LIKE '%@lid' BEGIN INSERT INTO contact_activity(chat,day,last_ms,total,own) VALUES(NEW.chat,CAST(NEW.timestamp AS INTEGER)/86400000,CAST(NEW.timestamp AS INTEGER),1,CASE WHEN NEW.own=1 THEN 1 ELSE 0 END) ON CONFLICT(chat,day) DO UPDATE SET last_ms=MAX(last_ms,excluded.last_ms),total=total+1,own=own+excluded.own; END").execute(c)?;
        sql_query("CREATE TRIGGER IF NOT EXISTS contact_activity_delete AFTER DELETE ON messages WHEN OLD.chat LIKE '%@s.whatsapp.net' OR OLD.chat LIKE '%@lid' BEGIN DELETE FROM contact_activity WHERE chat=OLD.chat AND day=CAST(OLD.timestamp AS INTEGER)/86400000; INSERT INTO contact_activity(chat,day,last_ms,total,own) SELECT chat,CAST(timestamp AS INTEGER)/86400000,MAX(CAST(timestamp AS INTEGER)),COUNT(*),SUM(CASE WHEN own=1 THEN 1 ELSE 0 END) FROM messages WHERE chat=OLD.chat AND CAST(timestamp AS INTEGER)/86400000=CAST(OLD.timestamp AS INTEGER)/86400000 GROUP BY chat,CAST(timestamp AS INTEGER)/86400000; END").execute(c)?;
        sql_query("CREATE TRIGGER IF NOT EXISTS contact_activity_update AFTER UPDATE OF chat,timestamp,own ON messages BEGIN DELETE FROM contact_activity WHERE (chat=OLD.chat AND day=CAST(OLD.timestamp AS INTEGER)/86400000) OR (chat=NEW.chat AND day=CAST(NEW.timestamp AS INTEGER)/86400000); INSERT INTO contact_activity(chat,day,last_ms,total,own) SELECT chat,CAST(timestamp AS INTEGER)/86400000,MAX(CAST(timestamp AS INTEGER)),COUNT(*),SUM(CASE WHEN own=1 THEN 1 ELSE 0 END) FROM messages WHERE (chat LIKE '%@s.whatsapp.net' OR chat LIKE '%@lid') AND ((chat=OLD.chat AND CAST(timestamp AS INTEGER)/86400000=CAST(OLD.timestamp AS INTEGER)/86400000) OR (chat=NEW.chat AND CAST(timestamp AS INTEGER)/86400000=CAST(NEW.timestamp AS INTEGER)/86400000)) GROUP BY chat,CAST(timestamp AS INTEGER)/86400000; END").execute(c)?;
        Ok(())
    })
}
#[derive(QueryableByName,Clone,Default)]pub struct Stats{#[diesel(sql_type=Text)]pub chat:String,#[diesel(sql_type=BigInt)]pub last_ms:i64,#[diesel(sql_type=BigInt)]pub recent:i64,#[diesel(sql_type=BigInt)]pub outgoing:i64,#[diesel(sql_type=BigInt)]pub total:i64}
impl Store{
    pub fn remember_verified_person(&self,pn:&str,lid:&str)->Result<String>{
        ensure!(pn.ends_with("@s.whatsapp.net")&&lid.ends_with("@lid")&&crate::autopilot::private_chat(pn)&&crate::autopilot::private_chat(lid),"invalid verified pair");
        let id=person_id(pn);let mut c=self.0.lock()?;
        // Never silently remap a known identifier. A conflict requires operator review.
        sql_query("INSERT INTO people(person_id,pn,lid,verified_at_ms) VALUES(?,?,?,?) ON CONFLICT(person_id) DO NOTHING").bind::<Text,_>(&id).bind::<Text,_>(pn).bind::<Text,_>(lid).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(&mut *c)?;
        #[derive(QueryableByName)]struct Pair{#[diesel(sql_type=Text)]lid:String}
        let stored=sql_query("SELECT lid FROM people WHERE person_id=? AND pn=?").bind::<Text,_>(&id).bind::<Text,_>(pn).get_result::<Pair>(&mut *c)?;
        ensure!(stored.lid==lid,"verified identity conflict");Ok(id)
    }
    pub fn activity_batch(&self,ids:&[String],now:i64)->Result<HashMap<String,Stats>>{
        if ids.is_empty(){return Ok(HashMap::new())}
        ensure!(ids.len()<=600,"activity candidate limit");
        let cutoff=now-30*86400000;let day=cutoff.div_euclid(86400000);
        let mut c=self.read()?;
        // Entire days use the incremental index; the boundary day is exact.
        let rows=sql_query("WITH wanted AS (SELECT DISTINCT value AS chat FROM json_each(?)), sums AS (SELECT a.chat,MAX(a.last_ms) AS last_ms,SUM(a.total) AS total,SUM(CASE WHEN a.day>? THEN a.total ELSE 0 END) AS recent,SUM(CASE WHEN a.day>? THEN a.own ELSE 0 END) AS outgoing FROM contact_activity a JOIN wanted w ON a.chat=w.chat GROUP BY a.chat), edge AS (SELECT m.chat,COUNT(*) AS n,SUM(CASE WHEN m.own=1 THEN 1 ELSE 0 END) AS own FROM messages m JOIN wanted w ON m.chat=w.chat WHERE CAST(m.timestamp AS INTEGER)>=? AND CAST(m.timestamp AS INTEGER)<? GROUP BY m.chat) SELECT w.chat,COALESCE(s.last_ms,0) AS last_ms,COALESCE(s.total,0) AS total,COALESCE(s.recent,0)+COALESCE(e.n,0) AS recent,COALESCE(s.outgoing,0)+COALESCE(e.own,0) AS outgoing FROM wanted w LEFT JOIN sums s ON w.chat=s.chat LEFT JOIN edge e ON w.chat=e.chat").bind::<Text,_>(serde_json::to_string(ids)?).bind::<BigInt,_>(day).bind::<BigInt,_>(day).bind::<BigInt,_>(cutoff).bind::<BigInt,_>((day+1)*86400000).load::<Stats>(&mut *c)?;
        Ok(rows.into_iter().map(|r|(r.chat.clone(),r)).collect())
    }
    pub fn context_candidates(&self)->Result<Vec<Value>>{
        #[derive(QueryableByName)]struct Candidate{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=BigInt)]last_ms:i64}
        let mut c=self.read()?;
        let rows=sql_query("WITH recent AS (SELECT chat,MAX(last_ms) AS last_ms FROM contact_activity GROUP BY chat ORDER BY last_ms DESC LIMIT 101) SELECT r.chat AS jid,COALESCE((SELECT json_extract(p.payload,'$.name') FROM records p WHERE p.kind='contact' AND p.chat=r.chat ORDER BY p.updated_ms DESC LIMIT 1),b.name,n.name,r.chat) AS name,r.last_ms FROM recent r LEFT JOIN saved_contacts b ON b.jid=r.chat LEFT JOIN chat_names n ON n.jid=r.chat ORDER BY r.last_ms DESC").load::<Candidate>(&mut *c)?;
        Ok(rows.into_iter().map(|r|json!({"jid":r.jid,"name":r.name,"source":"observed_recent_chat","last_interaction_ms":r.last_ms})).collect())
    }
    pub fn graph_clues(&self,hint:Option<&str>)->Result<HashMap<String,Vec<String>>>{
        let Some(hint)=hint else{return Ok(HashMap::new())};
        let words=crate::contact_rank::key(hint).split_whitespace().map(|x|x.trim_matches(|c:char|!c.is_alphanumeric())).filter(|x|x.chars().count()>=4&&!matches!(*x,"scrivi"|"chiama"|"quello"|"progetto"|"persona"|"contatto")).map(str::to_owned).collect::<Vec<_>>();
        let mut out:HashMap<String,Vec<String>>=HashMap::new();
        if words.is_empty(){return Ok(out)}
        for r in self.records("project",None,None,200)?{
            let d=&r["data"];let Some(name)=d["name"].as_str()else{continue};
            let key=crate::contact_rank::key(name);
            if !words.iter().any(|w|key.split(|c:char|!c.is_alphanumeric()).any(|x|x==w.as_str())){continue}
            // Only explicit owner-confirmed links or a source-backed recorded project.
            if d["confirmed_by_user"]!=true{continue}
            for j in d["chat_jids"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|j|crate::autopilot::private_chat(j)){
                let row=out.entry(j.to_owned()).or_default();if row.len()<5&&!row.iter().any(|x|x==name){row.push(name.to_owned());}
            }
        }Ok(out)
    }
    // Only observed direct chats; no directory scraping or network contact lookups.
    pub fn identity_candidates_after(&self,after:&str)->Result<Vec<String>>{
        #[derive(QueryableByName)]struct Candidate{#[diesel(sql_type=Text)]chat:String}
        let mut c=self.read()?;
        Ok(sql_query("SELECT DISTINCT a.chat FROM contact_activity a WHERE a.chat>? AND NOT EXISTS(SELECT 1 FROM people p WHERE p.pn=a.chat OR p.lid=a.chat) ORDER BY a.chat LIMIT 64").bind::<Text,_>(after).load::<Candidate>(&mut *c)?.into_iter().map(|r|r.chat).collect())
    }
    pub fn known_person(&self,j:&str)->Result<Option<Value>>{
        #[derive(QueryableByName)]struct Person{#[diesel(sql_type=Text)]person_id:String,#[diesel(sql_type=Text)]pn:String,#[diesel(sql_type=Text)]lid:String,#[diesel(sql_type=BigInt)]verified_at_ms:i64}
        let mut c=self.read()?;
        Ok(sql_query("SELECT person_id,pn,lid,verified_at_ms FROM people WHERE pn=? OR lid=?").bind::<Text,_>(j).bind::<Text,_>(j).load::<Person>(&mut *c)?.pop().map(|p|json!({"person_id":p.person_id,"verified_identities":[p.pn,p.lid],"verified_at_ms":p.verified_at_ms,"source":"previously_verified_protocol_mapping","permissions_inherited":false})))
    }
    pub fn people_status(&self)->Result<Value>{
        #[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
        let mut c=self.read()?;let p=sql_query("SELECT COUNT(*) AS n FROM people").get_result::<Count>(&mut *c)?.n;let a=sql_query("SELECT COUNT(*) AS n FROM contact_activity").get_result::<Count>(&mut *c)?.n;
        Ok(json!({"verified_people":p,"activity_day_rows":a,"permissions_inherited":false,"incremental":true}))
    }
}
#[cfg(test)]mod tests{use super::*;use crate::store::Message;
#[test]fn indexed_activity_and_dedup(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let now=chrono::Utc::now().timestamp_millis();let j="111@lid";for (id,t,own) in [("a",now-1000,1),("b",now-31*86400000,0),("a",now-1000,1)]{st.ingest(Message{chat:j.into(),id:id.into(),sender:j.into(),timestamp:t.to_string(),own,text:"fixture".into()}).unwrap()}let v=st.activity_batch(&[j.into()],now).unwrap();assert_eq!(v[j].total,2);assert_eq!(v[j].recent,1);assert_eq!(v[j].outgoing,1);let id=st.remember_verified_person("123@s.whatsapp.net",j).unwrap();assert_eq!(id,person_id("123@s.whatsapp.net"));assert!(st.remember_verified_person("123@s.whatsapp.net","222@lid").is_err());}
}

pub async fn identity_worker(s:std::sync::Arc<crate::App>){
    use std::{sync::atomic::Ordering,time::Duration};
    let mut cursor=String::new();
    let mut tick=tokio::time::interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop{
        tick.tick().await;
        if !s.client_running.load(Ordering::Acquire){return}
        if !s.connected.load(Ordering::Acquire){continue}
        let Ok(rows)=s.store.identity_candidates_after(&cursor)else{continue};
        if rows.is_empty(){cursor.clear();continue}
        for j in &rows{
            if !s.connected.load(Ordering::Acquire){break}
            let _=tokio::time::timeout(Duration::from_secs(2),crate::native_ops::verified_identity(&s,j)).await;
        }
        cursor=rows.last().cloned().unwrap_or_default();
    }
}
#[cfg(test)]mod identity_index_tests{
    use super::*;
    #[test]fn known_pairs_do_not_transfer_permissions(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let pn="123@s.whatsapp.net";let lid="456@lid";
        assert!(st.known_person(pn).unwrap().is_none());
        st.remember_verified_person(pn,lid).unwrap();
        assert_eq!(st.known_person(pn).unwrap(),st.known_person(lid).unwrap());
        assert_eq!(st.known_person(pn).unwrap().unwrap()["permissions_inherited"],false);
        st.change_policy_checked(pn,&json!({"mode":"draft","scope":"fixture","confirmed_by_user":true}),None).unwrap();
        assert_eq!(st.policy(lid).unwrap()["mode"],"on_request");
    }
}
