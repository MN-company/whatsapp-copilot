//! Pure, deterministic inbound call routing. No provider, network or database access.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Rule { Manual, Delay(u64) }
pub const OFFER_TTL:u64=30;
pub const MAX_DELAY:u64=20;
pub fn direct_identity(j:&str)->bool {
    j.split_once('@').is_some_and(|(id,domain)|!id.is_empty()&&id.bytes().all(|c|c.is_ascii_digit())&&matches!(domain,"s.whatsapp.net"|"lid"))
}
pub fn validated_delay(n:u64)->Option<u64>{(2..=MAX_DELAY).contains(&n).then_some(n)}
pub fn decide(default:Rule,rules:impl IntoIterator<Item=Rule>,elapsed:u64)->Option<u64>{
    if elapsed>=OFFER_TTL{return None}
    let mut chosen=None;
    for rule in rules{
        match rule{Rule::Manual=>return None,Rule::Delay(d)=>chosen=Some(chosen.map_or(d,|old:u64|old.max(d)))}
    }
    let delay=match chosen{Some(d)=>d,None=>match default{Rule::Manual=>return None,Rule::Delay(d)=>d}};
    validated_delay(delay).map(|d|d.saturating_sub(elapsed))
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn direct_only(){assert!(direct_identity("123@lid"));assert!(direct_identity("123@s.whatsapp.net"));for j in ["@lid","123@g.us","abc@lid","123@newsletter","123@lid@x","123:2@lid"]{assert!(!direct_identity(j));}}
    #[test]fn boundaries(){for n in 0..=60{assert_eq!(validated_delay(n).is_some(),(2..=20).contains(&n));}}
    #[test]fn countdown(){assert_eq!(decide(Rule::Delay(15),[],0),Some(15));assert_eq!(decide(Rule::Delay(15),[],14),Some(1));assert_eq!(decide(Rule::Delay(15),[],15),Some(0));assert_eq!(decide(Rule::Delay(15),[],30),None);}
    #[test]fn manual_default_and_override(){assert_eq!(decide(Rule::Manual,[],10),None);assert_eq!(decide(Rule::Manual,[Rule::Delay(2)],2),Some(0));assert_eq!(decide(Rule::Delay(15),[Rule::Manual],20),None);}
    #[test]fn alias_conflict_fails_closed(){for rules in [[Rule::Manual,Rule::Delay(2)],[Rule::Delay(2),Rule::Manual]]{assert_eq!(decide(Rule::Delay(15),rules,20),None);}assert_eq!(decide(Rule::Manual,[Rule::Delay(2),Rule::Delay(20)],3),Some(17));}
    #[test]fn exhaustive_timing(){for d in 2..=20{for elapsed in 0..=40{assert_eq!(decide(Rule::Delay(d),[],elapsed),if elapsed>=30{None}else{Some(d.saturating_sub(elapsed))});}}}
}
