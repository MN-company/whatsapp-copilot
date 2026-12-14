//! In-process invalidation bus. Only topic and sequence leave the backend; no private data.
use std::sync::{LazyLock,atomic::{AtomicU64,Ordering}};
use tokio::sync::broadcast;
static SEQ:AtomicU64=AtomicU64::new(0);
static BUS:LazyLock<broadcast::Sender<(u64,&'static str)>>=LazyLock::new(||broadcast::channel(256).0);
pub fn publish(topic:&'static str){let seq=SEQ.fetch_add(1,Ordering::Relaxed)+1;let _=BUS.send((seq,topic));}
pub fn subscribe()->broadcast::Receiver<(u64,&'static str)>{BUS.subscribe()}
pub fn seq()->u64{SEQ.load(Ordering::Relaxed)}
#[cfg(test)]mod tests{use super::*;#[tokio::test]async fn invalidation_no_payload(){let mut r=subscribe();publish("fixture");let (id,topic)=r.recv().await.unwrap();assert!(id>0);assert_eq!(topic,"fixture");}}
