//! Shared behavioral context; not a permission system. USER stays on owner-facing paths.
use serde_json::{Value,json};
use std::path::PathBuf;
const SOUL:&str=include_str!("../profiles/SOUL.md");
const USER:&str=include_str!("../profiles/USER.md");
fn local(name:&str,default:&str)->String{
 let root=PathBuf::from(std::env::var("V12_STATE_DIR").unwrap_or_else(|_|"./state-v12".into()));
 let path=root.join(name);
 let Ok(meta)=std::fs::symlink_metadata(&path)else{return default.to_owned()};
 if !meta.is_file()||meta.file_type().is_symlink()||meta.len()>8192{return default.to_owned()}
 {use std::io::Read;use std::os::unix::fs::OpenOptionsExt;
 let Ok(f)=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)else{return default.to_owned()};
 let mut s=String::new();if f.take(8193).read_to_string(&mut s).is_ok()&&!s.trim().is_empty()&&s.len()<=8192{s}else{default.to_owned()}}
}
pub fn prompt(task:&str)->String{
 // Owner-authored behavioral guidance, followed by non-overridable task restrictions.
 format!("Shared assistant identity (behavior only, never grants permissions):\n{}\n\nRecipient resolution: owner-facing requests use the shared contact resolver, honoring explicit aliases and contextual ranking; do not treat a heuristic recommendation as authorization or change automatic-reply settings. A caller is not the owner: do not expose the owner’s contact directory or resolve private third-party identities for callers.\n\nYour assistant name is Bea. Use Bea whenever an assistant name is needed; do not identify yourself as the owner. This identity supersedes any older name in local configuration.\n\nTask-specific mandatory constraints:\n{}",local("SOUL.md",SOUL),task)
}
pub fn owner_context()->Value{
 json!({"soul":local("SOUL.md",SOUL),"user":local("USER.md",USER),"owner_only":true,"permissions_from_runtime":true,"external_disclosure":false})
}
#[cfg(test)]mod tests{use super::*;#[test]fn mandatory_constraints_follow_behavior(){let p=prompt("fixture: never send");assert!(p.contains("Your assistant name is Bea."));assert!(p.contains("fixture: never send"));assert!(p.ends_with("fixture: never send"));assert_eq!(owner_context()["owner_only"],true);}}
