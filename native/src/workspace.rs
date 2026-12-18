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
            if data["shareable"]!=true{data["owner_global"]=json!(false);}
            if data["owner_global"]==true{
                ensure!(k=="memory"&&data["confirmed_by_user"]==true&&owner_global_eligible(data),"only explicitly confirmed owner facts can be global");
                data["allowed_chat_jids"]=json!([]);
            }else if data["shareable"]==true{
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
        "work"=>{strarg(data,"title",512)?;ensure!(matches!(data["owner"].as_str(),Some("me"|"them")),"owner required");ensure!(matches!(data["state"].as_str(),Some("open"|"waiting"|"done"|"skip"|"snoozed"|"proposed")),"invalid work state");for f in ["due_at","remind_at"]{if !data[f].is_null(){timestamp(&data[f])?;}}
            if !data["project_id"].is_null(){let id=strarg(data,"project_id",128)?;let project=get(c,"project",id)?.context("project not found")?.value()?;ensure!(chat.is_empty()||project["data"]["chat_jids"].as_array().is_some_and(|rows|rows.iter().any(|v|v==chat.as_str())),"work chat outside project");}
        }
        "project"=>{strarg(data,"name",512)?;let ids=data["chat_jids"].as_array().context("project chat list required")?;ensure!(ids.len()<=50,"chat limit");data["chat_jids"]=json!(ids.iter().map(|v|exact_jid(v.as_str().context("invalid chat")?)).collect::<Result<Vec<_>>>()?);}
        "meeting"=>{strarg(data,"title",512)?;ensure!(timestamp(&data["start"])?<timestamp(&data["end"])?,"invalid meeting interval");strarg(data,"state",64)?;}
        "policy"=>{ensure!(!chat.is_empty(),"policy chat required");ensure!(matches!(data["mode"].as_str(),Some("on_request"|"draft"|"automatic")),"invalid mode");if data["mode"]=="automatic"{ensure!(data["confirmed_by_user"]==true&&!chat.ends_with("@g.us"),"explicit owner confirmation required");strarg(data,"scope",2000)?;}}
        "focus"=>{timestamp(&data["until"])?;}
        _=>{}
    }
    Ok(chat)
}
// Caller owns the transaction and has checked the exact goal/owner revision.
pub(crate) fn complete_goal_work(c:&mut SqliteConnection,id:&str,project:&str,expected_fingerprint:&str,at:i64)->Result<()>{
    let old=get(c,"work",id)?.context("work unavailable")?;
    let mut data:Value=serde_json::from_str(&old.payload)?;
    let fp=crate::assistant::hash(&json!({"id":old.id,"chat":old.chat,"revision":old.updated_ms,"data":data}));
    ensure!(fp==expected_fingerprint&&data["project_id"].as_str()==Some(project),"work source changed");
    ensure!(data["owner"]=="me"&&matches!(data["state"].as_str(),Some("open"|"snoozed")),"only owner work can be completed");
    data["state"]=json!("done");let chat=normalize(c,"work",&mut data)?;
    let n=sql_query("UPDATE records SET payload=?,chat=?,updated_ms=? WHERE kind='work' AND id=? AND updated_ms=?").bind::<Text,_>(data.to_string()).bind::<Text,_>(chat).bind::<BigInt,_>(at.max(old.updated_ms.saturating_add(1))).bind::<Text,_>(id).bind::<BigInt,_>(old.updated_ms).execute(c)?;
    ensure!(n==1,"work revision conflict");sql_query("DELETE FROM memory_vectors WHERE kind='work' AND id=?").bind::<Text,_>(id).execute(c)?;
    audit(c,"work",id,"goal_work_completed")?;Ok(())
}
// Resolve a display label locally; identity never inherits another chat's grants.
pub(crate) fn owner_global_eligible(d:&Value)->bool{
    d["subject"]=="owner"&&!d["chat_jid"].as_str().is_some_and(crate::autopilot::group_chat)&&d["source_invalidated"]!=true&&d["status"]=="active"
      &&d["text"].as_str().is_some_and(|t|!crate::memory_backfill::secret_hint(t))
      &&d["sources"].as_array().is_none_or(|rows|rows.iter().all(|v|v["speaker"]=="owner"))
      &&!matches!(d["category"].as_str(),Some("shared_language"|"communication_pattern"))
}
pub(crate) fn memory_mentions_agent(text:&str)->bool{
    text.split(|c:char|!c.is_alphanumeric()).any(|w|w.eq_ignore_ascii_case("bea"))
}
pub(crate) fn memory_label_text(text:&str,label:&str)->String{
    format!("{} — {}",label,text.trim())
}
impl Store{
    pub(crate) fn memory_contact_name(&self,chat:&str)->Result<String>{
        if chat.is_empty(){return Ok("Owner".into())}
        #[derive(QueryableByName)]struct Name{#[diesel(sql_type=Text)]name:String}
        let mut c=self.read()?;
        let rows=sql_query("SELECT name FROM (SELECT name,0 AS priority FROM saved_contacts WHERE jid=? UNION ALL SELECT name,1 FROM chat_names WHERE jid=? UNION ALL SELECT subject AS name,2 FROM group_directory WHERE jid=? UNION ALL SELECT s.name,3 FROM people p JOIN saved_contacts s ON s.jid=p.pn OR s.jid=p.lid WHERE p.pn=? OR p.lid=? UNION ALL SELECT n.name,4 FROM people p JOIN chat_names n ON n.jid=p.pn OR n.jid=p.lid WHERE p.pn=? OR p.lid=?) WHERE length(trim(name))>0 ORDER BY priority,name LIMIT 1")
            .bind::<Text,_>(chat).bind::<Text,_>(chat).bind::<Text,_>(chat).bind::<Text,_>(chat).bind::<Text,_>(chat).bind::<Text,_>(chat).bind::<Text,_>(chat).load::<Name>(&mut *c)?;
        Ok(rows.into_iter().next().map(|r|r.name.chars().filter(|c|!c.is_control()).take(160).collect::<String>()).filter(|n|!n.trim().is_empty()&&n!=chat).unwrap_or_else(||if crate::autopilot::group_chat(chat){"Gruppo".into()}else{"Contatto".into()}))
    }
    pub(crate) fn records(&self,k:&str,q:Option<&str>,chat:Option<&str>,limit:i32)->Result<Vec<Value>>{
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE kind=? AND (? IS NULL OR chat=?) AND (? IS NULL OR instr(lower(payload),lower(?))>0) ORDER BY updated_ms DESC,id LIMIT ?"))
            .bind::<Text,_>(k).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Integer,_>(limit).load::<Record>(&mut *c)?;
        rows.iter().map(Record::value).collect()
    }
    pub(crate) fn memory_review_page(&self,q:Option<&str>,chat:Option<&str>,filter:&str,page:i64)->Result<Value>{self.memory_review_group_page(q,chat,filter,page,None)}
    pub(crate) fn memory_review_group_page(&self,q:Option<&str>,chat:Option<&str>,filter:&str,page:i64,group:Option<&str>)->Result<Value>{
        ensure!(matches!(filter,"pending"|"confirmed"|"all"),"invalid memory filter");
        ensure!((0..=10000).contains(&page),"invalid memory page");
        let mut c=self.read()?;
        let rows=sql_query(format!("{SELECT} WHERE kind IN ('memory','correction')
          AND (? IS NULL OR chat=?) AND (? IS NULL OR instr(lower(payload),lower(?))>0 OR EXISTS(SELECT 1 FROM chat_names n WHERE n.jid=records.chat AND instr(lower(n.name),lower(?))>0) OR EXISTS(SELECT 1 FROM saved_contacts n WHERE n.jid=records.chat AND instr(lower(n.name),lower(?))>0) OR EXISTS(SELECT 1 FROM group_directory g WHERE g.jid=records.chat AND instr(lower(g.subject),lower(?))>0))
          AND (? IS NULL OR (CASE WHEN chat='' OR json_extract(payload,'$.subject')='owner' THEN '' ELSE chat END)=?)
          AND (?='all' OR (json_extract(payload,'$.status')='active' AND
              ((?='pending' AND json_extract(payload,'$.confirmed_by_user')=0) OR
               (?='confirmed' AND json_extract(payload,'$.confirmed_by_user')=1))))
          ORDER BY CASE WHEN json_extract(payload,'$.confirmed_by_user')=0 AND json_extract(payload,'$.status')='active' THEN 0 ELSE 1 END,updated_ms DESC,id LIMIT 31 OFFSET ?"))
          .bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat)
          .bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q)
          .bind::<Nullable<Text>,_>(group).bind::<Nullable<Text>,_>(group)
          .bind::<Text,_>(filter).bind::<Text,_>(filter).bind::<Text,_>(filter)
          .bind::<BigInt,_>(page*30).load::<Record>(&mut *c)?;
        let more=rows.len()>30;
        let mut records=rows.iter().take(30).map(Record::value).collect::<Result<Vec<_>>>()?;
        drop(c);
        let mut candidates=std::collections::BTreeMap::<String,Vec<Value>>::new();
        for record in &mut records{
            let Some(j)=record["chat_jid"].as_str().map(str::to_owned)else{continue};
            record["contact_name"]=json!(self.memory_contact_name(&j)?);
            if crate::autopilot::group_chat(&j){
                let p=self.policy(&j)?;
                record["group_memory_use_permitted"]=json!(p["confirmed_by_user"]==true&&p["learn_memory"]==true);
            }
            if record["data"]["status"]!="active"{continue}
            let Some(text)=record["data"]["text"].as_str()else{continue};
            let key=crate::memory_consolidation::normalized(text);if key.is_empty(){continue}
            if !candidates.contains_key(&j){let mut rows=self.records("memory",None,Some(&j),128)?;rows.extend(self.records("correction",None,Some(&j),128)?);candidates.insert(j.clone(),rows);}
            let duplicate=candidates[&j].iter().any(|r|r["data"]["status"]=="active"
                &&(r["record_id"]!=record["record_id"]||r["kind"]!=record["kind"])
                &&r["data"]["profile_section"]==record["data"]["profile_section"]
                &&r["data"]["text"].as_str().is_some_and(|t|crate::memory_consolidation::normalized(t)==key));
            record["possible_duplicate"]=json!(duplicate);
        }
        Ok(json!({"records":records,"has_more":more,"page":page,"private_by_default":true}))
    }
    pub(crate) fn memory_review_groups(&self,q:Option<&str>,filter:&str,page:i64)->Result<Value>{
        ensure!(matches!(filter,"pending"|"confirmed"|"all")&&(0..=10000).contains(&page),"invalid memory group page");
        #[derive(QueryableByName)]struct GroupRow{#[diesel(sql_type=Text)]group_key:String,#[diesel(sql_type=BigInt)]pending:i64,#[diesel(sql_type=BigInt)]confirmed:i64,#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]updated_ms:i64}
        let mut c=self.read()?;
        let rows=sql_query("SELECT CASE WHEN chat='' OR json_extract(payload,'$.subject')='owner' THEN '' ELSE chat END AS group_key,
          SUM(CASE WHEN json_extract(payload,'$.status')='active' AND json_extract(payload,'$.confirmed_by_user')=0 THEN 1 ELSE 0 END) AS pending,
          SUM(CASE WHEN json_extract(payload,'$.status')='active' AND json_extract(payload,'$.confirmed_by_user')=1 THEN 1 ELSE 0 END) AS confirmed,
          COUNT(*) AS total,MAX(updated_ms) AS updated_ms FROM records WHERE kind IN ('memory','correction')
          AND (? IS NULL OR instr(lower(payload),lower(?))>0 OR EXISTS(SELECT 1 FROM saved_contacts n WHERE n.jid=records.chat AND instr(lower(n.name),lower(?))>0) OR EXISTS(SELECT 1 FROM chat_names n WHERE n.jid=records.chat AND instr(lower(n.name),lower(?))>0) OR EXISTS(SELECT 1 FROM group_directory g WHERE g.jid=records.chat AND instr(lower(g.subject),lower(?))>0))
          GROUP BY group_key HAVING ?='all' OR (?='pending' AND pending>0) OR (?='confirmed' AND confirmed>0)
          ORDER BY CASE WHEN group_key='' THEN 0 ELSE 1 END,pending DESC,updated_ms DESC,group_key LIMIT 31 OFFSET ?")
          .bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q)
          .bind::<Text,_>(filter).bind::<Text,_>(filter).bind::<Text,_>(filter).bind::<BigInt,_>(page*30).load::<GroupRow>(&mut *c)?;
        drop(c);
        let more=rows.len()>30;
        let groups=rows.into_iter().take(30).map(|r|Ok(json!({"key":r.group_key,"name":self.memory_contact_name(&r.group_key)?,"pending":r.pending,"confirmed":r.confirmed,"total":r.total,"updated_ms":r.updated_ms}))).collect::<Result<Vec<Value>>>()?;
        Ok(json!({"groups":groups,"has_more":more,"page":page}))
    }
    pub(crate) fn memory_status(&self)->Result<Value>{
        #[derive(QueryableByName)]struct Totals{
            #[diesel(sql_type=BigInt)]total:i64,
            #[diesel(sql_type=BigInt)]confirmed:i64,
            #[diesel(sql_type=BigInt)]pending:i64,
            #[diesel(sql_type=BigInt)]retracted:i64,
            #[diesel(sql_type=BigInt)]indexed:i64,
            #[diesel(sql_type=BigInt)]shareable:i64
        }
        let mut c=self.read()?;
        let t=sql_query("SELECT COUNT(*) AS total,
            COALESCE(SUM(CASE WHEN json_extract(r.payload,'$.confirmed_by_user')=1 AND json_extract(r.payload,'$.status')='active' THEN 1 ELSE 0 END),0) AS confirmed,
            COALESCE(SUM(CASE WHEN json_extract(r.payload,'$.confirmed_by_user')=0 AND json_extract(r.payload,'$.status')='active' THEN 1 ELSE 0 END),0) AS pending,
            COALESCE(SUM(CASE WHEN json_extract(r.payload,'$.status')='retracted' THEN 1 ELSE 0 END),0) AS retracted,
            COALESCE(SUM(CASE WHEN json_extract(r.payload,'$.confirmed_by_user')=1 AND json_extract(r.payload,'$.status')='active' AND v.id IS NOT NULL THEN 1 ELSE 0 END),0) AS indexed,
            COALESCE(SUM(CASE WHEN json_extract(r.payload,'$.confirmed_by_user')=1 AND json_extract(r.payload,'$.status')='active' AND json_extract(r.payload,'$.shareable')=1 THEN 1 ELSE 0 END),0) AS shareable
            FROM records r LEFT JOIN memory_vectors v ON v.kind=r.kind AND v.id=r.id AND v.model=? WHERE r.kind IN ('memory','correction')")
            .bind::<Text,_>(crate::semantic::MODEL).get_result::<Totals>(&mut *c)?;
        Ok(json!({"records_total":t.total,"confirmed_active_before_validity_filter":t.confirmed,"pending_review":t.pending,
            "retracted":t.retracted,"cached_vector_records_before_validity_filter":t.indexed,"shareable_before_validity_filter":t.shareable,
            "empty":t.total==0,"automatic_confirmation":false,"vector_integrity_verified":false}))
    }
    pub(crate) fn memory_candidates(&self,chat:Option<&str>)->Result<Vec<Value>>{
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE kind IN ('memory','correction') AND (? IS NULL OR chat=?) AND json_extract(payload,'$.confirmed_by_user')=1 AND json_extract(payload,'$.status')='active' ORDER BY updated_ms DESC,id LIMIT 2001"))
            .bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).load::<Record>(&mut *c)?;
        let mut out=Vec::new();for row in rows.iter(){let v=row.value()?;if current(&v){out.push(v)}}
        Ok(out)
    }
    // Only the reply path uses this union; owner searches and same-chat
    // learning retain their original scope. Global facts never import a chat.
    pub(crate) fn recipient_memory_candidates(&self,chat:&str)->Result<Vec<Value>>{
        let mut rows=self.memory_candidates(Some(chat))?;
        let mut c=self.read()?;
        let globals=sql_query(format!("{SELECT} WHERE kind='memory' AND chat<>? AND json_extract(payload,'$.subject')='owner' AND json_extract(payload,'$.owner_global')=1 AND json_extract(payload,'$.shareable')=1 AND json_extract(payload,'$.confirmed_by_user')=1 AND json_extract(payload,'$.status')='active' ORDER BY updated_ms DESC,id LIMIT 2001")).bind::<Text,_>(chat).load::<Record>(&mut *c)?;
        for row in globals{let v=row.value()?;if current(&v)&&owner_global_eligible(&v["data"]){rows.push(v)}}
        Ok(rows)
    }
    pub(crate) fn save_record(&self,k:&str,id:Option<&str>,changes:Value)->Result<Value>{
        self.save_record_checked(k,id,changes,None)
    }
    pub(crate) fn save_record_checked(&self,k:&str,id:Option<&str>,changes:Value,expected:Option<(i64,&Value)>)->Result<Value>{
        let fields=changes.as_object().context("record object required")?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let (id,mut data)=if let Some(id)=id{let r=get(c,k,id)?.context("record not found")?;(id.to_owned(),serde_json::from_str::<Value>(&r.payload)?)}else{let r=sql_query("SELECT lower(hex(randomblob(16))) AS id").get_result::<Exists>(c)?;(r.id,json!({}))};
            if let Some((revision,expected_data))=expected{
                let old=get(c,k,&id)?.context("record missing")?;
                ensure!(old.updated_ms==revision&&data==*expected_data,"memory_revision_conflict");
            }
            // A change to meaning, provenance, validity or exact-chat identity
            // invalidates inherited confirmation and recipient grants.
            let revised=matches!(k,"memory"|"correction")&&data.get("text").is_some()&&
                ["text","chat_jid","source_message_id","sources","profile_section","valid_from","valid_until","subject","category"].iter().any(|key|fields.get(*key).is_some_and(|v|v!=&data[*key]));
            if revised{data["confirmed_by_user"]=json!(false);data["shareable"]=json!(false);data["owner_global"]=json!(false);data["allowed_chat_jids"]=json!([]);}
            for (key,value) in fields{data[key]=value.clone();}
            // Confirmation may be explicit in this edit, but disclosure of
            // revised evidence requires a separate recipient grant.
            if revised{data["shareable"]=json!(false);data["owner_global"]=json!(false);data["allowed_chat_jids"]=json!([]);}
            let j=normalize(c,k,&mut data)?;
            if k=="project"{let chats=data["chat_jids"].as_array().context("project chat list required")?;let linked=sql_query("SELECT kind,id,chat,payload,updated_ms FROM records WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.project_id')=? AND chat<>''").bind::<Text,_>(&id).load::<Record>(c)?;ensure!(linked.iter().all(|w|chats.iter().any(|v|v==w.chat.as_str())),"unlink project work before removing chat");}
            if matches!(k,"memory"|"correction")&&crate::autopilot::group_chat(&j)&&data["shareable"]==true{
                let p=crate::assistant::policy(c,&j)?;
                ensure!(p["confirmed_by_user"]==true&&p["learn_memory"]==true,"group memory permission required");
                ensure!(data["owner_global"]!=true&&data["allowed_chat_jids"]==json!([j]),"group memory exact scope required");
            }
            let payload=data.to_string();let t=now();
            let row=sql_query("INSERT INTO records(kind,id,chat,payload,updated_ms) VALUES(?,?,?,?,?) ON CONFLICT(kind,id) DO UPDATE SET chat=excluded.chat,payload=excluded.payload,updated_ms=excluded.updated_ms RETURNING kind,id,chat,payload,updated_ms")
                .bind::<Text,_>(k).bind::<Text,_>(&id).bind::<Text,_>(&j).bind::<Text,_>(&payload).bind::<BigInt,_>(t).get_result::<Record>(c)?;
            if matches!(k,"memory"|"correction"){sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(k).bind::<Text,_>(&id).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;}
            sql_query("DELETE FROM memory_vectors WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(&id).execute(c)?;
            audit(c,k,&id,"saved")?;row.value()
        })
    }

    pub(crate) fn learned_observations(&self,j:&crate::autopilot::Job,p:&Value,rows:&[(String,String,String)])->Result<usize>{
        let contact_name=self.memory_contact_name(&j.chat)?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<usize,anyhow::Error,_>(|c|{
            let current=crate::assistant::policy(c,&j.chat)?;
            ensure!(current==*p&&crate::learning::eligible(p,j),"learning permission changed");
            let mut inserted=0;
            for(section,text,source)in rows{
                ensure!(matches!(section.as_str(),"fact"|"communication_rules"|"commitment")&&text.len()<=800&&!text.trim().is_empty(),"invalid observation");
                ensure!(source_exists(c,&j.chat,source)?,"missing learning source");
                if section=="commitment"{
                    ensure!(p["organize_commitments"]==true&&p["confirmed_by_user"]==true&&p["legacy_review_required"]!=true&&source==&j.id&&text.len()<=512,"invalid commitment scope");
                    let id=crate::store::fingerprint("work_proposal",&json!({"chat":j.chat,"source":source,"title":text}));
                    let mut data=json!({"title":text,"owner":"me","state":"proposed","chat_jid":j.chat,"source_message_id":source,"origin":"v14_commitment_proposal"});
                    normalize(c,"work",&mut data)?;
                    let n=sql_query("INSERT OR IGNORE INTO records(kind,id,chat,payload,updated_ms) VALUES('work',?,?,?,?)").bind::<Text,_>(&id).bind::<Text,_>(&j.chat).bind::<Text,_>(data.to_string()).bind::<BigInt,_>(now()).execute(c)?;
                    if n==1{audit(c,"work",&id,"proposal_pending_review")?;inserted+=1;}
                    continue
                }
                ensure!(if section=="fact"{p["learn_memory"]==true}else{p["learn_persona"]==true},"learning section disabled");
                let id=crate::store::fingerprint("learning",&json!({"chat":j.chat,"source":source,"section":section,"text":text}));
                if memory_mentions_agent(text){continue}
                let subject=if section=="fact"{"contact"}else{"owner"};
                let subject_name=if subject=="owner"{"Owner"}else{contact_name.as_str()};
                let mut data=json!({"text":memory_label_text(text,subject_name),"subject":subject,"subject_name":subject_name,"contact_name":contact_name,"chat_jid":j.chat,"source_message_id":source,"origin":"v13_observation","profile_section":section,"confirmed_by_user":false,"shareable":false,"status":"active"});
                normalize(c,"memory",&mut data)?;
                let payload=data.to_string();let t=now();
                let n=sql_query("INSERT OR IGNORE INTO records(kind,id,chat,payload,updated_ms) VALUES('memory',?,?,?,?)").bind::<Text,_>(&id).bind::<Text,_>(&j.chat).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;
                if n==1{sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES('memory',?,?,?)").bind::<Text,_>(&id).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;audit(c,"memory",&id,"observation_pending_review")?;inserted+=1;}
            }
            sql_query("UPDATE learning_events SET state=? WHERE chat=? AND id=? AND state='claimed'").bind::<Text,_>(if inserted>0{"completed_with_proposals"}else{"completed_no_new_proposals"}).bind::<Text,_>(&j.chat).bind::<Text,_>(&j.id).execute(c)?;
            Ok(inserted)
        })
    }
    // Explicit owner grant for the existing exact-chat record only. This does
    // not reassign the source, approve an edit, or authorize an alias.
    pub(crate) fn memory_grant(&self,k:&str,id:&str,expected:&Value,permit:bool)->Result<Value>{
        self.memory_scope(k,id,expected,if permit{"chat"}else{"private"})
    }
    pub(crate) fn memory_scope(&self,k:&str,id:&str,expected:&Value,scope:&str)->Result<Value>{
        ensure!(matches!(k,"memory"|"correction")&&matches!(scope,"private"|"chat"|"global"),"invalid memory scope");
        let permit=scope!="private";
        let mut c=self.0.lock()?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let row=get(c,k,id)?.context("record missing")?;
            let old=row.value()?;
            ensure!(old["data"]==*expected,"memory_revision_conflict");
            let mut data=old["data"].clone();
            let chat=row.chat.clone();
            if scope=="global"{
                ensure!(!crate::autopilot::group_chat(&chat)&&k=="memory"&&current(&old)&&owner_global_eligible(&data),"only confirmed owner facts can be global");
            }else if permit{
                ensure!(current(&old)&&(crate::autopilot::private_chat(&chat)||crate::autopilot::group_chat(&chat)),"confirmed exact-chat memory required");
                if crate::autopilot::group_chat(&chat){
                    let p=crate::assistant::policy(c,&chat)?;
                    ensure!(p["confirmed_by_user"]==true&&p["learn_memory"]==true,"group memory permission required");
                }
            }
            data["shareable"]=json!(permit);
            data["owner_global"]=json!(scope=="global");
            data["allowed_chat_jids"]=if scope=="chat"{json!([chat])}else{json!([])};
            // Revocation only reduces authority; historical evidence may have
            // disappeared after sync, retention or migration. Never require
            // re-validating unavailable sources merely to revoke disclosure.
            if permit{normalize(c,k,&mut data)?;}
            let payload=data.to_string();let t=now();
            let saved=sql_query("UPDATE records SET payload=?,updated_ms=? WHERE kind=? AND id=? RETURNING kind,id,chat,payload,updated_ms").bind::<Text,_>(&payload).bind::<BigInt,_>(t).bind::<Text,_>(k).bind::<Text,_>(id).get_result::<Record>(c)?;
            sql_query("INSERT INTO record_versions(kind,id,payload,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(k).bind::<Text,_>(id).bind::<Text,_>(&payload).bind::<BigInt,_>(t).execute(c)?;
            // Text is unchanged. Keep the existing vector; current grant is
            // rechecked independently before any model use or dispatch.
            audit(c,k,id,match scope{"global"=>"owner_global_granted","chat"=>"recipient_granted",_=>"recipient_revoked"})?;
            saved.value()
        })
    }
    fn forget_record(&self,k:&str,id:&str)->Result<Value>{self.forget_record_checked(k,id,None)}
    pub(crate) fn forget_record_checked(&self,k:&str,id:&str,revision:Option<&str>)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            if let Some(expected)=revision{ensure!(matches!(k,"memory"|"correction"),"invalid forget scope");let r=get(c,k,id)?.context("record missing")?.value()?;ensure!(crate::store::fingerprint("memory_forget",&r)==expected,"memory_revision_conflict");}
            let n=sql_query("DELETE FROM records WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            sql_query("DELETE FROM record_versions WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            sql_query("DELETE FROM memory_vectors WHERE kind=? AND id=?").bind::<Text,_>(k).bind::<Text,_>(id).execute(c)?;
            if n==1{audit(c,k,id,"deleted")?;}
            Ok(json!({"record_id":id,"deleted":n==1,"whatsapp_messages_deleted":false,"backup_copies_removed":false}))
        })
    }
    pub(crate) fn record(&self,k:&str,id:&str)->Result<Value>{let mut c=self.read()?;get(&mut c,k,id)?.context("record missing")?.value()}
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
            if let Some(config)=a["data"].get("style_training"){
                ensure!(k=="analysis"&&a["record_id"].is_null()&&a["data"].as_object().is_some_and(|o|o.len()==1),"style training must be a separate owner request");
                return crate::style_training::control(s.clone(),config).await;
            }
            if let Some(test)=a["data"].get("memory_preview"){
                ensure!(k=="analysis"&&a["record_id"].is_null()&&a["data"].as_object().is_some_and(|o|o.len()==1)&&test["confirmed_by_user"]==true,"explicit owner memory preview required");
                let j=exact_jid(strarg(test,"chat_jid",128)?)?;
                return crate::memory_backfill::preview(&s,&j).await;
            }
            if let Some(test)=a["data"].get("simulation"){
                ensure!(k=="analysis"&&a["record_id"].is_null()&&a["data"].as_object().is_some_and(|o|o.len()==1),"simulation must be a separate explicit request");
                return crate::autopilot::simulate(&s,test).await;
            }
            if k=="sticker"{return crate::stickers::save(&s,&a).await}
            if k=="focus"&&a["data"].get("mode_settings").is_some(){ensure!(a["record_id"].is_null()&&a["data"].as_object().is_some_and(|o|o.len()==1),"separate mode configuration required");let cfg=&a["data"]["mode_settings"];ensure!(cfg["confirmed_by_user"]==true,"explicit owner confirmation required");return match cfg["operation"].as_str(){Some("profile")=>crate::global_mode::save_profile(st,cfg),Some("activate")=>crate::global_mode::save(st,cfg),_=>bail!("invalid mode operation")};}
            if k=="notification"&&a["data"].get("integration_settings").is_some(){
                ensure!(a["data"].as_object().is_some_and(|o|o.len()==1)&&a["record_id"].is_null(),"separate integration configuration required");let cfg=&a["data"]["integration_settings"];ensure!(cfg["confirmed_by_user"]==true,"explicit owner consent required");
                let op=cfg["operation"].as_str().context("operation required")?;
                return match op{"bark_enable"=>crate::bark::invoke(&s,"bark_save",&json!({"enabled":cfg["enabled"]})).await,"bark_test"=>crate::bark::invoke(&s,"bark_test",&json!({})).await,"contacts_enable"=>crate::contacts_icloud::invoke(s.clone(),"icloud_contacts_save",&json!({"enabled":cfg["enabled"]})).await,"contacts_sync"=>crate::contacts_icloud::invoke(s.clone(),"icloud_contacts_sync",&json!({})).await,_=>bail!("unknown integration operation")};
            }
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
            ensure!(a["data"]["owner_global"]!=true,"global owner scope requires explicit dashboard review");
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
            for j in r["data"]["chat_jids"].as_array().into_iter().flatten().take(20){if let Some(j)=j.as_str(){conversations.push(json!({"chat_jid":j,"messages":st.query_messages(serde_json::from_value(json!({"chat_jid":j,"limit":5}))?)?}));work.extend(st.records("work",None,Some(j),20)?.into_iter().filter(|v|v["data"]["project_id"]==r["record_id"]&&matches!(v["data"]["state"].as_str(),Some("open"|"waiting"|"snoozed"))));}}
            let coordination=crate::coordination::snapshot(st,&r,chrono::Utc::now().timestamp_millis())?;
            Ok(json!({"project":r,"conversations":conversations,"open_work":work,"coordination":coordination,"internal_only":true,"history_complete":false}))
        }
        "copilot_activity"=>{if a["analytics"].is_object(){return st.conversation_analytics(&a["analytics"])}st.activity(limit(&a,50,200)?)},
        "meeting_export"=>meeting(&st.record("meeting",strarg(&a,"meeting_id",128)?)?),
        _=>bail!("unsupported workspace tool")
    }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn revisions_and_forget(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let r=s.save_record("memory",None,json!({"text":"first","confirmed_by_user":true})).unwrap();let id=r["record_id"].as_str().unwrap();assert!(current(&r));let r=s.save_record("memory",Some(id),json!({"text":"second"})).unwrap();assert!(!current(&r));assert_eq!(s.history("memory",id).unwrap()["versions"].as_array().unwrap().len(),2);s.forget_record("memory",id).unwrap();assert!(s.record("memory",id).is_err());assert!(s.history("memory",id).unwrap()["versions"].as_array().unwrap().is_empty());}
