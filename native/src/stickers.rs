//! Owner-approved sticker library with semantic preview and exact-recipient manual dispatch.
use crate::{App,store::Store,semantic};
use anyhow::{Result,Context,ensure,bail};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection};
use diesel::sql_types::{Text,Binary,BigInt,Nullable};
use sha2::{Sha256,Digest};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use std::time::Duration;
const MAX_BYTES:usize=1024*1024;
const MAX_STICKERS:i64=100;
const MAX_LIBRARY:i64=32*1024*1024;
#[derive(QueryableByName)]struct Row{
    #[diesel(sql_type=Text)]id:String,
    #[diesel(sql_type=Text)]metadata:String,
    #[diesel(sql_type=Nullable<Binary>)]vector:Option<Vec<u8>>,
    #[diesel(sql_type=Text)]model:String,
    #[diesel(sql_type=BigInt)]updated_ms:i64,
}
#[derive(QueryableByName)]struct Bytes{#[diesel(sql_type=Binary)]data:Vec<u8>}
#[derive(QueryableByName)]struct Totals{#[diesel(sql_type=BigInt)]count:i64,#[diesel(sql_type=BigInt)]size:i64}
fn now()->i64{chrono::Utc::now().timestamp_millis()}
fn text<'a>(v:&'a Value,k:&str,max:usize)->Result<&'a str>{
    let x=v[k].as_str().context("missing sticker field")?;
    ensure!(!x.trim().is_empty()&&x.len()<=max,"invalid sticker field");Ok(x)
}
fn exact_jid(v:&str)->Result<String>{
    ensure!(v.ends_with("@s.whatsapp.net")||v.ends_with("@lid")||v.ends_with("@g.us"),"exact chat required");
    let j:whatsapp_rust::Jid=v.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;Ok(j.to_string())
}
fn metadata(data:&Value)->Result<Value>{
    ensure!(data["confirmed_by_user"]==true,"explicit owner approval required");
    let description=text(data,"description",1200)?;
    let tone=data["tone"].as_str().unwrap_or("");let avoid=data["avoid"].as_str().unwrap_or("");
    ensure!(tone.len()<=200&&avoid.len()<=500,"sticker metadata limit");
    let chats=data["allowed_chat_jids"].as_array().cloned().unwrap_or_default();
    ensure!(chats.len()<=50,"recipient limit");
    let mut ids=chats.iter().map(|x|exact_jid(x.as_str().context("chat required")?)).collect::<Result<Vec<_>>>()?;
    ids.sort();ids.dedup();
    Ok(json!({"description":description,"tone":tone,"avoid":avoid,"allowed_chat_jids":ids,"confirmed_by_user":true,"automatic_send":false}))
}
pub(crate) fn validate_webp(data:&[u8])->Result<()>{
    ensure!((20..=MAX_BYTES).contains(&data.len())&&data.get(..4)==Some(b"RIFF")&&data.get(8..12)==Some(b"WEBP"),"invalid WebP sticker");
    let declared=u32::from_le_bytes(data[4..8].try_into().unwrap())as usize;
    ensure!(declared.checked_add(8)==Some(data.len()),"truncated WebP");
    ensure!(matches!(data.get(12..16),Some(b"VP8 "|b"VP8L"|b"VP8X")),"unsupported WebP");
    Ok(())
}
fn fingerprint(data:&[u8])->String{format!("{:x}",Sha256::digest(data))}
impl Row{
    fn public(&self)->Result<Value>{
        Ok(json!({"kind":"sticker","record_id":self.id,"data":serde_json::from_str::<Value>(&self.metadata)?,"indexed":self.model==semantic::MODEL&&self.vector.is_some(),"updated_ms":self.updated_ms,"automatic_send":false}))
    }
}
impl Store{
    fn sticker_rows(&self)->Result<Vec<Row>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT id,metadata,vector,model,updated_ms FROM sticker_library ORDER BY updated_ms DESC,id LIMIT 100").load::<Row>(&mut *c)?)
    }
    pub(crate) fn sticker_bytes(&self,id:&str)->Result<Vec<u8>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT data FROM sticker_library WHERE id=?").bind::<Text,_>(id).get_result::<Bytes>(&mut *c)?.data)
    }

    pub(crate) fn approved_sticker_candidates(&self,chat:&str,ids:&Value)->Result<Vec<Value>>{
        let Some(ids)=ids.as_array().filter(|a|!a.is_empty())else{return Ok(Vec::new())};
        let chat=exact_jid(chat)?;let mut result=Vec::new();
        for r in self.sticker_rows()?{
          if !ids.iter().any(|v|v.as_str()==Some(r.id.as_str())){continue}
          let m:Value=serde_json::from_str(&r.metadata)?;
          if m["confirmed_by_user"]==true&&allowed(&m,Some(&chat)){result.push(json!({"record_id":r.id,"description":m["description"],"tone":m["tone"],"avoid":m["avoid"]}));}
        }
        result.truncate(12);Ok(result)
    }
    pub(crate) fn sticker_for_send(&self,id:&str,chat:&str)->Result<Vec<u8>>{
        ensure!(id.len()==64&&id.bytes().all(|b|b.is_ascii_hexdigit()),"invalid sticker id");
        let chat=exact_jid(chat)?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        #[derive(QueryableByName)]struct SendRow{#[diesel(sql_type=Text)]metadata:String,#[diesel(sql_type=Binary)]data:Vec<u8>}
        let row=sql_query("SELECT metadata,data FROM sticker_library WHERE id=?").bind::<Text,_>(id).get_result::<SendRow>(&mut *c)?;
        let meta:Value=serde_json::from_str(&row.metadata)?;
        ensure!(meta["confirmed_by_user"]==true&&allowed(&meta,Some(&chat)),"recipient not approved for sticker");
        ensure!(fingerprint(&row.data)==id,"sticker integrity mismatch");
        validate_webp(&row.data)?;Ok(row.data)
    }
    fn authorize_sticker(&self,id:&str,chat:&str,permit:bool)->Result<Value>{
        ensure!(id.len()==64&&id.bytes().all(|b|b.is_ascii_hexdigit()),"invalid sticker id");
        let chat=exact_jid(chat)?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let row=sql_query("SELECT id,metadata,vector,model,updated_ms FROM sticker_library WHERE id=?").bind::<Text,_>(id).get_result::<Row>(c)?;
            let mut meta:Value=serde_json::from_str(&row.metadata)?;
            ensure!(meta["confirmed_by_user"]==true,"owner approval required");
            let mut chats=meta["allowed_chat_jids"].as_array().cloned().unwrap_or_default();
            chats.retain(|v|v.as_str()!=Some(&chat));
            if permit{chats.push(json!(chat));}
            ensure!(chats.len()<=50,"recipient limit");
            meta["allowed_chat_jids"]=json!(chats);
            sql_query("UPDATE sticker_library SET metadata=?,updated_ms=? WHERE id=?").bind::<Text,_>(meta.to_string()).bind::<BigInt,_>(now()).bind::<Text,_>(id).execute(c)?;
            Ok(json!({"record_id":id,"recipient":chat,"authorized":permit,"automatic_send":false,"sent":false}))
        })
    }
    fn register_sticker(&self,data:&[u8],meta:&Value)->Result<String>{
        validate_webp(data)?;let id=fingerprint(data);let payload=meta.to_string();
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<(),anyhow::Error,_>(|c|{
            let totals=sql_query("SELECT COUNT(*) AS count,COALESCE(SUM(length(data)),0) AS size FROM sticker_library WHERE id<>?").bind::<Text,_>(&id).get_result::<Totals>(c)?;
            ensure!(totals.count<MAX_STICKERS&&totals.size+data.len() as i64<=MAX_LIBRARY,"sticker library limit");
            sql_query("INSERT INTO sticker_library(id,data,metadata,model,vector,updated_ms) VALUES(?,?,?,'',NULL,?) ON CONFLICT(id) DO UPDATE SET metadata=excluded.metadata,model=CASE WHEN metadata=excluded.metadata THEN model ELSE '' END,vector=CASE WHEN metadata=excluded.metadata THEN vector ELSE NULL END,updated_ms=excluded.updated_ms").bind::<Text,_>(&id).bind::<Binary,_>(data).bind::<Text,_>(&payload).bind::<BigInt,_>(now()).execute(c)?;
            Ok(())
        })?;Ok(id)
    }
    fn sticker_index(&self,id:&str,metadata:&str,vector:&[f32])->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("UPDATE sticker_library SET model=?,vector=? WHERE id=? AND metadata=?").bind::<Text,_>(semantic::MODEL).bind::<Binary,_>(semantic::pack(vector)).bind::<Text,_>(id).bind::<Text,_>(metadata).execute(&mut *c)?==1)
    }
    pub fn forget_sticker(&self,id:&str)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let n=sql_query("DELETE FROM sticker_library WHERE id=?").bind::<Text,_>(id).execute(&mut *c)?;
        Ok(json!({"deleted":n==1,"record_id":id,"automatic_send":false}))
    }
}
fn png_preview(bytes:Vec<u8>)->Result<Vec<u8>>{
    use std::{io::{Read,Write},process::{Command,Stdio},os::unix::process::CommandExt};
    validate_webp(&bytes)?;
    let mut cmd=Command::new("/usr/bin/timeout");
    cmd.args(["--kill-after=1s","5s","/usr/bin/ffmpeg","-v","error","-nostdin","-protocol_whitelist","pipe","-threads","1","-max_pixels","1048576","-f","webp_pipe","-i","pipe:0","-frames:v","1","-vf","scale=512:512:force_original_aspect_ratio=decrease","-c:v","png","-threads","1","-f","image2pipe","pipe:1"]).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    unsafe{cmd.pre_exec(||{let cpu=libc::rlimit{rlim_cur:4,rlim_max:5};let mem=libc::rlimit{rlim_cur:512*1024*1024,rlim_max:512*1024*1024};if libc::setrlimit(libc::RLIMIT_CPU,&cpu)!=0||libc::setrlimit(libc::RLIMIT_AS,&mem)!=0{return Err(std::io::Error::last_os_error())}Ok(())});}
    let mut child=cmd.spawn()?;
    let mut input=child.stdin.take().context("preview input")?;let writer=std::thread::spawn(move||input.write_all(&bytes));
    let mut out=Vec::new();let read=child.stdout.take().context("preview output")?.take(2_000_001).read_to_end(&mut out);
    if read.is_err()||out.len()>2_000_000{let _=child.kill();}
    let status=child.wait()?;writer.join().map_err(|_|anyhow::anyhow!("preview writer failed"))??;read?;
    ensure!(status.success()&&out.len()<=2_000_000&&out.starts_with(b"\x89PNG\r\n\x1a\n"),"preview unavailable");Ok(out)
}
fn http()->Result<reqwest::Client>{Ok(reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(8)).build()?)}
async fn index(s:&App,row:&Row)->Result<bool>{
    if row.model==semantic::MODEL&&row.vector.is_some(){return Ok(true)}
    let key=std::env::var("GEMINI_API_KEY").context("embedding provider not configured")?;
    let meta:Value=serde_json::from_str(&row.metadata)?;
    let description=format!("title: personal WhatsApp sticker | text: {}. Tone: {}. Avoid: {}",meta["description"].as_str().unwrap_or(""),meta["tone"].as_str().unwrap_or(""),meta["avoid"].as_str().unwrap_or(""));
    let bytes=s.store.sticker_bytes(&row.id)?;
    let png=tokio::task::spawn_blocking(move||png_preview(bytes)).await?.ok();
    let mut parts=vec![json!({"text":description})];
    // Keep original WebP; PNG is only used for the provider's visual embedding.
    if let Some(png)=png{parts.push(json!({"inlineData":{"mimeType":"image/png","data":STANDARD.encode(png)}}));}
    s.store.provider_reserve("sticker_index",1)?;
    let r=http()?.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{}:embedContent",semantic::MODEL)).header("x-goog-api-key",key).json(&json!({"model":format!("models/{}",semantic::MODEL),"content":{"parts":parts},"outputDimensionality":768})).send().await?;
    ensure!(r.status().is_success(),"sticker embedding failed");let v:Value=r.json().await?;
    let v=semantic::normalize(v.pointer("/embedding/values").and_then(Value::as_array).context("embedding missing")?.iter().map(|x|x.as_f64().map(|x|x as f32).context("invalid embedding")).collect::<Result<Vec<_>>>()?)?;
    s.store.sticker_index(&row.id,&row.metadata,&v)
}
pub async fn save(s:&App,a:&Value)->Result<Value>{
    let data=&a["data"];
    ensure!(data["confirmed_by_user"]==true,"owner approval required");
    if let Some(chat)=data["authorize_recipient"].as_str(){
        ensure!(data.as_object().is_some_and(|o|o.keys().all(|k|matches!(k.as_str(),"confirmed_by_user"|"authorize_recipient"|"permit"))),"invalid recipient approval");
        let permit=data.get("permit").map(|v|v.as_bool().context("permit must be boolean")).transpose()?.unwrap_or(true);
        return s.store.authorize_sticker(text(a,"record_id",64)?,chat,permit)
    }
    let id=if let Some(id)=a["record_id"].as_str(){
        ensure!(data["reindex"]==true,"use exact original message to update metadata");
        ensure!(id.len()==64&&id.bytes().all(|b|b.is_ascii_hexdigit()),"invalid sticker id");id.to_owned()
    }else{
        let mut meta=metadata(data)?;let chat=exact_jid(text(data,"chat_jid",100)?)?;let id=text(data,"source_message_id",256)?;
        let ctx=s.store.context(id,Some(&chat),0,0)?;
        ensure!(ctx["message"]["media_type"]=="sticker","exact sticker message required");
        let downloaded=crate::media::download(s,&json!({"chat_jid":chat,"message_id":id})).await?;
        let encoded=downloaded.pointer("/content/0/resource/blob").and_then(Value::as_str).context("sticker unavailable")?;
        ensure!(encoded.len()<=MAX_BYTES.div_ceil(3)*4,"sticker size limit");
        let bytes=STANDARD.decode(encoded)?;
        meta["source_chat_jid"]=json!(chat);meta["source_message_id"]=json!(id);
        s.store.register_sticker(&bytes,&meta)?
    };
    let row=s.store.sticker_rows()?.into_iter().find(|r|r.id==id).context("sticker missing")?;
    let indexed=if data["index"]==false{row.vector.is_some()&&row.model==semantic::MODEL}else{index(s,&row).await.unwrap_or(false)};
    let mut public=row.public()?;public["indexed"]=json!(indexed);public["status"]=json!(if indexed{"indexed"}else{"stored_pending_index"});Ok(public)
}
fn allowed(meta:&Value,chat:Option<&str>)->bool{
    chat.is_none_or(|j|meta["allowed_chat_jids"].as_array().is_some_and(|v|v.iter().any(|x|x.as_str()==Some(j))))
}
fn tokens(v:&str)->Vec<String>{v.split(|c:char|!c.is_alphanumeric()).filter(|s|s.chars().count()>=3).map(str::to_lowercase).take(100).collect()}
fn lexical(meta:&Value,q:&str)->f32{
    let query=tokens(q);if query.is_empty(){return 0.0}
    let candidate=tokens(&format!("{} {}",meta["description"].as_str().unwrap_or(""),meta["tone"].as_str().unwrap_or("")));
    query.iter().filter(|x|candidate.contains(x)).count() as f32/query.len() as f32
}
pub async fn search(s:&App,a:&Value)->Result<Value>{
    let q=a["query"].as_str().unwrap_or("").trim();ensure!(q.len()<=256,"query limit");
    let chat=a["chat_jid"].as_str().map(exact_jid).transpose()?;
    let limit=a["limit"].as_u64().unwrap_or(20).clamp(1,100)as usize;
    let rows=s.store.sticker_rows()?;
    let rows=rows.into_iter().filter_map(|r|{let meta=serde_json::from_str::<Value>(&r.metadata).ok()?;allowed(&meta,chat.as_deref()).then_some((r,meta))}).collect::<Vec<_>>();
    let mut query=None;let mut query_cache_hit=None;
    if !q.is_empty()&&rows.iter().any(|(r,_)|r.model==semantic::MODEL&&r.vector.is_some()){
        if let Ok(key)=std::env::var("GEMINI_API_KEY"){if let Ok(client)=http(){if let Ok((v,hit))=semantic::query_cached(&s.store,&client,&key,q,"sticker_query").await{query=Some(v);query_cache_hit=Some(hit);}}}
    }
    let semantic=query.is_some();let mut ranked=Vec::new();
    for (r,meta) in rows{
        let score=if q.is_empty(){1.0}else if let Some(v)=query.as_ref(){if r.model==semantic::MODEL{r.vector.as_ref().and_then(|b|semantic::unpack(b).ok()).map(|x|semantic::similarity(v,&x)).unwrap_or(lexical(&meta,q))}else{lexical(&meta,q)}}else{lexical(&meta,q)};
        if q.is_empty()||score>=if semantic{0.35}else{0.01}{let mut public=r.public()?;public["score"]=json!(score);ranked.push((score,public));}
    }
    ranked.sort_by(|a,b|b.0.total_cmp(&a.0));ranked.truncate(limit);
    Ok(json!({"records":ranked.into_iter().map(|(_,x)|x).collect::<Vec<_>>(),"mode":if semantic{"semantic_preview"}else{"lexical_preview"},"query_cache_hit":query_cache_hit,"automatic_send":false,"approval_required":true}))
}
#[cfg(test)]mod tests{use super::*;
#[test]fn approval_and_destination(){assert!(metadata(&json!({"description":"test"})).is_err());let m=metadata(&json!({"description":"incredulity absurd joke","tone":"sarcastic","confirmed_by_user":true,"allowed_chat_jids":["123@s.whatsapp.net"]})).unwrap();assert!(allowed(&m,Some("123@s.whatsapp.net")));assert!(!allowed(&m,Some("456@s.whatsapp.net")));assert_eq!(m["automatic_send"],false);assert!(lexical(&m,"absurd joke")>0.5);}
#[test]fn local_registration_dedup_and_forget(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let m=metadata(&json!({"description":"fixture","confirmed_by_user":true})).unwrap();let mut b=b"RIFF".to_vec();b.extend(12u32.to_le_bytes());b.extend(b"WEBPVP8L");b.extend([0u8;4]);let id=s.register_sticker(&b,&m).unwrap();assert_eq!(s.register_sticker(&b,&m).unwrap(),id);assert_eq!(s.sticker_rows().unwrap().len(),1);assert!(s.register_sticker(b"not webp",&m).is_err());s.forget_sticker(&id).unwrap();assert!(s.sticker_rows().unwrap().is_empty());}}

