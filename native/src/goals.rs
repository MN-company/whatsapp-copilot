//! V20 durable owner goals and source-bound local planning.
//! Owner-confirmed exact-recipient follow-up uses the existing dispatch journal. No implicit grants or chat-history export.
use anyhow::{Context,Result,ensure};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,SqliteConnection,sql_types::{Text,BigInt}};
use crate::{store::Store,dashboard::OwnerSession};
use std::collections::{BTreeMap,BTreeSet};

const MAX_GOALS:i64=100;
const MAX_WORK:usize=64;
pub fn init(c:&mut SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS v20_goals(id TEXT PRIMARY KEY,revision INTEGER NOT NULL CHECK(revision>0),body TEXT NOT NULL,updated_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_goals_updated ON v20_goals(updated_ms DESC,id)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,goal_id TEXT NOT NULL,revision INTEGER NOT NULL,kind TEXT NOT NULL,at_ms INTEGER NOT NULL,UNIQUE(goal_id,revision))").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_notices(goal_id TEXT PRIMARY KEY,notice_key TEXT NOT NULL,goal_revision INTEGER NOT NULL,discovered_ms INTEGER NOT NULL,acknowledged_ms INTEGER)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_dispatch(goal_id TEXT NOT NULL,step_id TEXT NOT NULL,request_id TEXT NOT NULL UNIQUE,recipient TEXT NOT NULL,claimed_ms INTEGER NOT NULL,PRIMARY KEY(goal_id,step_id))").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_followup_jobs(goal_id TEXT NOT NULL,step_id TEXT NOT NULL,goal_revision INTEGER NOT NULL,recipient TEXT NOT NULL,message TEXT NOT NULL,not_before_ms INTEGER NOT NULL,expires_ms INTEGER NOT NULL,state TEXT NOT NULL CHECK(state IN ('queued','claimed','cancelled','expired','blocked')),PRIMARY KEY(goal_id,step_id))").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_dispatch_guard(request_id TEXT PRIMARY KEY,goal_revision INTEGER NOT NULL,message_hash TEXT NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_dispatch_schedule(request_id TEXT PRIMARY KEY,expires_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_goal_followup_due ON v20_goal_followup_jobs(state,not_before_ms)").execute(c)?;
    // Verification failures are pre-dispatch only; never retry a claimed send.
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_verify_backoff(goal_id TEXT NOT NULL,step_id TEXT NOT NULL,retry_after_ms INTEGER NOT NULL,PRIMARY KEY(goal_id,step_id))").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_goal_disclosure(goal_id TEXT NOT NULL,step_id TEXT NOT NULL,recipient TEXT NOT NULL,revision INTEGER NOT NULL,fingerprint TEXT NOT NULL,expires_ms INTEGER NOT NULL,PRIMARY KEY(goal_id,step_id,recipient))").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_disclosure_dispatch(request_id TEXT PRIMARY KEY,goal_id TEXT NOT NULL,step_id TEXT NOT NULL,recipient TEXT NOT NULL,goal_revision INTEGER NOT NULL,message_hash TEXT NOT NULL,claimed_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_dispatch_review(request_id TEXT PRIMARY KEY,acknowledged_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_disclosure_by_goal ON v20_disclosure_dispatch(goal_id,claimed_ms)").execute(c)?;
    // Match the exact planner predicates and ordering; avoid scanning unrelated work.
    sql_query("CREATE INDEX IF NOT EXISTS v20_work_project_active ON records(json_extract(payload,'$.project_id'),id) WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.state') IN ('open','waiting','snoozed','proposed')").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_invalid_work ON records(id) WHERE kind='work' AND NOT json_valid(payload)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_queued_expiry ON v20_goal_followup_jobs(expires_ms) WHERE state='queued'").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_grant_expiry ON v20_goal_disclosure(expires_ms)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS v20_travel_observations(goal_id TEXT PRIMARY KEY,route_hash TEXT NOT NULL,minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440),observed_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS v20_travel_route ON v20_travel_observations(route_hash,observed_ms DESC)").execute(c)?;
    Ok(())
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum State{Active,Paused,Completed,Cancelled}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum StepKind{Clarify,ReviewWork,FollowUpReview,DeadlineReview}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Step{id:String,kind:StepKind,title:String,source_id:Option<String>,source_fingerprint:Option<String>,due_at:Option<String>,reviewed:bool}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Goal{objective:String,project_id:Option<String>,source_fingerprint:String,state:State,steps:Vec<Step>,created_ms:i64,#[serde(default)]travel:Option<Travel>,#[serde(default)]dependencies:Vec<Dependency>,#[serde(default)]effort_minutes:BTreeMap<String,i64>}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq,PartialOrd,Ord)]
#[serde(deny_unknown_fields)]
struct Dependency{step_id:String,requires:String}
fn ready(g:&Goal,id:&str)->bool{
    g.dependencies.iter().filter(|d|d.step_id==id).all(|d|g.steps.iter().any(|s|s.id==d.requires&&s.reviewed))
}
fn validate_dependencies(steps:&[Step],edges:&[Dependency])->Result<()>{
    ensure!(edges.len()<=128,"dependency limit");
    let ids:BTreeSet<_>=steps.iter().map(|s|s.id.as_str()).collect();
    let mut unique=BTreeSet::new();
    for d in edges{
        ensure!(d.step_id!=d.requires&&ids.contains(d.step_id.as_str())&&ids.contains(d.requires.as_str())&&unique.insert(d),"invalid or duplicate dependency");
    }
    let mut visited=BTreeSet::new();
    loop{
        let before=visited.len();
        for id in &ids{
            if edges.iter().filter(|d|d.step_id.as_str()==*id).all(|d|visited.contains(d.requires.as_str())){visited.insert(*id);}
        }
        if visited.len()==before{break}
    }
    ensure!(visited.len()==ids.len(),"dependency cycle");
    Ok(())
}
fn invalidate_blocked(g:&mut Goal){
    loop{
        let blocked:BTreeSet<_>=g.steps.iter().filter(|s|s.reviewed&&!ready(g,&s.id)).map(|s|s.id.clone()).collect();
        if blocked.is_empty(){break}
        for s in &mut g.steps{if blocked.contains(&s.id){s.reviewed=false;}}
    }
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct Travel{origin:String,destination:String,min_minutes:i64,max_minutes:i64,arrive_by:String}
fn travel_input(v:&Value)->Result<Travel>{
    let mut t:Travel=serde_json::from_value(v.clone()).context("invalid travel estimate")?;
    for label in [&mut t.origin,&mut t.destination]{
        *label=label.trim().to_owned();
        ensure!(!label.is_empty()&&label.len()<=160&&!label.chars().any(char::is_control)&&!crate::memory_backfill::credential_hint(label),"invalid location label");
    }
    ensure!((1..=1440).contains(&t.min_minutes)&&(t.min_minutes..=1440).contains(&t.max_minutes),"invalid travel duration range");
    t.arrive_by=chrono::DateTime::parse_from_rfc3339(&t.arrive_by).context("invalid arrival deadline")?.to_rfc3339();
    Ok(t)
}
fn route_hash(t:&Travel)->String{crate::assistant::hash(&json!([t.origin.trim().to_lowercase(),t.destination.trim().to_lowercase()]))}
fn travel_history(c:&mut SqliteConnection,t:&Travel,now:i64)->Result<Value>{
    #[derive(QueryableByName)]struct DurationRow{#[diesel(sql_type=BigInt)]minutes:i64}
    let mut values=sql_query("SELECT minutes FROM v20_travel_observations WHERE route_hash=? AND observed_ms BETWEEN ? AND ? ORDER BY observed_ms DESC LIMIT 20").bind::<Text,_>(route_hash(t)).bind::<BigInt,_>(now.saturating_sub(90*86_400_000)).bind::<BigInt,_>(now).load::<DurationRow>(c)?.into_iter().map(|r|r.minutes).collect::<Vec<_>>();
    values.sort_unstable();let n=values.len();
    Ok(json!({"samples":n,"median_minutes":if n>=3{Some(values[n/2])}else{None},"conservative_minutes":if n>=3{values.last().copied()}else{None},"window_days":90,"owner_confirmed_observations":true,"live_traffic":false,"probability_estimated":false}))
}
fn record_travel(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let g=decode(&r)?;ensure!(g.state!=State::Cancelled,"cancelled goal");
    let t=g.travel.context("travel unavailable")?;
    let minutes=a["minutes"].as_i64().filter(|n|(1..=1440).contains(n)).context("invalid observed duration")?;
    sql_query("INSERT INTO v20_travel_observations(goal_id,route_hash,minutes,observed_ms) VALUES(?,?,?,?) ON CONFLICT(goal_id) DO UPDATE SET route_hash=excluded.route_hash,minutes=excluded.minutes,observed_ms=excluded.observed_ms").bind::<Text,_>(id).bind::<Text,_>(route_hash(&t)).bind::<BigInt,_>(minutes).bind::<BigInt,_>(now).execute(c)?;
    travel_history(c,&t,now)
}
fn travel_scenario(t:&Travel,departure:i64)->Result<Value>{
    let deadline=chrono::DateTime::parse_from_rfc3339(&t.arrive_by)?.timestamp_millis();
    let earliest=departure.checked_add(t.min_minutes*60_000).context("invalid travel time")?;
    let latest=departure.checked_add(t.max_minutes*60_000).context("invalid travel time")?;
    let risk=if earliest>deadline{"late_even_best_case"}else if latest>deadline{"uncertain"}else{"within_estimate"};
    Ok(json!({"earliest_arrival_ms":earliest,"latest_arrival_ms":latest,"arrive_by_ms":deadline,"risk":risk,"estimate_source":"owner_entered","live_traffic":false,"location_tracking":false,"external_disclosure":false}))
}
#[derive(QueryableByName)]struct Stored{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=BigInt)]revision:i64,#[diesel(sql_type=Text)]body:String,#[diesel(sql_type=BigInt)]updated_ms:i64}
#[derive(QueryableByName)]struct Record{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=BigInt)]updated_ms:i64}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}

fn id_valid(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
fn request_id(a:&Value)->Result<&str>{
    let id=a["goal_id"].as_str().filter(|s|id_valid(s)).context("invalid goal id")?;Ok(id)
}
fn objective(a:&Value)->Result<String>{
    let s=a["objective"].as_str().map(str::trim).filter(|x|!x.is_empty()&&x.len()<=2000&&!x.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t'))).context("invalid objective")?;
    ensure!(!crate::memory_backfill::credential_hint(s),"credential-like objective");Ok(s.to_owned())
}
fn project_id(a:&Value)->Result<Option<String>>{
    if a["project_id"].is_null(){return Ok(None)}
    Ok(Some(a["project_id"].as_str().filter(|s|id_valid(s)).context("invalid project id")?.to_owned()))
}
fn record_value(r:&Record)->Result<Value>{
    Ok(json!({"id":r.id,"chat":r.chat,"revision":r.updated_ms,"data":serde_json::from_str::<Value>(&r.payload)?}))
}
fn get(c:&mut SqliteConnection,id:&str)->Result<Option<Stored>>{
    Ok(sql_query("SELECT id,revision,body,updated_ms FROM v20_goals WHERE id=?").bind::<Text,_>(id).load::<Stored>(c)?.pop())
}
fn decode(r:&Stored)->Result<Goal>{ensure!(r.body.len()<=256_000,"goal storage limit");Ok(serde_json::from_str(&r.body)?)}
fn step_id(kind:&StepKind,id:&str)->String{crate::assistant::hash(&json!([kind,id]))}
fn plan(c:&mut SqliteConnection,project:Option<&str>,_now:i64)->Result<(String,Vec<Step>)>{
    let mut sources=vec![];let mut steps=vec![];
    if let Some(id)=project{
        let p=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='project' AND id=?").bind::<Text,_>(id).load::<Record>(c)?.pop().context("project unavailable")?;
        let source=record_value(&p)?;let mut scope=BTreeSet::new();
        let chats=source["data"]["chat_jids"].as_array().context("invalid project scope")?;
        ensure!(chats.len()<=20,"project scope limit");
        for j in chats{let j=j.as_str().context("invalid project chat")?;ensure!(crate::autopilot::private_chat(j)||crate::autopilot::group_chat(j),"invalid project chat");scope.insert(j.to_owned());}
        sources.push(source);
        ensure!(sql_query("SELECT COUNT(*) AS n FROM records INDEXED BY v20_invalid_work WHERE kind='work' AND NOT json_valid(payload)").get_result::<Count>(c)?.n==0,"invalid work payload");
        let rows=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.project_id')=? AND json_extract(payload,'$.state') IN ('open','waiting','snoozed','proposed') ORDER BY id LIMIT 65").bind::<Text,_>(id).load::<Record>(c)?;
        ensure!(rows.len()<=MAX_WORK,"project work limit; split the project");
        for r in rows{
            ensure!(r.chat.is_empty()||scope.contains(&r.chat),"project source outside explicit scope");
            let v=record_value(&r)?;
            let due=v["data"]["due_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d|d.to_rfc3339());
            let kind=if v["data"]["state"]=="waiting"&&v["data"]["owner"]=="them"{StepKind::FollowUpReview}else if due.is_some(){StepKind::DeadlineReview}else{StepKind::ReviewWork};
            let raw=v["data"]["title"].as_str().unwrap_or("Impegno collegato");
            let title=if crate::memory_backfill::credential_hint(raw){"Impegno da verificare".into()}else{crate::context_engine::clip(raw,512)};
            steps.push(Step{id:step_id(&kind,&r.id),kind,title,source_id:Some(r.id.clone()),source_fingerprint:Some(crate::assistant::hash(&v)),due_at:due,reviewed:false});
            sources.push(v);
        }
    }
    if steps.is_empty(){steps.push(Step{id:step_id(&StepKind::Clarify,"owner"),kind:StepKind::Clarify,title:"Definisci il prossimo passo e le condizioni di riuscita".into(),source_id:None,source_fingerprint:None,due_at:None,reviewed:false});}
    steps.sort_by(|a,b|a.due_at.is_none().cmp(&b.due_at.is_none()).then_with(||{
        let timestamp=|s:&Step|s.due_at.as_deref().and_then(|t|chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d|d.timestamp_millis()).unwrap_or(i64::MAX);
        timestamp(a).cmp(&timestamp(b))
    }).then_with(||a.id.cmp(&b.id)));
    Ok((crate::assistant::hash(&json!({"project":project,"sources":sources})),steps))
}
// Deterministic owner-facing advice; never a dispatch authorization.
fn effective_deadline<'a>(g:&'a Goal,root:&'a Step)->Option<(i64,&'a Step)>{
    let mut reachable=BTreeSet::new();reachable.insert(root.id.as_str());
    loop{
        let before=reachable.len();
        for edge in &g.dependencies{
            if reachable.contains(edge.requires.as_str()){reachable.insert(edge.step_id.as_str());}
        }
        if reachable.len()==before{break}
    }
    g.steps.iter().filter(|s|!s.reviewed&&reachable.contains(s.id.as_str()))
        .filter_map(|s|s.due_at.as_deref().and_then(|d|chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d|(d.timestamp_millis(),s)))
        .min_by_key(|(at,s)|(*at,s.id!=root.id))
}
// Critical-path lower bound (parallel independent tasks assumed). Missing
// effort is explicit; a bound is not a forecast of actual completion.
fn effort_forecast(g:&Goal,now:i64)->Value{
    let mut finishes:BTreeMap<String,i64>=BTreeMap::new();
    for s in &g.steps{if s.reviewed{finishes.insert(s.id.clone(),0);}}
    for _ in 0..g.steps.len(){
        let mut changed=false;
        for s in &g.steps{
            if finishes.contains_key(&s.id){continue}
            let Some(own)=g.effort_minutes.get(&s.id)else{continue};
            let prerequisites=g.dependencies.iter().filter(|d|d.step_id==s.id).map(|d|finishes.get(&d.requires).copied()).collect::<Option<Vec<_>>>();
            if let Some(p)=prerequisites{finishes.insert(s.id.clone(),own.saturating_add(p.into_iter().max().unwrap_or(0)));changed=true;}
        }
        if !changed{break}
    }
    let missing=g.steps.iter().filter(|s|!s.reviewed&&!g.effort_minutes.contains_key(&s.id)).count();
    let risks=g.steps.iter().filter(|s|!s.reviewed).filter_map(|s|{
        let deadline=chrono::DateTime::parse_from_rfc3339(s.due_at.as_deref()?).ok()?.timestamp_millis();
        let minutes=*finishes.get(&s.id)?;
        let finish=now.saturating_add(minutes.saturating_mul(60000));
        Some(json!({"step_id":s.id,"earliest_finish_ms":finish,"deadline_ms":deadline,"slack_minutes":deadline.saturating_sub(finish)/60000,"risk":if finish>deadline{"late_even_best_case"}else{"within_lower_bound"}}))
    }).collect::<Vec<_>>();
    json!({"method":"owner_effort_critical_path_lower_bound","missing_estimates":missing,"unresolved_paths":g.steps.len().saturating_sub(finishes.len()),"critical_path_minutes":if finishes.len()==g.steps.len(){finishes.values().max().copied()}else{None},"deadline_risks":risks,"probability_estimated":false,"calendar_capacity_assumed":false})
}
// Compare executable serial schedules without claiming calendar capacity or
// silently treating missing effort as zero. All choices respect the same DAG.
fn serial_scenario(g:&Goal,now:i64,shortest_first:bool)->Value{
    let mut done=g.steps.iter().filter(|s|s.reviewed).map(|s|s.id.clone()).collect::<BTreeSet<_>>();
    let mut cursor=now;let mut rows=Vec::new();let mut late=0usize;
    loop{
        let candidate=g.steps.iter().filter(|s|!done.contains(&s.id)&&g.effort_minutes.contains_key(&s.id)&&g.dependencies.iter().filter(|d|d.step_id==s.id).all(|d|done.contains(&d.requires)))
            .min_by_key(|s|{let effort=g.effort_minutes[&s.id];let deadline=effective_deadline(g,s).map(|(at,_)|at).unwrap_or(i64::MAX);if shortest_first{(effort,deadline,s.id.as_str())}else{(deadline,effort,s.id.as_str())}});
        let Some(s)=candidate else{break};
        let start=cursor;cursor=cursor.saturating_add(g.effort_minutes[&s.id].saturating_mul(60000));
        let due=s.due_at.as_deref().and_then(|d|chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d|d.timestamp_millis());
        let missed=due.is_some_and(|d|cursor>d);late+=usize::from(missed);
        rows.push(json!({"step_id":s.id,"start_ms":start,"finish_ms":cursor,"deadline_missed":missed}));done.insert(s.id.clone());
    }
    json!({"strategy":if shortest_first{"shortest_ready_first"}else{"deadline_first"},"steps":rows,"unscheduled":g.steps.len().saturating_sub(done.len()),"missed_deadlines":late,"finish_ms":cursor,"assumption":"one uninterrupted worker; no calendar capacity assumed","external_actions":0})
}
fn next_action(g:&Goal,source_current:bool,now:i64)->Value{
    if matches!(g.state,State::Completed|State::Cancelled){return json!({"kind":"none","step_id":null});}
    if !source_current{return json!({"kind":"refresh_plan","step_id":null});}
    if g.state==State::Paused{return json!({"kind":"resume","step_id":null});}
    if g.steps.iter().all(|s|s.reviewed){return json!({"kind":"complete","step_id":null});}
    // Propagate deadlines through the owner-defined graph: an undated
    // prerequisite may be more urgent than an independently dated task.
    let candidate=g.steps.iter().filter(|s|!s.reviewed&&ready(g,&s.id))
        .map(|s|(s,effective_deadline(g,s)))
        .min_by_key(|(_,due)|due.map(|(at,_)|at).unwrap_or(i64::MAX));
    let Some((s,due))=candidate else{return json!({"kind":"refresh_plan","step_id":null});};
    let forecast=effort_forecast(g,now);
    let at_risk=forecast["deadline_risks"].as_array().is_some_and(|rows|rows.iter().any(|r|r["step_id"].as_str()==due.map(|(_,step)|step.id.as_str())&&r["risk"]=="late_even_best_case"));
    let urgency=match due.map(|(at,_)|at){Some(t) if t<=now=>"overdue",Some(_) if at_risk=>"effort_at_risk",Some(t) if t<=now.saturating_add(86_400_000)=>"due_within_24h",Some(_)=>"scheduled",None=>"no_deadline"};
    let deadline_step=due.map(|(_,step)|step);
    json!({"kind":"review_step","step_id":s.id,"urgency":urgency,"due_at":s.due_at,"effective_due_at":deadline_step.and_then(|step|step.due_at.as_deref()),"deadline_inherited":deadline_step.is_some_and(|step|step.id!=s.id),"deadline_step_id":deadline_step.map(|step|step.id.as_str())})
}
#[derive(QueryableByName)]struct Notice{
    #[diesel(sql_type=Text)]notice_key:String,
    #[diesel(sql_type=BigInt)]goal_revision:i64,
    #[diesel(sql_type=BigInt)]discovered_ms:i64,
    #[diesel(sql_type=diesel::sql_types::Nullable<BigInt>)]acknowledged_ms:Option<i64>,
}
// Only active goals generate owner-local notices. No message or provider call.
fn proactive_action(c:&mut SqliteConnection,g:&Goal,current:bool,now:i64)->Result<Value>{
    let baseline=next_action(g,current,now);
    if g.state!=State::Active||!current||matches!(baseline["urgency"].as_str(),Some("overdue"|"due_within_24h"|"effort_at_risk")){return Ok(baseline)}
    // A real travel deadline can require action before a work deadline.
    if let Some(t)=g.travel.as_ref(){
        let deadline=chrono::DateTime::parse_from_rfc3339(&t.arrive_by)?.timestamp_millis();
        let latest_departure=deadline.saturating_sub(t.max_minutes*60000);
        if deadline>=now&&latest_departure<=now.saturating_add(3600000){
            return Ok(json!({"kind":"travel_review","step_id":null,"urgency":if latest_departure<=now{"departure_due"}else{"departure_within_hour"},"latest_departure_ms":latest_departure,"basis":"owner_travel_estimate","external_actions":0}));
        }
    }
    // A waiting source is an explicit work record, not an inference that
    // somebody ignored a message. Require a stable 48-hour source age.
    for step in g.steps.iter().filter(|s|s.kind==StepKind::FollowUpReview&&!s.reviewed&&ready(g,&s.id)){
        let Some(id)=step.source_id.as_deref()else{continue};
        let Some(row)=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(id).load::<Record>(c)?.pop()else{continue};
        if row.updated_ms>now.saturating_sub(48*3600000){continue}
        let already=sql_query("SELECT COUNT(*) AS n FROM v20_goal_dispatch WHERE step_id=?").bind::<Text,_>(&step.id).get_result::<Count>(c)?.n!=0;
        if already{continue}
        return Ok(json!({"kind":"review_step","step_id":step.id,"urgency":"waiting_review","basis":"explicit_waiting_work_unchanged_48h","external_actions":0}));
    }
    Ok(baseline)
}
fn notice_key(r:&Stored,g:&Goal,action:&Value)->Option<String>{
    if g.state!=State::Active{return None}
    let actionable=action["kind"]=="refresh_plan"||action["kind"]=="complete"||action["kind"]=="travel_review"||
        (action["kind"]=="review_step"&&matches!(action["urgency"].as_str(),Some("overdue"|"due_within_24h"|"effort_at_risk"|"waiting_review")));
    actionable.then(||crate::assistant::hash(&json!([r.id,r.revision,action])))
}
fn current_notice(c:&mut SqliteConnection,r:&Stored,g:&Goal,action:&Value)->Result<Value>{
    let Some(key)=notice_key(r,g,action)else{return Ok(Value::Null)};
    let row=sql_query("SELECT notice_key,goal_revision,discovered_ms,acknowledged_ms FROM v20_goal_notices WHERE goal_id=? AND notice_key=? AND goal_revision=?")
        .bind::<Text,_>(&r.id).bind::<Text,_>(&key).bind::<BigInt,_>(r.revision).load::<Notice>(c)?.pop();
    Ok(row.map(|n|json!({"key":n.notice_key,"goal_revision":n.goal_revision,"discovered_ms":n.discovered_ms,"acknowledged_ms":n.acknowledged_ms,"external_dispatch":false})).unwrap_or(Value::Null))
}
fn scan_notices_tx(c:&mut SqliteConnection,now:i64)->Result<usize>{
    let mut changes=sql_query("DELETE FROM v20_goal_notices WHERE NOT EXISTS(SELECT 1 FROM v20_goals g WHERE g.id=v20_goal_notices.goal_id AND json_extract(g.body,'$.state')='active')").execute(c)?;
    let rows=sql_query("SELECT id,revision,body,updated_ms FROM v20_goals WHERE json_extract(body,'$.state')='active' ORDER BY id LIMIT 100").load::<Stored>(c)?;
    for r in rows{
        let g=decode(&r)?;
        let current=plan(c,g.project_id.as_deref(),now).is_ok_and(|(fp,_)|fp==g.source_fingerprint);
        let action=proactive_action(c,&g,current,now)?;
        if let Some(key)=notice_key(&r,&g,&action){
            changes+=sql_query("INSERT INTO v20_goal_notices(goal_id,notice_key,goal_revision,discovered_ms,acknowledged_ms) VALUES(?,?,?,?,NULL) ON CONFLICT(goal_id) DO UPDATE SET notice_key=excluded.notice_key,goal_revision=excluded.goal_revision,discovered_ms=excluded.discovered_ms,acknowledged_ms=NULL WHERE v20_goal_notices.notice_key<>excluded.notice_key OR v20_goal_notices.goal_revision<>excluded.goal_revision")
                .bind::<Text,_>(&r.id).bind::<Text,_>(&key).bind::<BigInt,_>(r.revision).bind::<BigInt,_>(now).execute(c)?;
        }else{
            changes+=sql_query("DELETE FROM v20_goal_notices WHERE goal_id=?").bind::<Text,_>(&r.id).execute(c)?;
        }
    }
    Ok(changes)
}
pub fn scan_notices(st:&Store,now:i64)->Result<usize>{
    let mut c=st.0.lock()?;
    c.transaction::<_,anyhow::Error,_>(|c|scan_notices_tx(c,now))
}
fn acknowledge_notice(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;
    let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let g=decode(&r)?;
    let current=plan(c,g.project_id.as_deref(),now).is_ok_and(|(fp,_)|fp==g.source_fingerprint);
    let action=proactive_action(c,&g,current,now)?;
    let key=notice_key(&r,&g,&action).context("notice no longer current")?;
    ensure!(a["notice_key"].as_str()==Some(key.as_str()),"notice changed");
    let changed=sql_query("UPDATE v20_goal_notices SET acknowledged_ms=COALESCE(acknowledged_ms,?) WHERE goal_id=? AND notice_key=? AND goal_revision=?")
        .bind::<BigInt,_>(now).bind::<Text,_>(id).bind::<Text,_>(&key).bind::<BigInt,_>(r.revision).execute(c)?;
    ensure!(changed==1,"notice unavailable");
    view(c,&r,now)
}
#[derive(QueryableByName)]struct GoalReceipt{
    #[diesel(sql_type=Text)]step_id:String,
    #[diesel(sql_type=Text)]request_id:String,
    #[diesel(sql_type=Text)]state:String,
    #[diesel(sql_type=Text)]remote_id:String,
    #[diesel(sql_type=BigInt)]receipt_stage:i64,
    #[diesel(sql_type=Text)]recipient:String,
    #[diesel(sql_type=BigInt)]reviewed:i64,
}
fn receipt_value(r:GoalReceipt)->Value{
    let accepted=r.state=="accepted"&&!r.remote_id.is_empty();
    let group=crate::autopilot::group_chat(&r.recipient);
    json!({"step_id":r.step_id,"request_id":r.request_id,"state":r.state,"provider_accepted":accepted,"message_id":r.remote_id,"must_not_retry":true,"delivery_verified":accepted&&r.receipt_stage>=2&&!group,"group_member_delivery_observed":accepted&&r.receipt_stage>=2&&group,"receipt_stage":r.receipt_stage,"owner_reviewed":r.reviewed!=0})
}
fn receipts(c:&mut SqliteConnection,id:&str)->Result<Vec<Value>>{
    let rows=sql_query("SELECT g.step_id,g.request_id,g.recipient,COALESCE(d.state,'unknown_no_retry') AS state,COALESCE(d.remote_id,'') AS remote_id,COALESCE((SELECT MAX(m.stage) FROM message_receipts m WHERE m.chat=g.recipient AND m.id=d.remote_id),0) AS receipt_stage,EXISTS(SELECT 1 FROM v20_dispatch_review a WHERE a.request_id=g.request_id) AS reviewed FROM v20_goal_dispatch g LEFT JOIN dispatch d ON d.request_id=g.request_id WHERE g.goal_id=? ORDER BY g.step_id")
        .bind::<Text,_>(id).load::<GoalReceipt>(c)?;
    Ok(rows.into_iter().map(receipt_value).collect())
}
fn group_directory_current(c:&mut SqliteConnection,chat:&str,now:i64)->Result<bool>{
    Ok(sql_query("SELECT COUNT(*) AS n FROM group_directory g JOIN group_directory_state s ON s.id=1 WHERE g.jid=? AND s.last_success_ms BETWEEN ? AND ?").bind::<Text,_>(chat).bind::<BigInt,_>(now.saturating_sub(900000)).bind::<BigInt,_>(now).get_result::<Count>(c)?.n==1)
}
fn followup_recipient(chat:&str)->bool{crate::call_routing::direct_identity(chat)||crate::autopilot::group_chat(chat)}
fn followup_permission(c:&mut SqliteConnection,chat:&str,now:i64)->Result<bool>{
    let group=crate::autopilot::group_chat(chat);
    let policy=crate::assistant::policy(c,chat)?;
    if group{
        let delegation=crate::permission_engine::parse(&policy["delegations"])?;
        if !matches!(delegation.group_mode,crate::permission_engine::GroupMode::Collaborative|crate::permission_engine::GroupMode::Proactive){return Ok(false)}
    }
    let fresh=!group||group_directory_current(c,chat,now)?;
    Ok(crate::permission_engine::allowed(&policy,crate::permission_engine::Capability::FollowUp,now,group,fresh))
}
async fn verify_followup_recipient(s:&crate::App,chat:&str)->bool{
    if crate::autopilot::group_chat(chat){
        let Ok(jid)=chat.parse::<whatsapp_rust::Jid>()else{return false};
        return matches!(tokio::time::timeout(std::time::Duration::from_secs(8),s.client.groups().fetch_metadata(&jid)).await,Ok(Ok(ref group)) if group.id.to_string()==chat)
    }
    matches!(tokio::time::timeout(std::time::Duration::from_secs(8),crate::native_ops::verified_identity(s,chat)).await,Ok(Some(_)))
}
fn validate_follow_up_scope(c:&mut SqliteConnection,a:&Value,now:i64)->Result<String>{
    ensure!(a["confirmed"]==true,"explicit owner confirmation required");
    let id=request_id(a)?;
    let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let g=decode(&r)?;
    ensure!(g.state==State::Active,"goal not active");
    let (fp,_)=plan(c,g.project_id.as_deref(),now)?;
    ensure!(fp==g.source_fingerprint,"goal source changed; refresh plan");
    let step_id=a["step_id"].as_str().context("step required")?;
    let step=g.steps.iter().find(|s|s.id==step_id).context("step unavailable")?;
    ensure!(step.kind==StepKind::FollowUpReview&&!step.reviewed&&ready(&g,step_id),"follow-up step unavailable");
    let source=step.source_id.as_deref().context("source missing")?;
    let row=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(source).load::<Record>(c)?.pop().context("source missing")?;
    let v=record_value(&row)?;
    ensure!(step.source_fingerprint.as_deref()==Some(crate::assistant::hash(&v).as_str()),"source changed");
    let recipient=a["recipient"].as_str().context("recipient required")?;
    ensure!(recipient==row.chat&&followup_recipient(recipient),"exact source recipient required");
    let text=a["message"].as_str().map(str::trim).filter(|s|!s.is_empty()&&s.len()<=5000&&!s.contains('\0')).context("message required")?;
    ensure!(!crate::memory_backfill::credential_hint(text),"credential-like message");
    let paused=sql_query("SELECT COUNT(*) AS n FROM settings WHERE key='outbound_pause' AND value='1'").get_result::<Count>(c)?.n!=0;
    ensure!(!paused&&crate::live_queue::owner_hold_until(c,recipient,now)?<=now,"owner pause or takeover");
    ensure!(followup_permission(c,recipient,now)?,"follow-up grant unavailable");
    let request_id=format!("goal-{}",crate::assistant::hash(&json!([id,step_id])));
    Ok(request_id)
}
fn validate_follow_up(c:&mut SqliteConnection,a:&Value,now:i64)->Result<String>{
    let request_id=validate_follow_up_scope(c,a,now)?;
    let id=self::request_id(a)?;
    let step_id=a["step_id"].as_str().context("step required")?;
    let claimed=sql_query("SELECT COUNT(*) AS n FROM v20_goal_dispatch WHERE goal_id=? AND step_id=?").bind::<Text,_>(id).bind::<Text,_>(step_id).get_result::<Count>(c)?.n!=0;
    ensure!(!claimed,"follow-up already claimed; check receipt, never retry");
    Ok(request_id)
}
fn claim_follow_up(c:&mut SqliteConnection,a:&Value,now:i64)->Result<String>{
    let request_id=validate_follow_up(c,a,now)?;
    let id=self::request_id(a)?;
    let step_id=a["step_id"].as_str().context("step required")?;
    let recipient=a["recipient"].as_str().context("recipient required")?;
    let n=sql_query("INSERT OR IGNORE INTO v20_goal_dispatch(goal_id,step_id,request_id,recipient,claimed_ms) VALUES(?,?,?,?,?)")
        .bind::<Text,_>(id).bind::<Text,_>(step_id).bind::<Text,_>(&request_id).bind::<Text,_>(recipient).bind::<BigInt,_>(now).execute(c)?;
    ensure!(n==1,"follow-up already claimed; check receipt, never retry");
    let revision=a["expected_revision"].as_i64().context("revision required")?;
    let message=a["message"].as_str().context("message required")?.trim();
    sql_query("INSERT INTO v20_goal_dispatch_guard(request_id,goal_revision,message_hash) VALUES(?,?,?)").bind::<Text,_>(&request_id).bind::<BigInt,_>(revision).bind::<Text,_>(crate::assistant::hash(&json!(message))).execute(c)?;
    // Manual and scheduled paths share one claim. Remove queued text on either path.
    sql_query("UPDATE v20_goal_followup_jobs SET state='claimed',message='' WHERE goal_id=? AND step_id=? AND state='queued'").bind::<Text,_>(id).bind::<Text,_>(step_id).execute(c)?;
    Ok(request_id)
}
#[derive(QueryableByName)]struct DispatchGuard{
    #[diesel(sql_type=Text)]goal_id:String,
    #[diesel(sql_type=Text)]step_id:String,
    #[diesel(sql_type=Text)]recipient:String,
    #[diesel(sql_type=BigInt)]goal_revision:i64,
    #[diesel(sql_type=Text)]message_hash:String,
}
// Revalidate the exact persisted authorization at the final native send boundary.
// A stale, missing, altered or revoked claim is never a new send authorization.
pub(crate) fn authorize_claimed_dispatch(st:&Store,request:&str,recipient:&str,message:&str,now:i64)->Result<()>{
    if !request.starts_with("goal-"){return Ok(())}
    // Serialize the compound authorization with revocation and owner policy writes.
    let mut c=st.0.lock()?;
    if request.starts_with("goal-share-"){return authorize_share(&mut c,request,recipient,message,now)}
    let fresh=sql_query("SELECT COUNT(*) AS n FROM v20_goal_dispatch g WHERE request_id=? AND claimed_ms BETWEEN ? AND ? AND NOT EXISTS(SELECT 1 FROM v20_dispatch_review r WHERE r.request_id=g.request_id)").bind::<Text,_>(request).bind::<BigInt,_>(now.saturating_sub(60000)).bind::<BigInt,_>(now).get_result::<Count>(&mut *c)?.n==1;
    ensure!(fresh,"goal claim expired or reviewed");
    let row=sql_query("SELECT d.goal_id,d.step_id,d.recipient,g.goal_revision,g.message_hash FROM v20_goal_dispatch d JOIN v20_goal_dispatch_guard g ON g.request_id=d.request_id WHERE d.request_id=?").bind::<Text,_>(request).load::<DispatchGuard>(&mut *c)?.pop().context("goal dispatch authorization missing")?;
    ensure!(row.recipient==recipient&&row.message_hash==crate::assistant::hash(&json!(message)),"goal dispatch payload changed");
    let expired=sql_query("SELECT COUNT(*) AS n FROM v20_goal_dispatch_schedule WHERE request_id=? AND expires_ms<=?").bind::<Text,_>(request).bind::<BigInt,_>(now).get_result::<Count>(&mut *c)?.n!=0;
    ensure!(!expired,"scheduled dispatch authorization expired");
    let a=json!({"goal_id":row.goal_id,"step_id":row.step_id,"expected_revision":row.goal_revision,"recipient":recipient,"message":message,"confirmed":true});
    ensure!(validate_follow_up_scope(&mut c,&a,now)?==request,"goal dispatch identity changed");
    Ok(())
}
#[derive(QueryableByName)]struct FollowUpJob{
    #[diesel(sql_type=Text)]goal_id:String,
    #[diesel(sql_type=Text)]step_id:String,
    #[diesel(sql_type=BigInt)]goal_revision:i64,
    #[diesel(sql_type=Text)]recipient:String,
    #[diesel(sql_type=Text)]message:String,
    #[diesel(sql_type=BigInt)]not_before_ms:i64,
    #[diesel(sql_type=BigInt)]expires_ms:i64,
    #[diesel(sql_type=Text)]state:String,
}
const JOB_FIELDS:&str="goal_id,step_id,goal_revision,recipient,message,not_before_ms,expires_ms,state";
fn jobs(c:&mut SqliteConnection,id:&str)->Result<Vec<Value>>{
    let rows=sql_query(format!("SELECT {JOB_FIELDS} FROM v20_goal_followup_jobs WHERE goal_id=? ORDER BY step_id")).bind::<Text,_>(id).load::<FollowUpJob>(c)?;
    Ok(rows.into_iter().map(|j|json!({"step_id":j.step_id,"goal_revision":j.goal_revision,"not_before_ms":j.not_before_ms,"expires_ms":j.expires_ms,"state":j.state})).collect())
}
fn schedule_follow_up(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    validate_follow_up(c,a,now)?;
    let id=request_id(a)?;
    let rev=a["expected_revision"].as_i64().context("revision required")?;
    let step=a["step_id"].as_str().context("step required")?;
    let recipient=a["recipient"].as_str().context("recipient required")?;
    let text=a["message"].as_str().context("message required")?.trim();
    let at=a["not_before_ms"].as_i64().context("schedule required")?;
    let until=a["expires_ms"].as_i64().context("expiry required")?;
    ensure!(at>=now.saturating_add(60_000)&&at<=now.saturating_add(7*86_400_000)&&until>at&&until<=at.saturating_add(86_400_000),"invalid schedule or expiry");
    let n=sql_query("INSERT INTO v20_goal_followup_jobs(goal_id,step_id,goal_revision,recipient,message,not_before_ms,expires_ms,state) VALUES(?,?,?,?,?,?,?,'queued') ON CONFLICT(goal_id,step_id) DO UPDATE SET goal_revision=excluded.goal_revision,recipient=excluded.recipient,message=excluded.message,not_before_ms=excluded.not_before_ms,expires_ms=excluded.expires_ms,state='queued' WHERE v20_goal_followup_jobs.state IN ('cancelled','expired','blocked')")
        .bind::<Text,_>(id).bind::<Text,_>(step).bind::<BigInt,_>(rev).bind::<Text,_>(recipient).bind::<Text,_>(text).bind::<BigInt,_>(at).bind::<BigInt,_>(until).execute(c)?;
    ensure!(n==1,"existing queued or claimed follow-up");
    sql_query("DELETE FROM v20_goal_verify_backoff WHERE goal_id=? AND step_id=?").bind::<Text,_>(id).bind::<Text,_>(step).execute(c)?;
    let r=get(c,id)?.context("goal unavailable")?;view(c,&r,now)
}
// Atomic batch: either all independently authorized follow-ups are scheduled,
// or none are. Dependency and grant checks remain exactly those of single jobs.
fn schedule_batch(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;
    let revision=a["expected_revision"].as_i64().context("goal revision required")?;
    let actions=a["actions"].as_array().context("actions required")?;
    ensure!((1..=8).contains(&actions.len()),"batch limit");
    let mut seen=BTreeSet::new();
    for x in actions{
        let step=x["step_id"].as_str().context("step required")?;
        ensure!(seen.insert(step),"duplicate batch step");
        let request=json!({"goal_id":id,"expected_revision":revision,"confirmed":true,"step_id":step,"recipient":x["recipient"],"message":x["message"],"not_before_ms":x["not_before_ms"],"expires_ms":x["expires_ms"]});
        schedule_follow_up(c,&request,now)?;
    }
    let r=get(c,id)?.context("goal unavailable")?;
    Ok(json!({"scheduled":actions.len(),"atomic":true,"goal":view(c,&r,now)?,"messages_sent":0}))
}
#[derive(QueryableByName)]struct Disclosure{
    #[diesel(sql_type=Text)]step_id:String,
    #[diesel(sql_type=Text)]recipient:String,
    #[diesel(sql_type=BigInt)]revision:i64,
    #[diesel(sql_type=Text)]fingerprint:String,
    #[diesel(sql_type=BigInt)]expires_ms:i64,
}
fn disclosure_scope(c:&mut SqliteConnection,a:&Value,now:i64)->Result<(Stored,Step,String,String)>{
    let id=request_id(a)?;
    let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let g=decode(&r)?;
    ensure!(g.state==State::Active&&plan(c,g.project_id.as_deref(),now)?.0==g.source_fingerprint,"goal unavailable or stale");
    let project=g.project_id.as_deref().context("project required")?;
    let recipient=a["recipient"].as_str().filter(|j|crate::call_routing::direct_identity(j)||crate::autopilot::group_chat(j)).context("exact recipient required")?.to_owned();
    let p=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='project' AND id=?").bind::<Text,_>(project).load::<Record>(c)?.pop().context("project unavailable")?;
    ensure!(record_value(&p)?["data"]["chat_jids"].as_array().is_some_and(|ids|ids.iter().any(|j|j.as_str()==Some(recipient.as_str()))),"recipient outside explicit project");
    if crate::autopilot::group_chat(&recipient){
        let verified=sql_query("SELECT COUNT(*) AS n FROM group_directory g JOIN group_directory_state s ON s.id=1 WHERE g.jid=? AND s.last_success_ms BETWEEN ? AND ?").bind::<Text,_>(&recipient).bind::<BigInt,_>(now.saturating_sub(900000)).bind::<BigInt,_>(now).get_result::<Count>(c)?.n==1;
        ensure!(verified,"group membership directory unavailable");
    }
    let step=g.steps.iter().find(|s|a["step_id"].as_str()==Some(s.id.as_str())).cloned().context("step unavailable")?;
    let fp=step.source_fingerprint.clone().context("work source required")?;
    ensure!(!crate::memory_backfill::credential_hint(&step.title),"credential-like work title");
    Ok((r,step,recipient,fp))
}
fn disclosure_preview(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let (r,step,recipient,fp)=disclosure_scope(c,a,now)?;
    let grant=sql_query("SELECT step_id,recipient,revision,fingerprint,expires_ms FROM v20_goal_disclosure WHERE goal_id=? AND step_id=? AND recipient=?").bind::<Text,_>(&r.id).bind::<Text,_>(&step.id).bind::<Text,_>(&recipient).load::<Disclosure>(c)?.pop().context("recipient grant missing")?;
    ensure!(grant.revision==r.revision&&grant.fingerprint==fp&&grant.expires_ms>now,"recipient grant expired or stale");
    let mut p=json!({"goal_id":r.id,"revision":r.revision,"step_id":step.id,"recipient":recipient,"projection":{"title":step.title,"due_at":step.due_at},"expires_ms":grant.expires_ms,"owner_preview_only":true,"raw_messages_included":false,"external_disclosure":false,"messages_sent":0});
    p["message"]=json!(share_text(&p)?);Ok(p)
}
fn grant_disclosure(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let (r,step,recipient,fp)=disclosure_scope(c,a,now)?;
    let expires=a["expires_ms"].as_i64().filter(|t|*t>now&&*t<=now.saturating_add(86400000)).context("grant expires within 24 hours")?;
    sql_query("INSERT INTO v20_goal_disclosure(goal_id,step_id,recipient,revision,fingerprint,expires_ms) VALUES(?,?,?,?,?,?) ON CONFLICT(goal_id,step_id,recipient) DO UPDATE SET revision=excluded.revision,fingerprint=excluded.fingerprint,expires_ms=excluded.expires_ms").bind::<Text,_>(&r.id).bind::<Text,_>(&step.id).bind::<Text,_>(&recipient).bind::<BigInt,_>(r.revision).bind::<Text,_>(&fp).bind::<BigInt,_>(expires).execute(c)?;
    disclosure_preview(c,a,now)
}
fn share_text(p:&Value)->Result<String>{
    let title=p["projection"]["title"].as_str().context("missing title")?;
    let text=if let Some(due)=p["projection"]["due_at"].as_str(){format!("Impegno: {title}\nScadenza: {due}")}else{format!("Impegno: {title}")};
    ensure!(text.len()<=5000&&!crate::memory_backfill::credential_hint(&text),"invalid projection");Ok(text)
}
fn share_gate(c:&mut SqliteConnection,a:&Value,now:i64)->Result<(Value,String)>{
    let p=disclosure_preview(c,a,now)?;
    let recipient=p["recipient"].as_str().context("recipient required")?;
    let paused=sql_query("SELECT COUNT(*) AS n FROM settings WHERE key='outbound_pause' AND value='1'").get_result::<Count>(c)?.n!=0;
    ensure!(!paused&&crate::live_queue::owner_hold_until(c,recipient,now)?<=now,"owner pause or takeover");
    let policy=crate::assistant::policy(c,recipient)?;
    ensure!(policy["paused"]!=true,"recipient paused");
    let text=share_text(&p)?;Ok((p,text))
}
fn claim_share(c:&mut SqliteConnection,a:&Value,now:i64)->Result<(String,String)>{
    ensure!(a["confirmed"]==true,"explicit send confirmation required");
    let (p,text)=share_gate(c,a,now)?;
    ensure!(a["message"].as_str()==Some(text.as_str()),"projection changed; confirm exact text");
    let request=format!("goal-share-{}",crate::assistant::hash(&json!([p["goal_id"],p["revision"],p["step_id"],p["recipient"]])));
    let n=sql_query("INSERT OR IGNORE INTO v20_disclosure_dispatch(request_id,goal_id,step_id,recipient,goal_revision,message_hash,claimed_ms) VALUES(?,?,?,?,?,?,?)")
        .bind::<Text,_>(&request).bind::<Text,_>(p["goal_id"].as_str().context("goal")?).bind::<Text,_>(p["step_id"].as_str().context("step")?).bind::<Text,_>(p["recipient"].as_str().context("recipient")?).bind::<BigInt,_>(p["revision"].as_i64().context("revision")?).bind::<Text,_>(crate::assistant::hash(&json!(text))).bind::<BigInt,_>(now).execute(c)?;
    ensure!(n==1,"share already claimed; never retry");Ok((request,text))
}
fn authorize_share(c:&mut SqliteConnection,request:&str,recipient:&str,message:&str,now:i64)->Result<()>{
    let fresh=sql_query("SELECT COUNT(*) AS n FROM v20_disclosure_dispatch g WHERE request_id=? AND claimed_ms BETWEEN ? AND ? AND NOT EXISTS(SELECT 1 FROM v20_dispatch_review r WHERE r.request_id=g.request_id)").bind::<Text,_>(request).bind::<BigInt,_>(now.saturating_sub(60000)).bind::<BigInt,_>(now).get_result::<Count>(c)?.n==1;
    ensure!(fresh,"share claim expired");
    let r=sql_query("SELECT goal_id,step_id,recipient,goal_revision,message_hash FROM v20_disclosure_dispatch WHERE request_id=?").bind::<Text,_>(request).load::<DispatchGuard>(c)?.pop().context("share claim missing")?;
    ensure!(r.recipient==recipient&&r.message_hash==crate::assistant::hash(&json!(message)),"share payload changed");
    let a=json!({"goal_id":r.goal_id,"step_id":r.step_id,"recipient":recipient,"expected_revision":r.goal_revision});
    let (_,expected)=share_gate(c,&a,now)?;
    ensure!(expected==message,"share projection changed");Ok(())
}
pub(crate) async fn execute_share(s:&std::sync::Arc<crate::App>,owner:&OwnerSession<'_>,a:&Value)->Result<Value>{
    let recipient=a["recipient"].as_str().filter(|j|followup_recipient(j)).context("exact recipient required")?;
    ensure!(a["confirmed"]==true&&crate::allow_write(s).is_ok(),"share unavailable");
    {let mut c=s.store.read()?;owner.require(&mut c)?;share_gate(&mut c,a,chrono::Utc::now().timestamp_millis())?;}
    ensure!(verify_followup_recipient(s,recipient).await,"recipient not verified");
    let (request_id,text)={let mut c=s.store.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{owner.require(c)?;claim_share(c,a,chrono::Utc::now().timestamp_millis())})?};
    let q=crate::Send{request_id:request_id.clone(),recipient:recipient.to_owned(),text,mentioned_jids:None,quoted_message_id:None};
    let outcome=crate::send(axum::extract::State(s.clone()),axum::Json(q)).await.map(|axum::Json(v)|v).unwrap_or_else(|_|json!({"state":"unknown_no_retry"}));
    crate::ops_log::emit("cross_chat","dispatch",crate::ops_log::outcome(outcome["state"].as_str().unwrap_or("")),1,0);
    crate::events::publish("work");Ok(json!({"request_id":request_id,"outcome":outcome,"must_not_retry":true,"delivery_verified":false}))
}
fn revoke_disclosure(c:&mut SqliteConnection,a:&Value)->Result<Value>{
    let id=request_id(a)?;let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let step=a["step_id"].as_str().context("step required")?;let recipient=a["recipient"].as_str().context("recipient required")?;
    let n=sql_query("DELETE FROM v20_goal_disclosure WHERE goal_id=? AND step_id=? AND recipient=?").bind::<Text,_>(id).bind::<Text,_>(step).bind::<Text,_>(recipient).execute(c)?;
    Ok(json!({"revoked":n,"messages_sent":0}))
}
fn acknowledge_dispatch(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let request=a["request_id"].as_str().filter(|s|s.starts_with("goal-")&&id_valid(s)).context("invalid dispatch id")?;
    let n=sql_query("SELECT COUNT(*) AS n FROM (SELECT request_id,goal_id,claimed_ms FROM v20_goal_dispatch UNION ALL SELECT request_id,goal_id,claimed_ms FROM v20_disclosure_dispatch) g LEFT JOIN dispatch d ON d.request_id=g.request_id WHERE g.goal_id=? AND g.request_id=? AND g.claimed_ms<=? AND (d.state IS NULL OR d.state='unknown_no_retry')").bind::<Text,_>(id).bind::<Text,_>(request).bind::<BigInt,_>(now.saturating_sub(60000)).get_result::<Count>(c)?.n;
    ensure!(n==1,"only uncertain settled claims can be acknowledged");
    sql_query("INSERT OR IGNORE INTO v20_dispatch_review(request_id,acknowledged_ms) VALUES(?,?)").bind::<Text,_>(request).bind::<BigInt,_>(now).execute(c)?;
    Ok(json!({"owner_reviewed":true,"must_not_retry":true,"delivery_verified":false,"messages_sent":0}))
}
fn cancel_follow_up(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;
    let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let step=a["step_id"].as_str().context("step required")?;
    let n=sql_query("UPDATE v20_goal_followup_jobs SET state='cancelled',message='' WHERE goal_id=? AND step_id=? AND state='queued'").bind::<Text,_>(id).bind::<Text,_>(step).execute(c)?;
    ensure!(n==1,"follow-up not queued");
    view(c,&r,now)
}
// Independent Guardian repair: only local expiry, cancellation and data minimization.
 // Never reopen a claim, infer delivery, contact a provider or dispatch a message.
