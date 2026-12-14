//! Offline import of a consistent, owner-provided legacy message DB snapshot.
//! No connection, credentials, or external writes. Source is opened read-only.
use anyhow::{Result,Context,ensure};
use diesel::{Connection,RunQueryDsl,SqliteConnection,sql_query,QueryableByName};
use diesel::sql_types::{Text,BigInt};
use std::path::Path;
use serde_json::{Value,json};
use crate::store::Store;
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Integrity{#[diesel(sql_type=Text)]integrity_check:String}
fn count(c:&mut SqliteConnection,q:&str)->Result<i64>{Ok(sql_query(q).get_result::<Count>(c)?.n)}
pub fn import(store:&Store,source:&Path)->Result<Value>{
    let source=source.canonicalize()?;
    ensure!(source.is_file(),"snapshot must be a file");
    let path=source.to_str().context("invalid snapshot path")?;
    ensure!(!path.contains(['?','#','%']),"unsupported snapshot path");
    let mut c=store.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    sql_query("ATTACH DATABASE ? AS legacy").bind::<Text,_>(format!("file:{path}?mode=ro")).execute(&mut *c)?;
    let result=c.transaction::<Value,anyhow::Error,_>(|c|{
        let integrity=sql_query("PRAGMA legacy.integrity_check").load::<Integrity>(c)?;
        ensure!(integrity.len()==1&&integrity[0].integrity_check=="ok","legacy integrity failed");
        let total=count(c,"SELECT COUNT(*) AS n FROM legacy.messages")?;
        let invalid=count(c,"SELECT COUNT(*) AS n FROM legacy.messages WHERE id IS NULL OR id='' OR chat_jid IS NULL OR chat_jid='' OR sender IS NULL OR is_from_me IS NULL OR timestamp IS NULL OR unixepoch(timestamp,'subsec') IS NULL")?;
        ensure!(invalid==0,"legacy message rows have missing or invalid fields");
        let before=count(c,"SELECT COUNT(*) AS n FROM main.messages")?;
        // Never overwrite messages already received by the Rust client.
        sql_query("INSERT INTO main.messages(chat,id,sender,timestamp,own,text) SELECT chat_jid,id,sender,CAST(CAST(unixepoch(timestamp,'subsec')*1000 AS INTEGER) AS TEXT),CASE WHEN is_from_me THEN 1 ELSE 0 END,COALESCE(content,'') FROM legacy.messages WHERE 1 ON CONFLICT(chat,id) DO NOTHING").execute(c)?;
        sql_query("INSERT INTO main.message_meta(chat,id,sender_name,media_type,filename) SELECT chat_jid,id,COALESCE(sender_name,''),COALESCE(media_type,''),COALESCE(filename,'') FROM legacy.messages WHERE 1 ON CONFLICT(chat,id) DO NOTHING").execute(c)?;
        sql_query("INSERT INTO main.chat_names(jid,name) SELECT jid,name FROM legacy.chats WHERE jid IS NOT NULL AND name IS NOT NULL AND name<>'' ON CONFLICT(jid) DO NOTHING").execute(c)?;
        sql_query("INSERT INTO main.nicknames(jid,nickname) SELECT jid,nickname FROM legacy.contact_nicknames WHERE jid IS NOT NULL AND nickname IS NOT NULL AND nickname<>'' ON CONFLICT(jid) DO NOTHING").execute(c)?;
        let missing=count(c,"SELECT COUNT(*) AS n FROM legacy.messages l WHERE NOT EXISTS (SELECT 1 FROM main.messages m WHERE m.chat=l.chat_jid AND m.id=l.id)")?;
        ensure!(missing==0,"message identity reconciliation failed");
        let after=count(c,"SELECT COUNT(*) AS n FROM main.messages")?;
        Ok(json!({"source_messages":total,"inserted":after-before,"total_after":after,"missing_ids":missing,"source_modified":false,"media_keys_imported":false,"auth_imported":false,"history_complete":false}))
    });
    let detached=sql_query("DETACH DATABASE legacy").execute(&mut *c);
    match result{Ok(v)=>{detached?;Ok(v)},Err(e)=>Err(e)}
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn snapshot_import_idempotent(){
        let path=std::env::temp_dir().join(format!("v12-import-{}.db",std::process::id()));let _=std::fs::remove_file(&path);
        let mut c=SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        for q in ["CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,sender_name TEXT,content TEXT,timestamp TEXT,is_from_me INTEGER,media_type TEXT,filename TEXT)","CREATE TABLE chats(jid TEXT,name TEXT)","CREATE TABLE contact_nicknames(jid TEXT,nickname TEXT)","INSERT INTO messages VALUES('m','1@s.whatsapp.net','1@s.whatsapp.net','Nome','Didascalia','2026-11-30T12:00:00.123Z',0,'image','photo.jpg')","INSERT INTO chats VALUES('1@s.whatsapp.net','Nome')","INSERT INTO contact_nicknames VALUES('1@s.whatsapp.net','Alias')"]{sql_query(q).execute(&mut c).unwrap();}
        drop(c);
        let s=Store::open(Path::new(":memory:")).unwrap();
        let a=import(&s,&path).unwrap();assert_eq!(a["inserted"],1);assert_eq!(a["missing_ids"],0);
        let a=import(&s,&path).unwrap();assert_eq!(a["inserted"],0);
        assert_eq!(s.context("m",Some("1@s.whatsapp.net"),0,0).unwrap()["message"]["content"],"Didascalia");
        let _=std::fs::remove_file(path);
    }
}


// Legacy workspace import is intentionally offline. No legacy transport, provider,
// dispatch, credentials or automatic actions are replayed.
#[derive(QueryableByName)]
struct LegacyRecord {
    #[diesel(sql_type=BigInt)] rowid:i64,
    #[diesel(sql_type=Text)] kind:String,
    #[diesel(sql_type=Text)] id:String,
    #[diesel(sql_type=Text)] payload:String,
    #[diesel(sql_type=BigInt)] updated_ms:i64,
}
#[derive(QueryableByName)]
struct LegacyVersion {
    #[diesel(sql_type=Text)] kind:String,
    #[diesel(sql_type=Text)] id:String,
    #[diesel(sql_type=BigInt)] version:i64,
    #[diesel(sql_type=Text)] payload:String,
    #[diesel(sql_type=BigInt)] created_ms:i64,
}
#[derive(QueryableByName)]
struct ImportReport { #[diesel(sql_type=Text)] value:String }
const REPORT_KEY:&str="legacy_workspace_import_v1";

fn report(c:&mut SqliteConnection)->Result<Option<Value>>{
    let rows=sql_query("SELECT value FROM settings WHERE key=?").bind::<Text,_>(REPORT_KEY).load::<ImportReport>(c)?;
    rows.first().map(|r|serde_json::from_str(&r.value).map_err(Into::into)).transpose()
}
impl Store{
    pub(crate) fn legacy_workspace_report(&self)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(report(&mut c)?.unwrap_or_else(||json!({"legacy_imported":false,"status":"snapshot_not_imported"})))
    }
}
fn source_hash(path:&Path)->Result<String>{
    use sha2::{Sha256,Digest};
    use std::io::Read;
    let mut file=std::fs::File::open(path)?;
    ensure!(file.metadata()?.len()<=512*1024*1024,"snapshot size limit");
    let mut wal=path.as_os_str().to_os_string();wal.push("-wal");
    ensure!(std::fs::metadata(std::path::PathBuf::from(wal)).map(|m|m.len()==0).unwrap_or(true),"checkpointed snapshot required");
    let mut hash=Sha256::new();let mut b=[0u8;65536];
    loop{let n=file.read(&mut b)?;if n==0{break}hash.update(&b[..n]);}
    Ok(format!("{:x}",hash.finalize()))
}
fn normalize_legacy(c:&mut SqliteConnection,r:&LegacyRecord)->Result<(String,Value)>{
    ensure!(matches!(r.kind.as_str(),"contact"|"memory"|"correction"|"work"|"project"|"meeting"|"policy"|"focus"|"analysis"),"unsupported or historical record");
    ensure!(!r.id.is_empty()&&r.id.len()<=128&&r.id.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.:@-".contains(&b)),"legacy id unsupported");
    let mut d:Value=serde_json::from_str(&r.payload)?;
    ensure!(d.is_object(),"legacy object required");
    if matches!(r.kind.as_str(),"memory"|"correction"){
        if d["status"]=="superseded"{d["status"]=json!("retracted");}
        // Retain original authorization in the private archive. Reapprove sharing
        // after identity migration rather than granting a new cross-chat disclosure.
        d["shareable"]=json!(false);
        d["allowed_chat_jids"]=json!([]);
    }
    if r.kind=="policy"{d["paused"]=json!(true);}
    let chat=crate::workspace::normalize(c,&r.kind,&mut d)?;
    Ok((chat,d))
}
pub fn import_workspace(store:&Store,source:&Path)->Result<Value>{
    use std::collections::HashSet;
    let source=source.canonicalize()?;
    ensure!(source.is_file(),"snapshot must be a file");
    let path=source.to_str().context("invalid snapshot path")?;
    ensure!(!path.contains(['?','#','%']),"unsupported snapshot path");
    let hash=source_hash(&source)?;
    let mut c=store.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    if let Some(old)=report(&mut c)?{
        ensure!(old["source_sha256"].as_str()==Some(hash.as_str()),"different snapshot requires reconciliation");
        let mut old=old;old["idempotent_replay"]=json!(true);return Ok(old)
    }
    sql_query("ATTACH DATABASE ? AS legacy").bind::<Text,_>(format!("file:{path}?mode=ro")).execute(&mut *c)?;
    let result=c.transaction::<Value,anyhow::Error,_>(|c|{
        let integrity=sql_query("PRAGMA legacy.integrity_check").load::<Integrity>(c)?;
        ensure!(integrity.len()==1&&integrity[0].integrity_check=="ok","legacy integrity failed");
        let total=count(c,"SELECT COUNT(*) AS n FROM legacy.records")?;
        ensure!(total<=10000,"legacy record limit");
        ensure!(count(c,"SELECT COALESCE(SUM(length(COALESCE(data,''))),0) AS n FROM legacy.records")?<=32*1024*1024,"legacy payload limit");
        let rows=sql_query("SELECT rowid,COALESCE(kind,'') AS kind,COALESCE(id,'') AS id,COALESCE(data,'') AS payload,CAST(COALESCE(updated,0)*1000 AS INTEGER) AS updated_ms FROM legacy.records ORDER BY rowid").load::<LegacyRecord>(c)?;
        sql_query("CREATE TABLE IF NOT EXISTS legacy_workspace_records(rowid INTEGER PRIMARY KEY,kind TEXT NOT NULL,id TEXT NOT NULL,payload TEXT NOT NULL,updated_ms INTEGER NOT NULL,import_state TEXT NOT NULL)").execute(c)?;
        sql_query("CREATE TABLE IF NOT EXISTS legacy_workspace_versions(kind TEXT NOT NULL,id TEXT NOT NULL,version INTEGER NOT NULL,payload TEXT NOT NULL,created_ms INTEGER NOT NULL,PRIMARY KEY(kind,id,version))").execute(c)?;
        let mut imported=0i64;let mut conflicts=0i64;let mut quarantined=0i64;let mut paused=0i64;
        let mut imported_ids=HashSet::<(String,String)>::new();
        for r in &rows{
            let state=if let Ok((chat,d))=normalize_legacy(c,r){
                let n=sql_query("INSERT INTO main.records(kind,id,chat,payload,updated_ms) VALUES(?,?,?,?,?) ON CONFLICT(kind,id) DO NOTHING")
                    .bind::<Text,_>(&r.kind).bind::<Text,_>(&r.id).bind::<Text,_>(&chat).bind::<Text,_>(d.to_string()).bind::<BigInt,_>(r.updated_ms).execute(c)?;
                if n==1{
                    imported+=1;imported_ids.insert((r.kind.clone(),r.id.clone()));
                    if r.kind=="policy"{
                        let p=json!({"mode":d["mode"],"scope":d["scope"].as_str().unwrap_or(""),"paused":true,"confirmed_by_user":false,
                            "allow_freeform":false,"approved_replies":[],"approved_reactions":[],"media_enabled":false,"expires_at":null,"active_window":null,
                            "activated_ms":chrono::Utc::now().timestamp_millis(),"legacy_review_required":true});
                        paused+=sql_query("INSERT INTO conversation_policies(chat,payload) VALUES(?,?) ON CONFLICT(chat) DO NOTHING")
                            .bind::<Text,_>(&chat).bind::<Text,_>(p.to_string()).execute(c)? as i64;
                    }
                    "imported"
                }else{conflicts+=1;"existing_preserved"}
            }else{quarantined+=1;"archive_only"};
            sql_query("INSERT INTO legacy_workspace_records(rowid,kind,id,payload,updated_ms,import_state) VALUES(?,?,?,?,?,?)")
                .bind::<BigInt,_>(r.rowid).bind::<Text,_>(&r.kind).bind::<Text,_>(&r.id).bind::<Text,_>(&r.payload).bind::<BigInt,_>(r.updated_ms).bind::<Text,_>(state).execute(c)?;
        }
        let mut versions=0i64;let mut active_versions=0i64;
        if count(c,"SELECT COUNT(*) AS n FROM legacy.sqlite_master WHERE type='table' AND name='record_versions'")?==1{
            versions=count(c,"SELECT COUNT(*) AS n FROM legacy.record_versions")?;
            ensure!(versions<=50000,"legacy version limit");
            ensure!(count(c,"SELECT COALESCE(SUM(length(COALESCE(data,''))),0) AS n FROM legacy.record_versions")?<=64*1024*1024,"legacy version payload limit");
            let rows=sql_query("SELECT kind,record_id AS id,CAST(version AS INTEGER) AS version,data AS payload,CAST(recorded_at*1000 AS INTEGER) AS created_ms FROM legacy.record_versions ORDER BY kind,record_id,version").load::<LegacyVersion>(c)?;
            for v in rows{
                sql_query("INSERT INTO legacy_workspace_versions(kind,id,version,payload,created_ms) VALUES(?,?,?,?,?)").bind::<Text,_>(&v.kind).bind::<Text,_>(&v.id).bind::<BigInt,_>(v.version).bind::<Text,_>(&v.payload).bind::<BigInt,_>(v.created_ms).execute(c)?;
                if imported_ids.contains(&(v.kind.clone(),v.id.clone()))&&matches!(v.kind.as_str(),"memory"|"correction")&&serde_json::from_str::<Value>(&v.payload).is_ok_and(|d|d.is_object()){
                    sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(&v.kind).bind::<Text,_>(&v.id).bind::<Text,_>(&v.payload).bind::<BigInt,_>(v.created_ms).execute(c)?;
                    active_versions+=1;
                }
            }
        }
        ensure!(count(c,"SELECT COUNT(*) AS n FROM legacy_workspace_records")?==total,"archive reconciliation failed");
        ensure!(count(c,"SELECT COUNT(*) AS n FROM legacy_workspace_versions")?==versions,"version archive reconciliation failed");
        let result=json!({"status":"workspace_snapshot_archived","source_sha256":hash,"source_modified":false,"legacy_imported":quarantined==0&&conflicts==0,
            "source_records":total,"active_imported":imported,"archive_only":quarantined,"existing_preserved":conflicts,"source_versions":versions,"active_versions":active_versions,
            "policies_paused_for_review":paused,"sharing_reapproval_required":true,"automatic_actions_replayed":false,
            "scope":"workspace_records_and_versions","message_history_imported":false,"idempotent_replay":false});
        sql_query("INSERT INTO settings(key,value) VALUES(?,?)").bind::<Text,_>(REPORT_KEY).bind::<Text,_>(result.to_string()).execute(c)?;
        Ok(result)
    });
    let detached=sql_query("DETACH DATABASE legacy").execute(&mut *c);
    match result{Ok(v)=>{detached?;Ok(v)},Err(e)=>Err(e)}
}

#[cfg(test)]
mod workspace_import_tests{
    use super::*;
    #[test]fn archive_preserves_versions_and_pauses_automation(){
        let path=std::env::temp_dir().join(format!("v12-workspace-import-{}.db",std::process::id()));
        let _=std::fs::remove_file(&path);
        let mut c=SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        sql_query("CREATE TABLE records(kind TEXT,id TEXT,data TEXT,updated REAL,PRIMARY KEY(kind,id))").execute(&mut c).unwrap();
        sql_query("CREATE TABLE record_versions(kind TEXT,record_id TEXT,version INTEGER,data TEXT,recorded_at REAL,PRIMARY KEY(kind,record_id,version))").execute(&mut c).unwrap();
        for (k,id,d) in [
            ("memory","m1",json!({"text":"Fixture memory","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":["1@s.whatsapp.net"]})),
            ("policy","p1",json!({"chat_jid":"1@s.whatsapp.net","mode":"automatic","scope":"greetings","confirmed_by_user":true})),
            ("notification","n1",json!({"text":"historic notification"})),
        ]{sql_query("INSERT INTO records VALUES(?,?,?,1)").bind::<Text,_>(k).bind::<Text,_>(id).bind::<Text,_>(d.to_string()).execute(&mut c).unwrap();}
        sql_query("INSERT INTO record_versions VALUES('memory','m1',1,?,1)").bind::<Text,_>(json!({"text":"Historical fixture","version":1}).to_string()).execute(&mut c).unwrap();
        drop(c);
        let store=Store::open(Path::new(":memory:")).unwrap();
        let r=import_workspace(&store,&path).unwrap();
        assert_eq!(r["active_imported"],2);assert_eq!(r["archive_only"],1);assert_eq!(r["source_versions"],1);
        assert_eq!(store.record("memory","m1").unwrap()["data"]["shareable"],false);
        assert_eq!(store.policy("1@s.whatsapp.net").unwrap()["paused"],true);
        assert_eq!(store.policy("1@s.whatsapp.net").unwrap()["confirmed_by_user"],false);
        assert_eq!(import_workspace(&store,&path).unwrap()["idempotent_replay"],true);
        assert_eq!(store.legacy_workspace_report().unwrap()["source_records"],3);
        let _=std::fs::remove_file(path);
    }
}


