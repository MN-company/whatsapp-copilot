//! Incoming call policy and lifecycle. Explicit delegation and automatic routing remain distinct.
use super::{App,Store,Result,Context,Value,json,Arc,AtomicBool,Ordering,Duration,Jid,call_routing,native_ops,global_mode,allow_write,answer_impl};
static AUTO_ANSWER_RUNNING:AtomicBool=AtomicBool::new(false);
struct AutoAnswerGuard;
impl Drop for AutoAnswerGuard{fn drop(&mut self){AUTO_ANSWER_RUNNING.store(false,Ordering::Release);}}
fn auto_answer_peer(mode:&str,allowed:&std::collections::HashSet<String>,peer:&str)->bool{
    // All mode still only accepts direct WhatsApp calls, not group/newsletter identities.
    let direct=peer.parse::<Jid>().is_ok()&&peer.rsplit_once('@').is_some_and(|(id,domain)|!id.is_empty()&&matches!(domain,"s.whatsapp.net"|"lid"));
    direct&&match mode{"all"=>true,"allowlist"=>allowed.contains(peer),_=>false}
}
fn auto_answer_config()->(String,std::collections::HashSet<String>,String){
    let mode=std::env::var("V12_AUTO_ANSWER_MODE").unwrap_or_else(|_|"allowlist".into());
    let list=std::env::var("V12_AUTO_ANSWER_ALLOWLIST").unwrap_or_default();
    let allowed=list.split(',').map(str::trim).filter(|x|!x.is_empty()&&x.parse::<Jid>().is_ok()).map(str::to_owned).collect();
    let objective=std::env::var("V12_AUTO_ANSWER_OBJECTIVE").unwrap_or_default();
    (mode,allowed,objective)
}
fn auto_answer_configured(s:&App,mode:&str,allowed:&std::collections::HashSet<String>,objective:&str)->bool{
    std::env::var("V12_AUTO_ANSWER").as_deref()==Ok("1")&&std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1")&&s.writes
    &&(mode=="all"||(mode=="allowlist"&&!allowed.is_empty()))&&!objective.trim().is_empty()&&objective.len()<=1500
}
pub(super) fn routing_settings(store:&Store)->Result<Value>{
    let v=store.dash_setting("incoming_routing")?;
    if v.is_null(){Ok(json!({"default_delay":15,"unknown_delay":20,"rules":{}}))}else{Ok(v)}
}
pub(super) fn save_routing(store:&Store,settings:&Value)->Result<Value>{
    use anyhow::ensure;
    let o=settings.as_object().context("routing object required")?;
    ensure!(o.keys().all(|k|matches!(k.as_str(),"default_delay"|"unknown_delay"|"rules")),"unknown routing field");
    for key in ["default_delay","unknown_delay"]{ensure!(settings[key].as_u64().and_then(call_routing::validated_delay).is_some(),"delay must be 2..20");}
    let rules=settings["rules"].as_object().context("rules required")?;ensure!(rules.len()<=100,"rule limit");
    for (jid,v) in rules{ensure!(call_routing::direct_identity(jid),"direct exact contact required");ensure!(v=="manual"||v.as_u64().and_then(call_routing::validated_delay).is_some(),"invalid rule");}
    store.dash_save("incoming_routing",settings)?;Ok(settings.clone())
}
async fn route_offer(s:&App,settings:&Value,mode:&str,allowed:&std::collections::HashSet<String>,peer:&str,elapsed:u64)->Option<u64>{
    use call_routing::Rule;
    if !call_routing::direct_identity(peer){return None}
    let mut ids=vec![peer.to_owned()];
    if let Some((pn,lid))=native_ops::verified_identity(s,peer).await{if !ids.contains(&pn){ids.push(pn)}if !ids.contains(&lid){ids.push(lid)}}
    if !ids.iter().any(|id|global_mode::permits_chat(&s.store,"calls",id)){return None}
    let rules=settings["rules"].as_object()?;
    let specific=ids.iter().filter_map(|j|rules.get(j)).map(|r|if r=="manual"{Rule::Manual}else{r.as_u64().and_then(call_routing::validated_delay).map(Rule::Delay).unwrap_or(Rule::Manual)}).collect::<Vec<_>>();
    let known=ids.iter().any(|id|s.store.contacts(Some(id),1).is_ok_and(|rows|rows.iter().any(|r|r["jid"]==id.as_str())));
    let delay=settings[if known{"default_delay"}else{"unknown_delay"}].as_u64().and_then(call_routing::validated_delay)?;
    let default=if ids.iter().any(|j|auto_answer_peer(mode,allowed,j)){Rule::Delay(delay)}else{Rule::Manual};
    call_routing::decide(default,specific,elapsed)
}
pub(super) async fn dashboard_pending_offers(s:&App)->Result<Vec<Value>>{
    let settings=routing_settings(&s.store)?;let (mode,allowed,objective)=auto_answer_config();
    let enabled=auto_answer_configured(s,&mode,&allowed,&objective)&&s.store.voice_config().is_ok_and(|v|v["enabled"]==true)&&allow_write(s).is_ok();
    let rows=s.offers.lock().map_err(|_|anyhow::anyhow!("offer store unavailable"))?.iter().filter(|(_,(_,at))|at.elapsed()<Duration::from_secs(call_routing::OFFER_TTL)).map(|(id,(c,at))|(id.clone(),c.from.to_string(),*at)).collect::<Vec<_>>();
    let mut out=Vec::new();
    for(id,peer,at)in rows{let elapsed=at.elapsed().as_secs();let remaining=if enabled{route_offer(s,&settings,&mode,&allowed,&peer,elapsed).await}else{None};
        out.push(json!({"id":id,"recipient":peer,"elapsed":elapsed,"auto_in":remaining,"expires_in":call_routing::OFFER_TTL.saturating_sub(elapsed)}));}
    Ok(out)
}
pub(super) async fn decide_offer(s:Arc<App>,id:&str,action:&str)->Result<Value>{
    match action{
        "manual"=>{let removed=s.offers.lock().map_err(|_|anyhow::anyhow!("offer store unavailable"))?.remove(id).is_some();Ok(json!({"removed":removed,"state":"left_to_phone"}))}
        "delegate"=>{let(mode,allowed,objective)=auto_answer_config();anyhow::ensure!(auto_answer_configured(&s,&mode,&allowed,&objective),"AI auto answer not configured");let r=answer_impl(s,id.to_owned(),Some(objective)).await.map_err(|e|anyhow::anyhow!("accept failed ({})",e.as_u16()))?;Ok(r.0)}
        _=>anyhow::bail!("unknown decision")
    }
}
pub(super) fn auto_answer_status(s:&App)->Value{
    let (mode,allowed,objective)=auto_answer_config();
    json!({"configured":auto_answer_configured(s,&mode,&allowed,&objective),"mode":mode,"worker_running":AUTO_ANSWER_RUNNING.load(Ordering::Acquire),"allowlist_count":allowed.len(),"direct_calls_only":true,"one_call_at_a_time":true})
}
pub(super) async fn auto_answer(s:Arc<App>){
    let (mode,allowed,objective)=auto_answer_config();
    if !auto_answer_configured(&s,&mode,&allowed,&objective){return}
    AUTO_ANSWER_RUNNING.store(true,Ordering::Release);let _guard=AutoAnswerGuard;
    let mut tick=tokio::time::interval(Duration::from_millis(300));
    loop{
        tick.tick().await;
        if !s.offers.lock().is_ok_and(|o|o.values().any(|(_,t)|t.elapsed()<Duration::from_secs(call_routing::OFFER_TTL))){continue}
        if allow_write(&s).is_err()||s.call.lock().await.is_some(){continue}
        if s.store.voice_config().map_or(true,|v|v["enabled"]!=true){continue}
        let Ok(settings)=routing_settings(&s.store)else{continue};
        let mut rows=s.offers.lock().ok().map(|o|o.iter().filter(|(_,(_,t))|t.elapsed()<Duration::from_secs(call_routing::OFFER_TTL)).map(|(id,(c,t))|(id.clone(),c.from.to_string(),*t)).collect::<Vec<_>>()).unwrap_or_default();
        rows.sort_by_key(|(_,_,t)|*t);
        for(id,peer,at)in rows{
            if at.elapsed().as_secs()>=2&&route_offer(&s,&settings,&mode,&allowed,&peer,at.elapsed().as_secs()).await==Some(0){
                let _=answer_impl(s.clone(),id,Some(objective.clone())).await;break
            }
        }
    }
}
#[cfg(test)]mod auto_answer_tests{
    use super::*;
    #[test]fn explicit_mode_and_direct_identity_only(){
        let allowed=std::collections::HashSet::from(["123@s.whatsapp.net".into()]);
        assert!(auto_answer_peer("allowlist",&allowed,"123@s.whatsapp.net"));
        assert!(!auto_answer_peer("allowlist",&allowed,"456@lid"));
        assert!(auto_answer_peer("all",&allowed,"456@lid"));
        assert!(auto_answer_peer("all",&allowed,"456@s.whatsapp.net"));
        assert!(!auto_answer_peer("all",&allowed,"123@g.us"));
        assert!(!auto_answer_peer("all",&allowed,"123@newsletter"));
        assert!(!auto_answer_peer("unknown",&allowed,"123@s.whatsapp.net"));
        assert!(!auto_answer_peer("all",&allowed,"invalid"));
    }
}