fn repair_followup_rows(c:&mut SqliteConnection,now:i64)->Result<Value>{
    let old_travel=sql_query("DELETE FROM v20_travel_observations WHERE observed_ms<? OR NOT EXISTS(SELECT 1 FROM v20_goals g WHERE g.id=v20_travel_observations.goal_id AND json_type(g.body,'$.travel')='object')").bind::<BigInt,_>(now.saturating_sub(90*86_400_000)).execute(c)?;
    let revoked=sql_query("DELETE FROM v20_goal_disclosure WHERE expires_ms<=? OR NOT EXISTS(SELECT 1 FROM v20_goals g WHERE g.id=v20_goal_disclosure.goal_id AND g.revision=v20_goal_disclosure.revision AND json_extract(g.body,'$.state')='active')").bind::<BigInt,_>(now).execute(c)?;
    let expired=sql_query("UPDATE v20_goal_followup_jobs SET state='expired',message='' WHERE state='queued' AND expires_ms<=?").bind::<BigInt,_>(now).execute(c)?;
    let cancelled=sql_query("UPDATE v20_goal_followup_jobs SET state='cancelled',message='' WHERE state='queued' AND NOT EXISTS(SELECT 1 FROM v20_goals g WHERE g.id=v20_goal_followup_jobs.goal_id AND g.revision=v20_goal_followup_jobs.goal_revision AND json_extract(g.body,'$.state')='active')").execute(c)?;
    let scrubbed=sql_query("UPDATE v20_goal_followup_jobs SET message='' WHERE state<>'queued' AND message<>''").execute(c)?;
    // Reconcile unchanged goal revisions against the *current* linked work.
    // Cancel only on positively observed changed source; unavailable storage fails closed.
    let mut stale_jobs=0usize;let mut stale_grants=0usize;
    let active=sql_query("SELECT id,revision,body,updated_ms FROM v20_goals WHERE json_extract(body,'$.state')='active' AND (EXISTS(SELECT 1 FROM v20_goal_followup_jobs j WHERE j.goal_id=v20_goals.id AND j.state='queued') OR EXISTS(SELECT 1 FROM v20_goal_disclosure d WHERE d.goal_id=v20_goals.id)) LIMIT 100").load::<Stored>(c)?;
    let mut fingerprints:BTreeMap<Option<String>,Option<String>>=BTreeMap::new();
    for r in active{
        let goal=decode(&r)?;
        let fp=fingerprints.entry(goal.project_id.clone()).or_insert_with(||plan(c,goal.project_id.as_deref(),now).ok().map(|(fp,_)|fp));
        if let Some(fp)=fp.as_ref(){
            if fp!=&goal.source_fingerprint{
                stale_jobs+=sql_query("UPDATE v20_goal_followup_jobs SET state='cancelled',message='' WHERE goal_id=? AND state='queued'").bind::<Text,_>(&r.id).execute(c)?;
                stale_grants+=sql_query("DELETE FROM v20_goal_disclosure WHERE goal_id=?").bind::<Text,_>(&r.id).execute(c)?;
            }
        }
    }
    let pruned_backoff=sql_query("DELETE FROM v20_goal_verify_backoff WHERE NOT EXISTS(SELECT 1 FROM v20_goal_followup_jobs j WHERE j.goal_id=v20_goal_verify_backoff.goal_id AND j.step_id=v20_goal_verify_backoff.step_id AND j.state='queued')").execute(c)?;
    let unknown_shares=sql_query("SELECT COUNT(*) AS n FROM v20_disclosure_dispatch g LEFT JOIN dispatch d ON d.request_id=g.request_id WHERE g.claimed_ms<=? AND (d.state IS NULL OR d.state='unknown_no_retry') AND NOT EXISTS(SELECT 1 FROM v20_dispatch_review a WHERE a.request_id=g.request_id)").bind::<BigInt,_>(now.saturating_sub(60000)).get_result::<Count>(c)?.n;
    let unknown_followups=sql_query("SELECT COUNT(*) AS n FROM v20_goal_dispatch g LEFT JOIN dispatch d ON d.request_id=g.request_id WHERE g.claimed_ms<=? AND (d.state IS NULL OR d.state='unknown_no_retry') AND NOT EXISTS(SELECT 1 FROM v20_dispatch_review a WHERE a.request_id=g.request_id)").bind::<BigInt,_>(now.saturating_sub(60000)).get_result::<Count>(c)?.n;
    Ok(json!({"pruned_travel_observations":old_travel,"pruned_verification_backoff":pruned_backoff,"unknown_followup_claims":unknown_followups,"expired":expired,"cancelled_stale_revision":cancelled,"scrubbed_terminal_payloads":scrubbed,"expired_disclosure_grants":revoked,"cancelled_changed_source":stale_jobs,"revoked_changed_source":stale_grants,"unknown_share_claims":unknown_shares,"dispatch_replayed":false}))
}
pub(crate) fn guardian_repair(st:&Store,now:i64)->Result<Value>{
    let mut c=st.0.lock()?;
    c.transaction::<_,anyhow::Error,_>(|c|{
        let v=repair_followup_rows(c,now)?;
        let count=["pruned_travel_observations","pruned_verification_backoff","expired","cancelled_stale_revision","scrubbed_terminal_payloads","expired_disclosure_grants","cancelled_changed_source","revoked_changed_source"].iter().map(|k|v[*k].as_u64().unwrap_or(0) as usize).sum();
        crate::guardian::record_repair(c,"goal_followup_cleanup",count,&v,now)?;
        Ok(v)
    })
}
fn due_jobs(st:&Store,now:i64)->Result<Vec<FollowUpJob>>{
    // Discovery is read-only. Guardian owns global repair; the claim and
    // provider boundary still revalidate revision, source and permissions.
    let mut c=st.read()?;
    Ok(sql_query(format!("SELECT {JOB_FIELDS} FROM v20_goal_followup_jobs WHERE state='queued' AND not_before_ms<=? AND expires_ms>? AND NOT EXISTS(SELECT 1 FROM v20_goal_verify_backoff b WHERE b.goal_id=v20_goal_followup_jobs.goal_id AND b.step_id=v20_goal_followup_jobs.step_id AND b.retry_after_ms>?) ORDER BY not_before_ms,goal_id,step_id LIMIT 8")).bind::<BigInt,_>(now).bind::<BigInt,_>(now).bind::<BigInt,_>(now).load::<FollowUpJob>(&mut *c)?)
}
// Back off only the exact queued snapshot; a concurrent owner edit is untouched.
fn defer_verification(c:&mut SqliteConnection,j:&FollowUpJob,now:i64)->Result<usize>{
    sql_query("INSERT INTO v20_goal_verify_backoff(goal_id,step_id,retry_after_ms) SELECT goal_id,step_id,? FROM v20_goal_followup_jobs WHERE goal_id=? AND step_id=? AND state='queued' AND goal_revision=? AND recipient=? AND message=? AND not_before_ms=? AND expires_ms=? AND expires_ms>? ON CONFLICT(goal_id,step_id) DO UPDATE SET retry_after_ms=excluded.retry_after_ms")
        .bind::<BigInt,_>(now.saturating_add(120_000)).bind::<Text,_>(&j.goal_id).bind::<Text,_>(&j.step_id).bind::<BigInt,_>(j.goal_revision).bind::<Text,_>(&j.recipient).bind::<Text,_>(&j.message).bind::<BigInt,_>(j.not_before_ms).bind::<BigInt,_>(j.expires_ms).bind::<BigInt,_>(now).execute(c).map_err(Into::into)
}
fn claim_scheduled(c:&mut SqliteConnection,j:&FollowUpJob,now:i64)->Result<Option<String>>{
    let rows=sql_query(format!("SELECT {JOB_FIELDS} FROM v20_goal_followup_jobs WHERE goal_id=? AND step_id=? AND state='queued'")).bind::<Text,_>(&j.goal_id).bind::<Text,_>(&j.step_id).load::<FollowUpJob>(c)?;
    let Some(current)=rows.into_iter().next()else{return Ok(None)};
    // Never dispatch an updated or cancelled snapshot that was read before verification.
    if current.goal_revision!=j.goal_revision||current.recipient!=j.recipient||current.message!=j.message||current.not_before_ms!=j.not_before_ms||current.expires_ms!=j.expires_ms||now<current.not_before_ms||now>=current.expires_ms{return Ok(None)}
    let a=json!({"goal_id":j.goal_id,"step_id":j.step_id,"expected_revision":j.goal_revision,"recipient":j.recipient,"message":j.message,"confirmed":true});
    if validate_follow_up(c,&a,now).is_err(){
        sql_query("UPDATE v20_goal_followup_jobs SET state='blocked',message='' WHERE goal_id=? AND step_id=? AND state='queued'").bind::<Text,_>(&j.goal_id).bind::<Text,_>(&j.step_id).execute(c)?;
        return Ok(None)
    }
    let request=claim_follow_up(c,&a,now)?;
    sql_query("INSERT INTO v20_goal_dispatch_schedule(request_id,expires_ms) VALUES(?,?)").bind::<Text,_>(&request).bind::<BigInt,_>(j.expires_ms).execute(c)?;
    Ok(Some(request))
}
pub(crate) async fn run_due_followups(s:&std::sync::Arc<crate::App>)->Result<usize>{
    let st=s.store.clone();
    let rows=tokio::task::spawn_blocking(move||due_jobs(&st,chrono::Utc::now().timestamp_millis())).await??;
    let due=rows.len();let started=std::time::Instant::now();
    let mut sent=0;
    for j in rows{
        if !s.guardian.maintenance_allowed()||!s.client_running.load(std::sync::atomic::Ordering::Acquire){break}
        if crate::allow_write(s).is_err(){break}
        if !verify_followup_recipient(s,&j.recipient).await{
            let mut c=s.store.0.lock()?;
            defer_verification(&mut c,&j,chrono::Utc::now().timestamp_millis())?;
            continue
        }
        let request={
            let mut c=s.store.0.lock()?;
            c.transaction::<_,anyhow::Error,_>(|c|claim_scheduled(c,&j,chrono::Utc::now().timestamp_millis()))?
        };
        let Some(request)=request else{continue};
        let q=crate::Send{request_id:request,recipient:j.recipient,text:j.message,mentioned_jids:None,quoted_message_id:None};
        if let Ok(axum::Json(v))=crate::send(axum::extract::State(s.clone()),axum::Json(q)).await{
            if v["state"]=="accepted"&&v["message_id"].as_str().is_some_and(|id|!id.is_empty()){sent+=1;}
        }
        crate::events::publish("work");
    }
    if due>0{crate::ops_log::emit("goals","scheduler",if sent==due{"all_accepted"}else{"partial_or_blocked"},sent as u64,started.elapsed().as_millis() as u64);}
    Ok(sent)
}
// Separate durable scheduler: local insight scans cannot postpone dispatch for five minutes.
pub(crate) async fn run_scheduler(s:std::sync::Arc<crate::App>){
    use crate::guardian::Outcome;
    use std::{sync::atomic::Ordering,time::Duration};
    loop{
        if !s.client_running.load(Ordering::Acquire){return}
        s.guardian.begin("goal_dispatch");
        let outcome=if !s.guardian.maintenance_allowed()||crate::allow_write(&s).is_err(){Outcome::Skipped}else{
            if run_due_followups(&s).await.is_ok(){Outcome::Healthy}else{Outcome::Failed}
        };
        let delay:Duration=s.guardian.finish("goal_dispatch",outcome);
        tokio::time::sleep(delay).await;
    }
}
pub(crate) async fn execute_follow_up(s:&std::sync::Arc<crate::App>,owner:&OwnerSession<'_>,a:&Value)->Result<Value>{
    let recipient=a["recipient"].as_str().context("recipient required")?;
    ensure!(followup_recipient(recipient),"exact source recipient required");
    ensure!(crate::allow_write(s).is_ok(),"WhatsApp writes unavailable");
    ensure!(verify_followup_recipient(s,recipient).await,"recipient not verified");
    let request_id={
        let mut c=s.store.0.lock()?;
        c.transaction::<_,anyhow::Error,_>(|c|{
            owner.require(c)?;
            claim_follow_up(c,a,chrono::Utc::now().timestamp_millis())
        })?
    };
    // A persisted claim is never replayed, even if the request disconnects
    // before native dispatch. The existing journal remains the receipt source.
    let q=crate::Send{request_id:request_id.clone(),recipient:recipient.to_owned(),text:a["message"].as_str().context("message required")?.trim().to_owned(),mentioned_jids:None,quoted_message_id:None};
    let result=crate::send(axum::extract::State(s.clone()),axum::Json(q)).await;
    crate::events::publish("work");
    let outcome=result.map(|axum::Json(v)|v).unwrap_or_else(|_|json!({"state":"unknown_no_retry"}));
    Ok(json!({"request_id":request_id,"outcome":outcome,"must_not_retry":true,"delivery_verified":false}))
}
fn view(c:&mut SqliteConnection,r:&Stored,now:i64)->Result<Value>{
    let g=decode(r)?;
    let source_current=plan(c,g.project_id.as_deref(),now).is_ok_and(|(fp,_)|fp==g.source_fingerprint);
    let action=proactive_action(c,&g,source_current,now)?;
    let next=action["step_id"].clone();
    let notice=current_notice(c,r,&g,&action)?;
    let dispatch_receipts=receipts(c,&r.id)?;
    let share_receipts=sql_query("SELECT g.step_id,g.request_id,g.recipient,COALESCE(d.state,'unknown_no_retry') AS state,COALESCE(d.remote_id,'') AS remote_id,COALESCE((SELECT MAX(m.stage) FROM message_receipts m WHERE m.chat=g.recipient AND m.id=d.remote_id),0) AS receipt_stage,EXISTS(SELECT 1 FROM v20_dispatch_review a WHERE a.request_id=g.request_id) AS reviewed FROM v20_disclosure_dispatch g LEFT JOIN dispatch d ON d.request_id=g.request_id WHERE g.goal_id=? ORDER BY g.claimed_ms DESC LIMIT 128").bind::<Text,_>(&r.id).load::<GoalReceipt>(c)?.into_iter().map(receipt_value).collect::<Vec<_>>();
    let follow_up_jobs=jobs(c,&r.id)?;
    let project_chats=if let Some(id)=g.project_id.as_deref(){let p=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='project' AND id=?").bind::<Text,_>(id).load::<Record>(c)?.pop();p.and_then(|r|record_value(&r).ok()).and_then(|v|v["data"]["chat_jids"].as_array().cloned()).unwrap_or_default()}else{vec![]};
    let disclosure_grants=sql_query("SELECT step_id,recipient,revision,fingerprint,expires_ms FROM v20_goal_disclosure WHERE goal_id=? AND revision=? AND expires_ms>? ORDER BY step_id,recipient LIMIT 128").bind::<Text,_>(&r.id).bind::<BigInt,_>(r.revision).bind::<BigInt,_>(now).load::<Disclosure>(c)?.into_iter().map(|d|json!({"step_id":d.step_id,"recipient":d.recipient,"expires_ms":d.expires_ms,"active":source_current&&g.state==State::Active})).collect::<Vec<_>>();
    let travel_evidence=g.travel.as_ref().map(|t|travel_history(c,t,now)).transpose()?;
    let external_actions_executed=dispatch_receipts.iter().chain(share_receipts.iter()).any(|r|r["provider_accepted"]==true);
    let mut executable_work=Vec::new();
    if g.state==State::Active&&source_current{for step in &g.steps{if !step.reviewed&&ready(&g,&step.id){if let Some(source)=step.source_id.as_deref(){if let Some(row)=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(source).load::<Record>(c)?.pop(){let v=record_value(&row)?;if v["data"]["owner"]=="me"&&matches!(v["data"]["state"].as_str(),Some("open"|"snoozed")){executable_work.push(step.id.clone());}}}}}}
    let mut follow_up_targets=BTreeMap::new();
    if g.state==State::Active&&source_current{for step in &g.steps{if step.kind==StepKind::FollowUpReview&&!step.reviewed&&ready(&g,&step.id){if let Some(source)=step.source_id.as_deref(){let row=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(source).load::<Record>(c)?.pop();if let Some(row)=row{if followup_recipient(&row.chat)&&followup_permission(c,&row.chat,now).unwrap_or(false){follow_up_targets.insert(step.id.clone(),row.chat);}}}}}}
    Ok(json!({"id":r.id,"revision":r.revision,"updated_ms":r.updated_ms,"objective":g.objective,"project_id":g.project_id,"state":g.state,"steps":g.steps,"source_current":source_current,"next_step":next,"next_action":action,"notice":notice,"travel":g.travel,"travel_evidence":travel_evidence,"dependencies":g.dependencies,"effort_minutes":g.effort_minutes,"effort_forecast":effort_forecast(&g,now),"follow_up_targets":follow_up_targets,"executable_work":executable_work,"dispatch_receipts":dispatch_receipts,"follow_up_jobs":follow_up_jobs,"disclosure_grants":disclosure_grants,"share_receipts":share_receipts,"project_chats":project_chats,"manual_follow_up_enabled":true,"scheduled_follow_up_enabled":true,"owner_only":true,"external_execution_enabled":false,"external_actions_executed":external_actions_executed,"provider_calls":0}))
}
fn audit(c:&mut SqliteConnection,id:&str,rev:i64,kind:&str,now:i64)->Result<()>{
    sql_query("INSERT INTO v20_goal_events(goal_id,revision,kind,at_ms) VALUES(?,?,?,?)").bind::<Text,_>(id).bind::<BigInt,_>(rev).bind::<Text,_>(kind).bind::<BigInt,_>(now).execute(c)?;Ok(())
}
fn create(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;let objective=objective(a)?;let project=project_id(a)?;
    if let Some(r)=get(c,id)?{let g=decode(&r)?;ensure!(g.objective==objective&&g.project_id==project,"goal idempotency conflict");return view(c,&r,now)}
    let count=sql_query("SELECT COUNT(*) AS n FROM v20_goals").get_result::<Count>(c)?.n;
    ensure!(count<MAX_GOALS,"goal capacity reached");
    let (source_fingerprint,steps)=plan(c,project.as_deref(),now)?;
    let g=Goal{objective,project_id:project,source_fingerprint,state:State::Active,steps,created_ms:now,travel:None,dependencies:vec![],effort_minutes:BTreeMap::new()};
    sql_query("INSERT INTO v20_goals(id,revision,body,updated_ms) VALUES(?,1,?,?)").bind::<Text,_>(id).bind::<Text,_>(serde_json::to_string(&g)?).bind::<BigInt,_>(now).execute(c)?;
    audit(c,id,1,"created",now)?;let saved=get(c,id)?.context("goal missing")?;view(c,&saved,now)
}
fn mutate(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let mut g=decode(&r)?;
    let operation=a["operation"].as_str().context("operation required")?;
    let prior_route=g.travel.as_ref().map(route_hash);
    // Owner may erase manually entered locations even after an objective ends.
    ensure!(!matches!(g.state,State::Completed|State::Cancelled)||operation=="clear_travel","terminal goal");
    match operation{
        "pause"=>{ensure!(g.state==State::Active,"goal not active");g.state=State::Paused;}
        "resume"=>{ensure!(g.state==State::Paused,"goal not paused");g.state=State::Active;}
        "cancel"=>{g.state=State::Cancelled;}
        "set_travel"=>{g.travel=Some(travel_input(&a["travel"])?);}
        "clear_travel"=>{ensure!(g.travel.is_some(),"no travel estimate");g.travel=None;sql_query("DELETE FROM v20_travel_observations WHERE goal_id=?").bind::<Text,_>(id).execute(c)?;}
        "set_effort"=>{
            let (fp,_)=plan(c,g.project_id.as_deref(),now)?;
            ensure!(fp==g.source_fingerprint,"goal source changed; refresh plan");
            let step=a["step_id"].as_str().context("step required")?;
            ensure!(g.steps.iter().any(|s|s.id==step&&!s.reviewed),"open step required");
            if a["minutes"].is_null(){g.effort_minutes.remove(step);}
            else{let minutes=a["minutes"].as_i64().filter(|n|(5..=10080).contains(n)).context("invalid effort estimate")?;
                g.effort_minutes.insert(step.to_owned(),minutes);}
        }
        "copy_travel"=>{
            let source=a["source_goal_id"].as_str().filter(|s|id_valid(s)&&*s!=id).context("invalid source goal")?;
            let saved=get(c,source)?.context("source goal unavailable")?;
            ensure!(a["source_revision"].as_i64()==Some(saved.revision),"source revision changed");
            let mut travel=decode(&saved)?.travel.context("source travel unavailable")?;
            travel.arrive_by=a["arrive_by"].as_str().context("arrival deadline required")?.to_owned();
            g.travel=Some(travel_input(&serde_json::to_value(travel)?)?);
        }
        "set_dependencies"=>{
            let (fp,_)=plan(c,g.project_id.as_deref(),now)?;
            ensure!(fp==g.source_fingerprint,"goal source changed; refresh plan");
            let mut edges:Vec<Dependency>=serde_json::from_value(a["dependencies"].clone()).context("invalid dependencies")?;
            validate_dependencies(&g.steps,&edges)?;edges.sort();g.dependencies=edges;
            invalidate_blocked(&mut g);
        }
        "refresh_plan"=>{
            let (fp,mut steps)=plan(c,g.project_id.as_deref(),now)?;
            let previous:BTreeMap<_,_>=g.steps.iter().map(|s|(s.id.clone(),s.clone())).collect();
            for s in &mut steps{if let Some(old)=previous.get(&s.id){s.reviewed=old.reviewed&&old.source_fingerprint==s.source_fingerprint&&old.kind==s.kind;}}
            // A disappeared prerequisite invalidates its dependent review. Propagate
            // before pruning missing edges, so transitive dependents are not trusted.
            g.steps=steps;invalidate_blocked(&mut g);
            let ids:BTreeSet<_>=g.steps.iter().map(|s|s.id.clone()).collect();
            g.dependencies.retain(|d|ids.contains(&d.step_id)&&ids.contains(&d.requires));
            // Effort belongs to the reviewed source version; changed steps need a new estimate.
            g.effort_minutes.retain(|id,_|g.steps.iter().any(|s|s.id==*id&&previous.get(id).is_some_and(|old|old.source_fingerprint==s.source_fingerprint)));
            g.source_fingerprint=fp;
        }
        "execute_work_batch"=>{
            ensure!(g.state==State::Active,"goal paused");
            let project=g.project_id.as_deref().context("project required")?;
            ensure!(plan(c,Some(project),now)?.0==g.source_fingerprint,"goal source changed");
            let ids=a["step_ids"].as_array().context("step IDs required")?;
            ensure!((1..=16).contains(&ids.len()),"batch size");let mut seen=BTreeSet::new();
            for id in ids{
                let id=id.as_str().context("step ID required")?;ensure!(seen.insert(id)&&ready(&g,id),"duplicate or blocked step");
                let step=g.steps.iter_mut().find(|s|s.id==id).context("step missing")?;
                ensure!(!step.reviewed,"already reviewed");
                let source=step.source_id.as_deref().context("source required")?;
                crate::workspace::complete_goal_work(c,source,project,step.source_fingerprint.as_deref().context("source fingerprint required")?,now)?;
                step.reviewed=true;
            }
            // Refresh exact sources after the atomic mutation. Completed source
            // steps are removed; dependent review is conservatively invalidated.
            let (fp,mut steps)=plan(c,Some(project),now)?;
            for s in &mut steps{if let Some(old)=g.steps.iter().find(|x|x.id==s.id){s.reviewed=old.reviewed&&old.source_fingerprint==s.source_fingerprint;}}
            g.steps=steps;invalidate_blocked(&mut g);
            let ids=BTreeSet::from_iter(g.steps.iter().map(|s|s.id.clone()));
            g.dependencies.retain(|d|ids.contains(&d.step_id)&&ids.contains(&d.requires));
            g.effort_minutes.retain(|id,_|ids.contains(id));g.source_fingerprint=fp;
        }
        "review_step"|"review_batch"|"complete"=>{
            ensure!(g.state==State::Active,"goal paused");
            let (fp,_)=plan(c,g.project_id.as_deref(),now)?;
            ensure!(fp==g.source_fingerprint,"goal source changed; refresh plan");
            if operation=="review_step"{
                let step=a["step_id"].as_str().context("step required")?;
                ensure!(ready(&g,step),"prerequisite review required");
                let row=g.steps.iter_mut().find(|s|s.id==step).context("step missing")?;
                ensure!(!row.reviewed,"step already reviewed");row.reviewed=true;
            }else if operation=="review_batch"{
                // Atomic heterogeneous local review orchestration: the owner confirms every exact step.
                let ids=a["step_ids"].as_array().context("step IDs required")?;
                ensure!((1..=16).contains(&ids.len()),"batch size");let mut seen=BTreeSet::new();
                for id in ids{let id=id.as_str().context("invalid step")?;ensure!(seen.insert(id)&&ready(&g,id),"duplicate or blocked step");let step=g.steps.iter_mut().find(|s|s.id==id).context("step missing")?;ensure!(!step.reviewed,"step already reviewed");step.reviewed=true;}
            }else{
                ensure!(g.steps.iter().all(|s|s.reviewed),"unreviewed steps remain");g.state=State::Completed;
            }
        }
        _=>anyhow::bail!("unsupported goal operation")
    }
    if matches!(operation,"set_travel"|"copy_travel")&&prior_route!=g.travel.as_ref().map(route_hash){sql_query("DELETE FROM v20_travel_observations WHERE goal_id=?").bind::<Text,_>(id).execute(c)?;}
    let rev=r.revision.checked_add(1).context("goal revision overflow")?;
    let n=sql_query("UPDATE v20_goals SET revision=?,body=?,updated_ms=? WHERE id=? AND revision=?").bind::<BigInt,_>(rev).bind::<Text,_>(serde_json::to_string(&g)?).bind::<BigInt,_>(now).bind::<Text,_>(id).bind::<BigInt,_>(r.revision).execute(c)?;
    ensure!(n==1,"goal revision conflict");audit(c,id,rev,operation,now)?;
    sql_query("UPDATE v20_goal_followup_jobs SET state='cancelled',message='' WHERE goal_id=? AND state='queued'").bind::<Text,_>(id).execute(c)?;
    let saved=get(c,id)?.context("goal missing")?;view(c,&saved,now)
}
// Owner-only bounded local activity summaries. Counts are observed senders,
// not membership or inferred identities. No message content is selected.
#[derive(QueryableByName)]struct ActivityRow{
    #[diesel(sql_type=Text)]sender:String,
    #[diesel(sql_type=BigInt)]own:i64,
    #[diesel(sql_type=BigInt)]stamp:i64,
}
fn project_signals(c:&mut SqliteConnection,id:Option<&str>,steps:&[Step],now:i64)->Result<Vec<Value>>{
    let Some(id)=id else{return Ok(vec![])};
    let p=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='project' AND id=?").bind::<Text,_>(id).load::<Record>(c)?.pop().context("project unavailable")?;
    let v=record_value(&p)?;
    let chats=v["data"]["chat_jids"].as_array().context("invalid project scope")?;
    ensure!(chats.len()<=20,"project scope limit");
    // Only records already included in the revision-bound plan can become project topics.
    let mut linked:BTreeMap<String,Vec<Value>>=BTreeMap::new();
    for step in steps{
        let Some(source)=step.source_id.as_deref()else{continue};
        let r=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=? AND json_extract(payload,'$.project_id')=?").bind::<Text,_>(source).bind::<Text,_>(id).load::<Record>(c)?.pop().context("project source unavailable")?;
        let fingerprint=crate::assistant::hash(&record_value(&r)?);
        ensure!(step.source_fingerprint.as_deref()==Some(fingerprint.as_str()),"project source changed");
        if r.chat.is_empty(){continue}
        ensure!(chats.iter().any(|j|j.as_str()==Some(r.chat.as_str())),"project source outside explicit scope");
        linked.entry(r.chat).or_default().push(json!({"step_id":step.id,"source_id":source,"source_fingerprint":fingerprint,"title":step.title,"reviewed":step.reviewed,"due_at":step.due_at,"external_disclosure_authorized":false}));
    }
    let mut seen=BTreeSet::new();let mut out=Vec::new();
    for j in chats{
        let chat=j.as_str().context("invalid project chat")?;
        let group=crate::autopilot::group_chat(chat);
        ensure!(group||crate::autopilot::private_chat(chat),"invalid project chat");
        if !seen.insert(chat){continue}
        let since=now.saturating_sub(7*86400*1000);
        let rows=sql_query("SELECT sender,CAST(own AS INTEGER) AS own,(CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END) AS stamp FROM messages WHERE chat=? AND (CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END) BETWEEN ? AND ? ORDER BY (CASE WHEN CAST(timestamp AS INTEGER)<100000000000 THEN CAST(timestamp AS INTEGER)*1000 ELSE CAST(timestamp AS INTEGER) END) DESC,id DESC LIMIT 201").bind::<Text,_>(chat).bind::<BigInt,_>(since).bind::<BigInt,_>(now).load::<ActivityRow>(c)?;
        let truncated=rows.len()>200;
        let sample=&rows[..rows.len().min(200)];
        let mut timeline=[[0usize;2];7];
        for r in sample{
            let day=(now.saturating_sub(r.stamp)/86_400_000).clamp(0,6) as usize;
            timeline[day][if r.own==0{0}else{1}]+=1;
        }
        let bins=timeline.iter().enumerate().map(|(day,n)|json!({"days_ago":day,"incoming":n[0],"owner":n[1]})).collect::<Vec<_>>();
        // Observed turn transitions, never inferred sentiment or individual intent.
        let mut transitions=0usize;let mut gaps=Vec::new();let mut last_owner=None;
        for r in sample.iter().rev(){
            if r.own!=0{last_owner=Some(r.stamp);}
            else if let Some(at)=last_owner.take(){let gap=r.stamp.saturating_sub(at);if (0..=86_400_000).contains(&gap){transitions+=1;gaps.push(gap);}}
        }
        gaps.sort_unstable();let median=if gaps.len()>=3{Some(gaps[gaps.len()/2])}else{None};
        let others=sample.iter().filter(|r|r.own==0).count();
        let participants=sample.iter().filter(|r|r.own==0&&!r.sender.is_empty()).map(|r|r.sender.as_str()).collect::<BTreeSet<_>>().len();
        let fresh=if group{Some(sql_query("SELECT COUNT(*) AS n FROM group_directory g JOIN group_directory_state s ON s.id=1 WHERE g.jid=? AND s.last_success_ms BETWEEN ? AND ?").bind::<Text,_>(chat).bind::<BigInt,_>(now.saturating_sub(900_000)).bind::<BigInt,_>(now).get_result::<Count>(c)?.n==1)}else{None};
        out.push(json!({"chat_jid":chat,"kind":if group{"group"}else{"private"},"observed_messages":sample.len(),"observed_incoming":others,"observed_owner":sample.len()-others,"observed_other_senders":participants,"observed_owner_to_incoming_transitions":transitions,"median_observed_turn_gap_ms":median,"turn_gap_is_not_response_attribution":true,"last_observed_ms":sample.first().map(|r|r.stamp),"sample_truncated":truncated,"group_membership_fresh":fresh,"activity_by_rolling_day":bins,"linked_project_steps":linked.remove(chat).unwrap_or_default(),"topic_source":"explicit_project_work_only","history_complete":false,"messages_returned":false,"external_disclosure":false}));
    }
    Ok(out)
}
fn inspect(c:&mut SqliteConnection,a:&Value,now:i64)->Result<Value>{
    let id=request_id(a)?;
    let r=get(c,id)?.context("goal unavailable")?;
    ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision conflict");
    let g=decode(&r)?;
    ensure!(!matches!(g.state,State::Completed|State::Cancelled),"terminal goal");
    let (fp,_)=plan(c,g.project_id.as_deref(),now)?;
    ensure!(fp==g.source_fingerprint,"goal source changed; refresh plan");
    let hours=a["delay_hours"].as_i64().filter(|n|(0..=168).contains(n)).context("delay must be between zero and seven days")?;
    let future=now.checked_add(hours*3_600_000).context("invalid scenario time")?;
    let deadline=|s:&Step|s.due_at.as_deref().and_then(|t|chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d|d.timestamp_millis());
    let open=g.steps.iter().filter(|s|!s.reviewed).collect::<Vec<_>>();
    let overdue=open.iter().filter(|s|deadline(s).is_some_and(|t|t<=now)).count();
    let projected=open.iter().filter(|s|deadline(s).is_some_and(|t|t<=future)).count();
    let missing=open.iter().filter(|s|deadline(s).is_none()).count();
    let blocked=open.iter().filter(|s|!ready(&g,&s.id)).count();
    let followups=open.iter().filter(|s|s.kind==StepKind::FollowUpReview).count();
    let travel=g.travel.as_ref().map(|t|travel_scenario(t,future)).transpose()?;
    let travel_evidence=g.travel.as_ref().map(|t|travel_history(c,t,now)).transpose()?;
    let impacted=open.iter().filter(|s|deadline(s).is_some_and(|t|t>now&&t<=future)).map(|s|json!({"step_id":s.id,"title":s.title,"due_at":s.due_at})).collect::<Vec<_>>();
    // Compare deterministic no-progress scenarios; never infer probabilities from message volume.
    let mut horizons=vec![0,24,72,168,hours];horizons.sort_unstable();horizons.dedup();
    let comparisons=horizons.into_iter().map(|h|{
        let at=now.saturating_add(h*3_600_000);
        let late=open.iter().filter(|s|deadline(s).is_some_and(|t|t<=at)).count();
        let inherited_risk=open.iter().filter(|s|ready(&g,&s.id)&&effective_deadline(&g,s).is_some_and(|(t,_)|t<=at)).count();
        json!({"delay_hours":h,"overdue_steps":late,"newly_overdue":late.saturating_sub(overdue),"ready_steps_with_due_or_inherited_deadline":inherited_risk})
    }).collect::<Vec<_>>();
    let activity=project_signals(c,g.project_id.as_deref(),&g.steps,now)?;
    let mut sources=BTreeMap::new();for chat in &activity{if let Some(steps)=chat["linked_project_steps"].as_array(){for step in steps{if let (Some(id),Some(jid))=(step["step_id"].as_str(),chat["chat_jid"].as_str()){sources.insert(id,jid);}}}}
    let handoffs=g.dependencies.iter().filter_map(|d|{let from=sources.get(d.requires.as_str())?;let to=sources.get(d.step_id.as_str())?;if from==to{return None}Some(json!({"prerequisite":d.requires,"dependent":d.step_id,"source_chat":from,"target_chat":to,"blocked":!ready(&g,&d.step_id),"basis":"owner_defined_dependency","external_disclosure":false}))}).collect::<Vec<_>>();
    Ok(json!({"goal_id":id,"revision":r.revision,"scope":"explicit_project_only","activity_window_days":7,"activity":activity,"cross_chat_handoffs":handoffs,"scenario":{"delay_hours":hours,"open_steps":open.len(),"overdue_now":overdue,"overdue_if_no_progress":projected,"newly_overdue":projected.saturating_sub(overdue),"without_deadline":missing,"blocked_by_dependencies":blocked,"follow_up_review":followups,"impacted_steps":impacted,"comparisons":comparisons,"effort_forecast":effort_forecast(&g,future),"alternative_schedules":[serial_scenario(&g,future,false),serial_scenario(&g,future,true)],"travel":travel,"travel_evidence":travel_evidence,"assumption":"no reviewed step changes during delay","probability_estimated":false},"owner_only":true,"external_execution_enabled":false,"external_actions_executed":false,"provider_calls":0,"history_complete":false}))
}
// A read-only planner produces candidate slots from verified busy intervals.
// No events, invitations, disclosures, or implicit permission changes.
fn calendar_candidates(busy:&Value,start:i64,end:i64,minutes:i64)->Result<Vec<Value>>{
    ensure!((15..=480).contains(&minutes)&&end>start&&end.saturating_sub(start)<=7*86_400_000,"invalid planning horizon");
    let intervals=busy.as_array().context("missing verified busy intervals")?;
    ensure!(intervals.len()<=100,"calendar interval limit");
    let mut ranges=Vec::new();
    for x in intervals{
        let a=chrono::DateTime::parse_from_rfc3339(x["start"].as_str().context("invalid busy start")?)?.timestamp_millis();
        let b=chrono::DateTime::parse_from_rfc3339(x["end"].as_str().context("invalid busy end")?)?.timestamp_millis();
        ensure!(b>a,"invalid busy interval");ranges.push((a,b));
    }
    ranges.sort_unstable();
    let mut out=Vec::new();let step=15*60_000;
    let mut at=start.checked_add(step-1).context("invalid time")?.div_euclid(step)*step;
    while at.saturating_add(minutes*60_000)<=end&&out.len()<8{
        let finish=at+minutes*60_000;
        // Local working hours, including daylight-saving transitions.
        let local=chrono::DateTime::from_timestamp_millis(at).context("invalid time")?.with_timezone(&chrono_tz::Europe::Rome);
        let last=chrono::DateTime::from_timestamp_millis(finish).context("invalid time")?.with_timezone(&chrono_tz::Europe::Rome);
        use chrono::Timelike;
        if local.date_naive()==last.date_naive()&&local.hour()>=8&&(last.hour()<21||last.hour()==21&&last.minute()==0)&&!ranges.iter().any(|(a,b)|*a<finish&&*b>at){
            out.push(json!({"start_ms":at,"end_ms":finish}));at=finish;
        }else{at=at.saturating_add(step);}
    }
    Ok(out)
}
// Fit sequential work into actual verified availability. No booking or mutation.
fn calendar_schedule(g:&Goal,busy:&Value,start:i64,end:i64)->Result<Value>{
    let ordered=serial_scenario(g,start,false);let mut cursor=start;let mut scheduled=BTreeSet::new();let mut result=Vec::new();
    for row in ordered["steps"].as_array().context("missing serial plan")?{
        let id=row["step_id"].as_str().context("missing step")?;
        if g.dependencies.iter().filter(|d|d.step_id==id).any(|d|!scheduled.contains(&d.requires)&&!g.steps.iter().any(|s|s.id==d.requires&&s.reviewed)){continue}
        let minutes=g.effort_minutes.get(id).copied().unwrap_or(0);
        if !(15..=480).contains(&minutes)||cursor>=end{continue}
        let candidates=calendar_candidates(busy,cursor,end,minutes)?;
        let Some(slot)=candidates.first()else{continue};
        cursor=slot["end_ms"].as_i64().context("invalid slot")?;
        let due=g.steps.iter().find(|s|s.id==id).and_then(|s|s.due_at.as_deref()).and_then(|d|chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d|d.timestamp_millis());
        scheduled.insert(id.to_owned());result.push(json!({"step_id":id,"start_ms":slot["start_ms"],"end_ms":cursor,"deadline_missed":due.is_some_and(|d|cursor>d)}));
    }
    Ok(json!({"steps":result,"unscheduled":g.steps.iter().filter(|s|!s.reviewed).count().saturating_sub(scheduled.len()),"working_hours":"08:00-21:00 Europe/Rome","events_created":0,"reservation":false}))
}
pub(crate) async fn group_snapshot(s:&crate::App,owner:&OwnerSession<'_>,a:&Value)->Result<Value>{
    let _measure=crate::telemetry::Measure::new(&crate::telemetry::GOAL_GROUP_METADATA);
    let id=request_id(a)?;
    let chat=a["group_jid"].as_str().filter(|j|crate::autopilot::group_chat(j)).context("exact group required")?;
    let check=||->Result<()>{
        let mut c=s.store.read()?;owner.require(&mut c)?;
        let r=get(&mut c,id)?.context("goal unavailable")?;
        ensure!(a["expected_revision"].as_i64()==Some(r.revision),"goal revision changed");
        let g=decode(&r)?;
        ensure!(g.state==State::Active&&plan(&mut c,g.project_id.as_deref(),0)?.0==g.source_fingerprint,"goal unavailable or stale");
        let project=g.project_id.as_deref().context("project required")?;
        let p=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='project' AND id=?").bind::<Text,_>(project).load::<Record>(&mut *c)?.pop().context("project unavailable")?;
        ensure!(record_value(&p)?["data"]["chat_jids"].as_array().is_some_and(|ids|ids.iter().any(|j|j.as_str()==Some(chat))),"group outside project");
        Ok(())
    };
    check()?;
    let jid:whatsapp_rust::Jid=chat.parse()?;
    let group=tokio::time::timeout(std::time::Duration::from_secs(8),s.client.groups().fetch_metadata(&jid)).await;
    check()?;
    let Ok(Ok(group))=group else{return Ok(json!({"verified":false,"members":null,"messages_sent":0}))};
    ensure!(group.id.to_string()==chat,"group identity changed");
    Ok(json!({"verified":true,"group_jid":chat,"subject":group.subject,"members":group.participants.len(),"admins":group.participants.iter().filter(|p|p.is_admin()||p.is_super_admin()).count(),"owner_only":true,"participant_identities_exposed":false,"messages_sent":0}))
}
pub(crate) async fn calendar_plan(s:&crate::App,owner:&OwnerSession<'_>,a:&Value)->Result<Value>{
    let _measure=crate::telemetry::Measure::new(&crate::telemetry::GOAL_CALENDAR);
    ensure!(a["confirmed"]==true,"explicit owner availability request required");
    let id=request_id(a)?;
    let rev=a["expected_revision"].as_i64().context("goal revision required")?;
    let minutes=a["duration_minutes"].as_i64().filter(|n|(15..=480).contains(n)).context("invalid duration")?;
    let days=a["horizon_days"].as_i64().filter(|n|(1..=7).contains(n)).context("invalid horizon")?;
    let check=||->Result<()>{
        let mut c=s.store.read()?;
        owner.require(&mut c)?;
        let r=get(&mut c,id)?.context("goal unavailable")?;
        ensure!(r.revision==rev,"goal revision conflict");
        let g=decode(&r)?;
        ensure!(g.state==State::Active&&plan(&mut c,g.project_id.as_deref(),0)?.0==g.source_fingerprint,"goal unavailable or stale");
        Ok(())
    };
    check()?;
    let provider=a["provider"].as_str().unwrap_or("icloud");
    ensure!(matches!(provider,"icloud"|"google"|"both"),"invalid adapter");
    let start=chrono::Utc::now();let end=start+chrono::Duration::days(days);
    let v=tokio::time::timeout(std::time::Duration::from_secs(30),crate::calendar::goal_calendar_context(&s.calendar,provider,&start.to_rfc3339(),&end.to_rfc3339())).await;
    check()?;
    let Ok(Ok(evidence))=v else{crate::ops_log::emit("integration","calendar_plan","unavailable",1,0);return Ok(json!({"verified":false,"provider":provider,"slots":[],"reason":"calendar_unavailable","events_created":0,"external_disclosure":false}))};
    let slots=calendar_candidates(&evidence["busy"],start.timestamp_millis(),end.timestamp_millis(),minutes)?;
    let capacity={let mut c=s.store.read()?;owner.require(&mut c)?;let r=get(&mut c,id)?.context("goal unavailable")?;ensure!(r.revision==rev,"goal revision conflict");let g=decode(&r)?;ensure!(plan(&mut c,g.project_id.as_deref(),0)?.0==g.source_fingerprint,"goal source changed");calendar_schedule(&g,&evidence["busy"],start.timestamp_millis(),end.timestamp_millis())?};
    crate::ops_log::emit("integration","calendar_plan","verified",slots.len() as u64,0);
    Ok(json!({"goal_id":id,"revision":rev,"verified":true,"slots":slots,"capacity_plan":capacity,"expires_at":evidence["expires_at"],"provider":provider,"scope":"selected_provider_calendars_only","availability_is_not_commitment":true,"events_created":0,"external_disclosure":false}))
}
pub fn dispatch(st:&Store,owner:&OwnerSession<'_>,action:&str,a:&Value)->Result<Value>{
    let now=chrono::Utc::now().timestamp_millis();
    if action=="v20_goal_inspect"{
        let mut c=st.read()?;
        return c.transaction::<_,anyhow::Error,_>(|c|{owner.require(c)?;inspect(c,a,now)})
    }
    if action=="v20_goal_disclosure_preview"{let mut c=st.read()?;return c.transaction::<_,anyhow::Error,_>(|c|{owner.require(c)?;disclosure_preview(c,a,now)})}
    if action=="v20_goal_travel_library"{
        let mut c=st.read()?;owner.require(&mut c)?;
        let rows=sql_query("SELECT id,revision,body,updated_ms FROM v20_goals WHERE json_type(body,'$.travel')='object' ORDER BY updated_ms DESC LIMIT 20").load::<Stored>(&mut *c)?;
        let mut items=Vec::new();for row in rows{if let Some(t)=decode(&row)?.travel{items.push(json!({"goal_id":row.id,"revision":row.revision,"origin":t.origin,"destination":t.destination,"min_minutes":t.min_minutes,"max_minutes":t.max_minutes}));}}
        return Ok(json!({"estimates":items,"owner_only":true,"live_traffic":false,"location_tracking":false}));
    }
    if action=="v20_goals_list"{
        let mut c=st.read()?;
        return c.transaction::<_,anyhow::Error,_>(|c|{
        owner.require(c)?;
        let offset=if a["offset"].is_null(){0}else{a["offset"].as_i64().context("invalid goal offset")?};
        ensure!((0..MAX_GOALS).contains(&offset),"invalid goal offset");
        let total=sql_query("SELECT COUNT(*) AS n FROM v20_goals").get_result::<Count>(c)?.n;
        let rows=sql_query("SELECT id,revision,body,updated_ms FROM v20_goals ORDER BY CASE json_extract(body,'$.state') WHEN 'active' THEN 0 WHEN 'paused' THEN 1 ELSE 2 END,updated_ms DESC,id LIMIT 10 OFFSET ?").bind::<BigInt,_>(offset).load::<Stored>(c)?;
        let mut goals=Vec::new();for r in rows{goals.push(view(c,&r,now)?);}
        Ok(json!({"goals":goals,"total":total,"offset":offset,"next_offset":if offset+10<total{Some(offset+10)}else{None},"scope":"owner_only","execution":"local_review","external_execution_enabled":false}))
        });
    }
    ensure!(a["confirmed"]==true,"explicit owner action required");
    let mut c=st.0.lock()?;let result=c.transaction::<_,anyhow::Error,_>(|c|{
        owner.require(c)?;
        match action{"v20_goal_create"=>create(c,a,now),"v20_goal_update"=>mutate(c,a,now),"v20_goal_notice_ack"=>acknowledge_notice(c,a,now),"v20_goal_follow_up_schedule"=>schedule_follow_up(c,a,now),"v20_goal_follow_up_cancel"=>cancel_follow_up(c,a,now),"v20_goal_follow_up_batch"=>schedule_batch(c,a,now),"v20_goal_disclosure_grant"=>grant_disclosure(c,a,now),"v20_goal_disclosure_revoke"=>revoke_disclosure(c,a),"v20_goal_dispatch_ack"=>acknowledge_dispatch(c,a,now),"v20_goal_travel_observe"=>record_travel(c,a,now),_=>anyhow::bail!("invalid goal action")}
    })?;
    crate::events::publish("work");Ok(result)
}

