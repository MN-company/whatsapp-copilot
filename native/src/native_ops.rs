//! Native WhatsApp actions. Journal before dispatch; errors do not imply non-delivery.
use super::{App,normalize_recipient,allow_write,valid_id};
use anyhow::{Result,Context,ensure,bail};
use serde_json::{Value,json};
use std::{sync::{Arc,atomic::Ordering},time::Duration};
use whatsapp_rust::prelude::*;
use diesel::{RunQueryDsl,sql_query,QueryableByName};
use whatsapp_rust::wacore_binary::JidExt;
use diesel::sql_types::{BigInt,Text,Integer,Nullable};
use crate::store::Store;
fn string<'a>(a:&'a Value,k:&str)->Result<&'a str>{a[k].as_str().context("missing string")}
fn bounded<'a>(a:&'a Value,k:&str,max:usize)->Result<&'a str>{let v=string(a,k)?;ensure!(v.len()<=max,"too long");Ok(v)}
fn jid(a:&Value,k:&str)->Result<Jid>{normalize_recipient(bounded(a,k,128)?).map_err(|_|anyhow::anyhow!("invalid JID"))?.parse().map_err(|_|anyhow::anyhow!("invalid JID"))}
fn group(a:&Value,k:&str)->Result<Jid>{let j=jid(a,k)?;ensure!(j.to_string().ends_with("@g.us"),"group required");Ok(j)}
fn person(a:&Value,k:&str)->Result<Jid>{let j=jid(a,k)?;ensure!(!j.to_string().ends_with("@g.us"),"person required");Ok(j)}
fn choice<'a>(a:&'a Value,k:&str,values:&[&str])->Result<&'a str>{let v=string(a,k)?;ensure!(values.contains(&v),"invalid choice");Ok(v)}
fn online(s:&App)->Result<()>{ensure!(s.connected.load(Ordering::Acquire),"not connected");Ok(())}
pub fn handles(n:&str)->bool{matches!(n,"typing_indicator"|"profile_about_update"|"chat_settings_update"|"extended_set_presence"|"extended_subscribe_presence"|"extended_get_blocklist"|"extended_manage_blocklist"|"extended_get_group_info"|"extended_manage_group"|"extended_manage_nickname"|"extended_list_all_contacts"|"extended_get_direct_chat_by_contact"|"get_contact_chats"|"resolve_contact"|"extended_send_reaction"|"extended_edit_message"|"extended_delete_message"|"extended_mark_read"|"extended_create_poll"|"send_status"|"receive_status"|"call_result"|"voice_diagnostics"|"voice_preflight"|"system_diagnostics")}
pub fn plan_read(n:&str)->bool{matches!(n,"extended_get_blocklist"|"extended_get_group_info"|"extended_list_all_contacts"|"extended_get_direct_chat_by_contact"|"get_contact_chats"|"resolve_contact"|"send_status"|"receive_status"|"call_result"|"voice_diagnostics"|"system_diagnostics")}
#[derive(QueryableByName)]struct Contact{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=Nullable<Text>)]nickname:Option<String>}
impl Store{
    pub(crate) fn contacts(&self,q:Option<&str>,limit:i32)->Result<Vec<Value>>{
        let saved=self.records("contact",q,None,limit.clamp(1,101))?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("WITH ids AS (SELECT sender AS jid FROM messages WHERE own=0 UNION SELECT chat AS jid FROM messages UNION SELECT jid FROM chat_names UNION SELECT jid FROM nicknames UNION SELECT jid FROM saved_contacts) SELECT i.jid,COALESCE(b.name,n.name,i.jid) AS name,k.nickname FROM ids i LEFT JOIN chat_names n ON n.jid=i.jid LEFT JOIN nicknames k ON k.jid=i.jid LEFT JOIN saved_contacts b ON b.jid=i.jid WHERE (i.jid LIKE '%@s.whatsapp.net' OR i.jid LIKE '%@lid') AND (? IS NULL OR instr(lower(i.jid),lower(?))>0 OR instr(lower(COALESCE(b.name,n.name)),lower(?))>0 OR instr(lower(k.nickname),lower(?))>0) ORDER BY lower(COALESCE(k.nickname,b.name,n.name,i.jid)),i.jid LIMIT ?")
            .bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Integer,_>(limit.clamp(1,101)).load::<Contact>(&mut *c)?;
        let mut results=rows.into_iter().map(|x|json!({"jid":x.jid,"name":x.name,"nickname":x.nickname,"source":"local_observed"})).collect::<Vec<_>>();
        for row in saved{
            let data=&row["data"];let Some(jid)=data["chat_jid"].as_str()else{continue};
            if !jid.ends_with("@s.whatsapp.net")&&!jid.ends_with("@lid"){continue}
            let Some(name)=data["name"].as_str()else{continue};
            let matches=q.is_none_or(|q|{let q=q.to_lowercase();jid.contains(&q)||name.to_lowercase().contains(&q)||data["aliases"].as_array().is_some_and(|xs|xs.iter().any(|x|x.as_str().is_some_and(|s|s.to_lowercase().contains(&q))))});
            if !matches{continue}
            let item=json!({"jid":jid,"name":name,"nickname":null,"aliases":data["aliases"],"source":"owner_record"});
            if let Some(i)=results.iter().position(|v|v["jid"]==jid){results[i]=item;}else{results.push(item);}
        }
        results.sort_by_key(|r|r["name"].as_str().unwrap_or("").to_lowercase());results.truncate(limit.clamp(1,101) as usize);Ok(results)
    }
    fn contact_chats(&self,j:&str,alias:&str,limit:i64,page:i64)->Result<Vec<Value>>{
        ensure!((0..=1000).contains(&page),"invalid page");
        #[derive(QueryableByName)]struct Chat{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=BigInt)]last_ms:i64}
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT m.chat AS jid,COALESCE(n.name,m.chat) AS name,MAX(CAST(m.timestamp AS INTEGER)) AS last_ms FROM messages m LEFT JOIN chat_names n ON n.jid=m.chat WHERE m.chat IN (?,?) OR (m.chat LIKE '%@g.us' AND m.sender IN (?,?)) GROUP BY m.chat ORDER BY last_ms DESC LIMIT ? OFFSET ?").bind::<Text,_>(j).bind::<Text,_>(alias).bind::<Text,_>(j).bind::<Text,_>(alias).bind::<BigInt,_>(limit).bind::<BigInt,_>(page*limit).load::<Chat>(&mut *c)?;
        Ok(rows.into_iter().map(|r|json!({"jid":r.jid,"name":r.name,"last_observed_ms":r.last_ms})).collect())
    }
    fn nickname(&self,action:&str,jid:Option<&str>,name:Option<&str>)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        if action=="set"{sql_query("INSERT INTO nicknames(jid,nickname) VALUES(?,?) ON CONFLICT(jid) DO UPDATE SET nickname=excluded.nickname").bind::<Text,_>(jid.context("jid required")?).bind::<Text,_>(name.context("nickname required")?).execute(&mut *c)?;}
        if action=="remove"{sql_query("DELETE FROM nicknames WHERE jid=?").bind::<Text,_>(jid.context("jid required")?).execute(&mut *c)?;}
        let rows=sql_query("SELECT jid,jid AS name,nickname FROM nicknames WHERE (? IS NULL OR jid=?) ORDER BY jid LIMIT 100").bind::<Nullable<Text>,_>(jid).bind::<Nullable<Text>,_>(jid).load::<Contact>(&mut *c)?;
        Ok(json!({"nicknames":rows.into_iter().map(|x|json!({"jid":x.jid,"nickname":x.nickname})).collect::<Vec<_>>(),"scope":"copilot_local","action":action}))
    }
}
// Read the authoritative WhatsApp library's PN/LID cache and verify the reverse
// mapping. Never infer identity from display name or numeric similarity.
async fn verified_identity(s:&App,j:&str)->Option<(String,String)>{
 let input:Jid=j.parse().ok()?;
 let entry=s.client.get_lid_pn_entry(&input).await.ok()??;
 let phone=format!("{}@s.whatsapp.net",entry.phone_number);let lid=format!("{}@lid",entry.lid);
 let p:Jid=phone.parse().ok()?;let l:Jid=lid.parse().ok()?;
 if j!=phone&&j!=lid{return None}
 let by_p=s.client.get_lid_pn_entry(&p).await.ok()??;let by_l=s.client.get_lid_pn_entry(&l).await.ok()??;
 if by_p.lid!=entry.lid||by_p.phone_number!=entry.phone_number||by_l.lid!=entry.lid||by_l.phone_number!=entry.phone_number{return None}
 Some((phone,lid))
}
enum Action {
    Typing(Jid,bool),About(String),Presence(bool),Subscribe(Jid),Block(Jid,bool),
    Pin(Jid,bool),Archive(Jid,bool),Mute(Jid,Option<i64>),Ephemeral(Jid,u32),
    React(Jid,wa::MessageKey,String),Group(Jid,String,Vec<Jid>),CreateGroup(String,Option<String>,Vec<Jid>),UpdateGroup(Jid,Option<String>,Option<String>),
    Nick(String,String,Option<String>),
    Edit(Jid,String,String),Revoke(Jid,String,Option<Jid>),Receipt(Jid,Option<Jid>,Vec<String>,bool),Poll(Jid,String,Vec<String>,u32),
}
fn parse(st:&Store,n:&str,a:&Value)->Result<Action>{
    Ok(match n{
        "typing_indicator"=>Action::Typing(jid(a,"chat_jid")?,choice(a,"state",&["typing","paused"])?=="typing"),
        "profile_about_update"=>{let v=string(a,"text")?;ensure!(v.chars().count()<=139&&v.len()<=556,"about too long");Action::About(v.into())},
        "extended_set_presence"=>Action::Presence(choice(a,"presence",&["available","unavailable"])?=="available"),
        "extended_subscribe_presence"=>Action::Subscribe(person(a,"jid")?),
        "extended_manage_blocklist"=>Action::Block(person(a,"jid")?,choice(a,"action",&["block","unblock"])?=="block"),
        "chat_settings_update"=>{
            let j=jid(a,"chat_jid")?;let action=choice(a,"action",&["pin","archive","mute","disappearing"])?;
            if action=="disappearing"{
                ensure!(j.is_group()||j.is_pn()||j.is_lid(),"unsupported chat");
                let seconds=match string(a,"duration")?{"off"=>0,"24h"=>86400,"7d"=>604800,"90d"=>7776000,_=>bail!("invalid duration")};
                Action::Ephemeral(j,seconds)
            }else{
                let enabled=a["enabled"].as_bool().context("enabled required")?;
                match action{"pin"=>Action::Pin(j,enabled),"archive"=>Action::Archive(j,enabled),"mute"=>{
                    let until=if !enabled{None}else{Some(match a["duration"].as_str().unwrap_or("forever"){"forever"=>0,"15m"=>900_000,"1h"=>3_600_000,"8h"=>28_800_000,"1w"=>604_800_000,_=>bail!("invalid mute duration")})};
                    Action::Mute(j,until)
                },_=>unreachable!()}
            }
        }
        "extended_send_reaction"=>{
            let j=jid(a,"chat_jid")?;let chat=j.to_string();let id=bounded(a,"message_id",256)?;
            let ctx=st.context(id,Some(&chat),0,0)?;let m=&ctx["message"];
            let own=m["is_from_me"].as_bool().context("unknown sender")?;
            let group=chat.ends_with("@g.us");
            let mut key=wa::MessageKey::default();key.id=Some(id.into());key.remote_jid=Some(chat);key.from_me=Some(own);
            if group{let sender=string(m,"sender")?;let participant:Jid=sender.parse().map_err(|_|anyhow::anyhow!("unknown original group sender"))?;ensure!(participant.is_pn()||participant.is_lid(),"invalid original sender");key.participant=Some(participant.to_string());}
            Action::React(j,key,bounded(a,"emoji",64)?.into())
        }
        "extended_edit_message"|"extended_delete_message"=>{
            let j=jid(a,"chat_jid")?;let chat=j.to_string();let id=bounded(a,"message_id",256)?.to_owned();
            let ctx=st.context(&id,Some(&chat),0,0)?;let m=&ctx["message"];
            let own=m["is_from_me"].as_bool().context("missing author")?;
            if n=="extended_edit_message"{ensure!(own,"cannot edit another author's message");let v=bounded(a,"new_content",5000)?;ensure!(!v.trim().is_empty(),"empty text");Action::Edit(j,id,v.into())}
            else if own{ensure!(a["sender_jid"].is_null(),"sender override not needed");Action::Revoke(j,id,None)}
            else{ensure!(chat.ends_with("@g.us"),"cannot revoke another user's direct message");let sender=person(m,"sender")?;if !a["sender_jid"].is_null(){ensure!(person(a,"sender_jid")?==sender,"sender mismatch");}Action::Revoke(j,id,Some(sender))}
        }
        "extended_mark_read"=>{
            let j=jid(a,"chat_jid")?;let chat=j.to_string();let ids=a["message_ids"].as_array().context("missing ids")?;ensure!((1..=50).contains(&ids.len()),"invalid batch");
            let mut out=Vec::new();let mut sender:Option<Jid>=None;
            for x in ids{let id=x.as_str().context("invalid id")?;ensure!(!id.is_empty()&&id.len()<=256,"invalid id");
                let ctx=st.context(id,Some(&chat),0,0)?;let m=&ctx["message"];ensure!(m["is_from_me"]==false,"receipt requires incoming message");
                let author=person(m,"sender")?;if let Some(prev)=&sender{ensure!(prev==&author,"mixed sender batch");}else{sender=Some(author);}out.push(id.to_owned());
            }
            if !a["sender_jid"].is_null(){ensure!(Some(person(a,"sender_jid")?)==sender,"sender mismatch");}
            let played=match a["receipt_type"].as_str().unwrap_or("read"){"read"=>false,"played"=>true,_=>bail!("unsupported receipt type")};
            Action::Receipt(j,if chat.ends_with("@g.us"){sender}else{None},out,played)
        }
        "extended_create_poll"=>{
            let j=jid(a,"chat_jid")?;let title=bounded(a,"question",512)?.to_owned();ensure!(!title.trim().is_empty(),"empty question");
            let rows=a["options"].as_array().context("missing options")?;ensure!((2..=12).contains(&rows.len()),"invalid option count");
            let mut seen=std::collections::HashSet::new();let mut options=Vec::new();
            for x in rows{let v=x.as_str().context("invalid option")?;ensure!(!v.trim().is_empty()&&v.len()<=256&&seen.insert(v),"invalid or duplicate option");options.push(v.to_owned());}
            let count=if a["multi_select"].as_bool().unwrap_or(false){options.len() as u32}else{1};Action::Poll(j,title,options,count)
        }
        "extended_manage_group"=>{
            let op=choice(a,"action",&["create","update","add_members","remove_members","promote_admin","demote_admin","leave"])?;
            let mut peers=Vec::new();
            if !matches!(op,"leave"|"update"){
                if let Some(p)=a["participants"].as_array(){ensure!(p.len()<=32,"participant limit");for v in p{peers.push(person(&json!({"p":v}),"p")?);}}
                if a["participant"].is_string(){peers.push(person(a,"participant")?);}
                ensure!(!peers.is_empty()&&peers.len()<=32,"participant required");
            }
            match op{
                "create"=>Action::CreateGroup(bounded(a,"name",256)?.into(),a["topic"].as_str().map(str::to_owned),peers),
                "update"=>{let name=a["name"].as_str().map(str::to_owned);let topic=a["topic"].as_str().map(str::to_owned);ensure!(name.is_some()||topic.is_some(),"update fields required");Action::UpdateGroup(group(a,"group_jid")?,name,topic)}
                _=>Action::Group(group(a,"group_jid")?,op.into(),peers)
            }
        }
        "extended_manage_nickname"=>{
            let op=choice(a,"action",&["set","remove"])?;let j=person(a,"jid")?.to_string();
            let name=if op=="set"{let v=bounded(a,"nickname",128)?;ensure!(!v.trim().is_empty(),"empty nickname");Some(v.into())}else{None};
            Action::Nick(op.into(),j,name)
        }
        _=>bail!("unsupported native action")
    })
}
async fn execute(s:&App,a:Action)->Result<Value>{
    let c=&s.client;
    match a{
        Action::Typing(j,true)=>c.chatstate().send_composing(&j).await?,
        Action::Typing(j,false)=>c.chatstate().send_paused(&j).await?,
        Action::About(v)=>c.profile().set_status_text(&v).await?,
        Action::Presence(true)=>c.presence().set_available().await?,
        Action::Presence(false)=>c.presence().set_unavailable().await?,
        Action::Subscribe(j)=>c.presence().subscribe(j).await?,
        Action::Block(j,true)=>c.blocking().block(&j).await?,
        Action::Block(j,false)=>c.blocking().unblock(&j).await?,
        Action::Pin(j,true)=>c.chat_actions().pin_chat(&j).await?,
        Action::Pin(j,false)=>c.chat_actions().unpin_chat(&j).await?,
        Action::Archive(j,true)=>c.chat_actions().archive_chat(&j,None).await?,
        Action::Archive(j,false)=>c.chat_actions().unarchive_chat(&j,None).await?,
        Action::Mute(j,None)=>c.chat_actions().unmute_chat(&j).await?,
        Action::Mute(j,Some(0))=>c.chat_actions().mute_chat(&j).await?,
        Action::Mute(j,Some(ms))=>c.chat_actions().mute_chat_until(&j,chrono::Utc::now().timestamp_millis()+ms).await?,
        Action::Ephemeral(j,seconds)=>{if j.is_group(){c.groups().set_ephemeral(j,seconds).await?;}else{let r=c.set_chat_disappearing_timer(j,seconds).await?;return Ok(json!({"state":"accepted","message_id":r.message_id.to_string(),"delivery_verified":false}));}},
        Action::React(j,k,emoji)=>{let r=c.send_reaction_raw(j,k,&emoji).await?;return Ok(json!({"state":"accepted","message_id":r.message_id.to_string(),"delivery_verified":false}));}
        Action::CreateGroup(name,topic,peers)=>{
            let subject=whatsapp_rust::GroupSubject::new(name.clone())?;
            let mut opts=whatsapp_rust::GroupCreateOptions::new(subject.as_str().to_owned()).with_participants(peers.into_iter().map(whatsapp_rust::GroupParticipantOptions::new).collect());
            opts.description=topic.map(whatsapp_rust::GroupDescription::new).transpose()?;
            let r=c.groups().create_group(opts).await?;
            return Ok(json!({"state":"accepted","group_jid":r.metadata.id.to_string(),"message_id":r.metadata.id.to_string(),"name":r.metadata.subject}));
        }
        Action::UpdateGroup(j,name,topic)=>{
            let name=name.map(whatsapp_rust::GroupSubject::new).transpose()?;
            let topic=topic.map(|t|if t.is_empty(){Ok(None)}else{whatsapp_rust::GroupDescription::new(t).map(Some)}).transpose()?;
            if let Some(name)=name{c.groups().set_subject(j.clone(),name).await?;}
            if let Some(topic)=topic{c.groups().set_description(j.clone(),topic,whatsapp_rust::PreviousDescription::Resolve).await?;}
            return Ok(json!({"state":"accepted","group_jid":j.to_string(),"metadata_verified":false}));
        }
        Action::Group(j,op,peers)=>{
            if op=="leave"{c.groups().leave(j).await?;}else{
                let rows=match op.as_str(){
                    "add_members"=>c.groups().add_participants(j,&peers).await?,
                    "remove_members"=>c.groups().remove_participants(j,&peers).await?,
                    "promote_admin"=>c.groups().promote_participants(j,&peers).await?,
                    "demote_admin"=>c.groups().demote_participants(j,&peers).await?,
                    _=>bail!("unsupported group action")};
                return Ok(json!({"state":"response_received","participant_response_count":rows.len(),"membership_verified":false}));
            }
        }
        Action::Edit(j,id,v)=>{let r=c.edit_message_raw(j,id,wa::Message::text(&v),EditOptions::default()).await?;return Ok(json!({"state":"accepted","message_id":r.message_id.to_string(),"delivery_verified":false}));}
        Action::Revoke(j,id,sender)=>{let kind=match sender{Some(original_sender)=>whatsapp_rust::send::RevokeType::Admin{original_sender},None=>whatsapp_rust::send::RevokeType::Sender};let r=c.revoke_message_raw(j,id,kind).await?;return Ok(json!({"state":"accepted","message_id":r.message_id.to_string(),"delivery_verified":false}));}
        Action::Receipt(j,sender,ids,played)=>{let ids=ids.iter().map(String::as_str).collect::<Vec<_>>();if played{c.mark_as_played(&j,sender.as_ref(),&ids).await?;}else{c.mark_as_read(&j,sender.as_ref(),&ids).await?;}}
        Action::Poll(j,title,options,count)=>{let chat=j.to_string();let r=c.polls().create(j,&title,&options,count).await?;let id=r.send_result().message_id.to_string();let persisted=s.store.save_poll(&chat,&id,&r.creator().to_string(),&title,&options,r.secret().as_bytes()).is_ok();return Ok(json!({"state":"accepted","message_id":id,"delivery_verified":false,"poll_metadata_persisted":persisted}));}
        Action::Nick(op,j,v)=>return s.store.nickname(&op,Some(&j),v.as_deref())
    };
    Ok(json!({"state":"accepted","delivery_verified":false}))
}
pub async fn invoke(s:Arc<App>,n:&str,a:Value)->Result<Value>{
    match n{
        "send_status"=>{let id=bounded(&a,"request_id",128)?;let op=s.store.dispatch(id)?;let receipts=op.as_ref().map(|d|s.store.receipts(&d.remote_id)).transpose()?.unwrap_or(json!([]));return Ok(json!({"operation":op,"receipts":receipts,"retry_unknown":false}));}
        "receive_status"=>{let (messages,chats)=s.store.counts()?;return Ok(json!({"connected":s.connected.load(Ordering::Acquire),"messages":messages,"chats":chats,"ingest_errors":s.ingest_errors.load(Ordering::Relaxed),"history_complete":false}));}
        "call_result"=>{let id=bounded(&a,"call_id",256)?;let rows=s.store.calls(Some(id),1)?;let proposals=s.store.call_proposals(id)?;let t=s.store.transcript(id)?;return Ok(json!({"call":rows.first(),"proposals":proposals,"transcript":t["segments"],"summary":t["summary"],"transcript_available":t["segments"].as_array().is_some_and(|a|!a.is_empty()),"summary_available":t["summary"].is_object(),"transcription_unverified":true,"bridge_metrics":s.store.dash_setting(&format!("voice_stats:{id}"))?,"media_verified":rows.first().is_some_and(|c|c.media_connected!=0)}));}
        "voice_diagnostics"|"voice_preflight"=>{
            let connected=s.connected.load(Ordering::Acquire);
            let configured=std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1")&&std::env::var_os("GEMINI_API_KEY").is_some();
            let paused=s.store.pause()?||!s.writes;
            let probe=if n=="voice_preflight"&&configured{
                s.store.provider_reserve("voice_probe",1)?;
                let p=super::gemini::preflight(&s.store.voice_config()?).await;
                if p["status"]!="probe_running"{s.store.dash_save("voice_probe",&p)?;}p
            }else{s.store.dash_setting("voice_probe")?};
            let fresh=probe["at"].as_i64().is_some_and(|t|chrono::Utc::now().timestamp()-t<86400);
            return Ok(json!({"connected":connected,"single_session":true,"gemini_configured":configured,"outbound_paused":paused,"local_preconditions_met":connected&&configured&&!paused,"provider_verified":fresh&&probe["ok"]==true,"synthetic_probe":probe,"live_call_verified":false,"calls_started":0}));
        }
        "system_diagnostics"=>{let (messages,chats)=s.store.counts()?;return Ok(json!({"backend":"rust","connected":s.connected.load(Ordering::Acquire),"message_count":messages,"chat_count":chats,"ingest_errors":s.ingest_errors.load(Ordering::Relaxed),"history_complete":false,"production_ready":false,"provider_usage":s.store.provider_usage()?,"memory":s.store.memory_status()?,"autopilot":super::autopilot::status()}));}
        "extended_get_blocklist"=>{online(&s)?;let rows=s.client.blocking().get_blocklist().await?;return Ok(json!({"blocked":rows.iter().map(|r|json!({"jid":r.jid.to_string(),"timestamp":r.timestamp})).collect::<Vec<_>>()}));}
        "extended_get_group_info"=>{
            online(&s)?;let j=group(&a,"group_jid")?;let g=s.client.groups().fetch_metadata(&j).await?;
            return Ok(json!({"jid":g.id.to_string(),"name":g.subject,"description":g.description,"participants":g.participants.iter().map(|p|json!({"jid":p.jid.to_string(),"phone_number":p.phone_number.as_ref().map(ToString::to_string),"is_admin":p.is_admin(),"is_super_admin":p.is_super_admin()})).collect::<Vec<_>>() }));
        }
        "extended_list_all_contacts"|"resolve_contact"=>{
            let limit=a["limit"].as_i64().unwrap_or(if n=="resolve_contact"{20}else{100});ensure!((1..=100).contains(&limit),"invalid limit");
            let query=if n=="resolve_contact"{Some(bounded(&a,"query",128)?)}else{None};
            let mut rows=s.store.contacts(query,limit as i32+1)?;let more=rows.len()>limit as usize;rows.truncate(limit as usize);
            if n=="resolve_contact"{
                let mut unique:Vec<Value>=Vec::new();
                for batch in rows.chunks(4){
                    let found=futures_util::future::join_all(batch.iter().map(|r|async{let mut r=r.clone();let pair=if let Some(j)=r["jid"].as_str(){verified_identity(&s,j).await}else{None};if let Some((p,l))=pair{r["verified_identities"]=json!([p,l]);r["identity_verified"]=json!(true);}else{r["identity_verified"]=json!(false);}r})).await;
                    for row in found{
                        if row["identity_verified"]==true&&unique.iter().any(|r|r["verified_identities"]==row["verified_identities"]){continue}
                        unique.push(row);
                    }
                }
                rows=unique;
            }
            let verified=rows.len()==1&&rows[0]["identity_verified"]==true&&!more;
            return Ok(json!({"contacts":rows,"ambiguous":n=="resolve_contact"&&(more||rows.len()!=1),"has_more":more,"history_complete":false,"identity_verified":verified}));
        }
        "extended_get_direct_chat_by_contact"|"get_contact_chats"=>{
            let j=person(&a,if n=="get_contact_chats"{"jid"}else{"phone_number"})?.to_string();
            let page=a["page"].as_i64().unwrap_or(0);ensure!(page>=0,"invalid page");
            if n=="get_contact_chats"{
                let limit=a["limit"].as_i64().unwrap_or(20).clamp(1,100);
                let pair=verified_identity(&s,&j).await;
                let alias=pair.as_ref().map(|(p,l)|if p==&j{l.as_str()}else{p.as_str()}).unwrap_or(&j);
                let rows=s.store.contact_chats(&j,alias,limit,page)?;
                return Ok(json!({"chats":rows,"verified_identities":pair.as_ref().map(|(p,l)|vec![p,l]),"scope":"observed_direct_and_group_participation","current_membership_verified":false,"history_complete":false}));
            }
            let rows=if page>0{json!([])}else{s.store.chats(serde_json::from_value(json!({"limit":1}))?,Some(&j))?};
            return Ok(json!({"chats":rows,"scope":"exact_direct_chat","history_complete":false}));
        }
        "extended_manage_nickname" if matches!(a["action"].as_str(),Some("get"|"list"))=>{
            let op=string(&a,"action")?;let j=if op=="get"{Some(person(&a,"jid")?.to_string())}else{None};return s.store.nickname(op,j.as_deref(),None);
        }
        _=>{}
    }
    let id=bounded(&a,"request_id",128)?.to_owned();ensure!(valid_id(&id),"invalid request id");
    let action=parse(&s.store,n,&a)?;
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused or disconnected"))?;
    let fp=crate::store::fingerprint(n,&a);
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    // Never dispatch twice, even if caller disconnects during the network operation.
    let task=tokio::spawn(async move{
        if allow_write(&s).is_err(){s.store.finish(&id,"blocked_before_dispatch","")?;bail!("writes paused")}
        match tokio::time::timeout(Duration::from_secs(30),execute(&s,action)).await{
            Ok(Ok(v))=>{s.store.finish(&id,"accepted",v["message_id"].as_str().unwrap_or(""))?;Ok(v)}
            _=>{s.store.finish(&id,"unknown_no_retry","")?;Ok(json!({"state":"unknown_no_retry","request_id":id,"retry_unknown":false}))}
        }
    });
    task.await?
}

