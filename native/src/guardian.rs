//! Guardian V17: persistent recovery of known repeatable maintenance operations.
//! No message, call, calendar mutation, credential change, or database restore.
//! Worker counters are process-local; incident transitions persist. Stalled workers are reported, not aborted.
use serde_json::{json, Value};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
use std::{collections::BTreeMap, sync::{Arc, Mutex, atomic::Ordering}, time::{Duration, Instant}};

const FAST_RETRY: [u64; 3] = [30, 60, 120];
// Backoff limits request frequency, never the number of recovery attempts.
fn recovery_delay(attempt:u32,normal:u64)->u64{FAST_RETRY.get(attempt as usize).copied().unwrap_or(300).min(normal.max(1))}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome { Healthy, Failed, Skipped }

#[derive(Clone, Copy)]
struct Spec {
    normal_secs: u64,
    max_run_secs: u64,
    local_retry: bool,
}
struct Worker {
    spec: Spec,
    registered: Instant,
    started: Option<Instant>,
    finished: Option<Instant>,
    last_success: Option<Instant>,
    outcome: Option<Outcome>,
    failures: u32,
    attempts: u64,
    recovery_attempts: u64,
    supervisor_restarts: u64,
    next_secs: u64,
}
impl Worker {
    fn new(spec: Spec, now: Instant) -> Self {
        Self { spec, registered: now, started: None, finished: None, last_success: None,
            outcome: None, failures: 0, attempts: 0, recovery_attempts: 0, supervisor_restarts:0,
            next_secs: spec.normal_secs }
    }
    fn begin(&mut self, now: Instant) {
        self.started = Some(now);
        self.attempts = self.attempts.saturating_add(1);
    }
    fn finish(&mut self, now: Instant, outcome: Outcome, enabled: bool) -> (u64, bool) {
        self.started = None;
        self.finished = Some(now);
        self.outcome = Some(outcome);
        match outcome {
            Outcome::Healthy => { self.failures = 0; self.last_success = Some(now); }
            Outcome::Skipped => { /* An idle cycle is not evidence that a previous fault healed. */ }
            Outcome::Failed => { self.failures = self.failures.saturating_add(1); }
        }
        let candidate = if outcome == Outcome::Failed && self.spec.local_retry {
            Some(recovery_delay(self.failures.saturating_sub(1),self.spec.normal_secs))
        } else { None };
        let scheduled = enabled && candidate.is_some();
        if scheduled { self.recovery_attempts = self.recovery_attempts.saturating_add(1); }
        self.next_secs = if scheduled { candidate.unwrap_or(self.spec.normal_secs) } else { self.spec.normal_secs };
        (self.next_secs, candidate.is_some())
    }
    fn state(&self, now: Instant) -> &'static str {
        if let Some(started) = self.started {
            return if now.saturating_duration_since(started).as_secs() > self.spec.max_run_secs {
                "stalled"
            } else { "running" };
        }
        let last = self.finished.unwrap_or(self.registered);
        if now.saturating_duration_since(last).as_secs() > self.next_secs.saturating_add(120) {
            return "heartbeat_overdue";
        }
        match self.outcome {
            None => "waiting_first_check",
            Some(Outcome::Healthy) => "healthy",
            Some(Outcome::Skipped) if self.failures > 0 => "degraded",
            Some(Outcome::Skipped) => "skipped",
            Some(Outcome::Failed) if self.failures > FAST_RETRY.len() as u32 && self.spec.local_retry => "recovering",
            Some(Outcome::Failed) => "degraded",
        }
    }
    fn snapshot(&self, now: Instant) -> Value {
        let age = |t: Option<Instant>| t.map(|v| now.saturating_duration_since(v).as_secs());
        json!({
            "state": self.state(now),
            "attempts": self.attempts,
            "consecutive_failures": self.failures,
            "recovery_attempts_scheduled": self.recovery_attempts,
            "supervisor_restarts":self.supervisor_restarts,
            "last_finished_age_secs": age(self.finished),
            "last_success_age_secs": age(self.last_success),
            "current_run_age_secs": age(self.started),
            "next_delay_secs": self.next_secs,
            "fast_retry_allowed": self.spec.local_retry,
            "max_run_secs": self.spec.max_run_secs
        })
    }
}

pub(crate) struct Guardian {
    recovery_enabled: bool,
    resource_pressure: std::sync::atomic::AtomicU8,
    workers: Mutex<BTreeMap<&'static str, Worker>>,
    runtime: Mutex<Value>,
}
impl Guardian {
    pub(crate) fn new(recovery_enabled: bool) -> Self {
        let now = Instant::now();
        let workers = [
            ("runtime", Spec { normal_secs: 30, max_run_secs: 90, local_retry: false }),
            ("goal_repair", Spec { normal_secs: 30, max_run_secs: 30, local_retry: true }),
            ("queue_repair", Spec { normal_secs: 30, max_run_secs: 30, local_retry: true }),
            ("goal_dispatch", Spec { normal_secs: 15, max_run_secs: 360, local_retry: true }),
            ("extension_registry", Spec { normal_secs: 60, max_run_secs: 30, local_retry: true }),
            ("integration_registry", Spec { normal_secs: 60, max_run_secs: 30, local_retry: true }),
            ("efficiency", Spec { normal_secs: 60, max_run_secs: 30, local_retry: true }),
            ("operational_log", Spec { normal_secs: 30, max_run_secs: 30, local_retry: true }),
            ("calendar_adapter_health", Spec { normal_secs: 30, max_run_secs: 10, local_retry: true }),
            ("external_recovery_point", Spec { normal_secs: 30, max_run_secs: 10, local_retry: true }),
            ("proactive_shadow", Spec { normal_secs: 300, max_run_secs: 60, local_retry: true }),
            ("adaptive_feedback", Spec { normal_secs: 300, max_run_secs: 60, local_retry: true }),
            ("memory_consolidation", Spec { normal_secs: 1800, max_run_secs: 120, local_retry: true }),
            ("memory_backfill", Spec { normal_secs: 900, max_run_secs: 120, local_retry: true }),
            ("learning_queue", Spec { normal_secs: 15, max_run_secs: 90, local_retry: true }),
            ("group_directory", Spec { normal_secs: 900, max_run_secs: 40, local_retry: true }),
            ("style_training", Spec { normal_secs: 1800, max_run_secs: 300, local_retry: true }),
            ("semantic_index", Spec { normal_secs: 300, max_run_secs: 120, local_retry: false }),
            ("calendar_availability", Spec { normal_secs: 900, max_run_secs: 60, local_retry: true }),
            ("icloud_contacts", Spec { normal_secs: 86400, max_run_secs: 120, local_retry: true }),
            ("backup_local", Spec { normal_secs: 3600, max_run_secs: 600, local_retry: true }),
            // External backup reconciles the alternate slot before any subsequent PUT.
            ("backup_external", Spec { normal_secs: 21600, max_run_secs: 600, local_retry: true }),
        ].into_iter().map(|(name, spec)| (name, Worker::new(spec, now))).collect();
        Self { recovery_enabled, resource_pressure:std::sync::atomic::AtomicU8::new(0), workers: Mutex::new(workers), runtime: Mutex::new(Value::Null) }
    }
    pub(crate) fn maintenance_allowed(&self)->bool{
        !self.recovery_enabled||self.resource_pressure.load(Ordering::Acquire)==0
    }
    pub(crate) fn begin(&self, name: &'static str) {
        if let Ok(mut workers) = self.workers.lock() {
            if let Some(worker) = workers.get_mut(name) { worker.begin(Instant::now()); }
        }
    }
    pub(crate) fn finish(&self, name: &'static str, outcome: Outcome) -> Duration {
        self.finish_with_delay(name,outcome,None)
    }
    pub(crate) fn finish_with_delay(&self, name: &'static str, outcome: Outcome, healthy_delay: Option<u64>) -> Duration {
        let mut next = 3600;
        if let Ok(mut workers) = self.workers.lock() {
            if let Some(worker) = workers.get_mut(name) {
                let was_failed=worker.failures>0;
                let elapsed=worker.started.map(|t|t.elapsed().as_millis() as u64).unwrap_or(0);
                let (_delay, _candidate) = worker.finish(Instant::now(), outcome, self.recovery_enabled);
                if outcome==Outcome::Healthy{if let Some(seconds)=healthy_delay{worker.next_secs=seconds.clamp(if name=="memory_backfill"{1}else{15},worker.spec.normal_secs);}}
                next = worker.next_secs;
                if outcome == Outcome::Healthy && was_failed {crate::ops_log::emit("guardian",name,"recovered",1,elapsed);}
                if outcome == Outcome::Failed && (worker.failures==1 || worker.failures.is_power_of_two()) {
                    crate::ops_log::emit("guardian",name,"failed",worker.failures as u64,elapsed);
                }
            }
        }
        Duration::from_secs(next)
    }
    pub(crate) fn status(&self) -> Value {
        let Ok(workers) = self.workers.lock() else {
            return json!({"state":"unavailable","scope":"current_process"});
        };
        let now = Instant::now();
        let mut entries = serde_json::Map::new();
        for (name, worker) in workers.iter() { entries.insert((*name).to_owned(), worker.snapshot(now)); }
        let needs_attention = workers.values().any(|w| w.failures > 0 || matches!(w.state(now),
            "degraded" | "stalled" | "heartbeat_overdue" | "retry_budget_exhausted" | "recovering"));
        let runtime = self.runtime.lock().map(|r|r.clone()).unwrap_or(Value::Null);
        let incomplete = workers.values().any(|w| w.outcome.is_none()) || runtime["startup_grace"]==true;
        json!({
            "mode": if self.recovery_enabled {"continuous_local_recovery"} else {"observe_only"},
            "scope": "current_process",
            "state": if needs_attention {"needs_attention"} else if incomplete {"checking"} else {"no_observed_fault"},
            "coverage": "runtime_observation_local_recovery_incident_journal_v20",
            "supervised_capabilities":["goal_dispatch","cross_chat_expiry","calendar_availability","extension_registry","integration_registry","backup","provider_circuits","voice_preflight"],
            "runtime": runtime,
            "workers": entries,
            "uncertain_external_replay": false,
            "recovery_attempt_limit":null,
            "supervised_worker_panic_recovery":self.recovery_enabled,
            "stalled_worker_abortion": false,
            "production_ready_verified": false
        })
    }
}