#[cfg(test)]mod tests{
    use super::*;
    fn create_local(st:&Store,a:&Value)->Result<Value>{let mut c=st.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|create(c,a,100))}
    fn update(st:&Store,a:&Value)->Result<Value>{let mut c=st.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|mutate(c,a,200))}
    #[test]fn idempotent_goal_and_revision_bound_review(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let a=json!({"goal_id":"fixture-goal","objective":"Organizzare una cena"});
        let first=create_local(&st,&a).unwrap();assert_eq!(create_local(&st,&a).unwrap(),first);
        assert!(create_local(&st,&json!({"goal_id":"fixture-goal","objective":"different"})).is_err());
        assert_eq!(first["external_execution_enabled"],false);
        assert!(update(&st,&json!({"goal_id":"fixture-goal","expected_revision":1,"operation":"complete"})).is_err());
        let next=update(&st,&json!({"goal_id":"fixture-goal","expected_revision":1,"operation":"review_step","step_id":first["next_step"]})).unwrap();
        assert_eq!(next["revision"],2);
        assert!(update(&st,&json!({"goal_id":"fixture-goal","expected_revision":1,"operation":"pause"})).is_err());
        assert_eq!(update(&st,&json!({"goal_id":"fixture-goal","expected_revision":2,"operation":"complete"})).unwrap()["state"],"completed");
        assert!(update(&st,&json!({"goal_id":"fixture-goal","expected_revision":3,"operation":"resume"})).is_err());
    }
    #[test]fn plan_never_imports_unlinked_work_and_stale_sources_block_review(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid"]})).unwrap();
        let id=p["record_id"].as_str().unwrap();
        let w=st.save_record("work",None,json!({"title":"linked","owner":"them","state":"waiting","chat_jid":"123@lid","project_id":id})).unwrap();
        st.save_record("work",None,json!({"title":"unrelated","owner":"me","state":"open","chat_jid":"123@lid"})).unwrap();
        let policy_before=st.policy("123@lid").unwrap();
        let first=create_local(&st,&json!({"goal_id":"fixture-project","objective":"Coordinate","project_id":id})).unwrap();
        assert_eq!(first["steps"].as_array().unwrap().len(),1);assert_eq!(first["steps"][0]["title"],"linked");
        assert!(!first.to_string().contains("unrelated"));
        st.save_record("work",w["record_id"].as_str(),json!({"title":"changed"})).unwrap();
        assert!(update(&st,&json!({"goal_id":"fixture-project","expected_revision":1,"operation":"review_step","step_id":first["next_step"]})).is_err());
        let revised=update(&st,&json!({"goal_id":"fixture-project","expected_revision":1,"operation":"refresh_plan"})).unwrap();
        assert_eq!(revised["steps"][0]["title"],"changed");assert_eq!(revised["source_current"],true);
        assert_eq!(st.policy("123@lid").unwrap(),policy_before);
    }
    #[test]fn goals_survive_restart_and_pause_blocks_review(){
        let root=tempfile::tempdir().unwrap();let path=root.path().join("goals.db");
        let first={let st=Store::open(&path).unwrap();let first=create_local(&st,&json!({"goal_id":"fixture-persist","objective":"Prepare plan"})).unwrap();update(&st,&json!({"goal_id":"fixture-persist","expected_revision":1,"operation":"pause"})).unwrap();first};
        let st=Store::open(&path).unwrap();
        assert!(update(&st,&json!({"goal_id":"fixture-persist","expected_revision":2,"operation":"review_step","step_id":first["next_step"]})).is_err());
        assert_eq!(update(&st,&json!({"goal_id":"fixture-persist","expected_revision":2,"operation":"resume"})).unwrap()["state"],"active");
    }
}

