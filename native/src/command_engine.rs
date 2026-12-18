//! V18 deterministic self-chat command registry. Parsing has no side effects.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Command<'a>{Help,Status(Option<&'a str>),Memory(&'a str),Why(&'a str),Start(Option<&'a str>),StartInstruction(&'a str,&'a str),Stop(Option<&'a str>),Pause(&'a str,u64),Forget(Option<&'a str>,bool),Legacy(&'a str)}
pub fn parse(text:&str)->Option<Command<'_>>{
 if text.len()>2000||text.contains(['\r','\0']){return None}
 if let Some((head,tail))=text.split_once('\n'){if let Some(Command::Start(Some(who)))=parse(head){if natural(tail){return Some(Command::StartInstruction(who,tail.trim()))}}return None}
 let text=text.trim();
 let (head,arg)=text.split_once(char::is_whitespace).map(|(h,a)|(h,a.trim())).unwrap_or((text,""));
 if !BUILTINS.iter().any(|(name,_,_)|*name==head){return None}
 match head{
 "/help" if arg.is_empty()=>Some(Command::Help),
 "/status" if arg.len()<=128=>Some(Command::Status((!arg.is_empty()).then_some(arg))),
 "/memory" if !arg.is_empty()&&arg.len()<=128=>Some(Command::Memory(arg)),
 "/why" if !arg.is_empty()&&arg.len()<=128=>Some(Command::Why(arg)),
 "/start" if arg.len()<=128=>Some(Command::Start((!arg.is_empty()).then_some(arg))),
 "/stop" if arg.len()<=128=>Some(Command::Stop((!arg.is_empty()).then_some(arg))),
 "/pause"=>parse_pause(arg),
 "/forget"=>parse_forget(arg),
 "/wa" if !arg.is_empty()=>Some(Command::Legacy(arg)),
 _=>None
 }
}
fn parse_forget(arg:&str)->Option<Command<'_>>{
 if arg.is_empty(){return Some(Command::Forget(None,false))}
 let (id,confirm)=if let Some(id)=arg.strip_suffix(" conferma"){(id,true)}else{(arg,false)};
 if !(16..=128).contains(&id.len())||!id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){return None}
 Some(Command::Forget(Some(id),confirm))
}
fn parse_pause(arg:&str)->Option<Command<'_>>{
 let (rest,unit)=arg.rsplit_once(' ')?;
 let (who,n)=rest.rsplit_once(' ')?;
 let who=who.trim();if who.is_empty()||who.len()>128{return None}
 let n=n.parse::<u64>().ok()?;
 let mins=match unit{"minuto"|"minuti"|"min"=>n,"ora"|"ore"=>n.checked_mul(60)?,_=>return None};
 if !(1..=1440).contains(&mins){return None}Some(Command::Pause(who,mins))
}
pub fn natural(text:&str)->bool{let t=text.trim();!t.is_empty()&&t.len()<=2000&&!t.starts_with('/')&&!t.starts_with("WaCopilot — ")&&!t.starts_with("Bea — ")&&!t.contains(['\n','\r','\0'])}
pub fn accepts(text:&str)->bool{parse(text).is_some()}
pub const HELP:&str="Comandi: /help, /status [contatto], /memory <contatto>, /why <contatto>, /start [contatto], /stop [contatto], /pause <contatto> 30 minuti, /forget [ID memoria]. /start riattiva soltanto autorizzazioni già concesse. Compatibilità: /wa status, /wa digest, /wa memory <ricerca>, /wa remind. Dopo /start <contatto> puoi descrivere una bozza, anche con un vocale o un allegato con didascalia. Scrivi invia soltanto dopo aver letto la bozza; la voce non conferma invii. Il contesto dura 10 minuti.";
#[cfg(test)]mod tests{use super::*;#[test]fn exact_slash_and_legacy(){assert_eq!(parse("/status Rita Esempio"),Some(Command::Status(Some("Rita Esempio"))));assert_eq!(parse("/memory Rita"),Some(Command::Memory("Rita")));assert_eq!(parse("/wa status"),Some(Command::Legacy("status")));assert_eq!(parse("/help"),Some(Command::Help));}#[test]fn rejects_multiline_unrecognized_and_implicit_commands(){for x in ["Ciao /help","/help\n/stop","/pause X 0 minuti","/memory","/help foo","/status\0"]{assert!(!accepts(x));}}}

