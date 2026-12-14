//! Bounded quality checks, shared by production replies and synthetic simulations.
//! These are quality heuristics, not permissions or an independent dispatch path.
use serde_json::{Value,json};
fn normalized(t:&str)->String{
    t.to_lowercase().split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).collect::<Vec<_>>().join(" ")
}
fn phrases(t:&str,patterns:&[&str])->bool{
    let t=format!(" {} ",normalized(t));patterns.iter().any(|q|t.contains(&format!(" {} ",q)))
}
pub fn text_parts(x:&Value)->anyhow::Result<Vec<String>>{
    use anyhow::{ensure,Context};
    let text=x["reply"].as_str().context("missing reply")?;
    let parts=if let Some(a)=x["messages"].as_array().filter(|a|!a.is_empty()){
        ensure!((2..=3).contains(&a.len()),"provider_invalid_decision");
        let p=a.iter().map(|v|v.as_str().filter(|s|!s.trim().is_empty()&&s.len()<=500&&!s.contains('\n')).map(str::to_owned).context("provider_invalid_decision")).collect::<anyhow::Result<Vec<_>>>()?;
        ensure!(p.join("\n")==text,"provider_invalid_decision");p
    }else{vec![text.to_owned()]};
    ensure!(!text.trim().is_empty()&&text.len()<=1000,"provider_invalid_decision");
    Ok(parts)
}
fn lower_opening(text:&str)->String{
    // Do not lowercase acronyms, initialisms, URLs, quoted strings, code, or obvious proper names.
    let t=text.trim();let mut chars=t.char_indices();
    let Some((_,first))=chars.next()else{return String::new()};
    if !first.is_uppercase(){return t.to_owned()}
    let end=t.find(|c:char|!c.is_alphabetic()).unwrap_or(t.len());let word=&t[..end];
    if word.chars().skip(1).any(|c|c.is_uppercase())||word.chars().count()==1{return t.to_owned()}
    // Ordinary Italian sentence openers, not an unsafe blanket lowercasing of names.
    let low=word.to_lowercase();
    let ordinary=["ciao","ehi","hey","sì","si","no","ok","okay","va","bene","boh","mah","dai","grande","grazie","prego","certo","esatto","allora","comunque","vabbè","vabbe","ma","però","per","come","che","cosa","quando","dove","quanto","quale","chi","non","ho","hai","abbiamo","sono","sei","ero","era","oggi","domani","ieri","stasera","stamattina","direi","penso","credo","secondo","mi","ti","ci","gli","le","lo","la","il","un","una","uno","questo","questa","quello","quella","anche","in","a","da","con","se","e","o","oppure","infatti","senti","aspetta","figurati","tranquillo","tranquilla","ottimo","perfetto","bello","bella","ah","ahah","ahahah","vediamo","devo","posso","puoi","potrei","potresti","vorrei","dipende","magari","peccato","scusa","complimenti","auguri","buongiorno","buonasera","buonanotte","fatto","d'accordo","capito","capisco","nessun","nessuna","tutto","niente","molto","forse","dovresti","prova","praticamente","effettivamente","purtroppo","ovviamente","sinceramente","naturalmente","sembra","serve","basta","voglio","volevo","stavo","sto","faccio","fai","facciamo","vedi","guarda","dimmi","chiedi","preferisco","preferisci","ricordo","avevi","avevo","potevi","potrebbe","è","é","sarebbe","sarà","andrà","andiamo","arrivo","parto","dovrei","giusto","assolutamente","nemmeno","neanche","almeno","solitamente","sempre","mai","ancora","finalmente","veramente","davvero","stessa","stesso"];
    if ordinary.contains(&low.as_str()){format!("{low}{}",&t[end..])}else{t.to_owned()}
}
pub fn normalize_text_decision(x:&mut Value,_ctx:&Value,multi:bool)->anyhow::Result<()>{
    let mut parts=text_parts(x)?;
    if !multi&&parts.len()>1{parts=vec![parts.join("\n")];}
    for p in &mut parts{*p=lower_opening(p);}
    x["reply"]=json!(parts.join("\n"));
    x["messages"]=if parts.len()>1{json!(parts)}else{json!([])};
    Ok(())
}
pub fn issue(reply:&str,agenda:Option<&Value>,ctx:&Value)->Option<&'static str>{
    // Check first-person promises, not ordinary advice or references to a third party.
    let promise=["ti faccio sapere","ti farò sapere","ti aggiorno","ti aggiornerò","ci aggiorniamo","ti scrivo dopo","ti scriverò","ti richiamo","ti chiamerò","ti avviso dopo","ti avviserò","te lo confermo dopo","te lo faccio sapere","i ll let you know","i will let you know","i ll get back to you","i will get back to you","i ll text you later"];
    if phrases(reply,&promise){return Some("unsupported_followup")}
    if agenda.is_some(){
        if phrases(reply,&["sono libero","sono libera","giornata libera","non ho impegni","non ho nulla da fare","non ho niente da fare","sono disponibile","ci sarò","ci sono sicuramente","i m free","i am free","i ll be there","i will be there"])
            && !phrases(reply,&["impegni segnati","impegni in calendario","non so se sono libero","non so se sono libera","non posso confermare","non ho conferma","non è detto che","non posso dire","non so se sono disponibile"]){
            return Some("unsupported_availability")
        }
    }
    let latest=ctx["messages"][0]["content"].as_str().unwrap_or("");
    let previous=ctx["messages"].as_array().into_iter().flatten().find(|v|v["is_from_me"]==true).and_then(|v|v["content"].as_str()).unwrap_or("");
    let praise=["grande","grandeee","complimenti","congratulazioni","mitico","bravissimo","bravissima","congrats"];
    if ctx["messages"][0]["is_from_me"]==false&&phrases(reply,&praise)&&phrases(previous,&praise)&&phrases(latest,&["finalmente","dopo settimane","dopo mesi","ci voleva","ce l ho fatta","ne è valsa la pena"]){
        return Some("repeated_praise")
    }
    if phrases(reply,&["andrà sicuramente bene","andrà benissimo","vedrai che andrà tutto bene","non preoccuparti andrà tutto bene"])&&phrases(latest,&["ansia","paura","preoccupa","agitato","agitata"]){
        return Some("unsupported_reassurance")
    }
    let norm=normalized(reply);
    if norm.chars().count()>=15&&ctx["messages"].as_array().into_iter().flatten().filter(|v|v["is_from_me"]==true).take(2).any(|v|normalized(v["content"].as_str().unwrap_or(""))==norm){
        return Some("repeated_reply")
    }
    None
}
pub fn feedback(code:&str)->&'static str{match code{
    "unsupported_followup"=>"Rewrite without promises to message, call, update or confirm later. Do not copy 'ti faccio sapere', 'ti aggiorno', 'ci aggiorniamo'. State what is known or that a decision remains pending. Keep the substantive answer.",
    "unsupported_availability"=>"Do not claim actual availability or absence of activities from calendar data. Say that no event is visible if appropriate, or availability remains unconfirmed. Never accept the invitation.",
    "repeated_reply"=>"Do not repeat the preceding outgoing sentence. Respond specifically to the new message, without repeating greetings or congratulations.",
    "repeated_praise"=>"The achievement was already acknowledged. Respond to the new detail rather than repeating congratulations or enthusiasm.",
    "unsupported_reassurance"=>"Acknowledge anxiety without predicting a guaranteed outcome. Ask what is worrying the person or offer one specific useful suggestion.",
    _=>"Use a truthful concise reply."
}}
pub fn safe_end(mut x:Value,code:&str,agenda:Option<&Value>,latest:&str)->Value{
    // Do not turn a blocked decision into a reply. This path is used only
    // after a free-form reply was already approved by the decision engine.
    if x["decision"]!="reply"{return x}
    if code=="unsupported_availability"||code=="unsupported_followup"{
        let english=phrases(latest,&["are you","what are","can you","would you","will you","do you","let me know","i invite"]);
        let text=if agenda.is_some()||phrases(latest,&["ti va","ti inviterei","ti invito","puoi venire","sei libero","sei libera"]){
            if english{"It's not confirmed yet."}else{"Non ho ancora conferma."}
        }else if english{"I can't confirm that."}else{"Non posso confermarlo."};
        x["reply"]=json!(lower_opening(text));x["reason"]=json!("clarification");
        x["messages"]=json!([]);
    }else{
        // A second failed quality check must not release the rejected text.
        x["decision"]=json!("needs_owner");x["reply"]=json!("");
        x["messages"]=json!([]);x["reason"]=json!("uncertain");
    }
    x
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn catches_false_promises_without_blocking_ordinary_answers(){
  let ctx=json!({"messages":[{"is_from_me":true,"content":"Grande, finalmente!"}]});
  let agenda=json!({"verified":true,"busy":false});
  assert_eq!(issue("Ti faccio sapere presto",Some(&agenda),&ctx),Some("unsupported_followup"));
  assert_eq!(issue("Oggi ho una giornata libera, tu?",Some(&agenda),&ctx),Some("unsupported_availability"));
  assert_eq!(issue("Non ho impegni segnati, ma non posso confermare.",Some(&agenda),&ctx),None);
  assert_eq!(issue("Oggi ho lezione",Some(&agenda),&ctx),None);
  assert_eq!(issue("Giochi a tennis!",None,&ctx),None);
  assert_eq!(issue("Grande, finalmente!",None,&ctx),Some("repeated_reply"));
  let v=safe_end(json!({"decision":"reply","reply":"Ti aggiorno dopo","reason":"in_scope"}),"unsupported_followup",Some(&agenda),"Ti va una pizza?");
  assert_eq!(v["reply"],"non ho ancora conferma.");
  let no=json!({"decision":"needs_owner","reply":"","reason":"sensitive_or_action"});
  assert_eq!(safe_end(no.clone(),"unsupported_followup",None,"PIN"),no);
 }
}

#[cfg(test)]mod bubble_tests{use super::*;
 #[test]fn repeated_quality_failure_cannot_dispatch(){
    for issue in ["repeated_reply","repeated_praise","unsupported_reassurance"]{
        let v=safe_end(json!({"decision":"reply","reply":"fixture","messages":["fixture","other"],"reason":"in_scope"}),issue,None,"fixture");
        assert_eq!(v["decision"],"needs_owner");assert_eq!(v["reply"],"");assert_eq!(v["messages"],json!([]));
    }
 }
 #[test]fn lowercase_each_bubble_and_preserve_names(){
    let mut x=json!({"reply":"Ciao!\nTi va bene?","messages":["Ciao!","Ti va bene?"]});
    normalize_text_decision(&mut x,&Value::Null,true).unwrap();
    assert_eq!(x["messages"],json!(["ciao!","ti va bene?"]));
    assert_eq!(lower_opening("Marco arriva"),"Marco arriva");assert_eq!(lower_opening("HTTP funziona"),"HTTP funziona");
    assert!(text_parts(&json!({"reply":"safe","messages":["different","text"]})).is_err());
 }
}
