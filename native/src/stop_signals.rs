//! Exact-chat conversation ending signals. No provider inference is required.
use serde_json::Value;

pub(crate) fn valid(v:&Value)->bool{
    v.as_array().is_some_and(|a|a.len()<=20&&a.iter().all(|v|v.as_str().is_some_and(|s|{
        !s.trim().is_empty()&&s.len()<=120&&!s.chars().any(char::is_control)
    })))
}
fn normalize(s:&str)->String{
    s.trim().split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}
pub(crate) fn matches(policy:&Value,text:&str,media:&str)->bool{
    if !media.is_empty(){return false}
    let normalized=normalize(text);
    !normalized.is_empty()&&policy["stop_phrases"].as_array().is_some_and(|items|{
        items.iter().filter_map(Value::as_str).any(|s|normalize(s)==normalized)
    })
}
#[cfg(test)]mod tests{
    use super::*;
    use serde_json::json;
    #[test]fn exact_match_not_substring(){
        let p=json!({"stop_phrases":["a posto così","Buonanotte!","👍"]});
        assert!(valid(&p["stop_phrases"]));
        assert!(matches(&p," A POSTO   COSÌ ",""));
        assert!(matches(&p,"buonanotte!",""));
        assert!(matches(&p,"👍",""));
        assert!(!matches(&p,"a posto così? puoi aiutarmi?",""));
        assert!(!matches(&p,"a posto così","audio"));
        assert!(!matches(&json!({}),"buonanotte!",""));
        assert!(!valid(&json!(["\n"])));
        assert!(!valid(&json!(["x".repeat(121)])));
    }
}