fn runtime_faults(connected:bool, client_running:bool, autopilot_expected:bool, worker_running:bool, live_ready:bool, queue_ok:bool)->Vec<&'static str>{
    let mut faults=Vec::new();
    if !client_running{faults.push("client_stopped");}
    if !connected{faults.push("whatsapp_disconnected");}
    if autopilot_expected&&!worker_running{faults.push("autopilot_worker_unavailable");}
    if connected&&autopilot_expected&&worker_running&&!live_ready{faults.push("live_gate_not_ready");}
    if !queue_ok{faults.push("queue_read_failed");}
    faults
}
// Persistent, bounded incident transitions. The journal stores only fixed
// component names and aggregate state; no messages, recipient IDs or credentials.
pub(crate) fn init(c:&mut diesel::SqliteConnection)->anyhow::Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS guardian_incident_state(component TEXT PRIMARY KEY,state TEXT NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS guardian_incidents(seq INTEGER PRIMARY KEY AUTOINCREMENT,component TEXT NOT NULL,state TEXT NOT NULL,at_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS guardian_repairs(seq INTEGER PRIMARY KEY AUTOINCREMENT,kind TEXT NOT NULL,affected INTEGER NOT NULL,details TEXT NOT NULL,at_ms INTEGER NOT NULL)").execute(c)?;
    Ok(())
}
#[derive(QueryableByName)]
struct Incident{
    #[diesel(sql_type=Text)]component:String,
    #[diesel(sql_type=Text)]state:String,
    #[diesel(sql_type=BigInt)]at_ms:i64,
}
fn incident_states(snapshot:&Value)->BTreeMap<String,String>{
    let mut out=BTreeMap::new();
    if snapshot["runtime"]["startup_grace"]!=false{return out}
    if let Some(workers)=snapshot["workers"].as_object(){
        for (name,row) in workers{
            let state=row["state"].as_str().unwrap_or("");
            let failures=row["consecutive_failures"].as_u64().unwrap_or(0);
            let normalized=match state{
                "stalled"|"heartbeat_overdue"|"retry_budget_exhausted"|"degraded"|"recovering"=>Some("attention"),
                "healthy" if failures==0=>Some("healthy"),
                "skipped"=>Some("not_applicable"),
                "running" if failures>0=>Some("attention"),
                _=>None,
            };
            if let Some(v)=normalized{out.insert(name.clone(),v.into());}
        }
    }
    out
}
// Only fixed functional incidents are restored. An unknown or unavailable snapshot never proves recovery.
const FUNCTIONAL_FAULTS:[&str;3]=["autopilot_job_errors","autopilot_jobs_dropped","autopilot_queue_expired"];
fn restore_functional(st:&crate::store::Store)->anyhow::Result<FunctionalHealth>{
    let mut c=st.read()?;
    #[derive(QueryableByName)]struct ActiveIncident{#[diesel(sql_type=Text)]component:String}
    let rows=sql_query("SELECT component FROM guardian_incident_state WHERE state='attention'").load::<ActiveIncident>(&mut *c)?;
    let faults=FUNCTIONAL_FAULTS.into_iter().filter(|f|rows.iter().any(|r|r.component==format!("functional:{f}"))).collect();
    Ok(FunctionalHealth{faults,..Default::default()})
}
fn functional_incident_states(snapshot:&Value)->BTreeMap<String,String>{
    let mut out=BTreeMap::new();
    if snapshot["runtime"]["startup_grace"]!=false||snapshot["runtime"]["functional_sample_complete"]!=true{return out}
    let Some(faults)=snapshot["runtime"]["faults"].as_array()else{return out};
    for f in FUNCTIONAL_FAULTS{
        let active=faults.iter().any(|x|x.as_str()==Some(f));
        out.insert(format!("functional:{f}"),if active{"attention"}else{"healthy"}.into());
    }
    out
}
fn diagnose(fault:&str)->(&'static str,&'static str){
    match fault{
        "whatsapp_disconnected"=>("connection_unavailable","verify_pairing_and_network_no_automatic_relink"),
        "client_stopped"|"autopilot_worker_unavailable"=>("worker_unavailable","inspect_supervisor_and_process_exit"),
        "live_gate_not_ready"=>("live_sync_incomplete","await_verified_live_sync_no_history_replay"),
        "queue_read_failed"=>("local_queue_unavailable","check_sqlite_and_volume"),
        "autopilot_queue_expired"=>("input_deadline_missed","inspect_queue_age_owner_hold_and_provider_latency"),
        "autopilot_job_errors"|"autopilot_jobs_dropped"=>("job_execution_failed","inspect_terminal_journal_and_worker"),
        "autopilot_local_finalization_pending"=>("local_finalization_incomplete","allow_bounded_idempotent_finalization_only"),
        "provider_circuit_degraded"=>("provider_circuit_not_closed","allow_single_provider_probe_or_configured_fallback"),
        "resource_pressure"=>("resource_limit_reached","defer_optional_maintenance"),
        "goal_repair_failed"=>("goal_local_reconciliation_failed","retry_idempotent_cleanup_without_dispatch"),
        "followup_outcome_unknown"=>("followup_dispatch_unconfirmed","inspect_persisted_receipt_and_acknowledge_without_retry"),
        "cross_chat_outcome_unknown"=>("cross_chat_dispatch_unconfirmed","inspect_persisted_receipt_never_repeat_unknown_share"),
        "operational_log_gap_or_failure"=>("operational_log_integrity","retry_durable_flush_and_report_missing_sequences_without_inventing_events"),
        "calendar_adapter_attention"=>("calendar_coverage_unverified","retry_read_only_probe_or_request_owner_consent_without_expanding_scope"),
        "external_backup_stale_or_unverified"=>("external_recovery_point_stale_or_unverified","allow_existing_verified_alternate_slot_sync_no_overwrite_or_restore"),
        "efficiency_attention"=>("latency_or_cost_gate_attention","inspect_rolling_latency_and_qualified_routes_without_switching_providers"),
        "extension_registry_invalid"=>("extension_registry_invalid","keep_invalid_extensions_blocked_and_retry_registry_validation"),
        "integration_registry_invalid"=>("integration_registry_invalid","keep_invalid_tokens_blocked_and_retry_registry_validation"),
        "queue_repair_failed"=>("queue_local_reconciliation_failed","retry_expiry_only_without_claiming"),
        "outbound_voice_media_failed"=>("outbound_voice_media_not_established","verify_provider_separately_and_inspect_relay_no_automatic_redial"),
        _=>("unclassified","manual_review"),
    }
}
fn journal(st:&crate::store::Store,states:&BTreeMap<String,String>)->anyhow::Result<()>{
    if states.is_empty(){return Ok(())}
    let mut c=st.0.lock()?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        for (component,state) in states{
            // An unobserved/skipped check never clears an outstanding incident.
            if state=="not_applicable"{continue}
            #[derive(QueryableByName)]struct PriorState{#[diesel(sql_type=Text)]state:String}
            let prior=sql_query("SELECT state FROM guardian_incident_state WHERE component=?").bind::<Text,_>(component).load::<PriorState>(c)?.pop();
            let changed=sql_query("INSERT INTO guardian_incident_state(component,state) VALUES(?,?) ON CONFLICT(component) DO UPDATE SET state=excluded.state WHERE state<>excluded.state")
                .bind::<Text,_>(component).bind::<Text,_>(state).execute(c)?;
            if changed!=0{
                let at=chrono::Utc::now().timestamp_millis();
                sql_query("INSERT INTO guardian_incidents(component,state,at_ms) VALUES(?,?,?)").bind::<Text,_>(component).bind::<Text,_>(state)
                    .bind::<BigInt,_>(at).execute(c)?;
                // Use the existing durable Bark outbox. First healthy observations
                // are silent; only new incidents or positively verified recoveries
                // become owner notifications, atomically with the incident state.
                if state=="attention"||(state=="healthy"&&prior.as_ref().is_some_and(|p|p.state=="attention")){
                    sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('bark_guardian',?,?,?)")
                        .bind::<Text,_>(component).bind::<Text,_>(state).bind::<BigInt,_>(at).execute(c)?;
                }
            }
        }
        sql_query("DELETE FROM guardian_incidents WHERE seq NOT IN (SELECT seq FROM guardian_incidents ORDER BY seq DESC LIMIT 512)").execute(c)?;
        Ok(())
    })
}
// Local action receipts are persisted atomically with the repair, without identifiers or payloads.
pub(crate) fn record_repair(c:&mut diesel::SqliteConnection,kind:&str,count:usize,details:&Value,at:i64)->anyhow::Result<()>{
    anyhow::ensure!(matches!(kind,"live_queue_cleanup"|"goal_followup_cleanup"|"extension_receipt_cleanup"),"unknown repair kind");
    if count==0{return Ok(())}
    crate::ops_log::emit("guardian","local_repair","transaction_pending",count as u64,0);
    sql_query("INSERT INTO guardian_repairs(kind,affected,details,at_ms) VALUES(?,?,?,?)").bind::<Text,_>(kind).bind::<BigInt,_>(i64::try_from(count)?).bind::<Text,_>(details.to_string()).bind::<BigInt,_>(at).execute(c)?;
    sql_query("DELETE FROM guardian_repairs WHERE seq NOT IN (SELECT seq FROM guardian_repairs ORDER BY seq DESC LIMIT 512)").execute(c)?;
    Ok(())
}
#[derive(QueryableByName)]struct RepairReceipt{
    #[diesel(sql_type=Text)]kind:String,
    #[diesel(sql_type=BigInt)]affected:i64,
    #[diesel(sql_type=Text)]details:String,
    #[diesel(sql_type=BigInt)]at_ms:i64,
}
pub(crate) fn journal_status(st:&crate::store::Store)->anyhow::Result<Value>{
    let mut c=st.read()?;
    let rows=sql_query("SELECT component,state,at_ms FROM guardian_incidents ORDER BY seq DESC LIMIT 20").load::<Incident>(&mut *c)?;
    let repairs=sql_query("SELECT kind,affected,details,at_ms FROM guardian_repairs ORDER BY seq DESC LIMIT 20").load::<RepairReceipt>(&mut *c)?;
    Ok(json!({"persistent":true,"retention_max_entries":512,"recent":rows.into_iter().map(|r|json!({"component":r.component,"state":r.state,"at_ms":r.at_ms})).collect::<Vec<_>>(),"recent_repairs":repairs.into_iter().map(|r|json!({"kind":r.kind,"affected":r.affected,"details":serde_json::from_str::<Value>(&r.details).unwrap_or(Value::Null),"at_ms":r.at_ms})).collect::<Vec<_>>()}))
}
// Supervisor for explicitly selected repeatable workers. Goal dispatch is safe to
// restart only after return because its persistent exact-operation claims never replay.
// Never abort a running blocking operation. Release panic=abort is Railway's concern.
fn restart_delay(enabled:bool,attempt:u32)->Option<Duration>{
    if !enabled{return None}
    Some(Duration::from_secs(recovery_delay(attempt,300)))
}
pub(crate) async fn supervise_local<F,Fut>(s:Arc<crate::App>,name:&'static str,mut factory:F)
where F:FnMut(Arc<crate::App>)->Fut,Fut:std::future::Future<Output=()>{
    let mut consecutive=0u32;
    loop{
        let started=Instant::now();
        // Catch panics in repeatable maintenance tasks; never abort or replay dispatch.
        use futures_util::FutureExt;
        let _=std::panic::AssertUnwindSafe(factory(s.clone())).catch_unwind().await;
        if !s.client_running.load(Ordering::Acquire){return}
        let _=s.guardian.finish(name,Outcome::Failed);
        if started.elapsed()>=Duration::from_secs(3600){consecutive=0;}
        let Some(delay)=restart_delay(s.guardian.recovery_enabled,consecutive)else{return};
        tokio::time::sleep(delay).await;
        if !s.client_running.load(Ordering::Acquire){return}
        consecutive=consecutive.saturating_add(1);
        if let Ok(mut workers)=s.guardian.workers.lock(){
            if let Some(w)=workers.get_mut(name){w.supervisor_restarts=w.supervisor_restarts.saturating_add(1);}
        }
        crate::ops_log::emit("guardian",name,"supervisor_restart",consecutive as u64,delay.as_millis() as u64);
    }
}
// Optional maintenance yields to foreground work when observed memory or disk
// pressure crosses a threshold. Unknown measurements are not invented.
fn read_number(path:&str)->Option<u64>{std::fs::read_to_string(path).ok()?.trim().parse().ok()}
// Cgroup counters are aggregate container memory, not Rust heap allocations.
fn memory_stat(text:&str)->Value{
    let field=|key:&str|->Option<u64>{
        text.lines().find_map(|line|{
            let (name,value)=line.split_once(' ')?;
            if name==key{value.trim().parse().ok()}else{None}
        })
    };
    json!({"anon_bytes":field("anon"),"file_bytes":field("file"),
        "kernel_bytes":field("kernel"),"shmem_bytes":field("shmem"),
        "sock_bytes":field("sock"),"slab_bytes":field("slab"),
        "inactive_file_bytes":field("inactive_file")})
}
#[cfg(test)]
#[test]
fn memory_stat_uses_exact_keys_and_preserves_unknowns(){
    let v=memory_stat("anon 1024\nfile_mapped 12\nfile 2048\nsock broken\n");
    assert_eq!(v["anon_bytes"],1024);
    assert_eq!(v["file_bytes"],2048);
    assert!(v["kernel_bytes"].is_null());
    assert!(v["sock_bytes"].is_null());
    assert!(memory_stat("")["anon_bytes"].is_null());
}
fn resource_sample(root:&std::path::Path,previous:u8)->(Value,u8){
    let current=read_number("/sys/fs/cgroup/memory.current");
    if let Some(bytes)=current{crate::profiling::record_memory(bytes);}
    let limit=read_number("/sys/fs/cgroup/memory.max").filter(|n|*n>0);
    let used_pct=current.zip(limit).map(|(n,max)|100.0*n as f64/max as f64);
    let disk=fs2::available_space(root).ok();
    let memory_high=used_pct.is_some_and(|p|p>=90.0);
    let disk_low=disk.is_some_and(|n|n<128*1024*1024);
    let pressure=pressure_state(previous,used_pct,disk);
    (json!({"cgroup_memory_current_bytes":current,"cgroup_memory_limit_bytes":limit,"cgroup_memory_used_pct":used_pct,
        "cgroup_memory_breakdown":std::fs::read_to_string("/sys/fs/cgroup/memory.stat").ok().map(|text|memory_stat(&text)),
        "volume_available_bytes":disk,"memory_high":memory_high,"disk_low":disk_low,"pressure":pressure!=0,
        "complete":used_pct.is_some()&&disk.is_some(),"cpu_pressure_measured":false}),pressure)
}
fn pressure_state(previous:u8,memory_pct:Option<f64>,disk:Option<u64>)->u8{
    // Independent latches: an unsupported cgroup metric must not prevent
    // recovery from a measured disk-pressure incident (and vice versa).
    let memory=match memory_pct{Some(p) if p>=90.0=>true,Some(p) if p<80.0=>false,_=>previous&1!=0};
    let disk=match disk{Some(n) if n<128*1024*1024=>true,Some(n) if n>=256*1024*1024=>false,_=>previous&2!=0};
    u8::from(memory)|u8::from(disk)<<1
}
// Detect fresh operational failures, not historical cumulative counters.
// Require three clean samples before clearing an incident.
#[derive(Default)]
struct FunctionalHealth { previous:Option<(u64,u64,u64,u64)>, faults:Vec<&'static str>, clean:u8, success_seen:bool }
impl FunctionalHealth {
    fn sample(&mut self,errors:u64,dropped:u64,expired:u64,success:u64)->Vec<&'static str>{
        let current=(errors,dropped,expired,success);
        let mut fresh=Vec::new();
        let mut progress=false;
        if let Some((e,d,x,ok))=self.previous {
            if errors>e{fresh.push("autopilot_job_errors");}
            if dropped>d{fresh.push("autopilot_jobs_dropped");}
            if expired>x{fresh.push("autopilot_queue_expired");}
            progress=success>ok;
        }
        self.previous=Some(current);
        if !fresh.is_empty(){
            self.clean=0;self.success_seen=false;
            for fault in fresh{if !self.faults.contains(&fault){self.faults.push(fault);}}
        }else if !self.faults.is_empty(){
            self.success_seen|=progress;
            self.clean=self.clean.saturating_add(1);
            // Quiet is not recovery: require a subsequent accepted reply or ready draft.
            if self.clean>=3&&self.success_seen{self.faults.clear();self.success_seen=false;}
        }
        self.faults.clone()
    }
}
/// Local observer only: connection loss may mean logout, so no relink or write replay.
// An active recovery attempt is not a user action. Persist the throttle before any
// provider request so process restarts cannot repeatedly spend the probe budget.
const PROBE_INTERVAL_SECS:i64=60;
fn probe_reservation(previous:&Value,at:i64)->Option<Value>{
    let day=at.div_euclid(86400);
    let count=if previous.is_null(){0}else{
        let last=previous["last_attempt"].as_i64()?;
        let old_day=previous["day"].as_i64()?;
        let old_count=previous["count"].as_u64()?;
        if at.checked_sub(last)?<PROBE_INTERVAL_SECS||old_day>day{return None}
        if old_day==day{old_count}else{0}
    };
    Some(json!({"last_attempt":at,"day":day,"count":count.saturating_add(1),"outcome":"reserved"}))
}
async fn active_provider_recovery(s:&crate::App,queue:Option<&Value>,pressure:u8,starting:bool)->Value{
    let enabled=s.guardian.recovery_enabled&&std::env::var("V15_GUARDIAN_PROVIDER_PROBES").as_deref()==Ok("1")&&std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1");
    if !enabled{return json!({"enabled":false,"attempted":false,"verified":false})}
    let unavailable=||json!({"enabled":true,"attempted":false,"verified":false,"reason":"deferred"});
    if starting||pressure!=0||!s.connected.load(Ordering::Acquire)||s.store.pause().unwrap_or(true){return unavailable()}
    let Some(q)=queue else{return unavailable()};
    if q["pending"].as_u64().is_none()||q["claimed"].as_u64().is_none(){return unavailable()}
    let Ok(mut models)=crate::provider_http::guardian_probe_models(&s.store)else{return unavailable()};
    if std::env::var("V12_ENABLE_SEMANTIC").as_deref()==Ok("1"){models.push(crate::semantic::MODEL.to_owned());}
    if crate::gemini_decisions::configured(){models.push(crate::gemini_decisions::MODEL.to_owned());}
    let circuits=crate::provider_circuit::status();
    let Some(model)=models.iter().find(|m|circuits["models"].as_array().is_some_and(|rows|rows.iter().any(|r|r["model"].as_str()==Some(m.as_str())&&r["state"]=="awaiting_probe")))else{
        return json!({"enabled":true,"attempted":false,"verified":false,"reason":"no_due_circuit"})
    };
    let Ok(previous)=s.store.dash_setting("guardian_provider_probe")else{return unavailable()};
    let Some(mut next)=probe_reservation(&previous,chrono::Utc::now().timestamp())else{
        return json!({"enabled":true,"attempted":false,"verified":false,"reason":"probe_cooldown_or_invalid_clock","last":previous})
    };
    if s.store.dash_save("guardian_provider_probe",&next).is_err(){return unavailable()}
    let result=tokio::time::timeout(Duration::from_secs(14),crate::provider_http::guardian_probe(&s.store,model)).await;
    let verified=matches!(&result,Ok(Ok(v)) if v["ok"]==true);
    let reason=match result{
        Ok(Ok(_))=>"synthetic_decision_verified",
        Ok(Err(e))=>match e.to_string().as_str(){
            "provider_auth"=>"provider_auth","provider_configuration"=>"provider_configuration","provider_budget"=>"provider_budget",
            "provider_recovery_not_due"=>"provider_recovery_not_due","provider_rate_limit"=>"provider_rate_limit",
            "provider_timeout"=>"provider_timeout","provider_unavailable"=>"provider_unavailable",_=>"probe_failed"},
        Err(_)=>"probe_timeout"
    };
    next["outcome"]=json!(reason);next["verified"]=json!(verified);
    let persisted=s.store.dash_save("guardian_provider_probe",&next).is_ok();
    json!({"enabled":true,"attempted":true,"verified":verified,"reason":reason,"result_persisted":persisted,"daily_limit":Value::Null,"min_interval_secs":PROBE_INTERVAL_SECS,"personal_data_sent":false,"dispatch_replay":false})
}
// Historical inbound success cannot hide the latest outbound failure.
// Count only actual ended outbound attempts; do not treat ringing as failure.
// Guardian only emits repeat runtime summaries on transitions or the hourly heartbeat.
fn runtime_log_due(current:&[&str],previous:&[&str],elapsed:Option<Duration>)->bool{
    current.len()!=previous.len()||current.iter().any(|f|!previous.contains(f))||elapsed.is_none_or(|d|d>=Duration::from_secs(3600))
}
fn runtime_fault_transitions(previous:&[&'static str],current:&[&'static str])->(Vec<&'static str>,Vec<&'static str>){
    (current.iter().copied().filter(|f|!previous.contains(f)).collect(),
     previous.iter().copied().filter(|f|!current.contains(f)).collect())
}
fn voice_media_failure(detail:&Value)->bool{
    ["media_setup_failed","relay_allocate_failed","relay_allocate_timeout","relay_reconnect_timeout","audio_format_mismatch"].iter()
        .any(|k|detail["event_counts"][*k].as_u64().unwrap_or(0)>0)
}
// Only an allowlisted label is exposed to InfoLog/Guardian; never an upstream reason or peer identifier.
fn voice_media_category(detail:&Value)->&'static str{
    if detail["event_counts"]["relay_allocate_failed"].as_u64().unwrap_or(0)>0{return "relay_allocate_failed"}
    if detail["event_counts"]["relay_allocate_timeout"].as_u64().unwrap_or(0)>0{return "relay_allocate_timeout"}
    if detail["event_counts"]["relay_reconnect_timeout"].as_u64().unwrap_or(0)>0{return "relay_reconnect_timeout"}
    if detail["event_counts"]["audio_format_mismatch"].as_u64().unwrap_or(0)>0{return "audio_format_mismatch"}
    match detail.pointer("/media_setup_detail/category").and_then(Value::as_str){
        Some("relay_no_endpoints")=>"relay_no_endpoints",
        Some("relay_no_ipv4")=>"relay_no_ipv4",
        Some("relay_invalid_ipv4")=>"relay_invalid_ipv4",
        Some("relay_missing_token")=>"relay_missing_token",
        Some("relay_missing_integrity_key")=>"relay_missing_integrity_key",
        Some("relay_unsupported_integrity_tag")=>"relay_unsupported_integrity_tag",
        Some("media_invalid_call_key")=>"media_invalid_call_key",
        Some("offer_ack_connection_dropped")=>"offer_ack_connection_dropped",
        Some("connection_changed")=>"connection_changed",
        Some("relay_transport_connect_failed")=>"relay_transport_connect_failed",
        Some("relay_transport_unavailable")=>"relay_transport_unavailable",
        Some("media_codec_unavailable")=>"media_codec_unavailable",
        Some("media_invalid_audio_format")=>"media_invalid_audio_format",
        Some("media_backend_not_configured")=>"media_backend_not_configured",
        Some("offer_rejected")=>"offer_rejected",
        Some("offer_ack_missing_relay")=>"offer_ack_missing_relay",
        Some("offer_ack_timeout")=>"offer_ack_timeout",
        Some("connection_dropped")=>"connection_dropped",
        Some("setup_cancelled_unconfirmed")=>"setup_cancelled_unconfirmed",
        _=>"media_backend_failure"
    }
}
fn voice_failure_category(rows:&[crate::store::CallRecord],mut diagnostic:impl FnMut(&str)->Option<Value>)->&'static str{
    for row in rows.iter().filter(|r|r.direction=="outbound"&&r.ended_ms.is_some()){
        if row.media_connected!=0{return "recovered"}
        if let Some(detail)=diagnostic(&row.call_id){
            if voice_media_failure(&detail){return voice_media_category(&detail)}
        }
    }
    "unconfirmed"
}
fn voice_failure_observed(rows:&[crate::store::CallRecord],mut diagnostic:impl FnMut(&str)->Option<Value>)->Option<bool>{
    for row in rows.iter().filter(|r|r.direction=="outbound"&&r.ended_ms.is_some()){
        if row.media_connected!=0{return Some(false)}
        let detail=diagnostic(&row.call_id);
        if detail.as_ref().is_some_and(voice_media_failure){return Some(true)}
        // A refusal, unanswered call or missing event stream is not proof of either recovery or media failure.
    }
    None
}
const VOICE_PROBE_COOLDOWN:i64=900;
fn voice_probe_due(previous:&Value,manual_probe:&Value,now:i64)->bool{
    if !previous.is_null()&&!previous["last_attempt"].as_i64().is_some_and(|at|now.checked_sub(at).is_some_and(|age|age>=if previous["provider_verified"]==true{21_600}else{VOICE_PROBE_COOLDOWN})){return false}
    // Avoid re-running a fresh successful provider check just because the separate WhatsApp relay failed.
    !((manual_probe["duplex_provider_verified"]==true)&&manual_probe["at"].as_i64().is_some_and(|at|now.checked_sub(at).is_some_and(|age|(0..21_600).contains(&age))))
}
async fn active_voice_recovery(s:&crate::App,failed:Option<bool>,pressure:u8,starting:bool)->Value{
    let enabled=s.guardian.recovery_enabled&&std::env::var("V15_GUARDIAN_PROVIDER_PROBES").as_deref()==Ok("1")&&std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1");
    let deferred=|reason:&str|json!({"enabled":enabled,"attempted":false,"reason":reason,"calls_started":0,"relay_verified":false});
    if !enabled||failed!=Some(true)||starting||pressure!=0||!s.connected.load(Ordering::Acquire)||s.store.pause().unwrap_or(true){return deferred("not_due_or_unavailable")}
    if !s.call.try_lock().is_ok_and(|slot|slot.is_none()){return deferred("call_busy")}
    let Ok(previous)=s.store.dash_setting("guardian_voice_probe")else{return deferred("journal_unavailable")};
    let Ok(existing)=s.store.dash_setting("voice_probe")else{return deferred("journal_unavailable")};
    let now=chrono::Utc::now().timestamp();
    if !voice_probe_due(&previous,&existing,now){return deferred("cooldown_or_provider_already_verified")}
    let Ok(mut config)=s.store.voice_config()else{return deferred("voice_configuration_unavailable")};
    if config["enabled"]!=true{return deferred("voice_disabled")}
    let Ok(model)=crate::provider_http::selected_model(&s.store,"live")else{return deferred("model_unavailable")};
    config["live_model"]=json!(model);
    let mut reservation=json!({"last_attempt":now,"outcome":"reserved","calls_started":0});
    if s.store.dash_save("guardian_voice_probe",&reservation).is_err(){return deferred("journal_unavailable")}
    // This uses only synthetic PCM and the already configured, budget-governed provider.
    let probe=crate::gemini::preflight(&s.store,&config).await;
    let verified=probe["duplex_provider_verified"]==true;
    reservation["outcome"]=probe["status"].clone();reservation["provider_verified"]=json!(verified);
    let persisted=s.store.dash_save("guardian_voice_probe",&reservation).is_ok();
    // Keep an independent recovery probe; never overwrite a newer manual diagnostic.
    json!({"enabled":true,"attempted":true,"provider_verified":verified,"relay_verified":false,"calls_started":0,"result_persisted":persisted,"status":probe["status"],"min_interval_secs":VOICE_PROBE_COOLDOWN})
}
pub(crate) async fn monitor(s:Arc<crate::App>){
    let startup=Instant::now();
    let mut recorded=BTreeMap::new();
    let mut restored=false;
    let mut functional=FunctionalHealth::default();
    let mut last_advice_faults=Vec::<&str>::new();
    let mut last_log_output_errors=0u64;
    let mut last_runtime_log_faults=Vec::<&str>::new();
    let mut last_runtime_log_at:Option<Instant>=None;
    let mut decision_advice=Value::Null;
    let mut advice_at:Option<Instant>=None;
    loop{
        s.guardian.begin("runtime");
        let store=s.store.clone();
        let (queue,prior,voice_failed,voice_category)=tokio::task::spawn_blocking(move||{
            let prior=if restored{None}else{restore_functional(&store).ok()};
            let calls=store.calls(None,100).ok();
            let voice=calls.as_ref().and_then(|rows|voice_failure_observed(rows,|id|store.dash_setting(&format!("voice_signaling:{id}")).ok()));
            let category=if voice==Some(true){calls.as_ref().map(|rows|voice_failure_category(rows,|id|store.dash_setting(&format!("voice_signaling:{id}")).ok())).unwrap_or("unconfirmed")}else{"not_failed"};
            (store.queue_status().ok(),prior,voice,category)
        }).await.unwrap_or((None,None,None,"unavailable"));
        if let Some(prior)=prior{functional=prior;restored=true;}
        let connected=s.connected.load(Ordering::Acquire);
        let client_running=s.client_running.load(Ordering::Acquire);
        let autopilot=crate::autopilot::status();
        let expected=crate::autopilot::enabled()||crate::learning::enabled();
        let worker=autopilot["worker_running"]==true;
        let ready=autopilot["live_event_gate_ready"]==true;
        let mut faults=runtime_faults(connected,client_running,expected,worker,ready,queue.is_some());
        let mut functional_sample_complete=false;
        if let Some(q)=queue.as_ref(){
            if let (Some(expired),Some(success))=(q["expired_total"].as_u64(),q["successful_terminal_total"].as_u64()){
                if restored{functional_sample_complete=true;
                    faults.extend(functional.sample(autopilot["job_errors"].as_u64().unwrap_or(0),autopilot["jobs_dropped"].as_u64().unwrap_or(0),expired,success));
                }
            }
        }
        if autopilot["local_finalization_pending"].as_u64().unwrap_or(0)>0{faults.push("autopilot_local_finalization_pending");}
        let (resources,pressure)=resource_sample(&s.root,s.guardian.resource_pressure.load(Ordering::Acquire));
        s.guardian.resource_pressure.store(pressure,Ordering::Release);
        if pressure!=0{faults.push("resource_pressure");}
        if voice_failed==Some(true){faults.push("outbound_voice_media_failed");}
        // Local cleanup runs independently of the proactive dispatch worker.
        let goal_repair=if s.guardian.recovery_enabled&&pressure==0{
            s.guardian.begin("goal_repair");
            let st=s.store.clone();
            let result=tokio::task::spawn_blocking(move||crate::goals::guardian_repair(&st,chrono::Utc::now().timestamp_millis())).await;
            match result{
                Ok(Ok(v))=>{let _=s.guardian.finish("goal_repair",Outcome::Healthy);
                    if ["expired","cancelled_stale_revision","scrubbed_terminal_payloads","expired_disclosure_grants","cancelled_changed_source","revoked_changed_source"].iter().any(|k|v[*k].as_u64().unwrap_or(0)>0){crate::events::publish("work");}
                    v},
                _=>{let _=s.guardian.finish("goal_repair",Outcome::Failed);faults.push("goal_repair_failed");json!({"state":"failed"})}
            }
        }else{let _=s.guardian.finish("goal_repair",Outcome::Skipped);json!({"state":"deferred"})};
        // The shared cleanup path performs expiry and supersession only. It never claims work.
        let queue_repair=if s.guardian.recovery_enabled&&pressure==0{
            s.guardian.begin("queue_repair");
            let st=s.store.clone();
            match tokio::task::spawn_blocking(move||st.guardian_reconcile_queue()).await{
                Ok(Ok(v))=>{let _=s.guardian.finish("queue_repair",Outcome::Healthy);v},
                _=>{let _=s.guardian.finish("queue_repair",Outcome::Failed);faults.push("queue_repair_failed");json!({"state":"failed"})}
            }
        }else{let _=s.guardian.finish("queue_repair",Outcome::Skipped);json!({"state":"deferred"})};
        if goal_repair["unknown_share_claims"].as_i64().unwrap_or(0)>0{faults.push("cross_chat_outcome_unknown");}
        if goal_repair["unknown_followup_claims"].as_i64().unwrap_or(0)>0{faults.push("followup_outcome_unknown");}
        let log_health=if pressure==0{
            s.guardian.begin("operational_log");let st=s.store.clone();
            let v=tokio::task::spawn_blocking(move||crate::ops_log::flush(&st)).await.ok().and_then(Result::ok).unwrap_or(json!({"state":"unavailable"}));
            let output_errors=v["output_errors"].as_u64().unwrap_or(last_log_output_errors);
            let bad=v["state"]=="unavailable"||v["new_missing"].as_i64().unwrap_or(0)>0||output_errors>last_log_output_errors;
            last_log_output_errors=output_errors;
            let _=s.guardian.finish("operational_log",if bad{Outcome::Failed}else{Outcome::Healthy});
            if bad{faults.push("operational_log_gap_or_failure");}v
        }else{let _=s.guardian.finish("operational_log",Outcome::Skipped);json!({"state":"deferred"})};
        let (extension_health,integration_health)=if s.guardian.recovery_enabled&&pressure==0{
            s.guardian.begin("extension_registry");s.guardian.begin("integration_registry");
            let st=s.store.clone();let root=s.root.clone();
            let (extensions,integrations)=tokio::task::spawn_blocking(move||{let now=chrono::Utc::now();(crate::command_engine::guardian_reconcile(&st,now.timestamp_millis()),crate::integrators::guardian_health(&root,now.timestamp()))}).await.unwrap_or_else(|_|(Err(anyhow::anyhow!("registry check interrupted")),Err(anyhow::anyhow!("registry check interrupted"))));
            let ext_ok=extensions.is_ok();let int_ok=integrations.as_ref().is_ok_and(|v|v["invalid"]==0);
            let _=s.guardian.finish("extension_registry",if ext_ok{Outcome::Healthy}else{Outcome::Failed});let _=s.guardian.finish("integration_registry",if int_ok{Outcome::Healthy}else{Outcome::Failed});
            if !ext_ok{faults.push("extension_registry_invalid");}if !int_ok{faults.push("integration_registry_invalid");}
            (extensions.unwrap_or(json!({"state":"invalid"})),integrations.unwrap_or(json!({"state":"invalid"})))
        }else{let _=s.guardian.finish("extension_registry",Outcome::Skipped);let _=s.guardian.finish("integration_registry",Outcome::Skipped);(json!({"state":"deferred"}),json!({"state":"deferred"}))};
        let (efficiency,calendar_adapters)=if pressure==0{
            s.guardian.begin("efficiency");
            let st=s.store.clone();
            let measured=tokio::task::spawn_blocking(move||{
                let latency=st.efficiency_status()?;let free=crate::free_provider::readiness(&st)?;
                Ok::<Value,anyhow::Error>(json!({"latency":latency,"free_routes":free,"automatic_provider_switch":false}))
            }).await;
            let evidence=measured.ok().and_then(Result::ok).unwrap_or(json!({"state":"unavailable"}));
            let bad=evidence["state"]=="unavailable"||evidence["latency"]["state"]=="attention"||evidence["free_routes"]["cost_hold"]==true;
            let outcome=if bad{Outcome::Failed}else if evidence["latency"]["state"]=="insufficient_evidence"{Outcome::Skipped}else{Outcome::Healthy};
            let _=s.guardian.finish("efficiency",outcome);
            if bad{faults.push("efficiency_attention");}
            s.guardian.begin("calendar_adapter_health");
            let adapters=tokio::time::timeout(Duration::from_secs(2),crate::calendar::guardian_adapter_health(&s.calendar)).await.unwrap_or(json!({"state":"unavailable"}));
            let status=adapter_outcome(&adapters);
            let _=s.guardian.finish("calendar_adapter_health",status);
            if status==Outcome::Failed{faults.push("calendar_adapter_attention");}
            (evidence,adapters)
        }else{let _=s.guardian.finish("efficiency",Outcome::Skipped);let _=s.guardian.finish("calendar_adapter_health",Outcome::Skipped);(json!({"state":"deferred"}),json!({"state":"deferred"}))};
        // Freshness is independently measured; successful last sync is not an unlimited guarantee.
        s.guardian.begin("external_recovery_point");
        let root=s.root.clone();let external_point=tokio::task::spawn_blocking(move||crate::backup::external_health(&root,chrono::Utc::now())).await.unwrap_or(json!({"state":"unavailable"}));
        let backup_outcome=match external_point["state"].as_str(){Some("fresh")=>Outcome::Healthy,Some("not_configured")=>Outcome::Skipped,_=>Outcome::Failed};
        let _=s.guardian.finish("external_recovery_point",backup_outcome);
        if backup_outcome==Outcome::Failed{faults.push("external_backup_stale_or_unverified");}
        let probe=active_provider_recovery(&s,queue.as_ref(),pressure,startup.elapsed()<Duration::from_secs(120)).await;
        let voice_probe=active_voice_recovery(&s,voice_failed,pressure,startup.elapsed()<Duration::from_secs(120)).await;
        let circuits=crate::provider_circuit::status();
        if circuits["models"].as_array().is_some_and(|rows|rows.iter().any(|r|matches!(r["state"].as_str(),Some("open"|"half_open"|"awaiting_probe")))){faults.push("provider_circuit_degraded");}
        if !functional_sample_complete{
            // Preserve a previously observed fault when the underlying measurement disappears.
            faults.extend(functional.faults.iter().copied());
        }
        let warnings=if queue.as_ref().and_then(|q|q["chats_near_deadline"].as_u64()).unwrap_or(0)>0{vec!["queue_deadline_risk"]}else{vec![]};
        let diagnoses=faults.iter().map(|f|{let (category,next)=diagnose(f);json!({"fault":f,"category":category,"safe_next_step":next,"root_cause_confirmed":false})}).collect::<Vec<_>>();
        let starting=startup.elapsed()<Duration::from_secs(120);
        // Advisory only, never on a healthy periodic tick and never execute model suggestions.
        if faults.is_empty(){last_advice_faults.clear();decision_advice=Value::Null;}
        else if crate::gemini_decisions::enabled()&&!starting&&pressure==0&&s.guardian.maintenance_allowed()
            &&!s.store.pause().unwrap_or(true)&&faults!=last_advice_faults
            &&advice_at.is_none_or(|t|t.elapsed()>=Duration::from_secs(900))
            &&!faults.contains(&"provider_circuit_degraded"){
            last_advice_faults=faults.clone();advice_at=Some(Instant::now());
            let q=json!({"next":crate::gemini_decisions::choice("Choose an advisory next investigation for these aggregate runtime faults. Do not execute anything.",json!({"observe":"Observe and check whether transient","connection":"Inspect connectivity and bridge","queue":"Inspect queue and worker health","resources":"Inspect memory, CPU or disk pressure","provider":"Inspect provider configuration or quota","manual":"Request manual review"}))});
            decision_advice=match crate::gemini_decisions::evaluate(&s.store,"guardian_decision_advice",&json!({"faults":faults,"diagnoses":diagnoses}),q,Duration::from_secs(4)).await{
                Ok(v)=>json!({"next":crate::gemini_decisions::winner(&v["next"]).unwrap_or("manual"),"advisory_only":true,"action_executed":false,"at":chrono::Utc::now().timestamp()}),
                Err(_)=>json!({"state":"unavailable","advisory_only":true,"action_executed":false})
            };
        }
        let outcome=if faults.is_empty(){Outcome::Healthy}else if starting&&client_running&&queue.is_some(){Outcome::Skipped}else{Outcome::Failed};
        if let Ok(mut snapshot)=s.guardian.runtime.lock(){
            *snapshot=json!({"checked_at":chrono::Utc::now().to_rfc3339(),"startup_grace":starting,"faults":faults,"diagnoses":diagnoses,"decision_advice":decision_advice,"warnings":warnings,"functional_sample_complete":functional_sample_complete,"functional_incidents_restored":restored,
                "connected":connected,"client_running":client_running,"autopilot_expected":expected,
                "autopilot_worker_running":worker,"live_gate_ready":ready,
                "ingest_errors":s.ingest_errors.load(Ordering::Relaxed),"queue":queue,
                "goal_repair":goal_repair,"queue_repair":queue_repair,"log_health":log_health,"extension_health":extension_health,"integration_health":integration_health,"efficiency":efficiency,"calendar_adapters":calendar_adapters,"external_recovery_point":external_point,"voice_recovery_probe":voice_probe,"outbound_voice_failure_observed":voice_failed,"outbound_voice_failure_category":voice_category,"provider_probe_performed":probe["verified"]==true,"provider_probe":probe,"provider_circuits":circuits,"resources":resources,"catalog_cache":s.store.2.status(),"maintenance_deferred":!s.guardian.maintenance_allowed(),"external_writes_performed":false,"writes_performed":false,"local_repair_actions_reported":true});
        }
        let delay=s.guardian.finish("runtime",outcome);
        if runtime_log_due(&faults,&last_runtime_log_faults,last_runtime_log_at.map(|t|t.elapsed())){
            let (opened,recovered)=runtime_fault_transitions(&last_runtime_log_faults,&faults);
            for fault in opened{crate::ops_log::emit("guardian","fault_open",fault,1,0);}
            for fault in recovered{crate::ops_log::emit("guardian","fault_recovered",fault,1,0);}
            crate::ops_log::emit("guardian","runtime_check",if outcome==Outcome::Healthy{"healthy"}else if outcome==Outcome::Skipped{"skipped"}else{"failed"},faults.len() as u64,0);
            last_runtime_log_faults=faults.clone();last_runtime_log_at=Some(Instant::now());
        }
        let status=s.guardian.status();
        let mut states=incident_states(&status);
        states.extend(functional_incident_states(&status));
        if !starting{if let Some(failed)=voice_failed{states.insert("functional:outbound_voice_media_failed".into(),if failed{"attention"}else{"healthy"}.into());}}
        if !starting&&goal_repair["unknown_share_claims"].is_i64(){for (key,fault) in [("unknown_share_claims","cross_chat_outcome_unknown"),("unknown_followup_claims","followup_outcome_unknown")]{if let Some(n)=goal_repair[key].as_i64(){states.insert(format!("functional:{fault}"),if n>0{"attention"}else{"healthy"}.into());}}}
        // Merge only known states; an in-progress check is not a recovery.
        let mut next=recorded.clone();
        next.extend(states);
        if next!=recorded{
            let st=s.store.clone();let snapshot=next.clone();
            if matches!(tokio::task::spawn_blocking(move||journal(&st,&snapshot)).await,Ok(Ok(()))){recorded=next;}
        }
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local(now: Instant) -> Worker {
        Worker::new(Spec { normal_secs: 1800, max_run_secs: 300, local_retry: true }, now)
    }
    #[test] fn bounded_backoff_and_reset_after_success() {
        let now = Instant::now();
        let mut w = local(now);
        for expected in [30, 60, 120, 300, 300] {
            w.begin(now);
            assert_eq!(w.finish(now, Outcome::Failed, true).0, expected);
        }
        assert_eq!(w.state(now), "recovering");
        assert_eq!(w.recovery_attempts, 5);
        assert_eq!(w.finish(now, Outcome::Healthy, true).0, 1800);
        assert_eq!(w.failures, 0);
        assert_eq!(w.finish(now, Outcome::Failed, true).0, 30);
    }
    #[test] fn dry_run_never_accelerates() {
        let now = Instant::now();
        let mut w = local(now);
        assert_eq!(w.finish(now, Outcome::Failed, false), (1800, true));
        assert_eq!(w.recovery_attempts, 0);
    }
    #[test] fn external_operations_not_accelerated() {
        let now = Instant::now();
        let mut w = Worker::new(Spec { normal_secs: 3600, max_run_secs: 600, local_retry: false }, now);
        assert_eq!(w.finish(now, Outcome::Failed, true), (3600, false));
        assert_eq!(w.recovery_attempts, 0);
    }
    #[test] fn stalled_and_missing_heartbeat_are_not_green() {
        let now = Instant::now();
        let mut w = local(now);
        w.begin(now);
        assert_eq!(w.state(now + Duration::from_secs(301)), "stalled");
        w.finish(now, Outcome::Healthy, true);
        assert_eq!(w.state(now + Duration::from_secs(1921)), "heartbeat_overdue");
    }
    #[test] fn runtime_checks_respect_disabled_automation() {
        assert!(runtime_faults(true,true,false,false,false,true).is_empty());
        assert_eq!(runtime_faults(true,true,true,false,false,true),vec!["autopilot_worker_unavailable"]);
        assert_eq!(runtime_faults(true,true,true,true,false,true),vec!["live_gate_not_ready"]);
        assert_eq!(runtime_faults(false,true,false,false,false,false),vec!["whatsapp_disconnected","queue_read_failed"]);
    }
    #[test] fn idle_cycle_does_not_clear_a_persistence_fault() {
        let now=Instant::now();
        let mut w=local(now);
        w.finish(now,Outcome::Failed,true);
        w.finish(now,Outcome::Skipped,true);
        assert_eq!(w.failures,1);
        assert_eq!(w.state(now),"degraded");
        w.finish(now,Outcome::Healthy,true);
        assert_eq!(w.failures,0);
        assert_eq!(w.state(now),"healthy");
    }
    #[test] fn skipped_does_not_invent_success() {
        let now = Instant::now();
        let mut w = local(now);
        w.finish(now, Outcome::Skipped, true);
        assert_eq!(w.state(now), "skipped");
        assert!(w.last_success.is_none());
    }
}

