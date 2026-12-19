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
fn open_regular(p:&Path)->Result<fs::File>{
    let f=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(p)?;
    ensure!(f.metadata()?.is_file(),"backup input must be a regular file");Ok(f)
}
fn digest(p:&Path)->Result<String>{let mut f=open_regular(p)?;let mut h=Sha256::new();let mut b=[0u8;65536];loop{let n=f.read(&mut b)?;if n==0{break}h.update(&b[..n]);}Ok(format!("{:x}",h.finalize()))}
static SNAPSHOT_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn online(root:std::path::PathBuf)->Result<Value>{
    let guard=SNAPSHOT_LOCK.try_lock().context("backup already running")?;
    let result=tokio::task::spawn_blocking(move||{let _guard=guard;create(&root)}).await?;
    result
}
// A successful integrity check is not a new recovery point.
const SNAPSHOT_MAX_AGE_SECS:i64=3600;
fn snapshot_fresh(v:&Value,now:chrono::DateTime<chrono::Utc>)->bool{
    v["verified_copy_present"]==true&&v["application_restore_tested"]==true&&
        v["created_at"].as_str().and_then(|t|chrono::DateTime::parse_from_rfc3339(t).ok())
        .is_some_and(|t|{let age=now.signed_duration_since(t.with_timezone(&chrono::Utc)).num_seconds();(0..SNAPSHOT_MAX_AGE_SECS).contains(&age)})
}
const EXTERNAL_INTERVAL_SECS:i64=7200;
 // Two-hour off-volume recovery point by default. Allow an operator to choose
 // 1–6 hours without weakening the verification or alternating-slot protocol.