#[cfg(test)]mod controls{use super::*;#[test]fn parses_names_and_duration_without_ai(){assert_eq!(parse("/start"),Some(Command::Start(None)));assert_eq!(parse("/stop Mario Rossi"),Some(Command::Stop(Some("Mario Rossi"))));assert_eq!(parse("/pause Mario Rossi 2 ore"),Some(Command::Pause("Mario Rossi",120)));assert!(!accepts("/pause Mario Rossi 25 ore"));assert!(!accepts("/pause Mario Rossi 10"));}}

#[cfg(test)]mod followup_tests{use super::*;#[test]fn combined_start_only_accepts_plain_instruction(){assert_eq!(parse("/start Mario Rossi\nChiedigli se è libero sabato"),Some(Command::StartInstruction("Mario Rossi","Chiedigli se è libero sabato")));assert!(!accepts("/start Mario\n/stop"));assert!(!natural("WaCopilot — invia"));assert!(natural("invia"));}}

#[cfg(test)]mod forget_parser_tests{use super::*;#[test]fn exact_memory_id_and_explicit_confirmation(){assert_eq!(parse("/forget"),Some(Command::Forget(None,false)));assert_eq!(parse("/forget fixture-memory-id conferma"),Some(Command::Forget(Some("fixture-memory-id"),true)));assert!(!accepts("/forget tutto"));assert!(!accepts("/forget fixture-memory-id conferma ora"));}}

pub const BUILTINS:&[(&str,&str,&str)]=&[("/help","/help","read"),("/status","/status [contatto]","read"),("/memory","/memory <contatto>","read"),("/why","/why <contatto>","read"),("/start","/start [contatto]","existing_grant_only"),("/stop","/stop [contatto]","pause"),("/pause","/pause <contatto> <durata>","pause"),("/forget","/forget <ID> [conferma]","two_phase_delete"),("/wa","/wa <legacy>","legacy")];
pub fn catalog()->serde_json::Value{serde_json::json!({"schema_version":1,"extensions_enabled":false,"commands":BUILTINS.iter().map(|(name,syntax,effect)|serde_json::json!({"name":name,"syntax":syntax,"effect":effect,"source":"builtin"})).collect::<Vec<_>>()})}
#[cfg(test)]mod registry_tests{use super::*;#[test]fn names_unique_and_reserved(){let mut names=std::collections::HashSet::new();for(name,_,_)in BUILTINS{assert!(names.insert(name));assert!(name.starts_with('/'));}assert_eq!(catalog()["extensions_enabled"],false);}}