#[cfg(test)]
mod journal_tests{
    use super::*;
    #[test]fn transitions_are_deduplicated_and_persisted(){
        let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut states=BTreeMap::from([("runtime".into(),"attention".into())]);
        journal(&st,&states).unwrap();journal(&st,&states).unwrap();
        assert_eq!(journal_status(&st).unwrap()["recent"].as_array().unwrap().len(),1);
        states.insert("runtime".into(),"healthy".into());
        journal(&st,&states).unwrap();
        let v=journal_status(&st).unwrap();
        assert_eq!(v["recent"].as_array().unwrap().len(),2);
        assert_eq!(v["recent"][0]["state"],"healthy");
    }
    #[test]fn startup_or_running_never_certifies_recovery(){
        let v=json!({"runtime":{"startup_grace":true},"workers":{"runtime":{"state":"healthy"}}});
        assert!(incident_states(&v).is_empty());
        let v=json!({"runtime":{"startup_grace":false},"workers":{"runtime":{"state":"running","consecutive_failures":0},"system1_metrics":{"state":"running","consecutive_failures":1}}});
        let states=incident_states(&v);
        assert!(!states.contains_key("runtime"));assert_eq!(states.get("system1_metrics").map(String::as_str),Some("attention"));
    }
}

#[cfg(test)]mod supervisor_tests{
 use super::*;
 #[test]fn disabled_recovery_stops_but_enabled_never_exhausts(){
    assert_eq!(restart_delay(false,0),None);
    for (i,d) in [30,60,120].into_iter().enumerate(){assert_eq!(restart_delay(true,i as u32),Some(Duration::from_secs(d)));}
    assert_eq!(restart_delay(true,3),Some(Duration::from_secs(300)));assert_eq!(restart_delay(true,u32::MAX),Some(Duration::from_secs(300)));
 }
}

