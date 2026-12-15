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
        Ok(json!({"kind":"sticker","record_id":self.id,"data":serde_json::from_str::<Value>(&self.metadata)?,"indexed":self.model==semantic::MODEL&&self.vector.is_some(),"updated_ms":self.updated_ms,"automatic_send":false,"autopilot_library_approved":global_ids().contains(&self.id)}))
    }
}
// Explicit deployment-side snapshot of owner-approved sticker hashes.
// Empty or malformed configuration never grants automatic dispatch.
// New imports are NOT automatically included in the snapshot.
fn global_ids()->Vec<String>{
    let Ok(raw)=std::env::var("V15_AUTO_STICKER_IDS")else{return vec![]};
    if raw.len()>6500{return vec![]}
    let mut ids=raw.split(',').map(str::trim).map(str::to_owned).collect::<Vec<_>>();
    if ids.len()>100||ids.iter().any(|id|id.len()!=64||!id.bytes().all(|b|b.is_ascii_hexdigit())){return vec![]}
    ids.sort();ids.dedup();ids
}
fn auto_permitted(meta:&Value,chat:&str,id:&str,p:&Value,global:&[String])->bool{
    if !crate::autopilot::private_chat(chat)||p["mode"]!="automatic"||p["confirmed_by_user"]!=true
        ||p["allow_freeform"]!=true||p["paused"]!=false||p["legacy_review_required"]==true
        ||p["stickers_enabled"]==false||meta["confirmed_by_user"]!=true{return false}
    if meta["auto_denied_chat_jids"].as_array().is_some_and(|a|a.iter().any(|x|x.as_str()==Some(chat))){return false}
    let ids=p["approved_sticker_ids"].as_array();
    let explicit=ids.is_some_and(|a|a.iter().any(|x|x.as_str()==Some(id)));
    if ids.is_some_and(|a|!a.is_empty())&&!explicit{return false}
    let Some(grants)=meta["allowed_chat_jids"].as_array()else{return false};
    if !grants.is_empty()&&!allowed(meta,Some(chat)){return false}
    (explicit&&allowed(meta,Some(chat)))||global.iter().any(|x|x==id)
}
impl Store{
    fn auto_rank_rows(&self,chat:&str,p:&Value,global:&[String])->Result<Vec<Row>>{
        let chat=exact_jid(chat)?;
        Ok(self.sticker_rows()?.into_iter().filter(|r|serde_json::from_str::<Value>(&r.metadata).is_ok_and(|m|auto_permitted(&m,&chat,&r.id,p,global))).collect())
    }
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
    // Restrict before scoring: the exact chat grant AND per-chat policy allowlist
    // are both mandatory, even if an unapproved sticker is a perfect match.
    fn authorized_rank_rows(&self,chat:&str,ids:&Value)->Result<Vec<Row>>{
        let Some(ids)=ids.as_array().filter(|a|!a.is_empty())else{return Ok(Vec::new())};
        let chat=exact_jid(chat)?;
        Ok(self.sticker_rows()?.into_iter().filter(|r|ids.iter().any(|id|id.as_str()==Some(r.id.as_str()))&&serde_json::from_str::<Value>(&r.metadata).is_ok_and(|d|d["confirmed_by_user"]==true&&allowed(&d,Some(&chat)))).collect())
    }
    pub(crate) fn sticker_for_send(&self,id:&str,chat:&str)->Result<Vec<u8>>{
        self.sticker_for_dispatch(id,chat,None,&[])
    }
    pub(crate) fn sticker_for_auto_send(&self,id:&str,chat:&str,p:&Value)->Result<Vec<u8>>{
        self.sticker_for_dispatch(id,chat,Some(p),&global_ids())
    }
    fn sticker_for_dispatch(&self,id:&str,chat:&str,p:Option<&Value>,global:&[String])->Result<Vec<u8>>{
        ensure!(id.len()==64&&id.bytes().all(|b|b.is_ascii_hexdigit()),"invalid sticker id");
        let chat=exact_jid(chat)?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        #[derive(QueryableByName)]struct SendRow{#[diesel(sql_type=Text)]metadata:String,#[diesel(sql_type=Binary)]data:Vec<u8>}
        let row=sql_query("SELECT metadata,data FROM sticker_library WHERE id=?").bind::<Text,_>(id).get_result::<SendRow>(&mut *c)?;
        let meta:Value=serde_json::from_str(&row.metadata)?;
        ensure!(if let Some(p)=p{auto_permitted(&meta,&chat,id,p,global)}else{meta["confirmed_by_user"]==true&&allowed(&meta,Some(&chat))},"sticker not approved");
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
            let mut denied=meta["auto_denied_chat_jids"].as_array().cloned().unwrap_or_default();
            denied.retain(|v|v.as_str()!=Some(&chat));
            if !permit{denied.push(json!(chat));}
            ensure!(denied.len()<=100,"sticker exclusion limit");
            meta["auto_denied_chat_jids"]=json!(denied);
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
    let request=http()?.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{}:embedContent",semantic::MODEL)).header("x-goog-api-key",key).json(&json!({"model":format!("models/{}",semantic::MODEL),"content":{"parts":parts},"outputDimensionality":768}));
    let v=super::provider_http::budgeted_json(&s.store,semantic::MODEL,"sticker_index",request).await?;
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
fn rank_approved(rows:Vec<Row>,q:&str,vector:Option<&[f32]>)->Vec<Value>{
    let mut ranked=Vec::new();
    for r in rows{
        let Ok(meta)=serde_json::from_str::<Value>(&r.metadata)else{continue};
        let local=lexical(&meta,q);
        let similarity=vector.and_then(|v|if r.model==semantic::MODEL{r.vector.as_ref().and_then(|b|semantic::unpack(b).ok()).map(|x|semantic::similarity(v,&x))}else{None});
        let score=similarity.map(|s|s.max(0.0)*0.75+local*0.25).unwrap_or(local);
        // Keep the approved set available for Gemini to evaluate tone and irony.
        // Ranking is an advisory signal, not authorization or automatic selection.
        ranked.push((score,json!({"record_id":r.id,"description":crate::context_engine::clip(meta["description"].as_str().unwrap_or(""),400),"tone":crate::context_engine::clip(meta["tone"].as_str().unwrap_or(""),100),"avoid":crate::context_engine::clip(meta["avoid"].as_str().unwrap_or(""),200),"semantic_similarity":similarity,"relevance":score})));
    }
    ranked.sort_by(|a,b|b.0.total_cmp(&a.0).then_with(||a.1["record_id"].as_str().cmp(&b.1["record_id"].as_str())));
    ranked.into_iter().take(if crate::gemini_decisions::enabled(){32}else{12}).map(|(_,r)|r).collect()
}
pub async fn auto_candidates(s:&App,chat:&str,p:&Value,q:&str)->Result<Vec<Value>>{
    let rows=s.store.auto_rank_rows(chat,p,&global_ids())?;
    if rows.is_empty(){return Ok(vec![])}
    // Direct Decisions can inspect up to 32 approved candidates without a separate
    // embedding call. Larger libraries retain semantic ranking.
    if crate::gemini_decisions::enabled()&&rows.len()<=32{return Ok(rank_approved(rows,q,None))}
    let mut query=None;
    if std::env::var("V12_ENABLE_SEMANTIC").as_deref()==Ok("1")&&!q.is_empty()&&rows.iter().any(|r|r.model==semantic::MODEL&&r.vector.is_some()){
        if let (Ok(key),Ok(client))=(std::env::var("GEMINI_API_KEY"),super::provider_http::client()){
            if let Ok(Ok((v,_)))=tokio::time::timeout(Duration::from_secs(2),semantic::query_cached(&s.store,&client,&key,q,"sticker_query")).await{query=Some(v);}
        }
    }
    // A grant can change while embedding; fetch the current approved rows again.
    Ok(rank_approved(s.store.auto_rank_rows(chat,p,&global_ids())?,q,query.as_deref()))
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

#[cfg(test)]mod auto_rank_tests{
 use super::*;
 #[test]fn ranking_never_expands_recipient_grant(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let chat="123@lid";let other="456@lid";
    let mut a=b"RIFF".to_vec();a.extend(12u32.to_le_bytes());a.extend(b"WEBPVP8L");a.extend([0u8;4]);
    let mut b=a.clone();b[19]=1;
    let allowed_id=st.register_sticker(&a,&metadata(&json!({"description":"saluto","confirmed_by_user":true,"allowed_chat_jids":[chat]})).unwrap()).unwrap();
    let other_id=st.register_sticker(&b,&metadata(&json!({"description":"sorpresa perfetta","confirmed_by_user":true,"allowed_chat_jids":[other]})).unwrap()).unwrap();
    let ids=json!([allowed_id,other_id]);let rows=st.authorized_rank_rows(chat,&ids).unwrap();
    assert_eq!(rows.len(),1);assert_eq!(rank_approved(rows,"sorpresa perfetta",None)[0]["record_id"],allowed_id);
    st.authorize_sticker(&allowed_id,chat,false).unwrap();
    assert!(st.authorized_rank_rows(chat,&ids).unwrap().is_empty());
 }
}

#[cfg(test)]mod global_sticker_tests{use super::*;
#[test]fn owner_snapshot_is_shared_only_with_eligible_private_autopilot(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let m=metadata(&json!({"description":"fixture joke","confirmed_by_user":true})).unwrap();
 let mut a=b"RIFF".to_vec();a.extend(12u32.to_le_bytes());a.extend(b"WEBPVP8L");a.extend([0u8;4]);
 let id=st.register_sticker(&a,&m).unwrap();let mut b=a.clone();b[19]=1;
 let later=st.register_sticker(&b,&m).unwrap();let global=vec![id.clone()];
 let p=json!({"mode":"automatic","confirmed_by_user":true,"allow_freeform":true,"paused":false});
 assert_eq!(st.auto_rank_rows("123@lid",&p,&global).unwrap().len(),1);
 assert_eq!(st.sticker_for_dispatch(&id,"123@lid",Some(&p),&global).unwrap(),a);
 assert!(st.sticker_for_dispatch(&later,"123@lid",Some(&p),&global).is_err());
 assert!(st.sticker_for_send(&id,"123@lid").is_err());
 assert!(st.auto_rank_rows("123@g.us",&p,&global).unwrap().is_empty());
 for (k,v) in [("mode",json!("draft")),("allow_freeform",json!(false)),("paused",json!(true)),("confirmed_by_user",json!(false)),("stickers_enabled",json!(false)),("legacy_review_required",json!(true))]{
 let mut denied=p.clone();denied[k]=v;assert!(st.auto_rank_rows("123@lid",&denied,&global).unwrap().is_empty());}
 let mut narrow=p.clone();narrow["approved_sticker_ids"]=json!([later]);assert!(st.auto_rank_rows("123@lid",&narrow,&global).unwrap().is_empty());
 st.authorize_sticker(&id,"123@lid",false).unwrap();
 assert!(st.sticker_for_dispatch(&id,"123@lid",Some(&p),&global).is_err());
 assert!(st.auto_rank_rows("123@lid",&p,&global).unwrap().is_empty());
 st.authorize_sticker(&id,"123@lid",true).unwrap();
 assert!(st.sticker_for_dispatch(&id,"123@lid",Some(&p),&global).is_ok());
 assert!(st.sticker_for_dispatch(&id,"456@lid",Some(&p),&global).is_err());
 st.forget_sticker(&id).unwrap();assert!(st.auto_rank_rows("123@lid",&p,&global).unwrap().is_empty());
}}
