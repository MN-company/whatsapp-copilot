//! Conservative inbox triage. No automatic closure, read mark or external actions.
use serde_json::{Value,json};
pub fn classify(text:&str,media:&str,task:Option<&str>)->(&'static str,&'static str){
    if matches!(task,Some("done"|"skip"|"waiting")){return ("handled","owner_task_state")}
    if !media.is_empty(){return ("review","media_needs_review")}
    let t=text.trim().to_lowercase();let stripped=t.trim_matches(|c:char|c.is_whitespace()||matches!(c,'.'|'!'|','|'👍'|'👌'|'❤'));
    if t.is_empty(){return ("review","empty_or_unknown_text")}
    if t.contains('?'){return ("reply","explicit_question")}
    if ["top","ok","okay","okk","va bene","perfetto","grazie","grazie mille","ottimo","a dopo","a presto","ci vediamo","👍","👌","❤️"].contains(&stripped)||t.chars().all(|c|matches!(c,'👍'|'👌'|'❤'|' ')){return ("acknowledgment","likely_acknowledgment")}
    if ["fammi sapere","mi confermi","mi mandi","mi dici","ti chiedo","puoi ","riesci ","ricordati","mi serve","mandami","chiamami","scrivimi"].iter().any(|x|t.contains(x)){return ("reply","explicit_request_phrase")}
    ("review","intent_not_determined")
}
pub fn annotate(row:&mut Value){let chat=&row["chat"];let text=chat["last_message"].as_str().unwrap_or("");let media=chat["last_media_type"].as_str().unwrap_or("");let task=row["task"]["state"].as_str();let (kind,reason)=classify(text,media,task);row["attention"]=json!({"kind":kind,"reason":reason,"heuristic":true,"read_status_independent":true});}
#[cfg(test)]mod tests{use super::*;#[test]fn no_question_mark_acknowledgment(){assert_eq!(classify("Top!","",None).0,"acknowledgment");assert_eq!(classify("Grazie, mi confermi?","",None).0,"reply");assert_eq!(classify("Grazie","image",None).0,"review");assert_eq!(classify("Arrivo","",None).0,"review");}}
