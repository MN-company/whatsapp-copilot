//! Per-model inference circuit breaker. Never authorizes actions or retries dispatch.
use std::{collections::BTreeMap,sync::{LazyLock,Mutex},time::{Duration,Instant}};
use serde_json::{Value,json};
const THRESHOLD:u32=3;
const COOLDOWN:Duration=Duration::from_secs(60);
const CAPACITY:usize=32;
const MAX_IN_FLIGHT:u32=8;
const MAX_COOLDOWN:Duration=Duration::from_secs(300);
#[derive(Default)]
struct Circuit{failures:u32,until:Option<Instant>,probe:bool,generation:u64,in_flight:u32,reopen_count:u32}
#[derive(Clone,Copy)]
struct Ticket{generation:u64,probe:bool}
#[derive(Clone,Copy)]
pub enum Outcome{Success,Transient,Neutral}
impl Circuit{
    fn admit(&mut self,now:Instant)->Option<Ticket>{
        if self.until.is_some_and(|until|now<until)||self.probe||self.in_flight>=MAX_IN_FLIGHT{return None}
        let probe=self.until.is_some();
        if probe{self.probe=true;}
        self.in_flight+=1;
        Some(Ticket{generation:self.generation,probe})
    }
    fn evictable(&self)->bool{self.in_flight==0&&self.failures==0&&self.until.is_none()&&!self.probe}
    fn admit_recovery(&mut self,now:Instant)->Option<Ticket>{
        if !self.until.is_some_and(|until|now>=until)||self.probe{return None}
        self.admit(now)
    }
    fn finish(&mut self,t:Ticket,outcome:Outcome,now:Instant){
        self.in_flight=self.in_flight.saturating_sub(1);
        if self.generation!=t.generation{return}
        if t.probe{self.probe=false;}
        match outcome{
            Outcome::Success=>{
                self.failures=0;self.reopen_count=0;
                if self.until.take().is_some(){self.generation=self.generation.wrapping_add(1);}
            }
            Outcome::Transient=>{
                self.failures=self.failures.saturating_add(1);
                if t.probe||self.failures>=THRESHOLD{
                    if t.probe{self.reopen_count=self.reopen_count.saturating_add(1);}
                    let cooldown=COOLDOWN.saturating_mul(1u32<<self.reopen_count.min(3)).min(MAX_COOLDOWN);
                    self.until=Some(now+cooldown);
                    self.generation=self.generation.wrapping_add(1);
                    self.probe=false;
                }
            }
            Outcome::Neutral=>{
                // Cancellation or unrelated policy failure does not certify recovery.
                if t.probe{self.until=Some(now+COOLDOWN);}
            }
        }
    }
}
static CIRCUITS:LazyLock<Mutex<BTreeMap<String,Circuit>>>=LazyLock::new(||Mutex::new(BTreeMap::new()));
pub struct Permit{model:String,ticket:Option<Ticket>}
impl Permit{
    pub fn acquire(model:&str)->anyhow::Result<Self>{
        let mut map=CIRCUITS.lock().map_err(|_|anyhow::anyhow!("provider_circuit_open"))?;
        if !map.contains_key(model)&&map.len()>=CAPACITY{
            // Reclaim only a fully closed, idle, healthy model. A model change
            // must not exhaust the registry permanently or reset a live fault.
            let idle=map.iter().find(|(_,c)|c.evictable()).map(|(k,_)|k.clone());
            if let Some(key)=idle{map.remove(&key);}else{return Err(anyhow::anyhow!("provider_circuit_open"))}
        }
        let ticket=map.entry(model.to_owned()).or_default().admit(Instant::now()).ok_or_else(||anyhow::anyhow!("provider_circuit_open"))?;
        Ok(Self{model:model.to_owned(),ticket:Some(ticket)})
    }
    pub fn acquire_recovery(model:&str)->anyhow::Result<Self>{
        let mut map=CIRCUITS.lock().map_err(|_|anyhow::anyhow!("provider_circuit_open"))?;
        let ticket=map.get_mut(model).and_then(|c|c.admit_recovery(Instant::now())).ok_or_else(||anyhow::anyhow!("provider_recovery_not_due"))?;
        Ok(Self{model:model.to_owned(),ticket:Some(ticket)})
    }
    pub fn finish(mut self,outcome:Outcome){self.complete(outcome);}
    fn complete(&mut self,outcome:Outcome){
        if let Some(t)=self.ticket.take(){
            if let Ok(mut map)=CIRCUITS.lock(){
                if let Some(c)=map.get_mut(&self.model){c.finish(t,outcome,Instant::now());}
            }
        }
    }
}
impl Drop for Permit{fn drop(&mut self){self.complete(Outcome::Neutral);}}
pub fn classify(reason:&str)->Outcome{
    match reason{
        "provider_timeout"|"provider_transport"|"provider_rate_limit"|"provider_unavailable"|"provider_invalid_json"|"provider_invalid_decision"|"provider_empty_output"|"provider_incomplete"|"provider_output_limit"|"provider_response_too_large"|"provider_free_cost_unverified"|"provider_model_mismatch"=>Outcome::Transient,
        _=>Outcome::Neutral
    }
}
pub fn status()->Value{
    let Ok(map)=CIRCUITS.lock()else{return json!({"state":"unavailable"})};
    let now=Instant::now();
    let rows=map.iter().map(|(model,c)|json!({"model":model,"state":if c.probe{"half_open"}else if c.until.is_some_and(|u|u>now){"open"}else if c.until.is_some(){"awaiting_probe"}else{"closed"},"consecutive_transient_failures":c.failures,"in_flight":c.in_flight,"reopen_count":c.reopen_count,"cooldown_remaining_ms":c.until.map(|u|u.saturating_duration_since(now).as_millis() as u64)})).collect::<Vec<_>>();
    json!({"scope":"current_process","threshold":THRESHOLD,"cooldown_secs":COOLDOWN.as_secs(),"models":rows,"dispatch_replay":false})
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn opens_and_allows_only_one_probe(){
        let now=Instant::now();let mut c=Circuit::default();
        for _ in 0..THRESHOLD{let t=c.admit(now).unwrap();c.finish(t,Outcome::Transient,now);}
        assert!(c.admit(now).is_none());
        let later=now+COOLDOWN;
        let probe=c.admit(later).unwrap();assert!(probe.probe);assert!(c.admit(later).is_none());
        c.finish(probe,Outcome::Success,later);assert!(c.admit(later).is_some());
    }
    #[test]fn stale_completion_and_cancelled_probe_cannot_fake_recovery(){
        let now=Instant::now();let mut c=Circuit::default();let stale=c.admit(now).unwrap();
        for _ in 0..THRESHOLD{let t=c.admit(now).unwrap();c.finish(t,Outcome::Transient,now);}
        c.finish(stale,Outcome::Success,now);assert!(c.admit(now).is_none());
        let later=now+COOLDOWN;let t=c.admit(later).unwrap();c.finish(t,Outcome::Neutral,later);assert!(c.admit(later).is_none());
    }
    #[test]fn auth_and_safety_are_not_transient(){
        assert!(matches!(classify("provider_auth"),Outcome::Neutral));
        assert!(matches!(classify("provider_safety_block"),Outcome::Neutral));
    }
}