#[test]fn ics_escapes_injection(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let r=s.save_record("meeting",None,json!({"title":"Test\nATTENDEE:bad","start":"2026-12-01T10:00:00+01:00","end":"2026-12-01T11:00:00+01:00","state":"confirmed"})).unwrap();let i=meeting(&r).unwrap();let text=i["ics"].as_str().unwrap();assert!(text.contains("DTSTART:20261201T090000Z"));assert!(!text.contains("\r\nATTENDEE:"));}}

#[cfg(test)]mod memory_grant_tests{use super::*;
 #[test]fn grant_requires_current_record_and_preserves_exact_source(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let r=st.save_record("memory",None,json!({"chat_jid":"123@lid","text":"fixture","confirmed_by_user":true})).unwrap();
    let id=r["record_id"].as_str().unwrap();
    let g=st.memory_grant("memory",id,&r["data"],true).unwrap();
    assert_eq!(g["data"]["allowed_chat_jids"],json!(["123@lid"]));
    assert!(st.memory_grant("memory",id,&r["data"],false).is_err());
    let revoked=st.memory_grant("memory",id,&g["data"],false).unwrap();assert_eq!(revoked["data"]["shareable"],false);
    let global=st.save_record("memory",None,json!({"text":"private","confirmed_by_user":true})).unwrap();
    assert!(st.memory_grant("memory",global["record_id"].as_str().unwrap(),&global["data"],true).is_err());
 }
}

