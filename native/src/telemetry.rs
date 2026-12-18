//! Bounded, process-local latency histograms. No PII or provider payloads.
use diesel::SqliteConnection;
use serde_json::{Value,json};
use std::sync::{Mutex,MutexGuard,atomic::{AtomicU64,AtomicUsize,Ordering}};
use std::{ops::{Deref,DerefMut},time::Instant};
const LIMITS:[u64;22]=[50,100,250,500,1000,2500,5000,10000,25000,50000,100000,500000,2_000_000,5_000_000,10_000_000,15_000_000,20_000_000,30_000_000,45_000_000,60_000_000,90_000_000,120_000_000];
pub struct Histogram{buckets:[AtomicU64;23],count:AtomicU64,sum:AtomicU64,max:AtomicU64}
impl Histogram{
    pub const fn new()->Self{Self{buckets:[const{AtomicU64::new(0)};23],count:AtomicU64::new(0),sum:AtomicU64::new(0),max:AtomicU64::new(0)}}
    pub fn observe(&self,t:Instant){self.observe_us(t.elapsed().as_micros().min(u64::MAX as u128) as u64)}
    pub(crate) fn observe_us(&self,us:u64){let i=LIMITS.iter().position(|v|us<=*v).unwrap_or(LIMITS.len());self.buckets[i].fetch_add(1,Ordering::Relaxed);self.sum.fetch_add(us,Ordering::Relaxed);self.max.fetch_max(us,Ordering::Relaxed);self.count.fetch_add(1,Ordering::Relaxed);}
    pub fn value(&self)->Value{
        let n=self.count.load(Ordering::Relaxed);
        let percentile=|p:u64|->Option<u64>{if n==0{return None}let target=n.saturating_mul(p).div_ceil(100);let mut sum=0;for(i,b)in self.buckets.iter().enumerate(){sum+=b.load(Ordering::Relaxed);if sum>=target{return Some(LIMITS.get(i).copied().unwrap_or_else(||self.max.load(Ordering::Relaxed)))}}None};
        json!({"samples":n,"p50_us_upper":percentile(50),"p95_us_upper":percentile(95),"p99_us_upper":percentile(99),"mean_us":if n>0{Some(self.sum.load(Ordering::Relaxed)/n)}else{None},"max_us":if n>0{Some(self.max.load(Ordering::Relaxed))}else{None},"scope":"current_process_histogram"})
    }
}
pub static WRITE_WAIT:Histogram=Histogram::new();
pub static WRITE_HOLD:Histogram=Histogram::new();
pub static READ_WAIT:Histogram=Histogram::new();
pub static READ_HOLD:Histogram=Histogram::new();
pub static DASHBOARD:Histogram=Histogram::new();
pub static MCP:Histogram=Histogram::new();
pub static QUEUE_DELAY:Histogram=Histogram::new();
pub static RESOLVER:Histogram=Histogram::new();
pub static AUTOPILOT_PROCESS:Histogram=Histogram::new();
pub static AUTOPILOT_INFERENCE:Histogram=Histogram::new();
pub static AUTOPILOT_RECALL:Histogram=Histogram::new();
pub static GOAL_CALENDAR:Histogram=Histogram::new();
pub static GOAL_GROUP_METADATA:Histogram=Histogram::new();
pub struct Measure(&'static Histogram,Instant);
impl Measure{pub fn new(h:&'static Histogram)->Self{Self(h,Instant::now())}}
impl Drop for Measure{fn drop(&mut self){self.0.observe(self.1)}}
pub struct TrackedConnection{inner:Mutex<SqliteConnection>,reader:bool}
impl TrackedConnection{
    pub fn new(c:SqliteConnection,reader:bool)->Self{Self{inner:Mutex::new(c),reader}}
    pub fn lock(&self)->anyhow::Result<TrackedGuard<'_>>{let t=Instant::now();let inner=self.inner.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;if self.reader{READ_WAIT.observe(t)}else{WRITE_WAIT.observe(t)};Ok(TrackedGuard{inner,start:Instant::now(),reader:self.reader})}
}
pub struct TrackedGuard<'a>{inner:MutexGuard<'a,SqliteConnection>,start:Instant,reader:bool}
impl Deref for TrackedGuard<'_>{type Target=SqliteConnection;fn deref(&self)->&Self::Target{&self.inner}}
impl DerefMut for TrackedGuard<'_>{fn deref_mut(&mut self)->&mut Self::Target{&mut self.inner}}
impl Drop for TrackedGuard<'_>{fn drop(&mut self){if self.reader{READ_HOLD.observe(self.start)}else{WRITE_HOLD.observe(self.start)}}}
pub struct ReadPool{readers:Vec<TrackedConnection>,next:AtomicUsize}
impl ReadPool{
    pub fn new(readers:Vec<TrackedConnection>)->Self{Self{readers,next:AtomicUsize::new(0)}}
    pub fn lock<'a>(&'a self,fallback:&'a TrackedConnection)->anyhow::Result<TrackedGuard<'a>>{if self.readers.is_empty(){return fallback.lock()}let i=self.next.fetch_add(1,Ordering::Relaxed)%self.readers.len();self.readers[i].lock()}
    pub fn size(&self)->usize{self.readers.len()}
}
pub fn status()->Value{json!({"sqlite_writer_wait":WRITE_WAIT.value(),"sqlite_writer_hold":WRITE_HOLD.value(),"sqlite_reader_wait":READ_WAIT.value(),"sqlite_reader_hold":READ_HOLD.value(),"dashboard":DASHBOARD.value(),"mcp":MCP.value(),"queue_delay":QUEUE_DELAY.value(),"resolve_contact":RESOLVER.value(),"autopilot_process":AUTOPILOT_PROCESS.value(),"autopilot_inference":AUTOPILOT_INFERENCE.value(),"autopilot_recall":AUTOPILOT_RECALL.value(),"goal_calendar_read":GOAL_CALENDAR.value(),"goal_group_metadata":GOAL_GROUP_METADATA.value()})}
#[cfg(test)]mod tests{use super::*;#[test]fn histogram_reports_bounded_percentiles(){let h=Histogram::new();assert!(h.value()["p95_us_upper"].is_null());for _ in 0..95{h.observe_us(100)}for _ in 0..5{h.observe_us(1000)}assert_eq!(h.value()["samples"],100);assert_eq!(h.value()["p95_us_upper"],100);assert_eq!(h.value()["max_us"],1000);}}
