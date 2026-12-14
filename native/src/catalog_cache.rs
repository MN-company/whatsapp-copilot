//! Optional bounded cache experiment for non-sensitive provider catalog metadata.
//! Never cache authorization, conversation data, policy, selected model or writes.
use serde_json::{Value,json};
#[cfg(feature="cache-experiment")]
use std::{sync::atomic::{AtomicU64,Ordering},time::Duration};

pub struct CatalogCache{
    #[cfg(feature="cache-experiment")]
    inner:Option<moka::sync::Cache<(),Value>>,
    #[cfg(feature="cache-experiment")]
    hits:AtomicU64,
    #[cfg(feature="cache-experiment")]
    misses:AtomicU64,
}
impl CatalogCache{
    pub fn new()->Self{
        Self{
            #[cfg(feature="cache-experiment")]
            inner:(std::env::var("V15_CATALOG_CACHE").as_deref()==Ok("1")).then(||moka::sync::Cache::builder().max_capacity(1).time_to_live(Duration::from_secs(30)).build()),
            #[cfg(feature="cache-experiment")] hits:AtomicU64::new(0),
            #[cfg(feature="cache-experiment")] misses:AtomicU64::new(0),
        }
    }
    pub fn get(&self)->Option<Value>{
        #[cfg(feature="cache-experiment")]{
            let value=self.inner.as_ref()?.get(&());
            if value.is_some(){self.hits.fetch_add(1,Ordering::Relaxed);}else{self.misses.fetch_add(1,Ordering::Relaxed);}
            value
        }
        #[cfg(not(feature="cache-experiment"))] {None}
    }
    pub fn put(&self,value:&Value){
        #[cfg(feature="cache-experiment")] if let Some(cache)=&self.inner{
            // The serialized-size limit is a conservative input bound, not an
            // exact accounting of allocator metadata or Value heap overhead.
            if !value.is_null()&&value.to_string().len()<=64*1024{cache.insert((),value.clone());}
        }
        #[cfg(not(feature="cache-experiment"))] let _=value;
    }
    pub fn invalidate(&self){
        #[cfg(feature="cache-experiment")] if let Some(cache)=&self.inner{cache.invalidate(&());}
    }
    pub fn status(&self)->Value{
        #[cfg(feature="cache-experiment")] {json!({"enabled":self.inner.is_some(),"hits":self.hits.load(Ordering::Relaxed),"misses":self.misses.load(Ordering::Relaxed),"ttl_seconds":30,"max_entries":1})}
        #[cfg(not(feature="cache-experiment"))] {json!({"enabled":false})}
    }
}
#[cfg(all(test,feature="cache-experiment"))]
#[test]
fn catalog_cache_bounded_and_invalidated(){
    let cache=CatalogCache{inner:Some(moka::sync::Cache::builder().max_capacity(1).build()),hits:AtomicU64::new(0),misses:AtomicU64::new(0)};
    assert!(cache.get().is_none());
    cache.put(&json!({"models":["fixture"]}));assert_eq!(cache.get().unwrap()["models"][0],"fixture");
    cache.invalidate();assert!(cache.get().is_none());
    cache.put(&json!({"too_large":"x".repeat(65537)}));assert!(cache.get().is_none());
}
