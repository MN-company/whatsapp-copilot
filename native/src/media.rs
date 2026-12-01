//! Native bounded media storage and transfers. No arbitrary paths or sender-provided URLs.
use crate::{App,allow_write,normalize_recipient,valid_id};
use crate::store::Store;
use anyhow::{Result,Context,ensure,bail};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection};
use diesel::sql_types::{Text,Integer,BigInt,Binary,Nullable};
use serde_json::{Value,json};
use serde::{Serialize,Deserialize};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use sha2::{Sha256,Digest};
use std::{sync::{Arc,atomic::Ordering},time::Duration};
use whatsapp_rust::{prelude::*,download::{Downloadable,DownloadLimits,MediaType},upload::UploadOptions,protobuf::MessageField};
const MAX:usize=5_000_000;
pub fn handles(n:&str)->bool{matches!(n,"extended_send_file"|"extended_send_audio_message"|"upload_attachment"|"download_media"|"media_search")}
fn string<'a>(a:&'a Value,k:&str)->Result<&'a str>{a[k].as_str().context("missing string")}
pub(crate) fn filename(v:&str)->Result<String>{ensure!(!v.trim().is_empty()&&v.len()<=255&&!v.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'))&&v!="."&&v!="..","invalid filename");Ok(v.into())}
fn decode(v:&str)->Result<Vec<u8>>{ensure!(v.len()<=MAX.div_ceil(3)*4,"encoded attachment exceeds limit");let b=STANDARD.decode(v)?;ensure!(!b.is_empty()&&b.len()<=MAX,"invalid attachment size");Ok(b)}
pub(crate) fn mime(name:&str,bytes:&[u8])->(&'static str,MediaType){
    if bytes.starts_with(&[0xff,0xd8,0xff]){("image/jpeg",MediaType::Image)}
    else if bytes.starts_with(b"\x89PNG\r\n\x1a\n"){("image/png",MediaType::Image)}
    else if bytes.starts_with(b"OggS")&&bytes.windows(8).take(512).any(|x|x==b"OpusHead"){("audio/ogg",MediaType::Audio)}
    else if bytes.get(4..8)==Some(b"ftyp"){("video/mp4",MediaType::Video)}
    else if bytes.get(..4)==Some(b"RIFF")&&bytes.get(8..12)==Some(b"WEBP")&&crate::stickers::validate_webp(bytes).is_ok(){("image/webp",MediaType::Sticker)}
    else if bytes.starts_with(b"%PDF-"){("application/pdf",MediaType::Document)}
    else if name.to_ascii_lowercase().ends_with(".txt")&&std::str::from_utf8(bytes).is_ok(){("text/plain",MediaType::Document)}
    else{("application/octet-stream",MediaType::Document)}
}
#[derive(Serialize,Deserialize)]
pub struct Descriptor{kind:String,path:String,key:Vec<u8>,enc:Vec<u8>,sha:Vec<u8>,length:u64,mime:String}
impl Descriptor{
    fn from(d:&dyn Downloadable,kind:&str)->Option<Self>{
        let path=d.direct_path()?.to_owned();
        if !path.starts_with('/')||path.starts_with("//")||path.len()>4096{return None}
        let key=d.media_key()?.to_vec();let enc=d.file_enc_sha256()?.to_vec();let sha=d.file_sha256()?.to_vec();
        if key.len()!=32||enc.len()!=32||sha.len()!=32{return None}
        let length=d.file_length()?;if length==0||length>MAX as u64{return None}
        let mime=match kind{"image"=>"image/jpeg","video"=>"video/mp4","audio"=>"audio/ogg","sticker"=>"image/webp",_=>"application/octet-stream"}.into();
        Some(Self{kind:kind.into(),path,key,enc,sha,length,mime})
    }
}
impl Downloadable for Descriptor{
    fn direct_path(&self)->Option<&str>{Some(&self.path)}
    fn media_key(&self)->Option<&[u8]>{Some(&self.key)}
    fn file_enc_sha256(&self)->Option<&[u8]>{Some(&self.enc)}
    fn file_sha256(&self)->Option<&[u8]>{Some(&self.sha)}
    fn file_length(&self)->Option<u64>{Some(self.length)}
    fn app_info(&self)->MediaType{match self.kind.as_str(){"image"=>MediaType::Image,"video"=>MediaType::Video,"audio"=>MediaType::Audio,"sticker"=>MediaType::Sticker,_=>MediaType::Document}}
}
pub fn descriptor(msg:&wa::Message)->Option<Descriptor>{
    if msg.is_view_once()||msg.is_ephemeral(){return None}
    let b=msg.get_base_message();
    if let Some(d)=b.image_message.as_option(){Descriptor::from(d,"image")}
    else if let Some(d)=b.video_message.as_option(){Descriptor::from(d,"video")}
    else if let Some(d)=b.audio_message.as_option(){Descriptor::from(d,"audio")}
    else if let Some(d)=b.document_message.as_option(){Descriptor::from(d,"document")}
    else if let Some(d)=b.sticker_message.as_option(){Descriptor::from(d,"sticker")}
    else{None}
}
#[derive(QueryableByName)]struct Payload{#[diesel(sql_type=Text)]payload:String}
#[derive(QueryableByName)]struct Upload{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]filename:String,#[diesel(sql_type=Binary)]data:Vec<u8>}
#[derive(QueryableByName)]struct Size{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Hit{#[diesel(sql_type=Text)]chat_jid:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]sender:String,#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=BigInt)]ms:i64,#[diesel(sql_type=Text)]media_type:String,#[diesel(sql_type=Text)]filename:String,#[diesel(sql_type=Integer)]download_available:i32}
impl Store{
    pub fn save_descriptor(&self,chat:&str,id:&str,d:&Descriptor)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO media_refs(chat,id,payload) VALUES(?,?,?) ON CONFLICT(chat,id) DO NOTHING").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<Text,_>(serde_json::to_string(d)?).execute(&mut *c)?;Ok(())
    }
    fn descriptor(&self,chat:&str,id:&str)->Result<Descriptor>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let row=sql_query("SELECT payload FROM media_refs WHERE chat=? AND id=?").bind::<Text,_>(chat).bind::<Text,_>(id).get_result::<Payload>(&mut *c)?;
        let d:Descriptor=serde_json::from_str(&row.payload)?;
        ensure!(d.length>0&&d.length<=MAX as u64&&d.key.len()==32&&d.enc.len()==32&&d.sha.len()==32&&d.path.starts_with('/')&&!d.path.starts_with("//")&&d.path.len()<=4096&&!d.path.chars().any(|c|c.is_control()||c=='\\'),"invalid media reference");Ok(d)
    }
    pub(crate) fn stage(&self,name:String,data:Vec<u8>)->Result<Value>{
        let name=filename(&name)?;ensure!(!data.is_empty()&&data.len()<=MAX,"invalid attachment size");
        let hash=format!("{:x}",Sha256::digest(&data));let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            sql_query("DELETE FROM uploads WHERE expires_ms<=?").bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
            let total=sql_query("SELECT COALESCE(SUM(length(data)),0) AS n FROM uploads").get_result::<Size>(c)?.n;
            ensure!(total+data.len() as i64<=30_000_000,"upload storage quota");
            let row=sql_query("INSERT INTO uploads(id,filename,data,expires_ms) VALUES(lower(hex(randomblob(16))),?,?,?) RETURNING id,filename,data")
                .bind::<Text,_>(&name).bind::<Binary,_>(&data).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()+3_600_000).get_result::<Upload>(c)?;
            Ok(json!({"upload_id":row.id,"sha256":hash,"filename":row.filename,"bytes":row.data.len(),"expires_in_seconds":3600}))
        })
    }
    fn load_upload(&self,id:&str)->Result<Upload>{
        let id=id.strip_prefix("upload:").unwrap_or(id);ensure!(id.len()==32&&id.bytes().all(|b|b.is_ascii_hexdigit()),"only staged upload IDs are allowed");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT id,filename,data FROM uploads WHERE id=? AND expires_ms>?").bind::<Text,_>(id).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).get_result::<Upload>(&mut *c)?)
    }
    fn media_search(&self,a:Value)->Result<Value>{
        if a["transcript_only"]==true{return self.search_voice_transcripts(&a)}
        let limit=a["limit"].as_i64().unwrap_or(20);let page=a["page"].as_i64().unwrap_or(0);ensure!((1..=50).contains(&limit)&&(0..=1000).contains(&page),"invalid page");
        let time=|k:&str|->Result<Option<i64>>{a[k].as_str().map(|s|chrono::DateTime::parse_from_rfc3339(s).map(|d|d.timestamp_millis()).context("date must have timezone")).transpose()};
        let mut types=Vec::new();if let Some(v)=a["media_types"].as_array(){ensure!(v.len()<=8,"media type limit");for x in v{let k=x.as_str().context("invalid type")?;ensure!(["image","audio","voice","ptt","document","video","sticker","location"].contains(&k),"invalid type");types.push(if matches!(k,"voice"|"ptt"){"audio"}else{k});}}
        let types=if types.is_empty(){None}else{Some(format!(",{},",types.join(",")))};
        let chat=a["chat_jid"].as_str();let q=a["query"].as_str();let file=a["filename"].as_str();let sender=a["sender"].as_str();let from=time("after")?;let to=time("before")?;
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT m.chat AS chat_jid,m.id,m.sender,m.text AS content,CAST(m.timestamp AS INTEGER) AS ms,x.media_type,x.filename,CASE WHEN r.id IS NULL THEN 0 ELSE 1 END AS download_available FROM messages m JOIN message_meta x ON x.chat=m.chat AND x.id=m.id LEFT JOIN media_refs r ON r.chat=m.chat AND r.id=m.id LEFT JOIN media_interpretations a ON a.chat=m.chat AND a.id=m.id WHERE x.media_type<>'' AND (? IS NULL OR m.chat=?) AND (? IS NULL OR instr(lower(m.text),lower(?))>0 OR instr(lower(x.filename),lower(?))>0 OR instr(lower(a.analysis),lower(?))>0) AND (? IS NULL OR instr(lower(x.filename),lower(?))>0) AND (? IS NULL OR m.sender=?) AND (? IS NULL OR instr(?,','||x.media_type||',')>0) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)>?) AND (? IS NULL OR CAST(m.timestamp AS INTEGER)<?) ORDER BY ms DESC,m.id DESC,m.chat DESC LIMIT ? OFFSET ?")
            .bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(chat).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q).bind::<Nullable<Text>,_>(q)
            .bind::<Nullable<Text>,_>(file).bind::<Nullable<Text>,_>(file).bind::<Nullable<Text>,_>(sender).bind::<Nullable<Text>,_>(sender)
            .bind::<Nullable<Text>,_>(&types).bind::<Nullable<Text>,_>(&types).bind::<Nullable<BigInt>,_>(from).bind::<Nullable<BigInt>,_>(from).bind::<Nullable<BigInt>,_>(to).bind::<Nullable<BigInt>,_>(to)
            .bind::<Integer,_>((limit+1) as i32).bind::<Integer,_>((page*limit) as i32).load::<Hit>(&mut *c)?;
        let more=rows.len()>limit as usize;
        Ok(json!({"messages":rows.into_iter().take(limit as usize).map(|r|json!({"chat_jid":r.chat_jid,"id":r.id,"sender":r.sender,"content":r.content,"timestamp":chrono::DateTime::from_timestamp_millis(r.ms).map(|d|d.to_rfc3339()),"media_type":r.media_type,"filename":r.filename,"download_available":r.download_available!=0})).collect::<Vec<_>>(),"page":page,"has_more":more,"history_complete":false}))
    }
}
pub async fn download(s:&App,a:&Value)->Result<Value>{
    ensure!(s.connected.load(Ordering::Acquire),"not connected");
    let chat=string(a,"chat_jid")?;let id=string(a,"message_id")?;
    let ctx=s.store.context(id,Some(chat),0,0)?;
    let d=s.store.descriptor(chat,id)?;
    let bytes=tokio::time::timeout(Duration::from_secs(50),s.client.download(&d,DownloadLimits::new(MAX as u64+64,MAX as u64))).await??;
    ensure!(bytes.len()<=MAX,"media limit");
    let name=ctx["message"]["filename"].as_str().unwrap_or("");
    let (kind,_)=mime(name,&bytes);
    Ok(json!({"content":[{"type":"resource","resource":{"uri":format!("wacopilot://media/{}",id.replace(|c:char|!c.is_ascii_alphanumeric(),"_")),"mimeType":kind,"blob":STANDARD.encode(&bytes)}}],"isError":false}))
}
fn transcode(bytes:Vec<u8>)->Result<Vec<u8>>{
    use std::{io::{Read,Write},process::{Command,Stdio},os::unix::process::CommandExt};
    ensure!(!bytes.is_empty()&&bytes.len()<=MAX,"invalid audio size");
    let format=if bytes.starts_with(b"RIFF")&&bytes.get(8..12)==Some(b"WAVE"){"wav"}else if bytes.starts_with(b"ID3")||bytes.get(..2).is_some_and(|b|b[0]==0xff&&b[1]&0xe0==0xe0){"mp3"}else if bytes.starts_with(b"fLaC"){"flac"}else if bytes.starts_with(b"OggS"){"ogg"}else if bytes.get(4..8)==Some(b"ftyp"){"mov"}else{bail!("unsupported audio format")};
    let mut cmd=Command::new("/usr/bin/timeout");
    cmd.args(["--kill-after=2s","20s","/usr/bin/ffmpeg","-v","error","-nostdin","-protocol_whitelist","pipe","-f",format,"-i","pipe:0","-map","0:a:0","-vn","-sn","-dn","-t","300","-threads","1","-ac","1","-ar","48000","-c:a","libopus","-b:a","24k","-f","ogg","pipe:1"]).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    unsafe{cmd.pre_exec(||{let cpu=libc::rlimit{rlim_cur:10,rlim_max:12};if libc::setrlimit(libc::RLIMIT_CPU,&cpu)!=0{return Err(std::io::Error::last_os_error())}Ok(())});}
    let mut child=cmd.spawn()?;let mut stdin=child.stdin.take().context("audio input")?;
    let writer=std::thread::spawn(move||stdin.write_all(&bytes));
    let mut out=Vec::new();let read=child.stdout.take().context("audio output")?.take(MAX as u64+1).read_to_end(&mut out);
    if read.is_err()||out.len()>MAX{let _=child.kill();}
    let status=child.wait()?;let wrote=writer.join().map_err(|_|anyhow::anyhow!("audio writer failed"))?;
    read?;wrote?;ensure!(status.success()&&out.len()<=MAX&&mime("",&out).0=="audio/ogg","audio conversion failed");Ok(out)
}
// Read dimensions and animation from WebP headers, with bounded RIFF chunks.
fn sticker_dimensions(b:&[u8])->Result<(u32,u32,bool)>{
    crate::stickers::validate_webp(b)?;
    let mut at=12usize;
    while at+8<=b.len(){
        let tag=&b[at..at+4];let len=u32::from_le_bytes(b[at+4..at+8].try_into()?)as usize;
        let start=at+8;let end=start.checked_add(len).context("webp overflow")?;
        let p=b.get(start..end).context("truncated webp chunk")?;
        let result=match tag{
            b"VP8X" if p.len()>=10=>Some((1+u32::from_le_bytes([p[4],p[5],p[6],0]),1+u32::from_le_bytes([p[7],p[8],p[9],0]),p[0]&2!=0)),
            b"VP8L" if p.len()>=5&&p[0]==0x2f=>{let bits=u32::from_le_bytes(p[1..5].try_into()?);Some((1+(bits&0x3fff),1+((bits>>14)&0x3fff),false))},
            b"VP8 " if p.len()>=10&&p[3..6]==[0x9d,1,0x2a]=>Some(((u16::from_le_bytes(p[6..8].try_into()?)&0x3fff)as u32,(u16::from_le_bytes(p[8..10].try_into()?)&0x3fff)as u32,false)),
            _=>None,
        };
        if let Some((w,h,animated))=result{ensure!((1..=512).contains(&w)&&(1..=512).contains(&h),"sticker dimensions exceed 512 pixels");return Ok((w,h,animated))}
        at=end.checked_add(len%2).context("webp overflow")?;
    }
    bail!("unsupported sticker header")
}
struct StickerGuard{job:crate::autopilot::Job,fp:String,policy:Value}
fn sticker_guard(st:&Store,guard:Option<&StickerGuard>,chat:&str,sticker:&str)->Result<()>{
 if let Some(g)=guard{
  ensure!(g.job.chat==chat&&g.policy["mode"]=="automatic"&&crate::autopilot::eligible(&g.policy,&g.job)&&st.policy(chat)?==g.policy&&!st.pause()?,"sticker policy changed");
  ensure!(g.policy["approved_sticker_ids"].as_array().is_some_and(|v|v.iter().any(|x|x.as_str()==Some(sticker))),"sticker not approved");
  let c=st.conversation(chat,20)?;ensure!(c["reply_to"]==g.job.id&&c["context_fingerprint"]==g.fp,"sticker context changed");
 }Ok(())
}
pub(crate) async fn send_auto_sticker(s:Arc<App>,j:&crate::autopilot::Job,fp:&str,p:&Value,sticker:&str,id:String)->Result<Value>{
 let peer:Jid=j.chat.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;
 let g=StickerGuard{job:crate::autopilot::Job{chat:j.chat.clone(),id:j.id.clone(),timestamp_ms:j.timestamp_ms},fp:fp.into(),policy:p.clone()};
 send_sticker(s,json!({}),id,peer,sticker,Some(g)).await
}
async fn send_sticker(s:Arc<App>,a:Value,id:String,recipient:Jid,sticker_id:&str,guard:Option<StickerGuard>)->Result<Value>{
    ensure!(a["file_content_base64"].is_null()&&a["filename"].is_null(),"sticker requires only the library ID");
    let chat=recipient.to_string();
    let fp=crate::store::fingerprint("send_sticker",&json!({"recipient":chat,"sticker_id":sticker_id}));
    if let Some(v)=s.store.replay(&id,&fp)?{return Ok(v)}
    sticker_guard(&s.store,guard.as_ref(),&chat,sticker_id)?;
    let data=s.store.sticker_for_send(sticker_id,&chat)?;
    let (width,height,animated)=sticker_dimensions(&data)?;
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    let sticker_id=sticker_id.to_owned();
    tokio::spawn(async move{
        let upload=tokio::time::timeout(Duration::from_secs(40),s.client.upload(data,MediaType::Sticker,UploadOptions::default())).await;
        let u=match upload{Ok(Ok(u))=>u,_=>{s.store.finish(&id,"blocked_before_dispatch","")?;return Ok(json!({"state":"blocked_before_dispatch","reason":"upload_failed","delivery_verified":false}))}};
        if allow_write(&s).is_err()||s.store.sticker_for_send(&sticker_id,&chat).is_err()||sticker_guard(&s.store,guard.as_ref(),&chat,&sticker_id).is_err(){
            s.store.finish(&id,"blocked_before_dispatch","")?;return Ok(json!({"state":"blocked_before_dispatch","reason":"approval_or_pause_changed","delivery_verified":false}))
        }
        let mut m=wa::message::StickerMessage::default();
        m.url=Some(u.url);m.direct_path=Some(u.direct_path);m.media_key=Some(u.media_key.to_vec().into());m.file_sha256=Some(u.file_sha256.to_vec().into());m.file_enc_sha256=Some(u.file_enc_sha256.to_vec().into());m.file_length=Some(u.file_length);m.mimetype=Some("image/webp".into());m.width=Some(width);m.height=Some(height);m.is_animated=Some(animated);
        let mut msg=wa::Message::default();msg.sticker_message=MessageField::some(m);
        match tokio::time::timeout(Duration::from_secs(25),s.client.send_message(recipient,msg)).await{
            Ok(Ok(sent))=>{let remote=sent.message_id.to_string();s.store.finish(&id,"accepted",&remote)?;Ok(json!({"state":"accepted","message_id":remote,"kind":"sticker","delivery_verified":false}))},
            _=>{s.store.finish(&id,"unknown_no_retry","")?;Ok(json!({"state":"unknown_no_retry","retry_unknown":false}))}
        }
    }).await?
}
async fn send(s:Arc<App>,a:Value,voice:bool)->Result<Value>{
    let id=string(&a,"request_id")?.to_owned();ensure!(valid_id(&id),"invalid request id");
    let recipient:Jid=normalize_recipient(string(&a,"recipient")?).map_err(|_|anyhow::anyhow!("invalid recipient"))?.parse().map_err(|_|anyhow::anyhow!("invalid recipient"))?;
    let file=a["file_content_base64"].as_str();let path=a["media_path"].as_str();ensure!(file.is_some()!=path.is_some(),"provide one attachment source");
    if let Some(sticker_id)=path.and_then(|p|p.strip_prefix("sticker:")){ensure!(!voice,"sticker is not audio");let sticker_id=sticker_id.to_owned();return send_sticker(s,a,id,recipient,&sticker_id,None).await}
    let (mut name,mut data)=if let Some(v)=file{(filename(a["filename"].as_str().unwrap_or("attachment.bin"))?,decode(v)?)}else{let u=s.store.load_upload(path.unwrap())?;(filename(a["filename"].as_str().unwrap_or(&u.filename))?,u.data)};
    ensure!(!data.is_empty()&&data.len()<=MAX,"invalid media size");
    let original_hash=format!("{:x}",Sha256::digest(&data));
    if voice&&mime(&name,&data).0!="audio/ogg"{data=tokio::task::spawn_blocking(move||transcode(data)).await??;name="voice.ogg".into();}
    let (mime,mut kind)=mime(&name,&data);ensure!(!voice||mime=="audio/ogg","voice requires Ogg Opus");
    if kind==MediaType::Sticker{kind=MediaType::Document;} // Raw files never bypass the library grant.
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    let fp=crate::store::fingerprint(if voice{"send_audio"}else{"send_file"},&json!({"recipient":recipient.to_string(),"filename":name,"sha256":original_hash}));
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    let task=tokio::spawn(async move{
        let r=tokio::time::timeout(Duration::from_secs(65),async{
            let u=s.client.upload(data,kind,UploadOptions::default()).await?;
            allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused before message"))?;
            let mut msg=wa::Message::default();
            macro_rules! fields {($m:ident)=>{$m.url=Some(u.url.clone());$m.direct_path=Some(u.direct_path.clone());$m.media_key=Some(u.media_key.to_vec().into());$m.file_sha256=Some(u.file_sha256.to_vec().into());$m.file_enc_sha256=Some(u.file_enc_sha256.to_vec().into());$m.file_length=Some(u.file_length);$m.mimetype=Some(mime.into());};}
            match kind{
                MediaType::Image=>{let mut m=wa::message::ImageMessage::default();fields!(m);msg.image_message=MessageField::some(m);}
                MediaType::Video=>{let mut m=wa::message::VideoMessage::default();fields!(m);msg.video_message=MessageField::some(m);}
                MediaType::Audio=>{let mut m=wa::message::AudioMessage::default();fields!(m);m.ptt=Some(voice);msg.audio_message=MessageField::some(m);}
                _=>{let mut m=wa::message::DocumentMessage::default();fields!(m);m.file_name=Some(name);msg.document_message=MessageField::some(m);}
            }
            let sent=s.client.send_message(recipient,msg).await?;
            Ok::<_,anyhow::Error>(sent.message_id.to_string())
        }).await;
        match r{Ok(Ok(remote))=>{s.store.finish(&id,"accepted",&remote)?;Ok(json!({"state":"accepted","message_id":remote,"delivery_verified":false}))},_=>{s.store.finish(&id,"unknown_no_retry","")?;Ok(json!({"state":"unknown_no_retry","retry_unknown":false}))}}
    });
    task.await?
}
pub async fn invoke(s:Arc<App>,n:&str,a:Value)->Result<Value>{
    match n{
        "upload_attachment"=>{let name=filename(string(&a,"filename")?)?;let data=decode(string(&a,"data_base64")?)?;let store=s.store.clone();Ok(tokio::task::spawn_blocking(move||store.stage(name,data)).await??)}
        "media_search"=>{let store=s.store.clone();Ok(tokio::task::spawn_blocking(move||store.media_search(a)).await??)}
        "extended_send_file"=>send(s,a,false).await,
        "extended_send_audio_message"=>send(s,a,true).await,
        _=>bail!("unsupported media tool")
    }
}
#[cfg(test)]mod tests{use super::*;#[test]fn safe_upload(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();assert!(filename("../secret").is_err());assert!(s.load_upload("/etc/passwd").is_err());let a=s.stage("file.txt".into(),b"hello".to_vec()).unwrap();assert_eq!(s.load_upload(a["upload_id"].as_str().unwrap()).unwrap().data,b"hello");assert!(decode("invalid!").is_err());}}

#[cfg(test)]mod sticker_header_tests{use super::*;#[test]fn extended_webp_dimensions(){let mut b=b"RIFF".to_vec();b.extend(22u32.to_le_bytes());b.extend(b"WEBPVP8X");b.extend(10u32.to_le_bytes());b.extend([2,0,0,0,255,1,0,255,1,0]);assert_eq!(sticker_dimensions(&b).unwrap(),(512,512,true));b[25]=2;assert!(sticker_dimensions(&b).is_err());}}
