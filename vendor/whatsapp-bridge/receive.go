package main

// Canonical durable receipt: atomic chat/message write, private bounded fallback
// spool for transient SQLite failures. Never send or download media on replay.
import (
 "bytes"
 "database/sql"
 "crypto/sha256"
 "encoding/json"
 "fmt"
 "os"
 "path/filepath"
 "strings"
 "sync"
 "sync/atomic"
 "time"
)
type receiveRecord struct {
 ID,Chat,Sender,SenderFull,Name,Content,MediaType,Filename,URL,Direct,Source string
 At time.Time
 FromMe bool
 MediaKey,SHA,EncSHA []byte
 Length uint64
}
var receiptLock sync.Mutex
var receiptFailures atomic.Int64
const receiptLimit=1000
const receiptBytes=262144
const receiptTotalBytes=16*1024*1024
const receiptMaxAge=24*time.Hour
func receiptDir() string {return filepath.Join("store","receipt-retry")}
func (r *receiveRecord) sanitize(){
 if strings.HasPrefix(r.MediaType,"view_once_") {
  r.Content=viewOnceLabel(r.MediaType)
  r.Filename,r.URL,r.Direct="","",""
  r.MediaKey,r.SHA,r.EncSHA=nil,nil,nil
  r.Length=0
 }
}
func (s *MessageStore) applyReceipt(r receiveRecord,replay bool) error {
 tx,err:=s.db.Begin()
 if err!=nil{return err}
 defer tx.Rollback()
 _,err=tx.Exec("INSERT INTO chats(jid,name,last_message_time) VALUES(?,?,?) ON CONFLICT(jid) DO UPDATE SET name=CASE WHEN COALESCE(chats.name,'')='' THEN excluded.name ELSE chats.name END,last_message_time=CASE WHEN chats.last_message_time IS NULL OR julianday(excluded.last_message_time)>julianday(chats.last_message_time) THEN excluded.last_message_time ELSE chats.last_message_time END",r.Chat,r.Name,r.At)
 if err!=nil{return err}
 // History and replay may be stale. Retain the canonical caption and
 // existing media identity while permitting recovery of missing metadata.
 if replay || r.Source=="history" {
  var content,typ,filename,url,direct string
  var key,sha,enc []byte
  var length uint64
  err=tx.QueryRow("SELECT COALESCE(content,''),COALESCE(media_type,''),COALESCE(filename,''),COALESCE(url,''),COALESCE(direct_path,''),media_key,file_sha256,file_enc_sha256,COALESCE(file_length,0) FROM messages WHERE id=? AND chat_jid=?",r.ID,r.Chat).Scan(&content,&typ,&filename,&url,&direct,&key,&sha,&enc,&length)
  if err!=nil && err!=sql.ErrNoRows{return err}
  if err==nil && !strings.HasPrefix(r.MediaType,"view_once_"){
   if content!="" {r.Content=""}
   conflict:=typ!="" && (r.MediaType!=typ || len(key)>0 && len(r.MediaKey)>0 && !bytes.Equal(key,r.MediaKey) || len(sha)>0 && len(r.SHA)>0 && !bytes.Equal(sha,r.SHA) || len(enc)>0 && len(r.EncSHA)>0 && !bytes.Equal(enc,r.EncSHA))
   if conflict || strings.HasPrefix(typ,"view_once_"){r.MediaType="";r.Filename="";r.URL="";r.Direct="";r.MediaKey=nil;r.SHA=nil;r.EncSHA=nil;r.Length=0
   }else if typ!="" {
    if filename!=""{r.Filename=""};if url!=""{r.URL=""};if direct!=""{r.Direct=""}
    if len(key)>0{r.MediaKey=nil};if len(sha)>0{r.SHA=nil};if len(enc)>0{r.EncSHA=nil};if length>0{r.Length=0}
   }
  }
 }
 if err=storeMessageSQL(tx,r.ID,r.Chat,r.Sender,r.Content,r.At,r.FromMe,r.MediaType,r.Filename,r.URL,r.MediaKey,r.SHA,r.EncSHA,r.Length,r.Direct);err!=nil{return err}
 // Attention metadata is committed with the original message, not as a second write.
 _,err=tx.Exec("INSERT INTO message_attention VALUES(?,?,?,'unknown',?,?) ON CONFLICT(chat_jid,message_id) DO UPDATE SET sender_jid=CASE WHEN excluded.sender_jid!='' THEN excluded.sender_jid ELSE message_attention.sender_jid END",r.Chat,r.ID,r.SenderFull,r.Source,time.Now().Unix())
 if err!=nil{return err}
 return tx.Commit()
}
func spoolReceipt(dir string,r receiveRecord) error {
 if err:=os.MkdirAll(dir,0700);err!=nil{return err}
 entries,err:=os.ReadDir(dir);if err!=nil{return err}
 data,err:=json.Marshal(r);if err!=nil{return err}
 if len(data)>receiptBytes{return fmt.Errorf("receipt size limit")}
 // Unique record digest; an identical retry cannot reset its age.
 key:=fmt.Sprintf("%x",sha256.Sum256(data))
 target:=filepath.Join(dir,key+".json")
 if _,err:=os.Stat(target);err==nil{return nil}
 if len(entries)>=receiptLimit{return fmt.Errorf("receipt retry capacity exceeded")}
 var size int64
 for _,entry:=range entries{
  info,err:=entry.Info();if err!=nil{return err}
  size+=info.Size()
 }
 if size+int64(len(data))>receiptTotalBytes{return fmt.Errorf("receipt retry storage limit")}
 file,err:=os.CreateTemp(dir,".receipt-");if err!=nil{return err}
 defer os.Remove(file.Name())
 if _,err=file.Write(data);err!=nil{file.Close();return err}
 if err=file.Sync();err!=nil{file.Close();return err}
 if err=file.Close();err!=nil{return err}
 if err=os.Rename(file.Name(),target);err!=nil{return err}
 d,err:=os.Open(dir);if err!=nil{return err};defer d.Close()
 return d.Sync()
}
func (s *MessageStore) receive(r receiveRecord) error {
 if r.ID==""||r.Chat==""||r.At.IsZero(){return fmt.Errorf("invalid receipt identity")}
 r.sanitize()
 if err:=s.applyReceipt(r,false);err==nil{return nil}
 receiptLock.Lock();defer receiptLock.Unlock()
 if err:=spoolReceipt(receiptDir(),r);err!=nil{
  receiptFailures.Add(1);diagnostic("receipt_spool","failed");return fmt.Errorf("receipt persistence failed")
 }
 diagnostic("receipt_spool","queued")
 return nil
}
func (s *MessageStore) replayReceipts(dir string) {
 receiptLock.Lock();defer receiptLock.Unlock()
 entries,err:=os.ReadDir(dir);if err!=nil{return}
 done:=0
 for _,entry:=range entries{
  if done>=25{break}
  if entry.IsDir()||!strings.HasSuffix(entry.Name(),".json"){continue}
  done++
  path:=filepath.Join(dir,entry.Name())
  info,err:=entry.Info();if err!=nil{continue}
  if !info.Mode().IsRegular()||info.Size()>receiptBytes{
   _=os.Rename(path,path+".dead");continue
  }
  data,err:=os.ReadFile(path);if err!=nil{continue}
  var r receiveRecord
  if json.Unmarshal(data,&r)!=nil||r.ID==""||r.Chat==""||r.At.IsZero(){
   _=os.Rename(path,path+".dead");continue
  }
  r.sanitize()
  if err=s.applyReceipt(r,true);err==nil{_ = os.Remove(path)}else{
   // Quarantine an old persistent failure, but never delete it or send anything.
   // A storage outage is not resolved by retrying every remaining row in one pass.
   if time.Since(info.ModTime())>=receiptMaxAge{_ = os.Rename(path,path+".dead");continue}
   diagnostic("receipt_replay","failed");break
  }
 }
}
func (s *MessageStore) recoverReceipts(){
 s.replayReceipts(receiptDir())
 ticker:=time.NewTicker(10*time.Second);defer ticker.Stop()
 for range ticker.C{s.replayReceipts(receiptDir())}
}
func receiptHealth() map[string]any {
 pending,dead:=0,0
 var size int64
 var oldest int64
 accessible:=true
 if entries,err:=os.ReadDir(receiptDir());err==nil{
  for _,e:=range entries{
   info,err:=e.Info();if err!=nil{accessible=false;continue}
   size+=info.Size()
   if strings.HasSuffix(e.Name(),".json"){pending++;age:=int64(time.Since(info.ModTime()).Seconds());if age>oldest{oldest=age}}
   if strings.HasSuffix(e.Name(),".dead"){dead++}
  }
 }else if !os.IsNotExist(err){accessible=false}
 return map[string]any{"pending":pending,"dead":dead,"oldest_pending_seconds":oldest,"spool_bytes":size,"spool_accessible":accessible,"persistence_failures_since_start":receiptFailures.Load(),"history_complete":false}
}