#[cfg(test)]mod intelligence_tests{
    use super::*;
    #[test]fn owner_project_activity_and_deadline_scenario_are_exact_and_read_only(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=1_800_000_000_000i64;
        let due=chrono::DateTime::from_timestamp_millis(now+3_600_000).unwrap().to_rfc3339();
        let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@g.us","456@lid"]})).unwrap();
        let id=p["record_id"].as_str().unwrap();
        st.save_record("work",None,json!({"title":"linked deadline","owner":"me","state":"open","project_id":id,"chat_jid":"123@g.us","due_at":due})).unwrap();
        let mut c=st.0.lock().unwrap();
        for (chat,mid,sender,own) in [("123@g.us","a","111@lid",0),("123@g.us","b","222@lid",0),("123@g.us","c","333@lid",1),("999@g.us","d","444@lid",0)]{
            sql_query("INSERT INTO messages(chat,id,sender,timestamp,own,text) VALUES(?,?,?,?,?,'fixture-private-text')").bind::<Text,_>(chat).bind::<Text,_>(mid).bind::<Text,_>(sender).bind::<Text,_>((now-1000).to_string()).bind::<BigInt,_>(i64::from(own)).execute(&mut *c).unwrap();
        }
        let g=create(&mut c,&json!({"goal_id":"scenario","objective":"Prepare","project_id":id}),now).unwrap();
        let before=get(&mut c,"scenario").unwrap().unwrap().body;
        let r=inspect(&mut c,&json!({"goal_id":"scenario","expected_revision":1,"delay_hours":2}),now).unwrap();
        assert_eq!(r["activity"].as_array().unwrap().len(),2);
        let group=r["activity"].as_array().unwrap().iter().find(|x|x["chat_jid"]=="123@g.us").unwrap();
        assert_eq!(group["observed_messages"],3);assert_eq!(group["observed_other_senders"],2);
        assert_eq!(group["activity_by_rolling_day"][0]["incoming"],2);
        assert_eq!(group["activity_by_rolling_day"][0]["owner"],1);
        assert_eq!(group["linked_project_steps"][0]["title"],"linked deadline");
        assert_eq!(group["linked_project_steps"][0]["external_disclosure_authorized"],false);
        assert!(r["activity"].as_array().unwrap().iter().find(|x|x["chat_jid"]=="456@lid").unwrap()["linked_project_steps"].as_array().unwrap().is_empty());
        assert!(!r.to_string().contains("fixture-private-text"));assert!(!r.to_string().contains("999@g.us"));assert!(!r.to_string().contains("111@lid"));
        assert_eq!(r["scenario"]["newly_overdue"],1);assert_eq!(r["scenario"]["comparisons"][0]["delay_hours"],0);assert_eq!(r["scenario"]["comparisons"][0]["overdue_steps"],0);assert_eq!(r["scenario"]["comparisons"][1]["delay_hours"],2);assert_eq!(r["scenario"]["comparisons"][1]["newly_overdue"],1);assert_eq!(r["external_actions_executed"],false);
        assert_eq!(get(&mut c,"scenario").unwrap().unwrap().body,before);
        assert_eq!(g["revision"],1);
        assert!(inspect(&mut c,&json!({"goal_id":"scenario","expected_revision":2,"delay_hours":2}),now).is_err());
    }
}

