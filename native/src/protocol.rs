//! Native protocol operations and bounded history/read-state materialization.
use crate::{App,store::{Store,Message},normalize_recipient,allow_write,valid_id};
use anyhow::{Result,Context,ensure,bail};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection};
use diesel::sql_types::{Text,Integer,BigInt,Binary};
use serde_json::{Value,json};
use std::{sync::{Arc,atomic::Ordering},time::Duration};
use whatsapp_rust::{prelude::*,ProfilePictureRequest,ProfilePictureTarget,ProfilePictureType,ProfilePictureLookup,WAPatchName,AppStateResyncMode,PollVoteCiphertext};
pub fn handles(n:&str)->bool{matches!(n,"poll_results"|"whatsapp_privacy"|"extended_request_history"|"extended_get_profile_picture"|"extended_manage_newsletter"|"refresh_read_state")}
pub fn plan_read(n:&str)->bool{matches!(n,"poll_results"|"whatsapp_privacy"|"extended_get_profile_picture")}
fn arg<'a>(a:&'a Value,k:&str,max:usize)->Result<&'a str>{let v=a[k].as_str().context("missing string")?;ensure!(!v.trim().is_empty()&&v.len()<=max,"invalid argument");Ok(v)}
fn jid(a:&Value,k:&str)->Result<Jid>{normalize_recipient(arg(a,k,128)?).map_err(|_|anyhow::anyhow!("invalid JID"))?.parse().map_err(|_|anyhow::anyhow!("invalid JID"))}
#[derive(QueryableByName)]struct Poll{#[diesel(sql_type=Text)]creator:String,#[diesel(sql_type=Text)]question:String,#[diesel(sql_type=Text)]options:String,#[diesel(sql_type=Binary)]secret:Vec<u8>}
#[derive(QueryableByName)]struct Vote{#[diesel(sql_type=Text)]voter:String,#[diesel(sql_type=Binary)]payload:Vec<u8>,#[diesel(sql_type=Binary)]iv:Vec<u8>}
#[derive(QueryableByName)]struct ReadState{#[diesel(sql_type=Integer)]read:i32,#[diesel(sql_type=BigInt)]evidence_ms:i64,#[diesel(sql_type=Text)]last_message_id:String,#[diesel(sql_type=BigInt)]range_ms:i64}
impl Store{
    pub fn save_poll(&self,j:&str,id:&str,creator:&str,question:&str,options:&[String],secret:&[u8])->Result<()>{
        ensure!(secret.len()==32&&(2..=12).contains(&options.len()),"invalid poll metadata");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO polls(chat,id,creator,question,options,secret) VALUES(?,?,?,?,?,?) ON CONFLICT(chat,id) DO NOTHING")
            .bind::<Text,_>(j).bind::<Text,_>(id).bind::<Text,_>(creator).bind::<Text,_>(question).bind::<Text,_>(serde_json::to_string(options)?).bind::<Binary,_>(secret).execute(&mut *c)?;Ok(())
    }
    fn save_vote(&self,j:&str,id:&str,event:&str,voter:&str,ts:i64,payload:&[u8],iv:&[u8])->Result<()>{
        ensure!(payload.len()<=4096&&payload.len()>=16&&iv.len()==12,"invalid encrypted vote");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO poll_votes(chat,poll_id,event_id,voter,ts,payload,iv) VALUES(?,?,?,?,?,?,?) ON CONFLICT(chat,poll_id,event_id) DO NOTHING")
            .bind::<Text,_>(j).bind::<Text,_>(id).bind::<Text,_>(event).bind::<Text,_>(voter).bind::<BigInt,_>(ts).bind::<Binary,_>(payload).bind::<Binary,_>(iv).execute(&mut *c)?;Ok(())
    }
    pub fn capture_poll(&self,msg:&wa::Message,j:&str,id:&str,sender:&str,ts:i64)->Result<()>{
        let b=msg.get_base_message();
        if let Some(p)=b.poll_creation_message.as_option().or_else(||b.poll_creation_message_v3.as_option()){
            if let Some(secret)=b.message_context_info.as_option().and_then(|m|m.message_secret.as_deref()){
                let options=p.options.iter().filter_map(|x|x.option_name.clone()).collect::<Vec<_>>();
                self.save_poll(j,id,sender,p.name.as_deref().unwrap_or(""),&options,secret)?;
            }
        }
        if let Some(v)=b.poll_update_message.as_option(){
            if let (Some(key),Some(enc))=(v.poll_creation_message_key.as_option(),v.vote.as_option()){
                if let (Some(target),Some(payload),Some(iv))=(key.id.as_deref(),enc.enc_payload.as_deref(),enc.enc_iv.as_deref()){
                    if !target.is_empty(){self.save_vote(j,target,id,sender,ts,payload,iv)?;}
                }
            }
        }
        Ok(())
    }
    fn poll(&self,j:&str,id:&str)->Result<(Poll,Vec<Vote>)>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let p=sql_query("SELECT creator,question,options,secret FROM polls WHERE chat=? AND id=?").bind::<Text,_>(j).bind::<Text,_>(id).get_result::<Poll>(&mut *c)?;
        let rows=sql_query("SELECT voter,payload,iv FROM poll_votes WHERE chat=? AND poll_id=? ORDER BY ts,event_id LIMIT 10001").bind::<Text,_>(j).bind::<Text,_>(id).load::<Vote>(&mut *c)?;
        ensure!(rows.len()<=10000,"vote limit exceeded");Ok((p,rows))
    }
    pub fn read_evidence(&self,j:&str,read:bool,ts:i64,last_id:&str,range_ms:i64)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO read_ranges(chat,read,evidence_ms,last_message_id,range_ms) VALUES(?,?,?,?,?) ON CONFLICT(chat) DO UPDATE SET read=excluded.read,evidence_ms=excluded.evidence_ms,last_message_id=excluded.last_message_id,range_ms=excluded.range_ms WHERE excluded.evidence_ms>=read_ranges.evidence_ms")
            .bind::<Text,_>(j).bind::<Integer,_>(i32::from(read)).bind::<BigInt,_>(ts).bind::<Text,_>(last_id).bind::<BigInt,_>(range_ms).execute(&mut *c)?;Ok(())
    }
    pub fn read_state(&self,j:&str)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        read_state(&mut c,j)
    }
}
pub(crate) fn read_state(c:&mut diesel::SqliteConnection,j:&str)->Result<Value>{
    let r=sql_query("SELECT read,evidence_ms,last_message_id,range_ms FROM read_ranges WHERE chat=?").bind::<Text,_>(j).load::<ReadState>(c)?;
    #[derive(QueryableByName)]struct Latest{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=BigInt)]ms:i64}
    let latest=sql_query("SELECT id,CAST(timestamp AS INTEGER) AS ms FROM messages WHERE chat=? ORDER BY CAST(timestamp AS INTEGER) DESC,own DESC,rowid DESC LIMIT 1").bind::<Text,_>(j).load::<Latest>(c)?;
    if let Some(v)=r.first(){
        // Timestamp-only ranges do not prove which same-second message was covered.
        let covers=latest.first().is_some_and(|m|!v.last_message_id.is_empty()&&m.id==v.last_message_id&&v.range_ms>=m.ms&&v.evidence_ms>=m.ms);
        return Ok(json!({"state":if covers{if v.read!=0{"read"}else{"unread"}}else{"unknown"},"last_observed_state":if v.read!=0{"read"}else{"unread"},"evidence_ms":v.evidence_ms,"source":"app_state_mutation","covers_latest_message":covers,"message_id":v.last_message_id}))
    }
    Ok(json!({"state":"unknown","covers_latest_message":false}))
}