#[cfg(test)]mod pressure_tests{
 use super::*;
 #[test]fn resource_pressure_hysteresis_does_not_invent_recovery(){
   let free=Some(512*1024*1024);
   assert_eq!(pressure_state(0,Some(91.0),free),1);
   assert_eq!(pressure_state(1,Some(85.0),free),1);
   assert_eq!(pressure_state(1,None,free),1);
   assert_eq!(pressure_state(1,Some(70.0),free),0);
   assert_eq!(pressure_state(0,Some(20.0),Some(64*1024*1024)),2);
   assert_eq!(pressure_state(2,None,free),0);
   assert_eq!(pressure_state(0,None,None),0);
 }
}

#[cfg(test)]
mod functional_tests{
 use super::*;
 #[test]fn historical_counts_do_not_trigger_and_new_failures_latch(){
   let mut h=FunctionalHealth::default();
   assert!(h.sample(8,3,4,0).is_empty());
   assert_eq!(h.sample(9,3,5,0),vec!["autopilot_job_errors","autopilot_queue_expired"]);
   assert_eq!(h.sample(9,3,5,0).len(),2);
   assert_eq!(h.sample(9,3,5,0).len(),2);
   assert_eq!(h.sample(9,3,5,0).len(),2);
   assert!(h.sample(9,3,5,1).is_empty());
 }
 #[test]fn counter_reset_is_not_a_new_failure(){
   let mut h=FunctionalHealth::default();
   h.sample(9,3,5,0);
   assert!(h.sample(0,0,0,0).is_empty());
   assert_eq!(h.sample(0,1,0,0),vec!["autopilot_jobs_dropped"]);
 }
}