#[cfg(test)]mod larger_sticker_tests{use super::*;#[test]fn bounded_large_webp(){let mut data=vec![0u8;860_000];data[..4].copy_from_slice(b"RIFF");let len=(data.len()-8)as u32;data[4..8].copy_from_slice(&len.to_le_bytes());data[8..16].copy_from_slice(b"WEBPVP8X");assert!(validate_webp(&data).is_ok());data.resize(MAX_BYTES+1,0);assert!(validate_webp(&data).is_err());}}

#[cfg(test)]mod recipient_send_tests{use super::*;
#[test]fn send_requires_exact_grant_and_revocation(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let m=metadata(&json!({"description":"fixture","confirmed_by_user":true})).unwrap();
 let mut b=b"RIFF".to_vec();b.extend(12u32.to_le_bytes());b.extend(b"WEBPVP8L");b.extend([0u8;4]);
 let id=st.register_sticker(&b,&m).unwrap();
 assert!(st.sticker_for_send(&id,"123@s.whatsapp.net").is_err());
 st.authorize_sticker(&id,"123@s.whatsapp.net",true).unwrap();
 assert_eq!(st.sticker_for_send(&id,"123@s.whatsapp.net").unwrap(),b);
 assert!(st.sticker_for_send(&id,"123@lid").is_err());
 st.authorize_sticker(&id,"123@s.whatsapp.net",false).unwrap();
 assert!(st.sticker_for_send(&id,"123@s.whatsapp.net").is_err());
}}
