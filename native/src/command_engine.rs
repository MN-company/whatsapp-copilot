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
#[cfg(test)]mod tests{use super::*;#[test]fn exact_slash_and_legacy(){assert_eq!(parse("/status Martina Rossetti"),Some(Command::Status(Some("Martina Rossetti"))));assert_eq!(parse("/memory Martina"),Some(Command::Memory("Martina")));assert_eq!(parse("/wa status"),Some(Command::Legacy("status")));assert_eq!(parse("/help"),Some(Command::Help));}#[test]fn rejects_multiline_unrecognized_and_implicit_commands(){for x in ["Ciao /help","/help\n/stop","/pause X 0 minuti","/memory","/help foo","/status\0"]{assert!(!accepts(x));}}}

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
struct Extension{ name:String,description:String,operation:ExtensionOp,#[serde(default)]fixed_argument:String }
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
  if matches!(x.operation,ExtensionOp::Budget|ExtensionOp::Work){ensure!(x.fixed_argument.is_empty(),"command does not accept arguments");}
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
 Ok(json!({"schema_version":1,"revision":revision,"extensions":rows,"sandbox":"bounded_declarative_read_only","arbitrary_code":false,"network_access":false,"filesystem_access":false,"third_party_actions":false,"marketplace":false}))
}
static EXT_LOCK:std::sync::Mutex<()>=std::sync::Mutex::new(());
pub fn save_extensions(st:&Store,v:&Value,expected:i64)->Result<Value>{
 let rows=parse_extensions(v)?;let _guard=EXT_LOCK.lock().map_err(|_|anyhow::anyhow!("extension registry unavailable"))?;
 let (revision,_)=config(st)?;ensure!(revision==expected,"extension_revision_conflict");
 let revision=revision.checked_add(1).context("extension revision overflow")?;
 st.dash_save("v18_command_extensions",&json!({"revision":revision,"extensions":rows}))?;
 extension_status(st)
}
pub enum ExtensionInvocation{Builtin(String),Project(String),Budget,Work}
pub fn resolve_extension(st:&Store,text:&str)->Result<Option<ExtensionInvocation>>{
 let Some((name,arg))=custom_candidate(text)else{return Ok(None)};
 let (_,rows)=config(st)?;let Some(x)=rows.into_iter().find(|x|x.name==name)else{return Ok(None)};
 ensure!(x.fixed_argument.is_empty()||arg.is_empty(),"fixed command does not accept additional arguments");
 let argument=if x.fixed_argument.is_empty(){arg}else{&x.fixed_argument};
 ensure!(!argument.starts_with('/')&&!crate::memory_backfill::credential_hint(argument),"invalid command argument");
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
 Ok(Some(call))
}
pub fn catalog_for(st:&Store)->Result<Value>{
 let mut out=catalog();let (_,rows)=config(st)?;
 out["extensions_enabled"]=json!(true);out["extension_sandbox"]=json!("bounded_declarative_read_only");
 if let Some(items)=out["commands"].as_array_mut(){for x in rows{items.push(json!({"name":x.name,"syntax":x.name,"description":x.description,"effect":"read","source":"local_extension"}));}}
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
