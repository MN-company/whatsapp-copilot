//! Offline private SQLite snapshots. Does not export to an external provider.
use anyhow::{Result,ensure,Context};
use diesel::{Connection,RunQueryDsl,SqliteConnection,sql_query,QueryableByName};
use diesel::sql_types::Text;
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::{path::Path,fs::{self,OpenOptions},io::{Read,Write},os::unix::fs::{OpenOptionsExt,PermissionsExt}};
#[derive(QueryableByName)]struct Integrity{#[diesel(sql_type=Text)]integrity_check:String}
pub(crate) fn verify(p:&Path)->Result<()>{
    let path=p.to_str().context("invalid path")?;ensure!(!path.contains(['?','#','%']),"unsupported path");
    let mut c=SqliteConnection::establish(&format!("file:{path}?mode=ro"))?;
    let rows=sql_query("PRAGMA integrity_check").load::<Integrity>(&mut c)?;
    ensure!(rows.len()==1&&rows[0].integrity_check=="ok","integrity check failed");Ok(())
}
fn digest(p:&Path)->Result<String>{let mut f=fs::File::open(p)?;let mut h=Sha256::new();let mut b=[0u8;65536];loop{let n=f.read(&mut b)?;if n==0{break}h.update(&b[..n]);}Ok(format!("{:x}",h.finalize()))}
static SNAPSHOT_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn online(root:std::path::PathBuf)->Result<Value>{
    let guard=SNAPSHOT_LOCK.try_lock().context("backup already running")?;
    let result=tokio::task::spawn_blocking(move||{let _guard=guard;create(&root)}).await?;
    result
}
pub async fn scheduled(root:std::path::PathBuf,guardian:std::sync::Arc<crate::guardian::Guardian>){
    use crate::guardian::Outcome;
    use std::time::{Duration,Instant};
    // Keep local and external work sequential. Never accelerate external PUTs.
    let mut last_external:Option<Instant>=None;
    loop {
        guardian.begin("backup_local");
        let valid=tokio::task::spawn_blocking({let root=root.clone();move||status(&root)}).await;
        let fresh=matches!(valid,Ok(Ok(ref v)) if v["verified_copy_present"]==true&&v["application_restore_tested"]==true&&v["created_at"].as_str().and_then(|t|chrono::DateTime::parse_from_rfc3339(t).ok()).is_some_and(|t|{let age=chrono::Utc::now().signed_duration_since(t.with_timezone(&chrono::Utc));age.num_seconds()>=0&&age.num_hours()<24}));
        let local_ok=if fresh {true} else {match online(root.clone()).await{
            Ok(v)=>v["verified_copy_present"]==true&&v["application_restore_tested"]==true,
            Err(_)=>false,
        }};
        let delay=guardian.finish("backup_local",if local_ok{Outcome::Healthy}else{Outcome::Failed});
        let external_due=last_external.is_none_or(|t|t.elapsed()>=Duration::from_secs(3600));
        if external_due {
            guardian.begin("backup_external");
            let mut config=json!({});
            crate::external_backup::decorate(&root,&mut config);
            let outcome=if config["external_configured"]!=true || !local_ok {
                Outcome::Skipped
            } else if crate::external_backup::sync(&root).await.is_ok() {
                Outcome::Healthy
            } else {
                Outcome::Failed
            };
            let _=guardian.finish("backup_external",outcome);
            // Even an ambiguous provider result waits the normal interval.
            // If no local backup was available, allow verification after local recovery.
            if local_ok || config["external_configured"]!=true {last_external=Some(Instant::now());}
        }
        let external_delay=last_external.map(|t|Duration::from_secs(3600).saturating_sub(t.elapsed())).unwrap_or(delay);
        // An overdue external check must never override local failure backoff.
        let sleep=if local_ok{delay.min(external_delay).max(Duration::from_secs(1))}else{delay};
        tokio::time::sleep(sleep).await;
    }
}
pub fn create(root:&Path)->Result<Value>{
    let dir=root.join("backups");fs::create_dir_all(&dir)?;fs::set_permissions(&dir,fs::Permissions::from_mode(0o700))?;
    let name=format!("snapshot-{}",chrono::Utc::now().timestamp_millis());let tmp=dir.join(&name);fs::create_dir(&tmp)?;fs::set_permissions(&tmp,fs::Permissions::from_mode(0o700))?;
    let result=(||->Result<Value>{
        let mut files=Vec::new();
        for n in ["copilot-rust.db","whatsapp-rust.db"]{
            let source=root.join(n);ensure!(source.is_file(),"required database unavailable");let src=source.to_str().context("invalid path")?;
            ensure!(!src.contains(['?','#','%']),"unsupported path");
            let out=tmp.join(n);
            let mut c=SqliteConnection::establish(&format!("file:{src}?mode=ro"))?;
            sql_query("VACUUM INTO ?").bind::<Text,_>(out.to_str().context("invalid path")?).execute(&mut c)?;drop(c);
            fs::set_permissions(&out,fs::Permissions::from_mode(0o600))?;verify(&out)?;
            fs::File::open(&out)?.sync_all()?;
            files.push(json!({"name":n,"bytes":fs::metadata(&out)?.len(),"sha256":digest(&out)?}));
        }
        // Restore a disposable copy of the Copilot database using the actual application schema.
        let drill=tmp.join("restore-drill.db");fs::copy(tmp.join("copilot-rust.db"),&drill)?;let restored=crate::store::Store::open(&drill)?;let _=restored.counts()?;drop(restored);verify(&drill)?;fs::remove_file(&drill)?;
        let manifest=json!({"status":"verified_local","verified_copy_present":true,"off_volume":false,"restore_drill":"copilot_schema_open_and_counts","application_restore_tested":true,"snapshot":name,"files":files,"created_at":chrono::Utc::now().to_rfc3339(),"session_included":true});
        let p=dir.join("latest.tmp");let _=fs::remove_file(&p);let mut f=OpenOptions::new().create_new(true).write(true).mode(0o600).open(&p)?;f.write_all(manifest.to_string().as_bytes())?;f.sync_all()?;fs::rename(p,dir.join("latest.json"))?;fs::File::open(&dir)?.sync_all()?;
        // Keep only the latest verified native snapshot; never remove legacy data.
        for entry in fs::read_dir(&dir)?{let entry=entry?;let n=entry.file_name().to_string_lossy().to_string();if n!=name&&n.starts_with("snapshot-")&&n[9..].bytes().all(|b|b.is_ascii_digit())&&entry.file_type()?.is_dir(){let _=fs::remove_dir_all(entry.path());}}
        Ok(manifest)
    })();
    if result.is_err(){let _=fs::remove_dir_all(&tmp);}result
}
pub fn status(root:&Path)->Result<Value>{
    let dir=root.join("backups");let manifest=dir.join("latest.json");
    if !manifest.is_file(){return Ok(json!({"status":"not_created","verified_copy_present":false,"off_volume":false}))}
    let mut v:Value=serde_json::from_slice(&fs::read(manifest)?)?;
    let n=v["snapshot"].as_str().context("invalid snapshot")?;ensure!(n.starts_with("snapshot-")&&n[9..].bytes().all(|b|b.is_ascii_digit()),"invalid snapshot");
    let files=v["files"].as_array().context("invalid manifest")?;
    let present=files.len()==2&&files.iter().all(|f|{
        let name=f["name"].as_str().unwrap_or("");if !["copilot-rust.db","whatsapp-rust.db"].contains(&name){return false}
        let p=dir.join(n).join(name);fs::symlink_metadata(&p).is_ok_and(|m|m.is_file()&&Some(m.len())==f["bytes"].as_u64())&&digest(&p).is_ok_and(|h|f["sha256"].as_str()==Some(h.as_str()))
    });
    v["verified_copy_present"]=json!(present);v["verified_at_creation"]=json!(true);v["hash_rechecked_on_status"]=json!(true);if !present{v["status"]=json!("snapshot_missing_or_changed");}crate::external_backup::decorate(root,&mut v);Ok(v)
}
#[cfg(test)]mod tests{use super::*;#[test]fn offline_snapshot(){let root=std::env::temp_dir().join(format!("v12-backup-{}",std::process::id()));let _=fs::remove_dir_all(&root);fs::create_dir(&root).unwrap();for n in ["copilot-rust.db","whatsapp-rust.db"]{let mut c=SqliteConnection::establish(root.join(n).to_str().unwrap()).unwrap();sql_query("CREATE TABLE t(id INTEGER)").execute(&mut c).unwrap();}assert_eq!(create(&root).unwrap()["verified_copy_present"],true);assert_eq!(status(&root).unwrap()["verified_copy_present"],true);let v=status(&root).unwrap();let p=root.join("backups").join(v["snapshot"].as_str().unwrap()).join("copilot-rust.db");let mut data=fs::read(&p).unwrap();data[0]^=1;fs::write(&p,data).unwrap();assert_eq!(status(&root).unwrap()["verified_copy_present"],false);fs::remove_dir_all(root).unwrap();}}