#[cfg(test)]mod durable_functional_tests{
 use super::*;
 #[test]fn incident_survives_restart_and_requires_positive_progress(){
  let path=std::env::temp_dir().join(format!("guardian-functional-{}.sqlite",rand::random::<u64>()));
  let st=crate::store::Store::open(&path).unwrap();
  journal(&st,&BTreeMap::from([("functional:autopilot_queue_expired".into(),"attention".into())])).unwrap();
  drop(st);let st=crate::store::Store::open(&path).unwrap();
  let mut h=restore_functional(&st).unwrap();
  assert_eq!(h.sample(0,0,9,10),vec!["autopilot_queue_expired"]);
  for _ in 0..5{assert_eq!(h.sample(0,0,9,10),vec!["autopilot_queue_expired"]);}
  assert!(h.sample(0,0,9,11).is_empty());
  drop(st);let _=std::fs::remove_file(path);
 }
 #[test]fn unknown_measurement_never_writes_healthy(){
  let v=json!({"runtime":{"startup_grace":false,"functional_sample_complete":false,"faults":[]}});
  assert!(functional_incident_states(&v).is_empty());
  let v=json!({"runtime":{"startup_grace":false,"functional_sample_complete":true,"faults":["autopilot_job_errors","autopilot_queue_expired"]}});
  let states=functional_incident_states(&v);
  assert_eq!(states.get("functional:autopilot_job_errors").map(String::as_str),Some("attention"));
  assert_eq!(states.get("functional:autopilot_jobs_dropped").map(String::as_str),Some("healthy"));
  assert_eq!(states.get("functional:autopilot_queue_expired").map(String::as_str),Some("attention"));
 }
}