fn external_interval_secs()->i64{
 std::env::var("V20_EXTERNAL_BACKUP_INTERVAL_SECS").ok().and_then(|v|v.parse::<i64>().ok()).filter(|n|(3600..=21600).contains(n)).unwrap_or(EXTERNAL_INTERVAL_SECS)
}
fn external_remaining(v:&Value,now:chrono::DateTime<chrono::Utc>)->Option<u64>{external_remaining_with_interval(v,now,external_interval_secs())}
fn external_remaining_with_interval(v:&Value,now:chrono::DateTime<chrono::Utc>,interval:i64)->Option<u64>{
    if v["off_volume"]!=true||v["external_restore_tested"]!=true||v["external_active_key_verified"]!=true{return None}
    let created=chrono::DateTime::parse_from_rfc3339(v["external_created_at"].as_str()?).ok()?;
    let age=now.signed_duration_since(created.with_timezone(&chrono::Utc)).num_seconds();
    (0..interval).contains(&age).then(||(interval-age) as u64)
}
pub(crate) fn external_health(root:&Path,now:chrono::DateTime<chrono::Utc>)->Value{
    let mut v=json!({});crate::external_backup::decorate(root,&mut v);
    let age=v["external_created_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t|now.signed_duration_since(t.with_timezone(&chrono::Utc)).num_seconds());
    let remaining=external_remaining(&v,now);
    json!({"state":if v["external_configured"]!=true{"not_configured"}else if remaining.is_some(){"fresh"}else{"stale_or_unverified"},"age_seconds":age,"target_seconds":external_interval_secs(),"remaining_seconds":remaining,"local_proof_only":true})
}
// Start refresh ten minutes before the recovery-point deadline, without relaxing verification.
fn external_refresh_delay(remaining:u64)->u64{remaining.saturating_sub(600).max(15)}
pub async fn scheduled(root:std::path::PathBuf,guardian:std::sync::Arc<crate::guardian::Guardian>){
    use crate::guardian::Outcome;
    use std::time::{Duration,Instant};
    // Keep local and external work sequential. External sync first reads and
    // authenticates the alternate slot; the last verified slot is protected.
    let mut next_external=Instant::now();
    loop {
        guardian.begin("backup_local");
        let valid=tokio::task::spawn_blocking({let root=root.clone();move||status(&root)}).await;
        let fresh=matches!(valid,Ok(Ok(ref v)) if snapshot_fresh(v,chrono::Utc::now()));
        let local_ok=if fresh {true} else {match online(root.clone()).await{
            Ok(v)=>v["verified_copy_present"]==true&&v["application_restore_tested"]==true,
            Err(_)=>false,
        }};
        let delay=guardian.finish("backup_local",if local_ok{Outcome::Healthy}else{Outcome::Failed});
        let external_due=Instant::now()>=next_external;
        if external_due {
            guardian.begin("backup_external");
            let mut config=json!({});
            crate::external_backup::decorate(&root,&mut config);
            let remaining=external_remaining(&config,chrono::Utc::now());
            let mut verified_remaining=remaining;
            let outcome=if config["external_configured"]!=true || !local_ok {
                Outcome::Skipped
            } else if verified_remaining.is_some_and(|n|n>600) {
                Outcome::Healthy
            } else {
                let synced=crate::external_backup::sync(&root).await.is_ok();
                let mut refreshed=json!({});
                crate::external_backup::decorate(&root,&mut refreshed);
                verified_remaining=external_remaining(&refreshed,chrono::Utc::now());
                if synced&&verified_remaining.is_some(){Outcome::Healthy}else{Outcome::Failed}
            };
            // A successful HTTP exchange alone cannot mark an unverified recovery point healthy.
            let next_check=if outcome==Outcome::Healthy{
                Some(external_refresh_delay(verified_remaining.unwrap_or(0)))
            }else{None};
            let retry=guardian.finish_with_delay("backup_external",outcome,next_check);
            next_external=Instant::now()+if !local_ok{delay}else{retry};
        }
        let external_delay=next_external.saturating_duration_since(Instant::now());
        // An overdue external check must never override local failure backoff.
        let sleep=if local_ok{delay.min(external_delay).max(Duration::from_secs(1))}else{delay};
        tokio::time::sleep(sleep).await;
    }
}
pub fn create(root:&Path)->Result<Value>{
    let dir=root.join("backups");fs::create_dir_all(&dir)?;
    ensure!(fs::symlink_metadata(&dir)?.is_dir(),"backup directory must not be a symlink");
    fs::set_permissions(&dir,fs::Permissions::from_mode(0o700))?;
    let name=format!("snapshot-{}",chrono::Utc::now().timestamp_millis());let tmp=dir.join(&name);fs::create_dir(&tmp)?;fs::set_permissions(&tmp,fs::Permissions::from_mode(0o700))?;
    let result=(||->Result<Value>{
        let mut files=Vec::new();
        for n in ["copilot-rust.db","whatsapp-rust.db"]{
            let source=root.join(n);ensure!(fs::symlink_metadata(&source).is_ok_and(|m|m.is_file()),"required regular database unavailable");let src=source.to_str().context("invalid path")?;
            ensure!(!src.contains(['?','#','%']),"unsupported path");
            let out=tmp.join(n);
            let mut c=SqliteConnection::establish(&format!("file:{src}?mode=ro"))?;
            sql_query("VACUUM INTO ?").bind::<Text,_>(out.to_str().context("invalid path")?).execute(&mut c)?;drop(c);
            fs::set_permissions(&out,fs::Permissions::from_mode(0o600))?;verify(&out)?;
            fs::File::open(&out)?.sync_all()?;
            files.push(json!({"name":n,"bytes":fs::metadata(&out)?.len(),"sha256":digest(&out)?}));
        }
        // Restore a disposable copy of the Copilot database using the actual application schema.
        let drill=tmp.join("restore-drill.db");fs::copy(tmp.join("copilot-rust.db"),&drill)?;let restored=crate::store::Store::open(&drill)?;let _=restored.counts()?;let _=restored.v18_cost_status()?;let _=restored.v18_price_status()?;let _=crate::command_engine::extension_status(&restored)?;let _=crate::coordination::list(&restored)?;drop(restored);verify(&drill)?;fs::remove_file(&drill)?;
        let manifest=json!({"status":"verified_local","verified_copy_present":true,"off_volume":false,"restore_drill":"copilot_schema_open_counts_and_v18_settings","vault_key_included":false,"google_consent_storage":"encrypted_database_row_when_migrated","application_restore_tested":true,"snapshot":name,"files":files,"created_at":chrono::Utc::now().to_rfc3339(),"session_included":true});
        let p=dir.join("latest.tmp");let _=fs::remove_file(&p);let mut f=OpenOptions::new().create_new(true).write(true).mode(0o600).open(&p)?;f.write_all(manifest.to_string().as_bytes())?;f.sync_all()?;fs::rename(p,dir.join("latest.json"))?;fs::File::open(&dir)?.sync_all()?;
        // Keep only the latest verified native snapshot; never remove legacy data.
        for entry in fs::read_dir(&dir)?{let entry=entry?;let n=entry.file_name().to_string_lossy().to_string();if n!=name&&n.starts_with("snapshot-")&&n[9..].bytes().all(|b|b.is_ascii_digit())&&entry.file_type()?.is_dir(){let _=fs::remove_dir_all(entry.path());}}
        Ok(manifest)
    })();
    if result.is_err(){let _=fs::remove_dir_all(&tmp);}result
}
pub fn status(root:&Path)->Result<Value>{
    let dir=root.join("backups");let manifest=dir.join("latest.json");
    let unavailable=||json!({"status":"not_created","verified_copy_present":false,"off_volume":false});
    match fs::symlink_metadata(&dir){
        Ok(m)=>ensure!(m.is_dir(),"invalid backup directory"),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(unavailable()),
        Err(e)=>return Err(e.into()),
    }
    let f=match open_regular(&manifest){
        Ok(f)=>f,
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|x|x.kind()==std::io::ErrorKind::NotFound)=>return Ok(unavailable()),
        Err(e)=>return Err(e),
    };
    const MANIFEST_MAX:u64=16_384;
    ensure!(f.metadata()?.len()<=MANIFEST_MAX,"oversized backup manifest");
    let mut data=Vec::new();f.take(MANIFEST_MAX+1).read_to_end(&mut data)?;
    ensure!(data.len() as u64<=MANIFEST_MAX,"oversized backup manifest");
    let mut v:Value=serde_json::from_slice(&data)?;
    let n=v["snapshot"].as_str().context("invalid snapshot")?;ensure!(n.starts_with("snapshot-")&&n.len()>9&&n[9..].bytes().all(|b|b.is_ascii_digit()),"invalid snapshot");
    let files=v["files"].as_array().context("invalid manifest")?;
    let snapshot_dir=dir.join(n);
    let present=fs::symlink_metadata(&dir).is_ok_and(|m|m.is_dir())
        &&fs::symlink_metadata(&manifest).is_ok_and(|m|m.is_file())
        &&fs::symlink_metadata(&snapshot_dir).is_ok_and(|m|m.is_dir())
        &&files.len()==2&&["copilot-rust.db","whatsapp-rust.db"].iter().all(|name|{
            let mut matching=files.iter().filter(|f|f["name"].as_str()==Some(*name));
            let Some(f)=matching.next()else{return false};
            if matching.next().is_some(){return false}
            let p=snapshot_dir.join(name);
            fs::symlink_metadata(&p).is_ok_and(|m|m.is_file()&&Some(m.len())==f["bytes"].as_u64())
                &&digest(&p).is_ok_and(|h|f["sha256"].as_str()==Some(h.as_str()))
        });
    v["verified_copy_present"]=json!(present);v["verified_at_creation"]=json!(true);v["hash_rechecked_on_status"]=json!(true);if !present{v["status"]=json!("snapshot_missing_or_changed");}crate::external_backup::decorate(root,&mut v);Ok(v)
}
#[cfg(test)]mod tests{use super::*;#[test]fn offline_snapshot(){let root=std::env::temp_dir().join(format!("v12-backup-{}",std::process::id()));let _=fs::remove_dir_all(&root);fs::create_dir(&root).unwrap();for n in ["copilot-rust.db","whatsapp-rust.db"]{let mut c=SqliteConnection::establish(root.join(n).to_str().unwrap()).unwrap();sql_query("CREATE TABLE t(id INTEGER)").execute(&mut c).unwrap();}assert_eq!(create(&root).unwrap()["verified_copy_present"],true);assert_eq!(status(&root).unwrap()["verified_copy_present"],true);let v=status(&root).unwrap();let p=root.join("backups").join(v["snapshot"].as_str().unwrap()).join("copilot-rust.db");let mut data=fs::read(&p).unwrap();data[0]^=1;fs::write(&p,data).unwrap();assert_eq!(status(&root).unwrap()["verified_copy_present"],false);fs::remove_dir_all(root).unwrap();}}