#[cfg(test)]
mod next_action_tests{
    use super::*;
    #[test]
    fn advice_respects_lifecycle_source_and_deadline(){
        let now=1_800_000_000_000i64;
        let due=chrono::DateTime::from_timestamp_millis(now+3_600_000).unwrap().to_rfc3339();
        let mut g=Goal{objective:"fixture".into(),project_id:None,source_fingerprint:"fixture".into(),state:State::Active,steps:vec![Step{id:"step".into(),kind:StepKind::DeadlineReview,title:"fixture".into(),source_id:None,source_fingerprint:None,due_at:Some(due),reviewed:false}],created_ms:now,travel:None,dependencies:vec![],effort_minutes:BTreeMap::new()};
        assert_eq!(next_action(&g,true,now)["urgency"],"due_within_24h");
        assert_eq!(next_action(&g,true,now-86_400_000)["urgency"],"scheduled");
        assert_eq!(next_action(&g,true,now+3_600_000)["urgency"],"overdue");
        assert_eq!(next_action(&g,false,now)["kind"],"refresh_plan");
        assert!(next_action(&g,false,now)["step_id"].is_null());
        g.state=State::Paused;
        assert_eq!(next_action(&g,true,now)["kind"],"resume");
        assert!(next_action(&g,true,now)["step_id"].is_null());
        g.state=State::Active;g.steps[0].due_at=None;
        assert_eq!(next_action(&g,true,now)["urgency"],"no_deadline");
        g.steps[0].reviewed=true;
        assert_eq!(next_action(&g,true,now)["kind"],"complete");
        for state in [State::Completed,State::Cancelled]{
            g.state=state;g.steps[0].reviewed=false;
            assert_eq!(next_action(&g,false,now)["kind"],"none");
            assert!(next_action(&g,true,now)["step_id"].is_null());
        }
    }
    #[test]
    fn cancelled_goal_has_no_next_step_or_simulation(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut c=st.0.lock().unwrap();
        let a=json!({"goal_id":"cancel-fixture","objective":"fixture"});
        let first=create(&mut c,&a,100).unwrap();
        assert_eq!(first["next_action"]["kind"],"review_step");
        let cancelled=mutate(&mut c,&json!({"goal_id":"cancel-fixture","expected_revision":1,"operation":"cancel"}),200).unwrap();
        assert!(cancelled["next_step"].is_null());
        assert_eq!(cancelled["next_action"]["kind"],"none");
        assert!(inspect(&mut c,&json!({"goal_id":"cancel-fixture","expected_revision":2,"delay_hours":24}),200).is_err());
    }
}