#[cfg(test)]mod v15_revision_tests{
    use super::*;
    #[test]fn moving_a_memory_cannot_inherit_recipient_grant(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let r=st.save_record("memory",None,json!({"chat_jid":"123@lid","text":"fixture","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":["123@lid"]})).unwrap();
        let revised=st.save_record("memory",r["record_id"].as_str(),json!({"chat_jid":"456@lid","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":["456@lid"]})).unwrap();
        assert_eq!(revised["data"]["shareable"],false);
        assert!(revised["data"]["allowed_chat_jids"].as_array().unwrap().is_empty());
    }
}

#[cfg(test)]mod checked_memory_tests{
 use super::*;
 #[test]fn stale_review_never_overwrites_current_memory(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let r=st.save_record("memory",None,json!({"text":"first"})).unwrap();
  let id=r["record_id"].as_str().unwrap();
  let revision=r["updated_ms"].as_i64().unwrap();
  let saved=st.save_record_checked("memory",Some(id),json!({"text":"second"}),Some((revision,&r["data"]))).unwrap();
  assert!(st.save_record_checked("memory",Some(id),json!({"status":"retracted"}),Some((revision,&r["data"]))).is_err());
  assert_eq!(st.record("memory",id).unwrap()["data"],saved["data"]);
 }
}