#[cfg(test)]mod mutation_fixture_tests{
    use super::*;
    use crate::store::Message;
    #[test]fn native_write_plans_without_network(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let jid="123@s.whatsapp.net";let group="123-456@g.us";
        for (chat,id,own,sender) in [(jid,"incoming",0,jid),(jid,"outgoing",1,"456@s.whatsapp.net"),(group,"group-own",1,"456@s.whatsapp.net")]{
            st.ingest(Message{chat:chat.into(),id:id.into(),sender:sender.into(),timestamp:"1796076000000".into(),own,text:"synthetic".into()}).unwrap();
        }
        let cases=[
            ("typing_indicator",json!({"chat_jid":jid,"state":"typing"})),
            ("profile_about_update",json!({"text":"fixture"})),
            ("extended_set_presence",json!({"presence":"available"})),
            ("extended_subscribe_presence",json!({"jid":jid})),
            ("extended_manage_blocklist",json!({"jid":jid,"action":"block"})),
            ("chat_settings_update",json!({"chat_jid":jid,"action":"disappearing","duration":"24h"})),
            ("chat_settings_update",json!({"chat_jid":group,"action":"disappearing","duration":"off"})),
            ("chat_settings_update",json!({"chat_jid":jid,"action":"pin","enabled":true})),
            ("extended_send_reaction",json!({"chat_jid":group,"message_id":"group-own","emoji":"👍"})),
            ("extended_edit_message",json!({"chat_jid":jid,"message_id":"outgoing","new_content":"edited fixture"})),
            ("extended_delete_message",json!({"chat_jid":jid,"message_id":"outgoing"})),
            ("extended_mark_read",json!({"chat_jid":jid,"message_ids":["incoming"]})),
            ("extended_create_poll",json!({"chat_jid":jid,"question":"fixture","options":["A","B"]})),
            ("extended_manage_group",json!({"action":"create","name":"fixture","participants":[jid]})),
            ("extended_manage_group",json!({"action":"update","group_jid":group,"name":"fixture"})),
            ("extended_manage_group",json!({"action":"add_members","group_jid":group,"participants":[jid]})),
            ("extended_manage_nickname",json!({"action":"set","jid":jid,"nickname":"fixture"}))
        ];
        for (name,args) in cases{assert!(parse(&st,name,&args).is_ok(),"valid fixture rejected: {name}");eprintln!("qualification_native_plan {name} ok");}
        assert!(parse(&st,"extended_edit_message",&json!({"chat_jid":jid,"message_id":"incoming","new_content":"x"})).is_err());
        assert!(parse(&st,"extended_delete_message",&json!({"chat_jid":jid,"message_id":"incoming"})).is_err());
        assert!(parse(&st,"extended_send_reaction",&json!({"chat_jid":jid,"message_id":"group-own","emoji":"👍"})).is_err());
        assert!(parse(&st,"extended_create_poll",&json!({"chat_jid":jid,"question":"fixture","options":["A","A"]})).is_err());
    }
}
