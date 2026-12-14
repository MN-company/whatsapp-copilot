//! Explicit opt-in local training child. No second WA session, no secrets passed,
//! no external inference, no automatic promotion. Bounded and lower-priority.
use std::{path::Path, sync::atomic::{AtomicBool,Ordering}};
static STARTED:AtomicBool=AtomicBool::new(false);
pub fn start_once(root:&Path){
 let Ok(value)=std::env::var("V15_BEA_TRAIN_LOCAL_AS_OF_MS")else{return};
 let Ok(as_of)=value.parse::<i64>()else{eprintln!("BEA_LOCAL_TRAINING invalid_cutoff");return};
 if as_of<=0||as_of>chrono::Utc::now().timestamp_millis(){eprintln!("BEA_LOCAL_TRAINING invalid_cutoff");return}
 if STARTED.swap(true,Ordering::AcqRel){return}
 let root=root.to_path_buf();
 let _=std::thread::Builder::new().name("bea-local-training-supervisor".into()).spawn(move||{
  // Report contains only aggregate statistics. A fixed cutoff prevents accidental repeated fits on restart.
  let report=root.join(format!("bea-evaluation-{as_of}.json"));
  if report.is_file(){println!("BEA_LOCAL_TRAINING already_evaluated cutoff={as_of}");return}
  let Ok(exe)=std::env::current_exe()else{eprintln!("BEA_LOCAL_TRAINING executable_unavailable");return};
  let output=std::process::Command::new("/usr/bin/timeout")
   .args(["--kill-after=5s","180s","/usr/bin/nice","-n","10"])
   .arg(exe).args(["train-bea-personal","--confirm-local-training"])
   .arg(format!("--as-of-ms={as_of}"))
   .env_clear().env("PATH","/usr/bin:/bin").env("V12_STATE_DIR",&root)
   .env("BEA_SEMANTIC_MODEL_DIR","/opt/bea-semantic")
   .stdin(std::process::Stdio::null()).output();
  let Ok(output)=output else{eprintln!("BEA_LOCAL_TRAINING child_unavailable");return};
  if !output.status.success(){eprintln!("BEA_LOCAL_TRAINING failed code={:?}",output.status.code());return}
  if output.stdout.len()>128*1024{eprintln!("BEA_LOCAL_TRAINING report_too_large");return}
  let Ok(value)=serde_json::from_slice::<serde_json::Value>(&output.stdout)else{eprintln!("BEA_LOCAL_TRAINING invalid_report");return};
  if value["dispatch_authority"]!=false||value["raw_text_persisted"]!=false||value["test_locked"]!=true{
   eprintln!("BEA_LOCAL_TRAINING unexpected_report");return
  }
  use std::{io::Write,os::unix::fs::OpenOptionsExt};
  let tmp=root.join(format!(".bea-evaluation-{as_of}-{}.tmp",std::process::id()));
  if let Ok(mut f)=std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&tmp){
   let written=f.write_all(value.to_string().as_bytes()).and_then(|_|f.sync_all());drop(f);
   if written.is_err()||std::fs::rename(&tmp,&report).is_err(){
    let _=std::fs::remove_file(&tmp);eprintln!("BEA_LOCAL_TRAINING report_write_failed");return
   }
   println!("BEA_LOCAL_TRAINING_REPORT {}",value);
  }
 });
}