#[cfg(test)]mod freshness_tests{use super::*;
#[test]fn verified_snapshot_still_expires_hourly(){
 let now=chrono::DateTime::parse_from_rfc3339("2026-12-14T20:00:00Z").unwrap().with_timezone(&chrono::Utc);
 for (age,expected) in [(-1,false),(0,true),(3599,true),(3600,false),(21600,false)]{
 let v=json!({"verified_copy_present":true,"application_restore_tested":true,"created_at":(now-chrono::Duration::seconds(age)).to_rfc3339()});
 assert_eq!(snapshot_fresh(&v,now),expected);
 }
 assert!(!snapshot_fresh(&json!({"verified_copy_present":false,"application_restore_tested":true,"created_at":now.to_rfc3339()}),now));
}}

#[cfg(test)]mod external_schedule_tests{use super::*;#[test]fn restart_respects_verified_configured_window(){let now=chrono::Utc::now();let v=json!({"off_volume":true,"external_restore_tested":true,"external_active_key_verified":true,"external_created_at":(now-chrono::Duration::hours(5)).to_rfc3339()});assert_eq!(external_remaining_with_interval(&v,now,21600),Some(3600));assert_eq!(external_remaining_with_interval(&v,now+chrono::Duration::hours(1),21600),None);let mut bad=v;bad["external_active_key_verified"]=json!(false);assert_eq!(external_remaining_with_interval(&bad,now,21600),None);}}