enum Action{History(Jid,String,bool,i64,i32),Newsletter(String,Option<Jid>,String,String)}
fn parse(s:&App,n:&str,a:&Value)->Result<Action>{
    match n{
        "extended_request_history"=>{
            let j=jid(a,"chat_jid")?;let id=arg(a,"oldest_msg_id",256)?.to_owned();let ms=a["oldest_msg_timestamp"].as_i64().context("timestamp required")?;
            let own=a["oldest_msg_from_me"].as_bool().unwrap_or(false);let count=a["count"].as_i64().unwrap_or(50);ensure!((1..=50).contains(&count)&&ms>0,"invalid history request");
            let ctx=s.store.context(&id,Some(&j.to_string()),1,0)?;
            ensure!(ctx["before"].as_array().is_some_and(Vec::is_empty)&&ctx["message"]["is_from_me"]==own,"not oldest known message");
            let ts=ctx["message"]["timestamp"].as_str().context("timestamp missing")?;
            ensure!(chrono::DateTime::parse_from_rfc3339(ts)?.timestamp_millis()==ms,"anchor timestamp mismatch");
            Ok(Action::History(j,id,own,ms,count as i32))
        }
        "extended_manage_newsletter"=>{
            let op=arg(a,"action",16)?.to_owned();ensure!(["follow","unfollow","create"].contains(&op.as_str()),"invalid newsletter action");
            let j=if op=="create"{None}else{let v=arg(a,"jid",128)?;ensure!(v.ends_with("@newsletter")&&v.split('@').next().is_some_and(|x|!x.is_empty()&&x.bytes().all(|b|b.is_ascii_digit())),"invalid newsletter JID");Some(v.parse::<Jid>().map_err(|_|anyhow::anyhow!("invalid newsletter JID"))?)};
            let name=if op=="create"{arg(a,"name",256)?.to_owned()}else{String::new()};
            let desc=a["description"].as_str().unwrap_or("");ensure!(desc.len()<=2000,"description limit");
            Ok(Action::Newsletter(op,j,name,desc.to_owned()))
        }
        _=>bail!("unsupported protocol operation")
    }
}
async fn execute(s:&App,a:Action)->Result<Value>{
    match a{
        Action::History(j,id,own,ms,n)=>{let r=s.client.fetch_message_history(&j,&id,own,ms,n).await?;Ok(json!({"state":"accepted","message_id":r,"sync_complete":false}))}
        Action::Newsletter(op,j,name,desc)=>{
            if op=="create"{let r=s.client.newsletter().create(&name,Some(&desc)).await?;Ok(json!({"state":"accepted","jid":r.jid.to_string(),"name":r.name}))}
            else if op=="follow"{let r=s.client.newsletter().join(j.as_ref().unwrap()).await?;Ok(json!({"state":"accepted","jid":r.jid.to_string(),"name":r.name}))}
            else{s.client.newsletter().leave(j.as_ref().unwrap()).await?;Ok(json!({"state":"accepted","jid":j.unwrap().to_string()}))}
        }
    }
}
pub async fn invoke(s:Arc<App>,n:&str,a:Value)->Result<Value>{
    match n{
        "poll_results"=>{
            let j=jid(&a,"chat_jid")?;let id=arg(&a,"message_id",256)?;
            let (p,v)=s.store.poll(&j.to_string(),id)?;
            let options:Vec<String>=serde_json::from_str(&p.options)?;
            let creator:Jid=p.creator.parse().map_err(|_|anyhow::anyhow!("invalid creator"))?;
            let voters=v.iter().map(|x|x.voter.parse::<Jid>().map_err(|_|anyhow::anyhow!("invalid voter"))).collect::<Result<Vec<_>>>()?;
            let votes=v.iter().zip(&voters).map(|(x,j)|(j,PollVoteCiphertext{enc_payload:&x.payload,enc_iv:&x.iv})).collect::<Vec<_>>();
            let rows=s.client.polls().aggregate_votes(&options,&votes,&p.secret,id,&creator).await?;
            return Ok(json!({"chat_jid":j.to_string(),"message_id":id,"question":p.question,"results":rows.iter().map(|r|json!({"name":r.name,"votes":r.voters.len(),"voters":r.voters})).collect::<Vec<_>>(),"captured_vote_events":votes.len(),"history_complete":false}));
        }
        "whatsapp_privacy"=>{
            ensure!(s.connected.load(Ordering::Acquire),"not connected");let r=s.client.execute(whatsapp_rust::privacy_settings::PrivacySettingsSpec::new()).await?;
            return Ok(json!({"settings":r.settings.iter().map(|x|json!({"category":x.category.as_str(),"value":x.value.as_str()})).collect::<Vec<_>>(),"live_verified":true,"writes":false}));
        }
        "extended_get_profile_picture"=>{
            ensure!(s.connected.load(Ordering::Acquire),"not connected");let j=jid(&a,"jid")?;
            let target=if j.to_string().ends_with("@g.us"){ProfilePictureTarget::Group(&j)}else{ProfilePictureTarget::Contact(&j)};
            let typ=if a["preview"]==true{ProfilePictureType::Preview}else{ProfilePictureType::Full};
            let r=s.client.pictures().lookup(ProfilePictureRequest::new(target,typ)).await?;
            return Ok(match r{ProfilePictureLookup::Found(p)=>json!({"has_picture":true,"url":p.url,"id":p.id,"direct_path":p.direct_path,"type":if a["preview"]==true{"preview"}else{"image"}}),ProfilePictureLookup::NotAuthorized=>json!({"has_picture":null,"status":"not_authorized"}),ProfilePictureLookup::NotFound=>json!({"has_picture":false,"status":"not_found"}),_=>json!({"has_picture":null,"status":"unknown"})});
        }
        "refresh_read_state"=>{
            ensure!(s.connected.load(Ordering::Acquire),"not connected");
            let r=s.client.resync_app_state([WAPatchName::RegularLow],AppStateResyncMode::Snapshot).await?;
            return Ok(json!({"synced":r.synced.iter().map(|x|x.as_str()).collect::<Vec<_>>(),"fatal":r.fatal.len(),"retryable":r.retryable.len(),"marks_messages_read":false,"history_complete":false,"read_state":"timestamped_evidence_only"}));
        }
        _=>{}
    }
    let id=arg(&a,"request_id",128)?.to_owned();ensure!(valid_id(&id),"invalid request id");let action=parse(&s,n,&a)?;
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    let fp=crate::store::fingerprint(n,&a);
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    let task=tokio::spawn(async move{
        if allow_write(&s).is_err(){s.store.finish(&id,"blocked_before_dispatch","")?;bail!("writes paused")}
        match tokio::time::timeout(Duration::from_secs(30),execute(&s,action)).await{
            Ok(Ok(v))=>{s.store.finish(&id,"accepted",v["message_id"].as_str().or_else(||v["jid"].as_str()).unwrap_or(""))?;Ok(v)}
            _=>{s.store.finish(&id,"unknown_no_retry","")?;Ok(json!({"state":"unknown_no_retry","retry_unknown":false}))}
        }
    });task.await?
}