#[cfg(test)]mod memory_identity_cards_tests{use super::*;
#[test]fn identity_labels_and_review_groups_are_exact_and_read_only(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO saved_contacts(jid,name) VALUES('123@lid','Fixture Alice'),('456@lid','Fixture Alice')").execute(&mut *c).unwrap();}
 assert_eq!(st.memory_contact_name("123@lid").unwrap(),"Fixture Alice");
 assert_eq!(st.memory_contact_name("").unwrap(),"Owner");
 assert!(memory_mentions_agent("Bea preferisce il jazz"));assert!(!memory_mentions_agent("beat musicale"));
 assert_eq!(memory_label_text("Suona il piano","Owner"),"Owner — Suona il piano");
 for (chat,subject) in [("123@lid","owner"),("123@lid","contact"),("456@lid","contact")]{st.save_record("memory",None,json!({"chat_jid":chat,"subject":subject,"text":"fixture fact","confirmed_by_user":false})).unwrap();}
 let groups=st.memory_review_groups(None,"all",0).unwrap();
 assert_eq!(groups["groups"].as_array().unwrap().len(),3);
 assert_eq!(groups["groups"][0]["key"],"");
 let owner=st.memory_review_group_page(None,None,"all",0,Some("")).unwrap();
 assert_eq!(owner["records"].as_array().unwrap().len(),1);
 assert_eq!(owner["records"][0]["data"]["subject"],"owner");
 let contact=st.memory_review_group_page(None,None,"all",0,Some("123@lid")).unwrap();
 assert_eq!(contact["records"].as_array().unwrap().len(),1);
 assert_eq!(contact["records"][0]["contact_name"],"Fixture Alice");
 assert_eq!(st.memory_status().unwrap()["records_total"],3);
}}