#[cfg(test)]mod decision_fault_tests{
 use super::*;
 #[test]fn malformed_half_open_output_reopens_circuit_but_policy_denials_are_neutral(){
  assert!(matches!(classify("provider_invalid_json"),Outcome::Transient));
  assert!(matches!(classify("provider_invalid_decision"),Outcome::Transient));
  assert!(matches!(classify("provider_safety_block"),Outcome::Neutral));
  assert!(matches!(classify("provider_auth"),Outcome::Neutral));
  let now=Instant::now();let mut c=Circuit::default();
  for _ in 0..THRESHOLD{let t=c.admit(now).unwrap();c.finish(t,classify("provider_invalid_json"),now);}
  let later=now+COOLDOWN;let t=c.admit(later).unwrap();
  c.finish(t,classify("provider_invalid_decision"),later);
  assert!(c.admit(later).is_none());
  let after=later+COOLDOWN*2;let t=c.admit(after).unwrap();c.finish(t,Outcome::Success,after);
  assert!(c.admit(after).is_some());
 }
}

#[cfg(test)]mod guardian_recovery_tests{
 use super::*;
 #[test]fn recovery_never_probes_closed_or_busy_circuit(){
    let now=Instant::now();let mut c=Circuit::default();
    assert!(c.admit_recovery(now).is_none());
    for _ in 0..THRESHOLD{let t=c.admit(now).unwrap();c.finish(t,Outcome::Transient,now);}
    assert!(c.admit_recovery(now).is_none());
    let later=now+COOLDOWN;let t=c.admit_recovery(later).unwrap();
    assert!(t.probe);assert!(c.admit_recovery(later).is_none());assert!(c.admit(later).is_none());
    c.finish(t,Outcome::Success,later);assert!(c.admit_recovery(later).is_none());assert!(c.admit(later).is_some());
 }
}

#[cfg(test)]mod bounded_recovery_tests{use super::*;
#[test]fn in_flight_permits_bound_work_and_cannot_be_evicted(){let now=Instant::now();let mut c=Circuit::default();assert!(c.evictable());let tickets=(0..MAX_IN_FLIGHT).map(|_|c.admit(now).unwrap()).collect::<Vec<_>>();assert!(c.admit(now).is_none());assert!(!c.evictable());for t in tickets{c.finish(t,Outcome::Neutral,now);}assert!(c.evictable());}
#[test]fn failing_probe_backs_off_until_verified_recovery(){let now=Instant::now();let mut c=Circuit::default();for _ in 0..THRESHOLD{let t=c.admit(now).unwrap();c.finish(t,Outcome::Transient,now);}let first=now+COOLDOWN;let t=c.admit(first).unwrap();c.finish(t,Outcome::Transient,first);assert!(c.admit(first+COOLDOWN).is_none());assert!(!c.evictable());let next=first+COOLDOWN*2;let t=c.admit(next).unwrap();c.finish(t,Outcome::Success,next);assert!(c.evictable());assert_eq!(c.reopen_count,0);}}