#[cfg(test)]mod active_probe_tests{
 use super::*;
 #[test]fn persisted_cooldown_survives_restart_and_clock_regression(){
    let now=86400;let a=probe_reservation(&Value::Null,now).unwrap();
    assert!(probe_reservation(&a,now+59).is_none());
    assert!(probe_reservation(&a,now-1).is_none());
    let b=probe_reservation(&a,now+60).unwrap();
    let c=probe_reservation(&b,now+120).unwrap();
    let d=probe_reservation(&c,now+180).unwrap();
    assert_eq!(probe_reservation(&d,now+240).unwrap()["count"],5);
    assert_eq!(probe_reservation(&d,now+86400).unwrap()["count"],1);
    assert!(probe_reservation(&json!({"bad":true}),now).is_none());
 }
}

#[cfg(test)]mod memory_backlog_tests{use super::*;
#[test]fn backlog_delay_is_recorded_but_never_overrides_failure_recovery(){let g=Guardian::new(true);g.begin("memory_backfill");assert_eq!(g.finish_with_delay("memory_backfill",Outcome::Healthy,Some(30)),Duration::from_secs(30));assert_eq!(g.workers.lock().unwrap()["memory_backfill"].next_secs,30);g.begin("memory_backfill");let d=g.finish_with_delay("memory_backfill",Outcome::Failed,Some(15));assert_eq!(d.as_secs(),FAST_RETRY[0]);g.begin("memory_backfill");assert_eq!(g.finish("memory_backfill",Outcome::Healthy),Duration::from_secs(900));}}

