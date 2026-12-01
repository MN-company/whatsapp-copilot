//! Owner-visible persistent records. Nothing in this store authorizes disclosure to contacts.
use crate::{App,store::Store};
use anyhow::{Result,Context,ensure,bail};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt,Integer,Nullable};
use serde_json::{Value,json};
use std::sync::Arc;
pub fn handles(n:&str)->bool{matches!(n,"copilot_records"|"copilot_save"|"copilot_forget"|"memory_retrieve"|"knowledge_neighbors"|"memory_history"|"project_context"|"copilot_activity"|"meeting_export")}
pub fn plan_read(n:&str)->bool{matches!(n,"copilot_records"|"memory_retrieve"|"knowledge_neighbors"|"memory_history"|"project_context"|"copilot_activity"|"meeting_export")}
const KINDS:&[&str]=&["analysis","contact","correction","focus","meeting","memory","notification","policy","project","sticker","work"];
fn strarg<'a>(a:&'a Value,k:&str,max:usize)->Result<&'a str>{let v=a[k].as_str().context("missing string")?;ensure!(!v.trim().is_empty()&&v.len()<=max,"invalid string");Ok(v)}
fn kind(v:&str)->Result<&str>{ensure!(KINDS.contains(&v),"invalid record kind");Ok(v)}
fn limit(a:&Value,d:i32,max:i32)->Result<i32>{let v=a["limit"].as_i64().unwrap_or(d as i64);ensure!((1..=max as i64).contains(&v),"invalid limit");Ok(v as i32)}
fn now()->i64{chrono::Utc::now().timestamp_millis()}
fn timestamp(v:&Value)->Result<i64>{Ok(chrono::DateTime::parse_from_rfc3339(v.as_str().context("timestamp required")?)?.timestamp_millis())}
fn exact_jid(v:&str)->Result<String>{let s=crate::normalize_recipient(v).map_err(|_|anyhow::anyhow!("invalid chat"))?;let j:whatsapp_rust::Jid=s.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;Ok(j.to_string())}
#[derive(QueryableByName)]struct Record{#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=BigInt)]updated_ms:i64}
impl Record{fn value(&self)->Result<Value>{Ok(json!({"kind":self.kind,"record_id":self.id,"chat_jid":self.chat,"data":serde_json::from_str::<Value>(&self.payload)?,"updated_ms":self.updated_ms}))}}
#[derive(QueryableByName)]struct Revision{#[diesel(sql_type=BigInt)]seq:i64,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=BigInt)]created_ms:i64}
#[derive(QueryableByName)]struct Activity{#[diesel(sql_type=BigInt)]seq:i64,#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]record_id:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=BigInt)]created_ms:i64}
#[derive(QueryableByName)]struct Exists{#[diesel(sql_type=Text)]id:String}
const SELECT:&str="SELECT kind,id,chat,payload,updated_ms FROM records";
fn get(c:&mut SqliteConnection,k:&str,id:&str)->Result<Option<Record>>{Ok(sql_query(format!("{SELECT} WHERE kind=? AND id=?")).bind::<Text,_>(k).bind::<Text,_>(id).load::<Record>(c)?.pop())}
fn audit(c:&mut SqliteConnection,k:&str,id:&str,state:&str)->Result<()>{sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(k).bind::<Text,_>(id).bind::<Text,_>(state).bind::<BigInt,_>(now()).execute(c)?;Ok(())}
fn source_exists(c:&mut SqliteConnection,j:&str,id:&str)->Result<bool>{Ok(!sql_query("SELECT id FROM messages WHERE chat=? AND id=? LIMIT 1").bind::<Text,_>(j).bind::<Text,_>(id).load::<Exists>(c)?.is_empty())}
pub(crate) fn normalize(c:&mut SqliteConnection,k:&str,data:&mut Value)->Result<String>{
    ensure!(data.is_object()&&data.to_string().len()<=32_000,"record size exceeded");
    let chat=match data["chat_jid"].as_str(){Some(v)=>exact_jid(v)?,None=>String::new()};
    if !chat.is_empty(){data["chat_jid"]=json!(chat);}
    if let Some(id)=data["source_message_id"].as_str(){ensure!(!chat.is_empty()&&source_exists(c,&chat,id)?,"source must exist in exact chat");}
    if let Some(sources)=data["sources"].as_array(){ensure!(sources.len()<=100,"source limit");for s in sources{
        // Non-message citations are retained as user-provided data, never verified edges.
        if let (Some(j),Some(id))=(s["chat_jid"].as_str(),s["message_id"].as_str()){ensure!(source_exists(c,&exact_jid(j)?,id)?,"unknown source message");}
    }}
    match k{
        "contact"=>{ensure!(!chat.is_empty(),"contact chat required");strarg(data,"name",256)?;}
        "memory"|"correction"=>{
            strarg(data,"text",8000)?;
            if data["confirmed_by_user"].is_null(){data["confirmed_by_user"]=json!(false);}
            ensure!(data["confirmed_by_user"].is_boolean(),"invalid confirmation");
            if data["shareable"].is_null(){data["shareable"]=json!(false);}
            ensure!(data["shareable"].is_boolean(),"invalid sharing scope");
            if data["shareable"]==true{
                ensure!(data["confirmed_by_user"]==true,"sharing requires explicit confirmation");
                let allowed=data["allowed_chat_jids"].as_array().context("specific share destinations required")?;
                ensure!(!allowed.is_empty()&&allowed.len()<=50,"invalid sharing scope");
                let jids=allowed.iter().map(|x|exact_jid(x.as_str().context("invalid sharing destination")?)).collect::<Result<Vec<_>>>()?;
                data["allowed_chat_jids"]=json!(jids);
            }
            if data["status"].is_null(){data["status"]=json!("active");}
            ensure!(matches!(data["status"].as_str(),Some("active"|"retracted")),"invalid memory status");
            for f in ["valid_from","valid_until"]{if !data[f].is_null(){timestamp(&data[f])?;}}
            if !data["valid_from"].is_null()&&!data["valid_until"].is_null(){ensure!(timestamp(&data["valid_from"])?<timestamp(&data["valid_until"])?,"invalid validity");}
        }
        "work"=>{strarg(data,"title",512)?;ensure!(matches!(data["owner"].as_str(),Some("me"|"them")),"owner required");ensure!(matches!(data["state"].as_str(),Some("open"|"waiting"|"done"|"skip"|"snoozed")),"invalid work state");for f in ["due_at","remind_at"]{if !data[f].is_null(){timestamp(&data[f])?;}}}
        "project"=>{strarg(data,"name",512)?;let ids=data["chat_jids"].as_array().context("project chat list required")?;ensure!(ids.len()<=50,"chat limit");data["chat_jids"]=json!(ids.iter().map(|v|exact_jid(v.as_str().context("invalid chat")?)).collect::<Result<Vec<_>>>()?);}
        "meeting"=>{strarg(data,"title",512)?;ensure!(timestamp(&data["start"])?<timestamp(&data["end"])?,"invalid meeting interval");strarg(data,"state",64)?;}
        "policy"=>{ensure!(!chat.is_empty(),"policy chat required");ensure!(matches!(data["mode"].as_str(),Some("on_request"|"draft"|"automatic")),"invalid mode");if data["mode"]=="automatic"{ensure!(data["confirmed_by_user"]==true&&!chat.ends_with("@g.us"),"explicit owner confirmation required");strarg(data,"scope",2000)?;}}
        "focus"=>{timestamp(&data["until"])?;}
        _=>{}
    }
    Ok(chat)
}
impl Store{
    pub(crate) fn records(&self,k:&str,q:Option<&str>,chat:Option<&str>,limit:i32)->Result<Vec<Value>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE kind=? AND (? IS NULL OR chat=?) AND (? IS NULL OR instr(lower(payload),lower(?))>0) ORDER BY updated_ms DESC,id LIMIT ?"))
            .bind::<Text,_>(k).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Integer,_>(limit).load::<Record>(&mut *c)?;
        rows.iter().map(Record::value).collect()
    }
    pub(crate) fn memory_status(&self)->Result<Value>{
        #[derive(QueryableByName)]struct Totals{#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]confirmed:i64}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let t=sql_query("SELECT COUNT(*) AS total,COALESCE(SUM(CASE WHEN json_extract(payload,'$.confirmed_by_user')=1 AND json_extract(payload,'$.status')='active' THEN 1 ELSE 0 END),0) AS confirmed FROM records WHERE kind IN ('memory','correction')").get_result::<Totals>(&mut *c)?;
        Ok(json!({"records_total":t.total,"confirmed_active_before_validity_filter":t.confirmed,"empty":t.total==0,"automatic_confirmation":false}))
    }
    pub(crate) fn memory_candidates(&self,chat:Option<&str>)->Result<Vec<Value>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE kind IN ('memory','correction') AND (? IS NULL OR chat=?) AND json_extract(payload,'$.confirmed_by_user')=1 AND json_extract(payload,'$.status')='active' ORDER BY updated_ms DESC,id LIMIT 2001"))
            .bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).load::<Record>(&mut *c)?;
        let mut out=Vec::new();for row in rows.iter(){let v=row.value()?;if current(&v){out.push(v)}}
        Ok(out)
    }
    pub(crate) fn save_record(&self,k:&str,id:Option<&str>,changes:Value)->Result<Value>{
        let fields=changes.as_object().context("record object required")?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let (id,mut data)=if let Some(id)=id{let r=get(c,k,id)?.context("record not found")?;(id.to_owned(),serde_json::from_str::<Value>(&r.payload)?)}else{let r=sql_query("SELECT lower(hex(randomblob(16))) AS id").get_result::<Exists>(c)?;(r.id,json!({}))};
            // Revisions cannot silently inherit authorization to disclose changed facts.
            if matches!(k,"memory"|"correction")&&id.len()>0&&fields.contains_key("text")&&data["text"]!=fields["text"]{data["confirmed_by_user"]=json!(false);data["shareable"]=json!(false);}
            for (key,value) in fields{data[key]=value.clone();}
            let j=normalize(c,k,&mut data)?;
            let payload=data.to_string();let t=now();
            let row=sql_query("INSERT INTO records(kind,id,chat,payload,updated_ms) VALUES(?,?,?,?,?) ON CONFLICT(kind,id) DO UPDATE SET chat=excluded.chat,payload=excluded.payload,updated_ms=excluded.updated_ms RETURNING kind,id,chat,payload,updated_ms")
                .bind::<Text,_>(k).bind::<Text,_>(&id).bind::<Text,_>(&j).bind::<Text,_>(&payload).bind::<BigInt,_>(t).get_result::<Record>(c)?;
            if matches!(k,"memory"|"correction"){sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(k).bind::<Text,_>(&id).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;}
            sql_query("DELETE FROM memory_vectors WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(&id).execute(c)?;
            audit(c,k,&id,"saved")?;row.value()
        })
    }

    pub(crate) fn learned_observations(&self,j:&crate::autopilot::Job,p:&Value,rows:&[(String,String,String)])->Result<usize>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<usize,anyhow::Error,_>(|c|{
            #[derive(QueryableByName)]struct Policy{#[diesel(sql_type=Text)]payload:String}
            let current=sql_query("SELECT payload FROM conversation_policies WHERE chat=?").bind::<Text,_>(&j.chat).get_result::<Policy>(c)?;
            ensure!(serde_json::from_str::<Value>(&current.payload)?==*p&&crate::learning::eligible(p,j),"learning permission changed");
            let mut inserted=0;
            for(section,text,source)in rows{
                ensure!(matches!(section.as_str(),"fact"|"communication_rules")&&text.len()<=800&&!text.trim().is_empty(),"invalid observation");
                ensure!(source_exists(c,&j.chat,source)?,"missing learning source");
                let id=crate::store::fingerprint("learning",&json!({"chat":j.chat,"source":source,"section":section,"text":text}));
                let mut data=json!({"text":text,"chat_jid":j.chat,"source_message_id":source,"origin":"v13_observation","profile_section":section,"confirmed_by_user":false,"shareable":false,"status":"active"});
                normalize(c,"memory",&mut data)?;
                let payload=data.to_string();let t=now();
                let n=sql_query("INSERT OR IGNORE INTO records(kind,id,chat,payload,updated_ms) VALUES('memory',?,?,?,?)").bind::<Text,_>(&id).bind::<Text,_>(&j.chat).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;
                if n==1{sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES('memory',?,?,?)").bind::<Text,_>(&id).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;audit(c,"memory",&id,"observation_pending_review")?;inserted+=1;}
            }
            sql_query("UPDATE learning_events SET state='completed' WHERE chat=? AND id=? AND state='claimed'").bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).execute(c)?;
            Ok(inserted)
        })
    }
    fn forget_record(&self,k:&str,id:&str)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let n=sql_query("DELETE FROM records WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            sql_query("DELETE FROM record_versions WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            sql_query("DELETE FROM memory_vectors WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            if n==1{audit(c,k,id,"deleted")?;}
            Ok(json!({"record_id":id,"deleted":n==1,"whatsapp_messages_deleted":false,"backup_copies_removed":false}))
        })
    }
    pub(crate) fn record(&self,k:&str,id:&str)->Result<Value>{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;get(&mut c,k,id)?.context("record missing")?.value()}
    fn history(&self,k:&str,id:&str)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT seq,payload,created_ms FROM record_versions WHERE kind=? AND id=? ORDER BY seq DESC LIMIT 200").bind::<Text,_>(k).bind::<Text,_>(id).load::<Revision>(&mut *c)?;
        let versions=rows.iter().map(|r|Ok(json!({"revision":r.seq,"created_ms":r.created_ms,"data":serde_json::from_str::<Value>(&r.payload)?}))).collect::<Result<Vec<_>>>()?;
        Ok(json!({"versions":versions,"historical_not_current":true,"bounded":true}))
    }
    fn activity(&self,limit:i32)->Result<Value>{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;let rows=sql_query("SELECT seq,kind,record_id,state,created_ms FROM activity ORDER BY seq DESC LIMIT ?").bind::<Integer,_>(limit).load::<Activity>(&mut *c)?;Ok(json!({"events":rows.iter().map(|r|json!({"seq":r.seq,"kind":r.kind,"record_id":r.record_id,"state":r.state,"created_ms":r.created_ms})).collect::<Vec<_>>()}))}
}
pub(crate) fn current(v:&Value)->bool{let d=&v["data"];d["confirmed_by_user"]==true&&d["status"]=="active"&&(d["valid_from"].is_null()||timestamp(&d["valid_from"]).is_ok_and(|t|t<=now()))&&(d["valid_until"].is_null()||timestamp(&d["valid_until"]).is_ok_and(|t|t>now()))}
fn ics_text(s:&str)->String{s.replace('\\',"\\\\").replace('\r',"").replace('\n',"\\n").replace(';',"\\;").replace(',',"\\,")}
fn ics_date(v:&Value)->Result<String>{Ok(chrono::DateTime::from_timestamp_millis(timestamp(v)?).context("invalid date")?.format("%Y%m%dT%H%M%SZ").to_string())}
fn fold(line:&str)->String{let mut out=String::new();let mut size=0;for ch in line.chars(){if size+ch.len_utf8()>75{out.push_str("\r\n ");size=1;}out.push(ch);size+=ch.len_utf8();}out}
pub(crate) fn meeting(v:&Value)->Result<Value>{
    let d=&v["data"];ensure!(d["state"]=="confirmed","meeting not confirmed");
    let id=strarg(v,"record_id",128)?;ensure!(id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'),"invalid id");
    let lines=vec!["BEGIN:VCALENDAR".into(),"VERSION:2.0".into(),"PRODID:-//WhatsApp Copilot//Native//EN".into(),"BEGIN:VEVENT".into(),format!("UID:{id}@wacopilot.local"),format!("DTSTAMP:{}",chrono::DateTime::from_timestamp_millis(v["updated_ms"].as_i64().context("missing timestamp")?).context("invalid timestamp")?.format("%Y%m%dT%H%M%SZ")),format!("DTSTART:{}",ics_date(&d["start"])?),format!("DTEND:{}",ics_date(&d["end"])?),format!("SUMMARY:{}",ics_text(strarg(d,"title",512)?)),"END:VEVENT".into(),"END:VCALENDAR".into()];
    Ok(json!({"ics":lines.iter().map(|s|fold(s)).collect::<Vec<_>>().join("\r\n")+"\r\n","external_event_created":false}))
}
pub async fn invoke(s:Arc<App>,n:&str,a:Value)->Result<Value>{
    let st=&s.store;
    match n{
        "copilot_records"=>{let k=kind(strarg(&a,"kind",32)?)?;if k=="sticker"{return crate::stickers::search(&s,&a).await}let j=a["chat_jid"].as_str().map(exact_jid).transpose()?;let report=st.legacy_workspace_report()?;Ok(json!({"records":st.records(k,a["query"].as_str(),j.as_deref(),limit(&a,50,200)?)?,"legacy_imported":report["legacy_imported"],"legacy_workspace_import":report}))}
        "copilot_save"=>{let k=kind(strarg(&a,"kind",32)?)?;
            if k=="sticker"{return crate::stickers::save(&s,&a).await}
            if k=="notification"&&a["data"].get("scheduler_settings").is_some(){ensure!(a["data"].as_object().is_some_and(|o|o.len()==1)&&a["record_id"].is_null(),"separate scheduler configuration required");return crate::organizer::configure(st,&a["data"]["scheduler_settings"]);}
            if let Some(request)=a["data"].get("calendar_booking"){
                ensure!(k=="meeting"&&a["data"].as_object().is_some_and(|o|o.len()==1),"booking must be a separate explicit request for a saved meeting");
                let record=st.record("meeting",strarg(&a,"record_id",128)?)?;
                let booked=crate::calendar::book(&s,&record,request).await?;
                if booked["state"]=="accepted"&&booked["external_event_id"].as_str().is_some_and(|id|!id.is_empty()){
                    let saved=st.save_record("meeting",record["record_id"].as_str(),json!({"external_event_id":booked["external_event_id"],"calendar_alias":request["calendar_alias"],"calendar_provider":"icloud"}))?;
                    let mut booked=booked;booked["meeting_record"]=saved;return Ok(booked)
                }
                return Ok(booked)
            }
            st.save_record(k,a["record_id"].as_str(),a["data"].clone())
        }
        "copilot_forget"=>{let k=kind(strarg(&a,"kind",32)?)?;let id=strarg(&a,"record_id",128)?;if k=="sticker"{st.forget_sticker(id)}else{st.forget_record(k,id)}},
        "memory_history"=>{let k=kind(strarg(&a,"kind",32)?)?;ensure!(matches!(k,"memory"|"correction"),"invalid history kind");st.history(k,strarg(&a,"record_id",128)?)}
        "memory_retrieve"=>{
            let q=strarg(&a,"query",256)?;let j=a["chat_jid"].as_str().map(exact_jid).transpose()?;let lim=limit(&a,10,30)?;
            let mut candidates=st.memory_candidates(j.as_deref())?;let candidate_limit_reached=candidates.len()>2000;candidates.truncate(2000);let examined=candidates.len();
            let rows=crate::semantic::lexical_rank(q,candidates,60);
            let (rows,search)=crate::semantic::retrieve(&s,q,j.as_deref(),lim as usize,rows).await;
            // Without explicit chat, never search across WhatsApp message content.
            let sources=if let Some(j)=j{st.query_messages(serde_json::from_value(json!({"chat_jid":j,"query":q,"limit":lim}))?)?}else{json!([])};
            Ok(json!({"records":rows,"messages":sources,"search":search["mode"],"semantic":search,"private_not_permission_to_share":true,"memory_candidates_examined":examined,"memory_candidate_limit_reached":candidate_limit_reached,"history_complete":false}))
        }
        "knowledge_neighbors"=>{
            let r=st.record(kind(strarg(&a,"kind",32)?)?,strarg(&a,"record_id",128)?)?;let d=&r["data"];let mut edges=Vec::new();
            if let Some(j)=d["chat_jid"].as_str(){edges.push(json!({"relation":"chat","chat_jid":j,"source":"record"}));if let Some(id)=d["source_message_id"].as_str(){edges.push(json!({"relation":"message","chat_jid":j,"message_id":id,"source":"record"}));}}
            if let Some(ids)=d["chat_jids"].as_array(){for j in ids{edges.push(json!({"relation":"project_chat","chat_jid":j,"source":"record"}));}}
            if let Some(sources)=d["sources"].as_array(){for v in sources{if v["chat_jid"].is_string()&&v["message_id"].is_string(){edges.push(json!({"relation":"message","chat_jid":v["chat_jid"],"message_id":v["message_id"],"source":"record"}));}}}
            edges.truncate(limit(&a,50,100)? as usize);Ok(json!({"record":r,"edges":edges,"scope":"explicit_record_links"}))
        }
        "project_context"=>{
            let r=st.record("project",strarg(&a,"project_id",128)?)?;let mut conversations=Vec::new();let mut work=Vec::new();
            for j in r["data"]["chat_jids"].as_array().into_iter().flatten().take(20){if let Some(j)=j.as_str(){conversations.push(json!({"chat_jid":j,"messages":st.query_messages(serde_json::from_value(json!({"chat_jid":j,"limit":5}))?)?}));work.extend(st.records("work",None,Some(j),20)?.into_iter().filter(|v|matches!(v["data"]["state"].as_str(),Some("open"|"waiting"|"snoozed"))));}}
            Ok(json!({"project":r,"conversations":conversations,"open_work":work,"internal_only":true,"history_complete":false}))
        }
        "copilot_activity"=>{if a["analytics"].is_object(){return st.conversation_analytics(&a["analytics"])}st.activity(limit(&a,50,200)?)},
        "meeting_export"=>meeting(&st.record("meeting",strarg(&a,"meeting_id",128)?)?),
        _=>bail!("unsupported workspace tool")
    }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn revisions_and_forget(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let r=s.save_record("memory",None,json!({"text":"first","confirmed_by_user":true})).unwrap();let id=r["record_id"].as_str().unwrap();assert!(current(&r));let r=s.save_record("memory",Some(id),json!({"text":"second"})).unwrap();assert!(!current(&r));assert_eq!(s.history("memory",id).unwrap()["versions"].as_array().unwrap().len(),2);s.forget_record("memory",id).unwrap();assert!(s.record("memory",id).is_err());assert!(s.history("memory",id).unwrap()["versions"].as_array().unwrap().is_empty());}
#[test]fn ics_escapes_injection(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let r=s.save_record("meeting",None,json!({"title":"Test\nATTENDEE:bad","start":"2026-12-01T10:00:00+01:00","end":"2026-12-01T11:00:00+01:00","state":"confirmed"})).unwrap();let i=meeting(&r).unwrap();let text=i["ics"].as_str().unwrap();assert!(text.contains("DTSTART:20261201T090000Z"));assert!(!text.contains("\r\nATTENDEE:"));}}