#[cfg(test)]mod global_owner_tests{use super::*;#[test]fn global_owner_scope_is_explicit_and_revocable(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";let other="456@lid";let r=st.save_record("memory",None,json!({"chat_jid":chat,"subject":"owner","text":"Preferisco il jazz","status":"active","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":[chat]})).unwrap();let id=r["record_id"].as_str().unwrap();assert!(!crate::context_engine::shareable(&r,other));let global=st.memory_scope("memory",id,&r["data"],"global").unwrap();assert!(crate::context_engine::shareable(&global,other));assert_eq!(st.recipient_memory_candidates(other).unwrap().len(),1);assert!(st.memory_candidates(Some(other)).unwrap().is_empty());let private=st.memory_scope("memory",id,&global["data"],"private").unwrap();assert!(!crate::context_engine::shareable(&private,other));assert!(st.recipient_memory_candidates(other).unwrap().is_empty());let contact=st.save_record("memory",None,json!({"chat_jid":chat,"subject":"contact","text":"Preferisce il jazz","status":"active","confirmed_by_user":true})).unwrap();assert!(st.memory_scope("memory",contact["record_id"].as_str().unwrap(),&contact["data"],"global").is_err());}}

#[cfg(test)]mod v18_group_review_tests{use super::*;
 #[test]fn group_review_exact_scope_and_search(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123-456@g.us";
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO group_directory(jid,subject) VALUES(?,?)").bind::<Text,_>(chat).bind::<Text,_>("Fixture gruppo").execute(&mut *c).unwrap();}
  let r=st.save_record("memory",None,json!({"chat_jid":chat,"text":"fixture evidence","subject":"group","confirmed_by_user":false,"shareable":false})).unwrap();
  let private=st.save_record("memory",None,json!({"chat_jid":"123@lid","text":"fixture private","subject":"contact"})).unwrap();
  let groups=st.memory_review_groups(Some("Fixture gruppo"),"all",0).unwrap();
  assert_eq!(groups["groups"].as_array().unwrap().len(),1);assert_eq!(groups["groups"][0]["key"],chat);
  let page=st.memory_review_group_page(Some("Fixture gruppo"),None,"all",0,Some(chat)).unwrap();
  assert_eq!(page["records"].as_array().unwrap().len(),1);assert_eq!(page["records"][0]["group_memory_use_permitted"],false);assert_ne!(page["records"][0]["record_id"],private["record_id"]);
  let id=r["record_id"].as_str().unwrap();
  assert!(st.save_record_checked("memory",Some(id),json!({"confirmed_by_user":true,"shareable":true,"allowed_chat_jids":[chat]}),Some((r["updated_ms"].as_i64().unwrap(),&r["data"]))).is_err());
  let confirmed=st.save_record_checked("memory",Some(id),json!({"confirmed_by_user":true,"shareable":false}),Some((r["updated_ms"].as_i64().unwrap(),&r["data"]))).unwrap();assert_eq!(confirmed["data"]["confirmed_by_user"],true);
  assert!(!owner_global_eligible(&json!({"chat_jid":chat,"subject":"owner","status":"active","text":"fixture"})));
 }
}