use anyhow::{Result,Context,ensure};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use crate::store::Store;
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum ExtensionOp{Status,Memory,Why,Project,Budget,Work}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Extension{ name:String,description:String,operation:ExtensionOp,#[serde(default)]fixed_argument:String,#[serde(default)]allowed_arguments:Vec<String>,#[serde(default="extension_enabled")]enabled:bool,#[serde(default="extension_rate")]max_runs_per_minute:u32 }
fn extension_enabled()->bool{true}
fn extension_rate()->u32{5}
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,SqliteConnection,sql_types::{Text,BigInt}};
pub(crate) fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v20_extension_invocations(seq INTEGER PRIMARY KEY AUTOINCREMENT,name TEXT NOT NULL,revision INTEGER NOT NULL,at_ms INTEGER NOT NULL)").execute(c)?;
 sql_query("CREATE INDEX IF NOT EXISTS v20_extension_invocations_recent ON v20_extension_invocations(name,at_ms)").execute(c)?;
 Ok(())
}
#[derive(QueryableByName)]struct InvocationCount{#[diesel(sql_type=BigInt)]n:i64}
fn reserve_extension(st:&Store,name:&str,rev:i64,limit:u32,at:i64)->Result<()>{
 let mut c=st.0.lock()?;
 c.transaction::<_,anyhow::Error,_>(|c|{
  let count=sql_query("SELECT COUNT(*) AS n FROM v20_extension_invocations WHERE name=? AND at_ms>?").bind::<Text,_>(name).bind::<BigInt,_>(at.saturating_sub(60000)).get_result::<InvocationCount>(c)?.n;
  let total=sql_query("SELECT COUNT(*) AS n FROM v20_extension_invocations WHERE at_ms>?").bind::<BigInt,_>(at.saturating_sub(60000)).get_result::<InvocationCount>(c)?.n;
  ensure!(count<i64::from(limit)&&total<60,"extension rate limit");
  sql_query("INSERT INTO v20_extension_invocations(name,revision,at_ms) VALUES(?,?,?)").bind::<Text,_>(name).bind::<BigInt,_>(rev).bind::<BigInt,_>(at).execute(c)?;
  sql_query("DELETE FROM v20_extension_invocations WHERE at_ms<=? AND seq NOT IN (SELECT seq FROM v20_extension_invocations ORDER BY seq DESC LIMIT 512)").bind::<BigInt,_>(at.saturating_sub(60000)).execute(c)?;
  Ok(())
 })
}
fn extension_name(s:&str)->bool{
 let Some(n)=s.strip_prefix('/')else{return false};
 (2..=32).contains(&n.len())&&n.as_bytes()[0].is_ascii_lowercase()&&n.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'||b==b'_')&&!BUILTINS.iter().any(|(x,_,_)|*x==s)
}
pub fn custom_candidate(text:&str)->Option<(&str,&str)>{
 if text.len()>512||text.contains(['\n','\r','\0']){return None}
 let text=text.trim();let (name,arg)=text.split_once(char::is_whitespace).map(|(h,a)|(h,a.trim())).unwrap_or((text,""));
 (extension_name(name)&&arg.len()<=128).then_some((name,arg))
}
fn parse_extensions(v:&Value)->Result<Vec<Extension>>{
 let rows:Vec<Extension>=serde_json::from_value(v.clone()).context("invalid command definitions")?;
 ensure!(rows.len()<=32,"extension registry limit");
 let mut names=std::collections::HashSet::new();
 for x in &rows{
  ensure!(extension_name(&x.name)&&names.insert(x.name.clone()),"invalid or duplicate command name");
  ensure!(!x.description.trim().is_empty()&&x.description.len()<=160&&!x.description.chars().any(char::is_control)&&!crate::memory_backfill::credential_hint(&x.description),"invalid command description");
  ensure!(x.fixed_argument.len()<=128&&!x.fixed_argument.chars().any(char::is_control)&&!x.fixed_argument.starts_with('/')&&!crate::memory_backfill::credential_hint(&x.fixed_argument),"invalid fixed command argument");
  ensure!((1..=10).contains(&x.max_runs_per_minute)&&x.allowed_arguments.len()<=16,"extension resource limit");
  let mut args=std::collections::HashSet::new();
  for a in &x.allowed_arguments{ensure!(!a.is_empty()&&a.trim()==a&&a.len()<=128&&!a.chars().any(char::is_control)&&!a.starts_with('/')&&!crate::memory_backfill::credential_hint(a)&&args.insert(a),"invalid or duplicate allowed argument");}
  ensure!(x.fixed_argument.is_empty()||x.allowed_arguments.is_empty(),"choose fixed or allowed arguments");
  if matches!(x.operation,ExtensionOp::Budget|ExtensionOp::Work){ensure!(x.fixed_argument.is_empty()&&x.allowed_arguments.is_empty(),"command does not accept arguments");}
 }
 Ok(rows)
}
fn config(st:&Store)->Result<(i64,Vec<Extension>)>{
 let v=st.dash_setting("v18_command_extensions")?;
 if v.is_null(){return Ok((0,vec![]))}
 let rev=v["revision"].as_i64().context("extension revision invalid")?;
 Ok((rev,parse_extensions(&v["extensions"])?))
}
pub fn extension_status(st:&Store)->Result<Value>{
 let (revision,rows)=config(st)?;
 Ok(json!({"schema_version":2,"revision":revision,"extensions":rows,"sandbox":"bounded_declarative_read_only","arbitrary_code":false,"network_access":false,"filesystem_access":false,"third_party_actions":false,"marketplace":false,"exact_argument_allowlist":true,"persistent_rate_limits":true,"global_runs_per_minute":60,"execution_receipt":"admission_only","legacy_unscoped_sensitive_commands":"blocked_until_explicit_scope"}))
}
static EXT_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());
pub fn save_extensions(st:&Store,v:&Value,expected:i64)->Result<Value>{
 let rows=parse_extensions(v)?;let _guard=EXT_LOCK.lock().map_err(|_|anyhow::anyhow!("extension registry unavailable"))?;
 let (revision,_)=config(st)?;ensure!(revision==expected,"extension_revision_conflict");
 let revision=revision.checked_add(1).context("extension revision overflow")?;
 st.dash_save("v18_command_extensions",&json!({"revision":revision,"extensions":rows}))?;
 extension_status(st)
}
// Save under the exact owner session within the same SQL transaction.
pub(crate) fn save_extensions_owner(st:&Store,owner:&crate::dashboard::OwnerSession<'_>,v:&Value,expected:i64)->Result<Value>{
 let rows=parse_extensions(v)?;let _guard=EXT_LOCK.lock().map_err(|_|anyhow::anyhow!("extension registry unavailable"))?;
 let mut c=st.0.lock()?;
 #[derive(QueryableByName)]struct Raw{#[diesel(sql_type=Text)]value:String}
 c.transaction::<_,anyhow::Error,_>(|c|{
  owner.require(c)?;
  let raw=sql_query("SELECT value FROM settings WHERE key='dashboard:v18_command_extensions'").load::<Raw>(c)?.pop();
  let rev=match raw{None=>0,Some(r)=>serde_json::from_str::<Value>(&r.value)?["revision"].as_i64().context("extension revision invalid")?};
  ensure!(rev==expected,"extension_revision_conflict");
  let next=rev.checked_add(1).context("extension revision overflow")?;
  sql_query("INSERT INTO settings(key,value) VALUES('dashboard:v18_command_extensions',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind::<Text,_>(json!({"revision":next,"extensions":rows}).to_string()).execute(c)?;
  Ok(())
 })?;
 drop(c);crate::events::publish("settings");crate::ops_log::emit("extension","configuration","saved",rows.len() as u64,0);extension_status(st)
}
pub(crate) fn guardian_reconcile(st:&Store,now:i64)->Result<Value>{
 let _guard=EXT_LOCK.lock().map_err(|_|anyhow::anyhow!("extension registry unavailable"))?;
 let (_,rows)=config(st)?;
 let mut c=st.0.lock()?;
 c.transaction::<_,anyhow::Error,_>(|c|{
  let removed=sql_query("DELETE FROM v20_extension_invocations WHERE at_ms<=? AND seq NOT IN (SELECT seq FROM v20_extension_invocations ORDER BY seq DESC LIMIT 512)").bind::<BigInt,_>(now.saturating_sub(60000)).execute(c)?;
  let v=json!({"registered":rows.len(),"enabled":rows.iter().filter(|x|x.enabled).count(),"pruned":removed,"global_rate_limit":60,"arbitrary_code":false});
  crate::guardian::record_repair(c,"extension_receipt_cleanup",removed,&v,now)?;Ok(v)
 })
}
pub enum ExtensionInvocation{Builtin(String),Project(String),Budget,Work}
pub fn resolve_extension(st:&Store,text:&str)->Result<Option<ExtensionInvocation>>{
 let Some((name,arg))=custom_candidate(text)else{return Ok(None)};
 let _guard=EXT_LOCK.lock().map_err(|_|anyhow::anyhow!("extension registry unavailable"))?;
 let (revision,rows)=config(st)?;let Some(x)=rows.into_iter().find(|x|x.name==name)else{return Ok(None)};
 ensure!(x.enabled,"extension disabled");
 ensure!(x.fixed_argument.is_empty()||arg.is_empty(),"fixed command does not accept additional arguments");
 let argument=if x.fixed_argument.is_empty(){arg}else{&x.fixed_argument};
 ensure!(!argument.starts_with('/')&&!crate::memory_backfill::credential_hint(argument),"invalid command argument");
 if !argument.is_empty()&&x.fixed_argument.is_empty(){ensure!(x.allowed_arguments.iter().any(|a|a==argument),"extension argument outside owner-approved scope");}
 let call=match x.operation{
  ExtensionOp::Status|ExtensionOp::Memory|ExtensionOp::Why=>{
   let builtin=match x.operation{ExtensionOp::Status=>"/status",ExtensionOp::Memory=>"/memory",_=>"/why"};
   let text=if argument.is_empty(){builtin.to_owned()}else{format!("{builtin} {argument}")};
   ensure!(matches!(parse(&text),Some(Command::Status(_)|Command::Memory(_)|Command::Why(_))),"invalid read-only command arguments");
   ExtensionInvocation::Builtin(text)
  },
  ExtensionOp::Project=>{ensure!(!argument.is_empty()&&argument.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'),"exact project id required");ExtensionInvocation::Project(argument.to_owned())},
  ExtensionOp::Budget=>{ensure!(argument.is_empty(),"budget takes no arguments");ExtensionInvocation::Budget},
  ExtensionOp::Work=>{ensure!(argument.is_empty(),"work takes no arguments");ExtensionInvocation::Work}
 };
 reserve_extension(st,&x.name,revision,x.max_runs_per_minute,chrono::Utc::now().timestamp_millis())?;
 crate::ops_log::emit("extension","admission","accepted",1,0);
 Ok(Some(call))
}
pub fn catalog_for(st:&Store)->Result<Value>{
 let mut out=catalog();let (_,rows)=config(st)?;
 out["extensions_enabled"]=json!(true);out["extension_sandbox"]=json!("bounded_declarative_read_only");
 if let Some(items)=out["commands"].as_array_mut(){for x in rows.into_iter().filter(|x|x.enabled){items.push(json!({"name":x.name,"syntax":x.name,"description":x.description,"effect":"read","source":"local_extension","max_runs_per_minute":x.max_runs_per_minute,"scoped_arguments":!x.fixed_argument.is_empty()||!x.allowed_arguments.is_empty()}));}}
 Ok(out)
}
#[cfg(test)]mod extension_tests{use super::*;
 #[test]fn registry_is_persistent_bounded_read_only_and_reserves_builtins(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let v=json!([{"name":"/saldo","description":"Credito","operation":"budget"},{"name":"/stato","description":"Stato chat","operation":"status","fixed_argument":"123@lid"}]);
 assert!(save_extensions(&st,&v,0).is_ok());
 assert!(save_extensions(&st,&v,0).is_err());
 assert!(matches!(resolve_extension(&st,"/saldo").unwrap(),Some(ExtensionInvocation::Budget)));
 assert!(matches!(resolve_extension(&st,"/stato").unwrap(),Some(ExtensionInvocation::Builtin(s)) if s=="/status 123@lid"));
 assert!(resolve_extension(&st,"/stato 456@lid").is_err());
 assert!(save_extensions(&st,&json!([{"name":"/start","description":"x","operation":"status"}]),1).is_err());
 assert!(save_extensions(&st,&json!([{"name":"/exec","description":"x","operation":"shell"}]),1).is_err());
 assert!(save_extensions(&st,&json!([{"name":"/evil","description":"x","operation":"status","script":"bad"}]),1).is_err());
 assert!(custom_candidate("/saldo\n/stop").is_none());
 }
}

#[cfg(test)]mod v20_extension_scope_tests{use super::*;
 #[test]fn exact_scope_disable_and_rate_limit(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let v=json!([{"name":"/progetto","description":"Read selected project","operation":"project","allowed_arguments":["one"],"max_runs_per_minute":1},{"name":"/disabled","description":"Disabled","operation":"work","enabled":false}]);
 save_extensions(&st,&v,0).unwrap();
 assert!(resolve_extension(&st,"/progetto two").is_err());
 assert!(matches!(resolve_extension(&st,"/progetto one").unwrap(),Some(ExtensionInvocation::Project(_))));
 assert!(resolve_extension(&st,"/progetto one").is_err());assert!(resolve_extension(&st,"/disabled").is_err());
 }
}