#[cfg(test)]mod v17_drain_schedule_tests{use super::*;
 #[test]fn successful_history_can_continue_immediately_but_errors_back_off(){
  let g=Guardian::new(true);g.begin("memory_backfill");
  assert_eq!(g.finish_with_delay("memory_backfill",Outcome::Healthy,Some(1)),Duration::from_secs(1));
  g.begin("memory_backfill");assert!(g.finish_with_delay("memory_backfill",Outcome::Failed,Some(1)).as_secs()>1);
 }
}

#[cfg(test)]mod guardian_outbox_tests{use super::*;
#[test]fn incident_and_recovery_emit_once_without_skipped_clear(){let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();let mut states=BTreeMap::from([("calendar_availability".to_owned(),"healthy".to_owned())]);journal(&st,&states).unwrap();states.insert("calendar_availability".into(),"attention".into());journal(&st,&states).unwrap();journal(&st,&states).unwrap();states.insert("calendar_availability".into(),"not_applicable".into());journal(&st,&states).unwrap();states.insert("calendar_availability".into(),"healthy".into());journal(&st,&states).unwrap();journal(&st,&states).unwrap();let mut c=st.read().unwrap();#[derive(QueryableByName)]struct Out{#[diesel(sql_type=Text)]state:String}let rows=sql_query("SELECT state FROM activity WHERE kind='bark_guardian' ORDER BY seq").load::<Out>(&mut *c).unwrap();assert_eq!(rows.iter().map(|r|r.state.as_str()).collect::<Vec<_>>(),vec!["attention","healthy"]);}}