#[cfg(test)]
mod notice_tests{
    use super::*;
    #[test]
    fn notice_survives_restart_deduplicates_and_is_invalidated_by_lifecycle(){
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("notices.db");
        let now=1_800_000_000_000i64;
        let due=chrono::DateTime::from_timestamp_millis(now+3_600_000).unwrap().to_rfc3339();
        let notice_key;
        {
            let st=Store::open(&db).unwrap();
            let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid"]})).unwrap();
            let project=p["record_id"].as_str().unwrap();
            st.save_record("work",None,json!({"title":"fixture deadline","owner":"me","state":"open","project_id":project,"chat_jid":"123@lid","due_at":due})).unwrap();
            let mut c=st.0.lock().unwrap();
            create(&mut c,&json!({"goal_id":"notice-fixture","objective":"fixture","project_id":project}),now).unwrap();
            assert_eq!(scan_notices_tx(&mut c,now).unwrap(),1);
            assert_eq!(scan_notices_tx(&mut c,now+1).unwrap(),0);
            let r=get(&mut c,"notice-fixture").unwrap().unwrap();
            let v=view(&mut c,&r,now).unwrap();
            assert!(v["notice"]["acknowledged_ms"].is_null());
            notice_key=v["notice"]["key"].as_str().unwrap().to_owned();
            let a=json!({"goal_id":"notice-fixture","expected_revision":1,"notice_key":notice_key});
            assert!(acknowledge_notice(&mut c,&json!({"goal_id":"notice-fixture","expected_revision":1,"notice_key":"wrong"}),now).is_err());
            assert_eq!(acknowledge_notice(&mut c,&a,now+2).unwrap()["notice"]["acknowledged_ms"],now+2);
            assert_eq!(acknowledge_notice(&mut c,&a,now+3).unwrap()["notice"]["acknowledged_ms"],now+2);
        }
        let st=Store::open(&db).unwrap();
        let mut c=st.0.lock().unwrap();
        assert_eq!(scan_notices_tx(&mut c,now+4).unwrap(),0);
        let r=get(&mut c,"notice-fixture").unwrap().unwrap();
        assert_eq!(view(&mut c,&r,now+4).unwrap()["notice"]["acknowledged_ms"],now+2);
        assert_eq!(scan_notices_tx(&mut c,now+3_600_000).unwrap(),1);
        let v=view(&mut c,&r,now+3_600_000).unwrap();
        assert_ne!(v["notice"]["key"],notice_key);
        assert!(v["notice"]["acknowledged_ms"].is_null());
        let paused=mutate(&mut c,&json!({"goal_id":"notice-fixture","expected_revision":1,"operation":"pause"}),now+3_600_001).unwrap();
        assert!(paused["notice"].is_null());
        assert_eq!(scan_notices_tx(&mut c,now+3_600_002).unwrap(),1);
        assert_eq!(scan_notices_tx(&mut c,now+3_600_003).unwrap(),0);
    }
}

