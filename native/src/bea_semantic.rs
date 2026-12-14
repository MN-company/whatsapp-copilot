//! Frozen Model2Vec encoder: offline only, explicit local checkpoint, no provider calls.
//! The optional feature adds no Hub/network capability. The default binary stays unchanged.
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::path::Path;
pub const DIM:usize=256;
pub const FEATURE_DIM:usize=DIM*2+9;
pub const REPOSITORY:&str="javierlgroba/m2v-mrl-multilingual-european-256";
pub const REVISION:&str="5100c494984deb0245ae2244d5b8e59037d1845d";

pub struct Encoder{
 #[cfg(feature="bea-semantic")]
 model:model2vec_rs::model::StaticModel,
 pub identity:Value,
}
impl Encoder{
 pub fn from_env()->Result<Option<Self>>{
  let Some(p)=std::env::var_os("BEA_SEMANTIC_MODEL_DIR")else{return Ok(None)};
  Self::load(Path::new(&p)).map(Some)
 }
 #[cfg(not(feature="bea-semantic"))]
 fn load(_p:&Path)->Result<Self>{anyhow::bail!("Bea Semantic requires an offline build with --features bea-semantic")}
 #[cfg(feature="bea-semantic")]
 fn load(p:&Path)->Result<Self>{
  let root=p.canonicalize().context("local semantic model directory required")?;
  ensure!(root.is_dir(),"semantic checkpoint must be a local directory");
  let mut files=serde_json::Map::new();
  let mut read=|name:&str,max:u64|->Result<Vec<u8>>{
   let path=root.join(name);let meta=std::fs::symlink_metadata(&path).context("semantic checkpoint file missing")?;
   ensure!(meta.is_file()&&meta.len()>0&&meta.len()<=max,"invalid semantic checkpoint file");
   let bytes=std::fs::read(path)?;
   files.insert(name.to_owned(),json!({"bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))}));
   Ok(bytes)
  };
  let tokenizer=read("tokenizer.json",8*1024*1024)?;
  let weights=read("model.safetensors",128*1024*1024)?;
  let config=read("config.json",64*1024)?;
  let c:Value=serde_json::from_slice(&config)?;
  ensure!(c["hidden_dim"].as_u64()==Some(DIM as u64),"unexpected semantic checkpoint dimension");
  let model=model2vec_rs::model::StaticModel::from_bytes(tokenizer,weights,config,Some(true))?;
  let probe=model.encode_single("verifica locale");
  ensure!(probe.len()==DIM&&probe.iter().all(|v|v.is_finite()),"invalid semantic encoder output");
  Ok(Self{model,identity:json!({"expected_repository":REPOSITORY,"expected_revision":REVISION,"revision_verified_by_loader":false,"actual_file_digests":files,"dimension":DIM,"external_inference":false,"frozen":true})})
 }
 #[cfg(feature="bea-semantic")]
 fn embedding(&self,t:&str)->Result<Vec<f32>>{
  if t.trim().is_empty(){return Ok(vec![0.;DIM])}
  ensure!(t.len()<=1600,"semantic input exceeds bound");
  let e=self.model.encode_single(t);
  ensure!(e.len()==DIM&&e.iter().all(|v|v.is_finite()),"invalid semantic embedding");
  Ok(e)
 }
 #[cfg(not(feature="bea-semantic"))]
 fn embedding(&self,_t:&str)->Result<Vec<f32>>{anyhow::bail!("semantic encoder unavailable")}
 pub fn features(&self,t:&str,prior:&str,own:bool)->Result<Vec<f32>>{
  let a=self.embedding(t)?;let b=self.embedding(prior)?;
  fuse(&a,&b,t,prior,own)
 }
}
// Keep turn order separate. No contact identifier, text or future response is a feature.
fn fuse(a:&[f32],b:&[f32],latest:&str,prior:&str,own:bool)->Result<Vec<f32>>{
 ensure!(a.len()==DIM&&b.len()==DIM&&a.iter().chain(b).all(|v|v.is_finite()),"invalid vectors");
 let mut f=Vec::with_capacity(FEATURE_DIM);
 // Unit-normalized embeddings, with moderate weighting for the prior turn.
 f.extend(a.iter().map(|x|x*4.));
 f.extend(b.iter().map(|x|x*2.));
 let cosine=a.iter().zip(b).map(|(x,y)|x*y).sum::<f32>().clamp(-1.,1.);
 f.extend([cosine,usize::from(!prior.is_empty()) as f32,usize::from(own&&!prior.is_empty()) as f32,
  (latest.chars().count() as f32).ln_1p()/8.,(prior.chars().count() as f32).ln_1p()/8.,
  usize::from(latest.contains('?')) as f32,usize::from(prior.contains('?')) as f32,
  usize::from(latest.contains('!')) as f32,usize::from(latest.chars().find(|c|c.is_alphabetic()).is_some_and(|c|c.is_lowercase())) as f32]);
 ensure!(f.len()==FEATURE_DIM,"invalid semantic fusion");Ok(f)
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn ordered_fusion_is_finite_and_no_future_fields(){
  let mut a=vec![0.;DIM];let mut b=vec![0.;DIM];a[0]=1.;b[1]=1.;
  let f=fuse(&a,&b,"quando arrivi?","ciao",true).unwrap();
  assert_eq!(f.len(),FEATURE_DIM);assert_eq!(f[0],4.);assert_eq!(f[DIM+1],2.);assert_eq!(f[DIM*2],0.);
  assert_ne!(f,fuse(&b,&a,"ciao","quando arrivi?",false).unwrap());
 }
 #[test]fn rejects_non_finite_and_wrong_size(){
  assert!(fuse(&[0.],&[0.],"a","b",false).is_err());
  assert!(fuse(&vec![f32::NAN;DIM],&vec![0.;DIM],"a","b",false).is_err());
 }
 #[cfg(feature="bea-semantic")]
 #[test]fn public_checkpoint_smoke_if_configured(){
  let Some(encoder)=Encoder::from_env().unwrap()else{return};
  let f=encoder.features("a che ora ci vediamo?","ciao, tutto bene?",true).unwrap();
  assert_eq!(f.len(),FEATURE_DIM);assert!(f.iter().all(|v|v.is_finite()));
  assert!(f[..DIM].iter().any(|v|v.abs()>1e-6));
 }
}