#[cfg(test)]
mod v18_revocation_tests{
 use super::*;
 #[test]fn revocation_never_depends_on_missing_historical_source(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let chat="123@g.us";
  let payload=json!({"chat_jid":chat,"subject":"group","text":"fixture only","status":"active","confirmed_by_user":true,"shareable":true,"owner_global":false,"allowed_chat_jids":[chat],"source_message_id":"missing-fixture-message"});
  {
   let mut db=st.0.lock().unwrap();
   sql_query("INSERT INTO records(kind,id,chat,payload,updated_ms) VALUES('memory','fixture-revoke',?,?,1)")
    .bind::<Text,_>(chat).bind::<Text,_>(payload.to_string()).execute(&mut *db).unwrap();
  }
  assert!(st.memory_scope("memory","fixture-revoke",&json!({}),"private").is_err());
  let saved=st.memory_scope("memory","fixture-revoke",&payload,"private").unwrap();
  assert_eq!(saved["data"]["shareable"],false);
  assert_eq!(saved["data"]["allowed_chat_jids"],json!([]));
  assert_eq!(saved["data"]["source_message_id"],"missing-fixture-message");
  assert!(st.memory_scope("memory","fixture-revoke",&saved["data"],"chat").is_err());
  assert_eq!(st.record("memory","fixture-revoke").unwrap()["data"]["shareable"],false);
 }
}