#[cfg(test)]
mod travel_tests{
    use super::*;
    #[test]
    fn manual_travel_is_bounded_and_revision_bound(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=1_800_000_000_000i64;
        let due=chrono::DateTime::from_timestamp_millis(now+60*60_000).unwrap().to_rfc3339();
        let mut c=st.0.lock().unwrap();
        let first=create(&mut c,&json!({"goal_id":"trip","objective":"Arrive"}),now).unwrap();
        assert!(first["travel"].is_null());
        let mut a=json!({"goal_id":"trip","expected_revision":1,"operation":"set_travel","travel":{"origin":" Home ","destination":"Office","min_minutes":20,"max_minutes":40,"arrive_by":due}});
        let updated=mutate(&mut c,&a,now).unwrap();
        assert_eq!(updated["travel"]["origin"],"Home");
        assert!(mutate(&mut c,&a,now).is_err());
        let before=get(&mut c,"trip").unwrap().unwrap().body;
        let x=inspect(&mut c,&json!({"goal_id":"trip","expected_revision":2,"delay_hours":0}),now).unwrap();
        assert_eq!(x["scenario"]["travel"]["risk"],"within_estimate");
        let x=inspect(&mut c,&json!({"goal_id":"trip","expected_revision":2,"delay_hours":1}),now).unwrap();
        assert_eq!(x["scenario"]["travel"]["risk"],"late_even_best_case");
        assert_eq!(get(&mut c,"trip").unwrap().unwrap().body,before);
        a["expected_revision"]=json!(2);a["travel"]["max_minutes"]=json!(10);
        assert!(mutate(&mut c,&a,now).is_err());
        assert_eq!(mutate(&mut c,&json!({"goal_id":"trip","expected_revision":2,"operation":"clear_travel"}),now).unwrap()["travel"],Value::Null);
    }
    #[test]
    fn terminal_goal_can_erase_locations_without_reopening(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut c=st.0.lock().unwrap();
        create(&mut c,&json!({"goal_id":"privacy-trip","objective":"fixture"}),100).unwrap();
        mutate(&mut c,&json!({"goal_id":"privacy-trip","expected_revision":1,"operation":"set_travel","travel":{"origin":"A","destination":"B","min_minutes":10,"max_minutes":30,"arrive_by":"1970-01-01T00:20:00Z"}}),200).unwrap();
        mutate(&mut c,&json!({"goal_id":"privacy-trip","expected_revision":2,"operation":"cancel"}),300).unwrap();
        let result=mutate(&mut c,&json!({"goal_id":"privacy-trip","expected_revision":3,"operation":"clear_travel"}),400).unwrap();
        assert_eq!(result["state"],"cancelled");assert!(result["travel"].is_null());
        assert!(mutate(&mut c,&json!({"goal_id":"privacy-trip","expected_revision":4,"operation":"resume"}),500).is_err());
    }
    #[test]
    fn old_goal_json_decodes_and_uncertainty_is_not_a_probability(){
        let g:Goal=serde_json::from_value(json!({"objective":"fixture","project_id":null,"source_fingerprint":"fixture","state":"active","steps":[],"created_ms":0})).unwrap();
        assert!(g.travel.is_none());
        let t=travel_input(&json!({"origin":"A","destination":"B","min_minutes":10,"max_minutes":30,"arrive_by":"1970-01-01T00:20:00Z"})).unwrap();
        assert_eq!(travel_scenario(&t,0).unwrap()["risk"],"uncertain");
        assert_eq!(travel_scenario(&t,0).unwrap()["live_traffic"],false);
        assert_eq!(travel_scenario(&t,0).unwrap()["external_disclosure"],false);
    }
}

#[cfg(test)]
mod dependency_tests{
    use super::*;
    fn step(id:&str,reviewed:bool)->Step{Step{id:id.into(),kind:StepKind::ReviewWork,title:id.into(),source_id:None,source_fingerprint:None,due_at:None,reviewed}}
    fn edge(step_id:&str,requires:&str)->Dependency{Dependency{step_id:step_id.into(),requires:requires.into()}}
    #[test]
    fn dependency_graph_rejects_cycles_duplicates_and_missing_steps(){
        let steps=vec![step("a",false),step("b",false),step("c",false)];
        assert!(validate_dependencies(&steps,&[edge("a","b"),edge("b","c")]).is_ok());
        assert!(validate_dependencies(&steps,&[edge("a","b"),edge("b","c"),edge("c","a")]).is_err());
        assert!(validate_dependencies(&steps,&[edge("a","a")]).is_err());
        assert!(validate_dependencies(&steps,&[edge("a","missing")]).is_err());
        assert!(validate_dependencies(&steps,&[edge("a","b"),edge("a","b")]).is_err());
    }
    #[test]
    fn next_action_respects_dependencies_and_invalidation_propagates(){
        let mut g=Goal{objective:"fixture".into(),project_id:None,source_fingerprint:"fixture".into(),state:State::Active,steps:vec![step("a",true),step("b",true),step("c",false)],created_ms:0,travel:None,dependencies:vec![edge("a","b"),edge("b","c")],effort_minutes:BTreeMap::new()};
        invalidate_blocked(&mut g);
        assert!(g.steps.iter().all(|s|!s.reviewed));
        assert_eq!(next_action(&g,true,0)["step_id"],"c");
        g.steps[2].reviewed=true;assert_eq!(next_action(&g,true,0)["step_id"],"b");
        g.steps[1].reviewed=true;assert_eq!(next_action(&g,true,0)["step_id"],"a");
    }
    #[test]
    fn dependency_is_revision_bound_and_blocks_out_of_order_review(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid"]})).unwrap();
        let id=p["record_id"].as_str().unwrap();
        for title in ["first","second"]{st.save_record("work",None,json!({"title":title,"owner":"me","state":"open","project_id":id,"chat_jid":"123@lid"})).unwrap();}
        let mut c=st.0.lock().unwrap();
        let g=create(&mut c,&json!({"goal_id":"graph","objective":"fixture","project_id":id}),100).unwrap();
        let first=g["steps"][0]["id"].as_str().unwrap();let second=g["steps"][1]["id"].as_str().unwrap();
        let a=json!({"goal_id":"graph","expected_revision":1,"operation":"set_dependencies","dependencies":[{"step_id":first,"requires":second}]});
        let v=mutate(&mut c,&a,200).unwrap();assert_eq!(v["next_step"],second);
        assert!(mutate(&mut c,&a,200).is_err());
        assert!(mutate(&mut c,&json!({"goal_id":"graph","expected_revision":2,"operation":"review_step","step_id":first}),300).is_err());
        let v=mutate(&mut c,&json!({"goal_id":"graph","expected_revision":2,"operation":"review_step","step_id":second}),300).unwrap();
        assert_eq!(v["next_step"],first);
    }
}

#[cfg(test)]
mod inherited_deadline_tests{
    use super::*;
    #[test]
    fn urgent_downstream_deadline_prioritizes_undated_prerequisite(){
        let now=1_800_000_000_000i64;
        let due=|hours:i64|chrono::DateTime::from_timestamp_millis(now+hours*3_600_000).unwrap().to_rfc3339();
        let mk=|id:&str,deadline:Option<String>|Step{id:id.into(),kind:StepKind::ReviewWork,title:id.into(),source_id:None,source_fingerprint:None,due_at:deadline,reviewed:false};
        let g=Goal{objective:"fixture".into(),project_id:None,source_fingerprint:"fixture".into(),state:State::Active,steps:vec![mk("independent",Some(due(48))),mk("urgent",Some(due(1))),mk("middle",None),mk("prerequisite",None)],created_ms:now,travel:None,dependencies:vec![Dependency{step_id:"urgent".into(),requires:"middle".into()},Dependency{step_id:"middle".into(),requires:"prerequisite".into()}],effort_minutes:BTreeMap::new()};
        let action=next_action(&g,true,now);
        assert_eq!(action["step_id"],"prerequisite");
        assert_eq!(action["urgency"],"due_within_24h");
        assert_eq!(action["deadline_inherited"],true);
        assert_eq!(action["deadline_step_id"],"urgent");
        assert!(action["due_at"].is_null());
        assert_eq!(next_action(&g,true,now+3_600_000)["urgency"],"overdue");
    }
}

#[cfg(test)]
mod goal_dispatch_tests{
    use super::*;
    #[test]
    fn exact_follow_up_claim_requires_grant_scope_and_never_retries(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=chrono::Utc::now().timestamp_millis();
        let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid","456@lid"]})).unwrap();
        let id=p["record_id"].as_str().unwrap();
        st.save_record("work",None,json!({"title":"fixture","owner":"them","state":"waiting","project_id":id,"chat_jid":"123@lid"})).unwrap();
        let g={let mut c=st.0.lock().unwrap();create(&mut c,&json!({"goal_id":"followup","objective":"fixture","project_id":id}),now).unwrap()};
        let mut a=json!({"goal_id":"followup","expected_revision":1,"step_id":g["next_step"],"recipient":"123@lid","message":"fixture follow-up","confirmed":true});
        {let mut c=st.0.lock().unwrap();assert!(claim_follow_up(&mut c,&a,now).is_err());}
        let p=st.policy("123@lid").unwrap();
        st.change_policy_checked("123@lid",&json!({"delegations":{"follow_up":true},"confirmed_by_user":true}),Some(&crate::assistant::hash(&p))).unwrap();
        let mut c=st.0.lock().unwrap();
        a["recipient"]=json!("456@lid");assert!(claim_follow_up(&mut c,&a,now).is_err());
        a["recipient"]=json!("123@lid");a["confirmed"]=json!(false);assert!(claim_follow_up(&mut c,&a,now).is_err());
        a["confirmed"]=json!(true);
        let request=claim_follow_up(&mut c,&a,now).unwrap();
        assert!(request.starts_with("goal-"));assert!(claim_follow_up(&mut c,&a,now).is_err());
        let r=receipts(&mut c,"followup").unwrap();
        assert_eq!(r[0]["state"],"unknown_no_retry");assert_eq!(r[0]["must_not_retry"],true);
        assert!(receipts(&mut c,"unrelated").unwrap().is_empty());
        drop(c);
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now).is_ok());
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now+60001).is_err());
        assert!(authorize_claimed_dispatch(&st,&request,"456@lid","fixture follow-up",now).is_err());
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","changed",now).is_err());
        assert!(authorize_claimed_dispatch(&st,"goal-unknown","123@lid","fixture follow-up",now).is_err());
        st.set_pause(true).unwrap();
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now).is_err());
        st.set_pause(false).unwrap();
        let p=st.policy("123@lid").unwrap();
        st.change_policy_checked("123@lid",&json!({"delegations":{"follow_up":false},"confirmed_by_user":true}),Some(&crate::assistant::hash(&p))).unwrap();
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now).is_err());
        let p=st.policy("123@lid").unwrap();
        st.change_policy_checked("123@lid",&json!({"delegations":{"follow_up":true},"confirmed_by_user":true}),Some(&crate::assistant::hash(&p))).unwrap();
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now).is_ok());
        {let mut c=st.0.lock().unwrap();mutate(&mut c,&json!({"goal_id":"followup","expected_revision":1,"operation":"cancel"}),now+1).unwrap();}
        assert!(authorize_claimed_dispatch(&st,&request,"123@lid","fixture follow-up",now+1).is_err());
    }
}