#[cfg(test)]
mod manifest_regression_tests{
    use super::*;
    #[test]
    fn rejects_duplicate_missing_and_symlinked_snapshot_entries(){
        let root=tempfile::tempdir().unwrap();
        for n in ["copilot-rust.db","whatsapp-rust.db"]{
            let mut c=SqliteConnection::establish(root.path().join(n).to_str().unwrap()).unwrap();
            sql_query("CREATE TABLE t(id INTEGER)").execute(&mut c).unwrap();
        }
        let good=create(root.path()).unwrap();
        let dir=root.path().join("backups");
        let p=dir.join("latest.json");
        let mut bad=good.clone();
        bad["files"][1]=bad["files"][0].clone();
        fs::write(&p,serde_json::to_vec(&bad).unwrap()).unwrap();
        assert_eq!(status(root.path()).unwrap()["verified_copy_present"],false);
        fs::write(&p,serde_json::to_vec(&good).unwrap()).unwrap();
        let snapshot=dir.join(good["snapshot"].as_str().unwrap());
        let relocated=dir.join("relocated");
        fs::rename(&snapshot,&relocated).unwrap();
        std::os::unix::fs::symlink(&relocated,&snapshot).unwrap();
        assert_eq!(status(root.path()).unwrap()["verified_copy_present"],false);
    }
}

#[cfg(test)]
mod manifest_input_tests{
    use super::*;
    #[test]fn refuses_symlinks_nonregular_and_oversized_manifest_before_parsing(){
        let root=tempfile::tempdir().unwrap();
        let outside=tempfile::tempdir().unwrap();
        let dir=root.path().join("backups");
        std::os::unix::fs::symlink(outside.path(),&dir).unwrap();
        assert!(status(root.path()).is_err());
        assert!(create(root.path()).is_err());
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        let p=dir.join("latest.json");
        let target=outside.path().join("manifest");
        fs::write(&target,b"{}").unwrap();
        std::os::unix::fs::symlink(&target,&p).unwrap();
        assert!(status(root.path()).is_err());
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        assert!(status(root.path()).is_err());
        fs::remove_dir(&p).unwrap();
        fs::write(&p,vec![b' ';16_385]).unwrap();
        assert!(status(root.path()).is_err());
    }
}

#[cfg(test)]mod two_hour_backup_tests{use super::*;#[test]fn a_five_hour_old_copy_is_due(){
 let now=chrono::Utc::now();let v=json!({"off_volume":true,"external_restore_tested":true,"external_active_key_verified":true,"external_created_at":(now-chrono::Duration::hours(5)).to_rfc3339()});
 assert_eq!(external_remaining_with_interval(&v,now,7200),None);
 let fresh=json!({"off_volume":true,"external_restore_tested":true,"external_active_key_verified":true,"external_created_at":(now-chrono::Duration::minutes(30)).to_rfc3339()});
 assert_eq!(external_remaining_with_interval(&fresh,now,7200),Some(5400));
}}

#[cfg(test)]mod refresh_margin_tests{use super::*;#[test]fn refresh_precedes_expiry(){assert_eq!(external_refresh_delay(7200),6600);assert_eq!(external_refresh_delay(601),15);assert_eq!(external_refresh_delay(0),15);}}
