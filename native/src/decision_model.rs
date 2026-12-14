//! Small, CPU-only candidate trained on synthetic fixtures, never private messages.
//! The candidate is evaluated separately from the live heuristic; no routing authority.
use crate::system1::{Intent,predict};
use std::collections::{BTreeMap,BTreeSet};
use std::sync::LazyLock;
use serde_json::{Value,json};
const CLASSES:[Intent;5]=[Intent::Question,Intent::Closing,Intent::Acknowledgment,Intent::Substantive,Intent::Unknown];
const TRAIN:&[(&str,Intent)]=&[
    ("quando ci vediamo",Intent::Question),("dove sei?",Intent::Question),("come funziona",Intent::Question),
    ("mi dici a che ora",Intent::Question),("puoi aiutarmi?",Intent::Question),("quanto costa",Intent::Question),
    ("a domani",Intent::Closing),("buonanotte",Intent::Closing),("ci sentiamo presto",Intent::Closing),
    ("buona serata",Intent::Closing),("a dopo",Intent::Closing),("see you later",Intent::Closing),
    ("ok grazie",Intent::Acknowledgment),("va bene",Intent::Acknowledgment),("perfetto",Intent::Acknowledgment),
    ("capito",Intent::Acknowledgment),("grazie mille",Intent::Acknowledgment),("okay",Intent::Acknowledgment),
    ("domani ho una lezione",Intent::Substantive),("ho finito il progetto",Intent::Substantive),
    ("oggi sono arrivato tardi",Intent::Substantive),("ti racconto una cosa",Intent::Substantive),
    ("il treno è in ritardo",Intent::Substantive),("ho cambiato il programma",Intent::Substantive),
    ("boh",Intent::Unknown),("eh",Intent::Unknown),("mah",Intent::Unknown),("ciao",Intent::Unknown),
    ("si",Intent::Unknown),("forse",Intent::Unknown)
];
// Distinct synthetic holdout; this is a smoke benchmark, not representative
// Italian chat accuracy and not evidence for live deployment.
const HOLDOUT:&[(&str,Intent)]=&[
    ("quando parti?",Intent::Question),("mi puoi dire dove",Intent::Question),
    ("grazie davvero",Intent::Acknowledgment),("ok perfetto",Intent::Acknowledgment),
    ("a presto",Intent::Closing),("buona notte",Intent::Closing),
    ("ho appena finito il lavoro",Intent::Substantive),("oggi il treno non parte",Intent::Substantive),
    ("mmm",Intent::Unknown),("forse sì",Intent::Unknown)
];
fn features(text:&str)->BTreeSet<String>{
    let lower=text.to_lowercase();
    let mut out=lower.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).take(48).map(|w|format!("w:{w}")).collect::<BTreeSet<_>>();
    let n=lower.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).count();
    out.insert(if n<=1{"len:1"}else if n<=3{"len:2-3"}else{"len:4+"}.into());
    if text.contains('?'){out.insert("question_mark".into());}
    out
}
#[derive(Default)]
struct Model{docs:BTreeMap<Intent,usize>,counts:BTreeMap<(Intent,String),usize>,totals:BTreeMap<Intent,usize>,vocab:BTreeSet<String>}
impl Model{
    fn train(rows:&[(&str,Intent)])->Self{
        let mut m=Self::default();
        for (text,label) in rows{
            *m.docs.entry(*label).or_default()+=1;
            for feature in features(text){m.vocab.insert(feature.clone());*m.counts.entry((*label,feature)).or_default()+=1;*m.totals.entry(*label).or_default()+=1;}
        }
        m
    }
    fn classify(&self,text:&str,media:&str)->Intent{
        if !media.is_empty(){return Intent::Media}
        if text.len()>4096||!text.chars().any(char::is_alphanumeric){return Intent::Unknown}
        let f=features(text);let known=f.iter().filter(|x|self.vocab.contains(*x)).collect::<Vec<_>>();
        let mut scores=CLASSES.map(|label|{
            let prior=(*self.docs.get(&label).unwrap_or(&0) as f64+1.0).ln();
            let denom=(*self.totals.get(&label).unwrap_or(&0)+self.vocab.len()) as f64;
            let score=known.iter().map(|x|((*self.counts.get(&(label,(*x).to_string())).unwrap_or(&0) as f64+1.0)/denom).ln()).sum::<f64>()+prior;
            (label,score)
        });
        scores.sort_by(|a,b|b.1.total_cmp(&a.1));
        scores[0].0
    }
}
static MODEL:LazyLock<Model>=LazyLock::new(||Model::train(TRAIN));
pub fn benchmark()->Value{
    let mut baseline=0;let mut candidate=0;
    for (text,label) in HOLDOUT{
        baseline+=usize::from(predict(text,"").intent==*label);
        candidate+=usize::from(MODEL.classify(text,"")==*label);
    }
    json!({"model":"synthetic-naive-bayes-v1","training_examples":TRAIN.len(),"holdout_examples":HOLDOUT.len(),
        "baseline_correct":baseline,"candidate_correct":candidate,"data":"synthetic_smoke_only","representative_accuracy":false,
        "routing_authority":false,"external_requests":0,"private_training_examples":0})
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn separate_holdout_and_deterministic_local_candidate(){
        assert!(HOLDOUT.iter().all(|(text,_)|!TRAIN.iter().any(|(t,_)|t==text)));
        assert_eq!(MODEL.classify("test","audio"),Intent::Media);
        assert_eq!(MODEL.classify("🙂",""),Intent::Unknown);
        let a=benchmark();assert_eq!(a,benchmark());assert_eq!(a["representative_accuracy"],false);
    }
}