#[cfg(test)]
mod scheduled_follow_up_tests{
    use super::*;
    #[test]
    fn unavailable_recipients_do_not_starve_later_jobs_or_reopen_claims(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=1_800_000_000_000i64;
        {
            let mut c=st.0.lock().unwrap();
            create(&mut c,&json!({"goal_id":"valid","objective":"fixture"}),now).unwrap();
            for i in 0..10{
                sql_query("INSERT INTO v20_goal_followup_jobs(goal_id,step_id,goal_revision,recipient,message,not_before_ms,expires_ms,state) VALUES('valid',?,1,'123@lid','fixture',?,?,'queued')")
                    .bind::<Text,_>(format!("step-{i:02}")).bind::<BigInt,_>(now-1000).bind::<BigInt,_>(now+300_000).execute(&mut *c).unwrap();
            }
        }
        let first=due_jobs(&st,now).unwrap();
        assert_eq!(first.len(),8);
        {
            let mut c=st.0.lock().unwrap();
            for j in &first{assert_eq!(defer_verification(&mut c,j,now).unwrap(),1);}
        }
        let next=due_jobs(&st,now+1).unwrap();
        assert_eq!(next.len(),2);
        assert_eq!(next[0].step_id,"step-08");
        assert_eq!(due_jobs(&st,now+120_000).unwrap().len(),8);
        {
            let mut c=st.0.lock().unwrap();
            sql_query("UPDATE v20_goal_followup_jobs SET state='claimed',message='' WHERE step_id='step-00'").execute(&mut *c).unwrap();
            assert_eq!(defer_verification(&mut c,&first[0],now+1).unwrap(),0);
            sql_query("UPDATE v20_goal_followup_jobs SET message='changed' WHERE step_id='step-01'").execute(&mut *c).unwrap();
            assert_eq!(defer_verification(&mut c,&first[1],now+1).unwrap(),0);
        }
        let repair=guardian_repair(&st,now+2).unwrap();
        assert_eq!(repair["pruned_verification_backoff"],1);
        assert!(due_jobs(&st,now+120_000).unwrap().iter().all(|j|j.step_id!="step-00"));
    }
    #[test]
    fn scheduled_claim_is_due_revision_bound_and_erases_text(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=chrono::Utc::now().timestamp_millis();
        let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid"]})).unwrap();
        let id=p["record_id"].as_str().unwrap();
        st.save_record("work",None,json!({"title":"fixture","owner":"them","state":"waiting","project_id":id,"chat_jid":"123@lid"})).unwrap();
        let policy=st.policy("123@lid").unwrap();
        st.change_policy_checked("123@lid",&json!({"delegations":{"follow_up":true},"confirmed_by_user":true}),Some(&crate::assistant::hash(&policy))).unwrap();
        let mut c=st.0.lock().unwrap();
        let g=create(&mut c,&json!({"goal_id":"scheduled","objective":"fixture","project_id":id}),now).unwrap();
        let a=json!({"goal_id":"scheduled","expected_revision":1,"step_id":g["next_step"],"recipient":"123@lid","message":"fixture scheduled text","confirmed":true,"not_before_ms":now+60_000,"expires_ms":now+120_000});
        let v=schedule_follow_up(&mut c,&a,now).unwrap();
        assert_eq!(v["follow_up_jobs"][0]["state"],"queued");
        assert!(!v.to_string().contains("fixture scheduled text"));
        assert!(schedule_follow_up(&mut c,&a,now).is_err());
        drop(c);
        assert!(due_jobs(&st,now).unwrap().is_empty());
        let j=due_jobs(&st,now+60_000).unwrap().pop().unwrap();
        let mut c=st.0.lock().unwrap();
        assert!(claim_scheduled(&mut c,&j,now+59_999).unwrap().is_none());
        let claim=claim_scheduled(&mut c,&j,now+60_000).unwrap().unwrap();
        assert!(claim.starts_with("goal-"));
        assert!(claim_scheduled(&mut c,&j,now+60_000).unwrap().is_none());
        let row=sql_query(format!("SELECT {JOB_FIELDS} FROM v20_goal_followup_jobs WHERE goal_id='scheduled'")).get_result::<FollowUpJob>(&mut *c).unwrap();
        assert_eq!(row.state,"claimed");assert!(row.message.is_empty());
        drop(c);
        assert!(authorize_claimed_dispatch(&st,&claim,"123@lid","fixture scheduled text",now+60_000).is_ok());
        assert!(authorize_claimed_dispatch(&st,&claim,"123@lid","fixture scheduled text",now+120_000).is_err());
        {let mut c=st.0.lock().unwrap();mutate(&mut c,&json!({"goal_id":"scheduled","expected_revision":1,"operation":"pause"}),now+60_001).unwrap();}
        assert!(authorize_claimed_dispatch(&st,&claim,"123@lid","fixture scheduled text",now+60_001).is_err());
    }
}

#[cfg(test)]mod guardian_repair_tests{
    use super::*;
    #[test]fn repair_is_idempotent_and_never_reopens_claims(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let now=1_800_000_000_000i64;
        {let mut c=st.0.lock().unwrap();
        create(&mut c,&json!({"goal_id":"valid","objective":"fixture"}),now).unwrap();
        for (goal,step,revision,expires,state) in [("valid","expired",1,now,"queued"),("valid","stale",2,now+60000,"queued"),("valid","future",1,now+60000,"queued"),("missing","orphan",1,now+60000,"queued"),("valid","claimed",1,now+60000,"claimed")]{
            sql_query("INSERT INTO v20_goal_followup_jobs(goal_id,step_id,goal_revision,recipient,message,not_before_ms,expires_ms,state) VALUES(?,?,?,'123@lid','fixture',?,?,?)").bind::<Text,_>(goal).bind::<Text,_>(step).bind::<BigInt,_>(revision).bind::<BigInt,_>(now-1000).bind::<BigInt,_>(expires).bind::<Text,_>(state).execute(&mut *c).unwrap();
        }}
        let r=guardian_repair(&st,now).unwrap();
        assert_eq!(r["expired"],1);assert_eq!(r["cancelled_stale_revision"],2);assert_eq!(r["scrubbed_terminal_payloads"],1);
        assert_eq!(guardian_repair(&st,now).unwrap()["expired"],0);
        let journal=crate::guardian::journal_status(&st).unwrap();assert_eq!(journal["recent_repairs"].as_array().unwrap().len(),1);assert_eq!(journal["recent_repairs"][0]["affected"],4);
        let mut c=st.0.lock().unwrap();
        let rows=sql_query(format!("SELECT {JOB_FIELDS} FROM v20_goal_followup_jobs ORDER BY step_id")).load::<FollowUpJob>(&mut *c).unwrap();
        assert!(rows.iter().any(|r|r.step_id=="claimed"&&r.state=="claimed"&&r.message.is_empty()));
        assert!(rows.iter().any(|r|r.step_id=="future"&&r.state=="queued"&&r.message=="fixture"));
    }
}

#[cfg(test)]mod calendar_planning_tests{use super::*;
 #[test]fn slots_avoid_conflicts_and_invalid_evidence(){
 let t=chrono::DateTime::parse_from_rfc3339("2027-01-05T08:00:00+01:00").unwrap().timestamp_millis();
 let busy=json!([{"start":"2027-01-05T08:00:00+01:00","end":"2027-01-05T09:00:00+01:00"}]);
 let slots=calendar_candidates(&busy,t,t+3*3600000,30).unwrap();
 assert_eq!(slots[0]["start_ms"],t+3600000);assert_eq!(slots.len(),4);
 assert!(calendar_candidates(&Value::Null,t,t+3600000,30).is_err());
 assert!(calendar_candidates(&busy,t,t+3600000,0).is_err());
 }}

#[cfg(test)]mod effort_prediction_tests{use super::*;
 #[test]fn effort_path_detects_lateness_and_missing_estimates(){
 let now=1_800_000_000_000i64;let due=chrono::DateTime::from_timestamp_millis(now+60*60000).unwrap().to_rfc3339();
 let mut g=Goal{objective:"fixture".into(),project_id:None,source_fingerprint:"fixture".into(),state:State::Active,steps:vec![Step{id:"a".into(),kind:StepKind::Clarify,title:"a".into(),source_id:None,source_fingerprint:None,due_at:None,reviewed:false},Step{id:"b".into(),kind:StepKind::DeadlineReview,title:"b".into(),source_id:None,source_fingerprint:None,due_at:Some(due),reviewed:false}],created_ms:now,travel:None,dependencies:vec![Dependency{step_id:"b".into(),requires:"a".into()}],effort_minutes:BTreeMap::from([("a".into(),40),("b".into(),30)])};
 let v=effort_forecast(&g,now);assert_eq!(v["critical_path_minutes"],70);assert_eq!(v["deadline_risks"][0]["risk"],"late_even_best_case");g.effort_minutes.remove("a");let v=effort_forecast(&g,now);assert!(v["critical_path_minutes"].is_null());assert_eq!(v["unresolved_paths"],2);
 }}

#[cfg(test)]mod disclosure_tests{use super::*;
 #[test]fn recipient_projection_is_exact_and_revocable(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":["123@lid","456@lid"]})).unwrap();
 let id=p["record_id"].as_str().unwrap();
 st.save_record("work",None,json!({"title":"linked topic","owner":"me","state":"open","project_id":id,"chat_jid":"123@lid"})).unwrap();
 let mut c=st.0.lock().unwrap();let now=1_800_000_000_000i64;
 let g=create(&mut c,&json!({"goal_id":"fixture","objective":"coordinate","project_id":id}),now).unwrap();
 let mut a=json!({"goal_id":"fixture","expected_revision":1,"step_id":g["steps"][0]["id"],"recipient":"456@lid","expires_ms":now+60000});
 assert!(disclosure_preview(&mut c,&a,now).is_err());
 let v=grant_disclosure(&mut c,&a,now).unwrap();assert_eq!(v["projection"]["title"],"linked topic");assert_eq!(v["external_disclosure"],false);
 a["confirmed"]=json!(true);a["message"]=v["message"].clone();let (request,text)=claim_share(&mut c,&a,now).unwrap();assert!(authorize_share(&mut c,&request,"456@lid",&text,now).is_ok());assert!(authorize_share(&mut c,&request,"123@lid",&text,now).is_err());assert!(claim_share(&mut c,&a,now).is_err());
 a["recipient"]=json!("789@lid");assert!(grant_disclosure(&mut c,&a,now).is_err());
 a["recipient"]=json!("456@lid");assert!(disclosure_preview(&mut c,&a,now+60000).is_err());revoke_disclosure(&mut c,&a).unwrap();assert!(disclosure_preview(&mut c,&a,now).is_err());assert!(authorize_share(&mut c,&request,"456@lid",&text,now).is_err());
 }}

#[cfg(test)]mod group_followup_tests{use super::*;
 #[test]fn group_permission_requires_fresh_membership_and_collaborative_mode(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let now=1_800_000_000_000i64;
  let mut c=st.0.lock().unwrap();
  sql_query("INSERT INTO group_directory(jid,subject) VALUES('123@g.us','fixture')").execute(&mut *c).unwrap();
  sql_query("INSERT INTO group_directory_state(id,last_success_ms) VALUES(1,?)").bind::<BigInt,_>(now).execute(&mut *c).unwrap();
  assert!(group_directory_current(&mut c,"123@g.us",now).unwrap());
  assert!(!group_directory_current(&mut c,"123@g.us",now+900001).unwrap());
  assert!(!followup_permission(&mut c,"123@g.us",now).unwrap());
 }}

#[cfg(test)]mod receipt_production_tests{use super::*;
 #[test]fn accepted_is_not_delivered_and_review_never_enables_retry(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 let mut c=st.0.lock().unwrap();let now=1_800_000_000_000i64;
 create(&mut c,&json!({"goal_id":"fixture","objective":"fixture"}),now).unwrap();
 sql_query("INSERT INTO v20_goal_dispatch(goal_id,step_id,request_id,recipient,claimed_ms) VALUES('fixture','step','goal-fixture-dispatch','123@lid',?)").bind::<BigInt,_>(now-120000).execute(&mut *c).unwrap();
 let a=json!({"goal_id":"fixture","expected_revision":1,"request_id":"goal-fixture-dispatch"});
 assert_eq!(receipts(&mut c,"fixture").unwrap()[0]["delivery_verified"],false);
 assert_eq!(repair_followup_rows(&mut c,now).unwrap()["unknown_followup_claims"],1);
 acknowledge_dispatch(&mut c,&a,now).unwrap();
 assert_eq!(repair_followup_rows(&mut c,now).unwrap()["unknown_followup_claims"],0);
 let v=receipts(&mut c,"fixture").unwrap();assert_eq!(v[0]["owner_reviewed"],true);assert_eq!(v[0]["must_not_retry"],true);assert_eq!(v[0]["delivery_verified"],false);
 }}

#[cfg(test)]mod planner_index_tests{use super::*;
 #[test]fn indexed_plan_preserves_invalid_payload_fail_closed(){
   let st=Store::open(std::path::Path::new(":memory:")).unwrap();
   let mut c=st.0.lock().unwrap();
   #[derive(QueryableByName)]struct Explain{#[diesel(sql_type=Text)]detail:String}
   let q="EXPLAIN QUERY PLAN SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.project_id')=? AND json_extract(payload,'$.state') IN ('open','waiting','snoozed','proposed') ORDER BY id LIMIT 65";
   let rows=sql_query(q).bind::<Text,_>("fixture").load::<Explain>(&mut *c).unwrap();
   assert!(rows.iter().any(|r|r.detail.contains("v20_work_project_active")));
   sql_query("INSERT INTO records(kind,id,chat,payload,updated_ms) VALUES('work','bad','','invalid json',0)").execute(&mut *c).unwrap();
   assert_eq!(sql_query("SELECT COUNT(*) AS n FROM records INDEXED BY v20_invalid_work WHERE kind='work' AND NOT json_valid(payload)").get_result::<Count>(&mut *c).unwrap().n,1);
 }
}

#[cfg(test)]mod receipt_scope_tests{use super::*;#[test]fn one_group_receipt_is_not_group_delivery(){let r=receipt_value(GoalReceipt{step_id:"s".into(),request_id:"goal-test".into(),recipient:"123@g.us".into(),state:"accepted".into(),remote_id:"m".into(),receipt_stage:2,reviewed:0});assert_eq!(r["delivery_verified"],false);assert_eq!(r["group_member_delivery_observed"],true);}}

#[cfg(test)]mod v20_alternative_tests{use super::*;
#[test]fn serial_schedules_respect_prerequisites_and_missing_effort(){
 let mk=|id:&str|Step{id:id.into(),kind:StepKind::Clarify,title:id.into(),source_id:None,source_fingerprint:None,due_at:None,reviewed:false};
 let g=Goal{objective:"fixture".into(),project_id:None,source_fingerprint:"fixture".into(),state:State::Active,steps:vec![mk("a"),mk("b"),mk("c")],created_ms:0,travel:None,dependencies:vec![Dependency{step_id:"b".into(),requires:"a".into()}],effort_minutes:BTreeMap::from([("a".into(),60),("b".into(),5)])};
 for shortest in [true,false]{let v=serial_scenario(&g,0,shortest);assert_eq!(v["steps"][0]["step_id"],"a");assert_eq!(v["steps"][1]["step_id"],"b");assert_eq!(v["unscheduled"],1);assert_eq!(v["finish_ms"],3900000);}
}
}

#[cfg(test)]mod travel_evidence_tests{use super::*;#[test]fn route_observations_are_exact_bounded_and_need_three_samples(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let mut c=st.0.lock().unwrap();let now=1800000000000;let t=Travel{origin:"A".into(),destination:"B".into(),min_minutes:10,max_minutes:40,arrive_by:"2027-01-01T10:00:00Z".into()};for (i,m) in [20,30,40].into_iter().enumerate(){sql_query("INSERT INTO v20_travel_observations(goal_id,route_hash,minutes,observed_ms) VALUES(?,?,?,?)").bind::<Text,_>(i.to_string()).bind::<Text,_>(route_hash(&t)).bind::<BigInt,_>(m).bind::<BigInt,_>(now).execute(&mut *c).unwrap();}assert_eq!(travel_history(&mut c,&t,now).unwrap()["median_minutes"],30);let mut reverse=t.clone();std::mem::swap(&mut reverse.origin,&mut reverse.destination);assert_eq!(travel_history(&mut c,&reverse,now).unwrap()["samples"],0);}}

#[cfg(test)]mod local_execution_tests{use super::*;#[test]fn owner_work_execution_changes_source_and_preserves_atomicity(){
 let st=Store::open(std::path::Path::new(":memory:")).unwrap();let now=chrono::Utc::now().timestamp_millis();
 let p=st.save_record("project",None,json!({"name":"fixture","chat_jids":[]})).unwrap();let project=p["record_id"].as_str().unwrap();
 let work=st.save_record("work",None,json!({"title":"fixture","owner":"me","state":"open","project_id":project})).unwrap();let source=work["record_id"].as_str().unwrap();
 let mut c=st.0.lock().unwrap();let v=create(&mut c,&json!({"goal_id":"local-exec","objective":"fixture","project_id":project}),now).unwrap();
 let step=v["executable_work"][0].as_str().unwrap();
 let a=json!({"goal_id":"local-exec","expected_revision":1,"operation":"execute_work_batch","step_ids":[step,"missing"]});
 assert!(c.transaction::<_,anyhow::Error,_>(|c|mutate(c,&a,now)).is_err());
 let row=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(source).get_result::<Record>(&mut *c).unwrap();assert_eq!(record_value(&row).unwrap()["data"]["state"],"open");
 let a=json!({"goal_id":"local-exec","expected_revision":1,"operation":"execute_work_batch","step_ids":[step]});
 assert!(c.transaction::<_,anyhow::Error,_>(|c|mutate(c,&a,now)).is_ok());
 let row=sql_query("SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND id=?").bind::<Text,_>(source).get_result::<Record>(&mut *c).unwrap();assert_eq!(record_value(&row).unwrap()["data"]["state"],"done");
}}
