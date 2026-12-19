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
    pub(crate) fn self_marker(&self)->String{format!("self-media:{}",self.sha.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""))}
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
#[derive(QueryableByName)]struct UploadMetadata{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]filename:String}
#[derive(QueryableByName)]struct Size{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Hit{#[diesel(sql_type=Text)]chat_jid:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]sender:String,#[diesel(sql_type=Text)]content:String,#[diesel(sql_type=BigInt)]ms:i64,#[diesel(sql_type=Text)]media_type:String,#[diesel(sql_type=Text)]filename:String,#[diesel(sql_type=Integer)]download_available:i32}
impl Store{
    pub fn save_descriptor(&self,chat:&str,id:&str,d:&Descriptor)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO media_refs(chat,id,payload) VALUES(?,?,?) ON CONFLICT(chat,id) DO NOTHING").bind::<Text,_>(chat).bind::<Text,_>(id).bind::<Text,_>(serde_json::to_string(d)?).execute(&mut *c)?;Ok(())
    }
    pub(crate) fn descriptor(&self,chat:&str,id:&str)->Result<Descriptor>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let row=sql_query("SELECT payload FROM media_refs WHERE chat=? AND id=?").bind::<Text,_>(chat).bind::<Text,_>(id).get_result::<Payload>(&mut *c)?;
        let d:Descriptor=serde_json::from_str(&row.payload)?;
        ensure!(d.length>0&&d.length<=MAX as u64&&d.key.len()==32&&d.enc.len()==32&&d.sha.len()==32&&d.path.starts_with('/')&&!d.path.starts_with("//")&&d.path.len()<=4096&&!d.path.chars().any(|c|c.is_control()||c=='\\'),"invalid media reference");Ok(d)
    }
    pub(crate) fn stage(&self,name:String,data:Vec<u8>)->Result<Value>{
        let name=filename(&name)?;ensure!(!data.is_empty()&&data.len()<=MAX,"invalid attachment size");
        let bytes=data.len();let hash=format!("{:x}",Sha256::digest(&data));let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            sql_query("DELETE FROM uploads WHERE expires_ms<=?").bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
            let total=sql_query("SELECT COALESCE(SUM(length(data)),0) AS n FROM uploads").get_result::<Size>(c)?.n;
            ensure!(total+data.len() as i64<=30_000_000,"upload storage quota");
            let row=sql_query("INSERT INTO uploads(id,filename,data,expires_ms) VALUES(lower(hex(randomblob(16))),?,?,?) RETURNING id,filename")
                .bind::<Text,_>(&name).bind::<Binary,_>(&data).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()+3_600_000).get_result::<UploadMetadata>(c)?;
            Ok(json!({"upload_id":row.id,"sha256":hash,"filename":row.filename,"bytes":bytes,"expires_in_seconds":3600}))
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
// Stream into an anonymous file and expose it only after upstream integrity
// checks succeed. No partially decrypted bytes are returned to HTTP callers.
pub(crate) async fn download_file(s:&App,chat:String,id:String)->Result<(std::fs::File,u64)>{
    ensure!(s.connected.load(Ordering::Acquire),"not connected");
    let store=s.store.clone();let root=s.root.clone();
    let (d,file)=tokio::task::spawn_blocking(move||->Result<_>{
        let d=store.descriptor(&chat,&id)?;
        let file=tempfile::tempfile_in(root)?;
        Ok((d,file))
    }).await??;
    let file=tokio::time::timeout(Duration::from_secs(50),s.client.download_to_writer(&d,file,DownloadLimits::new(MAX as u64+64,MAX as u64))).await??;
    tokio::task::spawn_blocking(move||->Result<_>{
        use std::io::{Seek,SeekFrom};
        let mut file=file;let size=file.metadata()?.len();
        ensure!(size==d.length&&size<=MAX as u64,"media length mismatch");
        file.seek(SeekFrom::Start(0))?;
        Ok((file,size))
    }).await?
}
// Independent positional readers support upstream retry/resume without a
// named ciphertext path or shared file cursor.
struct FileUpload{file:Arc<std::fs::File>,len:u64}
struct PosReader{file:Arc<std::fs::File>,offset:u64}
impl std::io::Read for PosReader{
    fn read(&mut self,buf:&mut [u8])->std::io::Result<usize>{
        use std::os::unix::fs::FileExt;
        let n=self.file.read_at(buf,self.offset)?;
        self.offset=self.offset.saturating_add(n as u64);Ok(n)
    }
}
impl whatsapp_rust::wacore::upload::UploadSource for FileUpload{
    fn len(&self)->u64{self.len}
    fn reader_from(&self,offset:u64)->std::io::Result<Box<dyn std::io::Read+Send>>{
        if offset>self.len{return Err(std::io::ErrorKind::InvalidInput.into())}
        Ok(Box::new(PosReader{file:self.file.clone(),offset}))
    }
}
pub(crate) async fn send_document_file(s:Arc<App>,chat:String,name:String,id:String,file:std::fs::File,permit:tokio::sync::OwnedSemaphorePermit)->Result<Value>{
    use whatsapp_rust::wacore::upload::encrypt_media_streaming;
    let name=filename(&name)?;
    ensure!(valid_id(&id),"invalid request id");
    let recipient:Jid=chat.parse().map_err(|_|anyhow::anyhow!("invalid recipient"))?;
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    let root=s.root.clone();
    let (source,info,permit)=tokio::task::spawn_blocking(move||->Result<_>{
        use std::io::{Seek,SeekFrom};
        let mut file=file;let size=file.metadata()?.len();
        ensure!(size>0&&size<=MAX as u64,"media limit");
        file.seek(SeekFrom::Start(0))?;
        let mut encrypted=tempfile::tempfile_in(root)?;
        let info=encrypt_media_streaming(file,&mut encrypted,MediaType::Document)?;
        ensure!(info.file_length==size,"media length mismatch");
        let len=encrypted.metadata()?.len();
        Ok((FileUpload{file:Arc::new(encrypted),len},info,permit))
    }).await??;
    let hash=info.file_sha256.iter().map(|b|format!("{b:02x}")).collect::<String>();
    let fp=crate::store::fingerprint("rest_send_document",&json!({"recipient":chat,"filename":name,"sha256":hash}));
    if let Some(value)=s.store.replay(&id,&fp)?{return Ok(value)}
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    tokio::spawn(async move{
        let _permit=permit;
        let upload=tokio::time::timeout(Duration::from_secs(40),s.client.upload_stream(source,info,MediaType::Document)).await;
        let u=match upload{Ok(Ok(u))=>u,_=>{s.store.finish(&id,"blocked_before_dispatch","")?;return Ok(json!({"state":"blocked_before_dispatch","reason":"upload_failed","delivery_verified":false}))}};
        if allow_write(&s).is_err(){s.store.finish(&id,"blocked_before_dispatch","")?;return Ok(json!({"state":"blocked_before_dispatch","reason":"pause_changed","delivery_verified":false}))}
        let mut m=wa::message::DocumentMessage::default();
        m.url=Some(u.url);m.direct_path=Some(u.direct_path);m.media_key=Some(u.media_key.to_vec().into());
        m.file_sha256=Some(u.file_sha256.to_vec().into());m.file_enc_sha256=Some(u.file_enc_sha256.to_vec().into());
        m.file_length=Some(u.file_length);m.mimetype=Some("application/octet-stream".into());m.file_name=Some(name);
        let mut msg=wa::Message::default();msg.document_message=MessageField::some(m);
        match tokio::time::timeout(Duration::from_secs(25),s.client.send_message(recipient,msg)).await{
            Ok(Ok(sent))=>{let remote=sent.message_id.to_string();s.store.finish(&id,"accepted",&remote)?;Ok(json!({"state":"accepted","message_id":remote,"delivery_verified":false}))},
            _=>{s.store.finish(&id,"unknown_no_retry","")?;Ok(json!({"state":"unknown_no_retry","retry_unknown":false}))}
        }
    }).await?
}
#[cfg(test)]
#[test]
fn upload_readers_have_independent_offsets(){
    use std::io::{Read,Write};
    use whatsapp_rust::wacore::upload::UploadSource;
    let mut f=tempfile::tempfile().unwrap();f.write_all(b"abcdef").unwrap();
    let src=FileUpload{file:Arc::new(f),len:6};
    let mut a=src.reader_from(1).unwrap();let mut b=src.reader_from(3).unwrap();
    let mut x=[0;2];a.read_exact(&mut x).unwrap();assert_eq!(&x,b"bc");
    b.read_exact(&mut x).unwrap();assert_eq!(&x,b"de");
    a.read_exact(&mut x).unwrap();assert_eq!(&x,b"de");
    assert!(src.reader_from(7).is_err());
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
fn transcode(bytes:Vec<u8>)->Result<Vec<u8>>{transcode_inner(bytes,false)}
fn transcode_inner(bytes:Vec<u8>,synthetic_diagnostics:bool)->Result<Vec<u8>>{
    use std::{io::{Read,Write},process::{Command,Stdio},os::unix::process::CommandExt};
    ensure!(!bytes.is_empty()&&bytes.len()<=MAX,"invalid audio size");
    let format=if bytes.starts_with(b"RIFF")&&bytes.get(8..12)==Some(b"WAVE"){"wav"}else if bytes.starts_with(b"ID3")||bytes.get(..2).is_some_and(|b|b[0]==0xff&&b[1]&0xe0==0xe0){"mp3"}else if bytes.starts_with(b"fLaC"){"flac"}else if bytes.starts_with(b"OggS"){"ogg"}else if bytes.get(4..8)==Some(b"ftyp"){"mov"}else{bail!("unsupported audio format")};
    static AUDIO_WORKER:std::sync::Mutex<()>=std::sync::Mutex::new(());
    let _slot=AUDIO_WORKER.try_lock().map_err(|_|anyhow::anyhow!("audio converter busy"))?;
    // Bound decoder, encoder and filter threads independently. FFmpeg still starts muxer/filter pthreads;
    // a 512 MiB virtual-address cap produced pthread_create(EAGAIN) on the CI runtime.
    // Limit stack reservation per thread and keep a 1 GiB virtual-address ceiling.
    let mut cmd=Command::new("/usr/bin/timeout");
    cmd.process_group(0).args(["--kill-after=2s","20s","/usr/bin/ffmpeg","-v","error","-nostdin","-cpucount","1","-filter_threads","1","-filter_complex_threads","1","-threads","1","-protocol_whitelist","pipe","-f",format,"-i","pipe:0","-map","0:a:0","-vn","-sn","-dn","-t","300","-threads","1","-ac","1","-ar","48000","-c:a","libopus","-b:a","24k","-f","ogg","pipe:1"]).env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(if synthetic_diagnostics{Stdio::inherit()}else{Stdio::null()});
    unsafe{cmd.pre_exec(||{let cpu=libc::rlimit{rlim_cur:10,rlim_max:12};let mem=libc::rlimit{rlim_cur:1024*1024*1024,rlim_max:1024*1024*1024};let stack=libc::rlimit{rlim_cur:2*1024*1024,rlim_max:2*1024*1024};if libc::setrlimit(libc::RLIMIT_CPU,&cpu)!=0||libc::setrlimit(libc::RLIMIT_STACK,&stack)!=0||libc::setrlimit(libc::RLIMIT_AS,&mem)!=0{return Err(std::io::Error::last_os_error())}
        #[cfg(target_os="linux")]
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)!=0{return Err(std::io::Error::last_os_error())}Ok(())});}
    crate::media_sandbox::prepare(&mut cmd)?;
    let mut child=cmd.spawn()?;let mut stdin=child.stdin.take().context("audio input")?;
    let writer=std::thread::spawn(move||stdin.write_all(&bytes));
    let mut out=Vec::new();let read=child.stdout.take().context("audio output")?.take(MAX as u64+1).read_to_end(&mut out);
    if read.is_err()||out.len()>MAX{unsafe{libc::kill(-(child.id() as i32),libc::SIGKILL);};let _=child.kill();}
    let status=child.wait()?;let wrote=writer.join().map_err(|_|anyhow::anyhow!("audio writer failed"))?;
    read?;wrote?;ensure!(status.success(),"audio converter exited unsuccessfully ({status})");ensure!(out.len()<=MAX,"audio conversion exceeded output limit");ensure!(mime("",&out).0=="audio/ogg","audio converter produced non-Opus output");Ok(out)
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
struct StickerGuard{job:crate::autopilot::Job,fp:String,policy:Value,memory:Vec<Value>}
fn sticker_guard(st:&Store,guard:Option<&StickerGuard>,chat:&str,sticker:&str)->Result<()>{
 if let Some(g)=guard{
  ensure!(st.owner_hold(chat)?<=chrono::Utc::now().timestamp_millis(),"owner active");
  ensure!(crate::autopilot::enabled()&&crate::context_engine::grants_current(st,chat,&g.memory),"sticker authorization changed");
  ensure!(g.job.chat==chat&&g.policy["mode"]=="automatic"&&crate::autopilot::eligible(&g.policy,&g.job)&&st.policy(chat)?==g.policy&&!st.pause()?&&crate::global_mode::permits_chat(st,"messages",chat),"sticker policy changed");
  ensure!(crate::autopilot::private_chat(chat)&&g.policy["allow_freeform"]==true&&g.policy["stickers_enabled"]!=false&&sticker.len()==64,"sticker not approved");
  let c=st.conversation(chat,20)?;ensure!(c["reply_to"]==g.job.id&&c["context_fingerprint"]==g.fp,"sticker context changed");
 }Ok(())
}
pub(crate) async fn send_auto_sticker(s:Arc<App>,j:&crate::autopilot::Job,fp:&str,p:&Value,sticker:&str,id:String,memory:&[Value])->Result<Value>{
 let peer:Jid=j.chat.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;
 let g=StickerGuard{job:crate::autopilot::Job{chat:j.chat.clone(),id:j.id.clone(),timestamp_ms:j.timestamp_ms},fp:fp.into(),policy:p.clone(),memory:memory.to_vec()};
 send_sticker(s,json!({}),id,peer,sticker,Some(g)).await
}
async fn send_sticker(s:Arc<App>,a:Value,id:String,recipient:Jid,sticker_id:&str,guard:Option<StickerGuard>)->Result<Value>{
    ensure!(a["file_content_base64"].is_null()&&a["filename"].is_null(),"sticker requires only the library ID");
    let chat=recipient.to_string();
    let fp=crate::store::fingerprint("send_sticker",&json!({"recipient":chat,"sticker_id":sticker_id}));
    if let Some(v)=s.store.replay(&id,&fp)?{return Ok(v)}
    sticker_guard(&s.store,guard.as_ref(),&chat,sticker_id)?;
    let data=if let Some(g)=guard.as_ref(){s.store.sticker_for_auto_send(sticker_id,&chat,&g.policy)?}else{s.store.sticker_for_send(sticker_id,&chat)?};
    let (width,height,animated)=sticker_dimensions(&data)?;
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    let sticker_id=sticker_id.to_owned();
    tokio::spawn(async move{
        let upload=tokio::time::timeout(Duration::from_secs(40),s.client.upload(data,MediaType::Sticker,UploadOptions::default())).await;
        let u=match upload{Ok(Ok(u))=>u,_=>{s.store.finish(&id,"blocked_before_dispatch","")?;return Ok(json!({"state":"blocked_before_dispatch","reason":"upload_failed","delivery_verified":false}))}};
        if allow_write(&s).is_err()||sticker_guard(&s.store,guard.as_ref(),&chat,&sticker_id).is_err()||if let Some(g)=guard.as_ref(){s.store.sticker_for_auto_send(&sticker_id,&chat,&g.policy).is_err()}else{s.store.sticker_for_send(&sticker_id,&chat).is_err()}{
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
    let resolved=super::assistant::resolve(&s,string(&a,"recipient")?).await?;if resolved["ambiguous"]==true{return Ok(json!({"status":"recipient_unresolved","candidates":resolved["candidates"],"recommended_contact":resolved["recommended_contact"],"requires_owner_selection":true,"messages_sent":0}));}
    let recipient:Jid=resolved["chat_jid"].as_str().context("missing recipient")?.parse().map_err(|_|anyhow::anyhow!("invalid recipient"))?;
    let strip_exif=a["strip_exif"].as_bool().unwrap_or(false);
    ensure!(!strip_exif||!voice,"EXIF removal only supports JPEG documents/images");
    let file=a["file_content_base64"].as_str();let path=a["media_path"].as_str();ensure!(file.is_some()!=path.is_some(),"provide one attachment source");
    if let Some(sticker_id)=path.and_then(|p|p.strip_prefix("sticker:")){ensure!(!voice&&!strip_exif,"sticker is not audio or JPEG");let sticker_id=sticker_id.to_owned();return send_sticker(s,a,id,recipient,&sticker_id,None).await}
    let (mut name,mut data)=if let Some(v)=file{(filename(a["filename"].as_str().unwrap_or("attachment.bin"))?,decode(v)?)}else{let u=s.store.load_upload(path.unwrap())?;(filename(a["filename"].as_str().unwrap_or(&u.filename))?,u.data)};
    ensure!(!data.is_empty()&&data.len()<=MAX,"invalid media size");
    let original_hash=format!("{:x}",Sha256::digest(&data));
    if strip_exif{crate::jpeg_privacy::strip_jpeg_app1(&mut data)?;}
    if voice&&mime(&name,&data).0!="audio/ogg"{data=tokio::task::spawn_blocking(move||transcode(data)).await??;name="voice.ogg".into();}
    let (mime,mut kind)=mime(&name,&data);ensure!(!voice||mime=="audio/ogg","voice requires Ogg Opus");
    if kind==MediaType::Sticker{kind=MediaType::Document;} // Raw files never bypass the library grant.
    allow_write(&s).map_err(|_|anyhow::anyhow!("writes paused"))?;
    let mut binding=json!({"recipient":recipient.to_string(),"filename":name,"sha256":original_hash});
    if strip_exif{binding["strip_exif"]=json!(true);}
    let fp=crate::store::fingerprint(if voice{"send_audio"}else{"send_file"},&binding);
    if !s.store.claim_bound(&id,&fp)?{return s.store.replay(&id,&fp)?.context("dispatch missing")}
    let task=tokio::spawn(async move{
        let r=tokio::time::timeout(Duration::from_secs(65),async{
            let u=s.client.upload(data,kind,UploadOptions::default()).await?;
            if crate::organizer::owner_chat(&s.client,&recipient.to_string()){
                let marker=format!("self-media:{}",u.file_sha256.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""));
                s.store.mark_self_generated(&marker)?;
            }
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
#[cfg(test)]mod tests{use super::*;#[test]fn safe_upload(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();assert!(filename("../secret").is_err());assert!(s.load_upload("/etc/passwd").is_err());let a=s.stage("file.txt".into(),b"hello".to_vec()).unwrap();assert_eq!(a["bytes"],5);assert_eq!(a["filename"],"file.txt");assert_eq!(a["sha256"],format!("{:x}",Sha256::digest(b"hello")));assert_eq!(s.load_upload(a["upload_id"].as_str().unwrap()).unwrap().data,b"hello");assert!(decode("invalid!").is_err());}}

#[cfg(test)]mod sticker_header_tests{use super::*;#[test]fn extended_webp_dimensions(){let mut b=b"RIFF".to_vec();b.extend(22u32.to_le_bytes());b.extend(b"WEBPVP8X");b.extend(10u32.to_le_bytes());b.extend([2,0,0,0,255,1,0,255,1,0]);assert_eq!(sticker_dimensions(&b).unwrap(),(512,512,true));b[25]=2;assert!(sticker_dimensions(&b).is_err());}}

pub(crate) fn qualification_test()->Result<()>{
    // One second of synthetic, mono PCM. Never use an account's audio.
    let samples=16_000u32;let n=samples*2;let mut wav=Vec::new();
    wav.extend_from_slice(b"RIFF");wav.extend_from_slice(&(36+n).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");wav.extend_from_slice(&n.to_le_bytes());
    for i in 0..samples{let sample=if i%36<18{1000i16}else{-1000i16};wav.extend_from_slice(&sample.to_le_bytes());}
    let ogg=transcode_inner(wav,true).context("synthetic WAV qualification")?;
    ensure!(ogg.starts_with(b"OggS")&&ogg.windows(8).any(|w|w==b"OpusHead"),"audio qualification format");
    let again=transcode_inner(ogg,true).context("synthetic Opus roundtrip qualification")?;
    ensure!(again.starts_with(b"OggS")&&again.windows(8).any(|w|w==b"OpusHead"),"audio qualification roundtrip");
    ensure!(transcode(b"not audio".to_vec()).is_err(),"audio qualification invalid input accepted");
    println!("media-qualification: synthetic WAV and Opus roundtrip under limits; invalid input rejected");
    Ok(())
}