#[cfg(test)]mod runtime_log_rate_tests{use super::*;
#[test]fn runtime_flood_is_suppressed_but_recovery_and_new_faults_are_logged(){
 assert!(runtime_log_due(&[],&[],None));
 assert!(!runtime_log_due(&["outbound_voice_media_failed"],&["outbound_voice_media_failed"],Some(Duration::from_secs(3599))));
 assert!(runtime_log_due(&["outbound_voice_media_failed"],&["outbound_voice_media_failed"],Some(Duration::from_secs(3600))));
 assert!(runtime_log_due(&[],&["outbound_voice_media_failed"],Some(Duration::from_secs(1))));
 assert!(runtime_log_due(&["external_backup_stale_or_unverified"],&["outbound_voice_media_failed"],Some(Duration::from_secs(1))));
 let (opened,recovered)=runtime_fault_transitions(&["outbound_voice_media_failed"],&["external_backup_stale_or_unverified"]);
 assert_eq!(opened,vec!["external_backup_stale_or_unverified"]);
 assert_eq!(recovered,vec!["outbound_voice_media_failed"]);
}}
#[cfg(test)]mod voice_recovery_tests{
    use super::*;
    fn row(id:&str,direction:&str,media:i32,ended:bool)->crate::store::CallRecord{
        crate::store::CallRecord{call_id:id.into(),peer:"fixture".into(),direction:direction.into(),ai:1,state:"ended".into(),created_ms:1000,ended_ms:ended.then_some(1100),media_connected:media}
    }
    #[test]fn no_false_recovery_from_inbound_or_unanswered_calls(){
        let fail=|id:&str|if id=="failed"{Some(json!({"event_counts":{"media_setup_failed":1}}))}else{None};
        let history=[row("in","inbound",1,true),row("unanswered","outbound",0,true),row("failed","outbound",0,true),row("old","outbound",1,true)];
        assert_eq!(voice_failure_observed(&history,fail),Some(true));
        assert_eq!(voice_failure_observed(&[row("in","inbound",1,true),row("ringing","outbound",0,false)],|_|None),None);
        assert_eq!(voice_failure_observed(&[row("new","outbound",1,true),row("failed","outbound",0,true)],fail),Some(false));
    }
    #[test]fn relay_failures_are_detected_but_untrusted_upstream_text_is_redacted(){
        let relay=json!({"event_counts":{"relay_allocate_timeout":1}});
        assert!(voice_media_failure(&relay));
        assert_eq!(voice_media_category(&relay),"relay_allocate_timeout");
        let generic=json!({"event_counts":{"media_setup_failed":1},"media_setup_detail":{"category":"private_untrusted_error"}});
        assert_eq!(voice_media_category(&generic),"media_backend_failure");
        let rows=[row("relay","outbound",0,true)];
        assert_eq!(voice_failure_category(&rows,|_|Some(relay.clone())),"relay_allocate_timeout");
        assert_eq!(voice_failure_observed(&rows,|_|Some(relay.clone())),Some(true));
        assert_eq!(voice_failure_observed(&rows,|_|Some(json!({"event_counts":{"relay_allocated":1}}))),None);
    }
    #[test]fn synthetic_probe_is_rate_limited_and_fresh_provider_evidence_prevents_reprobe(){
        let now=100000;
        assert!(voice_probe_due(&Value::Null,&Value::Null,now));
        assert!(!voice_probe_due(&json!({"last_attempt":now-899}),&Value::Null,now));
        assert!(!voice_probe_due(&json!({"last_attempt":now+1}),&Value::Null,now));
        assert!(voice_probe_due(&json!({"last_attempt":now-900}),&Value::Null,now));
        assert!(!voice_probe_due(&json!({"last_attempt":now-900,"provider_verified":true}),&Value::Null,now));
        assert!(!voice_probe_due(&Value::Null,&json!({"at":now-5,"duplex_provider_verified":true}),now));
    }
}

fn adapter_outcome(v:&Value)->Outcome{
    if v["state"]=="unavailable"{return Outcome::Failed}
    let apple=&v["icloud"];let google=&v["google"];
    let configured=apple["credentials_present"]==true||google["configured"]==true;
    if !configured{return Outcome::Skipped}
    if apple["credentials_present"]==true&&(apple["configured"]!=true||apple["verified"]!=true){return Outcome::Failed}
    if google["configured"]==true&&(google["connected"]!=true||google["selected_scope_valid"]!=true){return Outcome::Failed}
    // Google connection evidence is not a live availability test.
    if google["configured"]==true{return Outcome::Skipped}
    Outcome::Healthy
}
pub(crate) fn qualification_test()->anyhow::Result<()>{
    anyhow::ensure!(cfg!(panic="unwind"),"Guardian requires unwind-enabled shipping binary");
    // Pure fixture: no account, network or production state is initialized.
    let captured=std::panic::catch_unwind(||panic!("synthetic Guardian recovery fixture"));
    anyhow::ensure!(captured.is_err(),"panic recovery unavailable");
    let g=Guardian::new(true);g.begin("goal_dispatch");g.finish("goal_dispatch",Outcome::Failed);
    anyhow::ensure!(g.status()["workers"]["goal_dispatch"]["consecutive_failures"]==1,"failure not recorded");
    g.begin("goal_dispatch");g.finish("goal_dispatch",Outcome::Healthy);
    anyhow::ensure!(g.status()["workers"]["goal_dispatch"]["consecutive_failures"]==0,"recovery not recorded");
    println!("BEA_QUALIFICATION guardian_release_recovery=pass synthetic=true");Ok(())
}
#[cfg(test)]mod adapter_tests{use super::*;#[test]fn configured_but_unverified_is_not_healthy(){assert_eq!(adapter_outcome(&json!({"icloud":{"credentials_present":true,"configured":true,"verified":false}})),Outcome::Failed);assert_eq!(adapter_outcome(&json!({"google":{"configured":true,"connected":true,"selected_scope_valid":true}})),Outcome::Skipped);assert_eq!(adapter_outcome(&json!({"icloud":{"credentials_present":true,"configured":true,"verified":true}})),Outcome::Healthy);}}
