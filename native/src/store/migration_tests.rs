//! Qualification on an isolated disk database. Never opens production data.
use super::*;
#[test]
fn legacy_schema_migration_preserves_policy_messages_and_no_retry(){
    let root=std::env::temp_dir().join(format!("wacopilot-v14-migration-{}",format!("{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    std::fs::create_dir_all(&root).unwrap();
    let path=root.join("fixture.sqlite");
    {
        let mut c=SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        sql_query("CREATE TABLE messages(chat TEXT NOT NULL,id TEXT NOT NULL,sender TEXT NOT NULL,timestamp TEXT NOT NULL,own INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(chat,id))").execute(&mut c).unwrap();
        sql_query("CREATE TABLE conversation_policies(chat TEXT PRIMARY KEY,payload TEXT NOT NULL)").execute(&mut c).unwrap();
        sql_query("CREATE TABLE dispatch(request_id TEXT PRIMARY KEY,state TEXT NOT NULL,remote_id TEXT NOT NULL DEFAULT '')").execute(&mut c).unwrap();
        sql_query("INSERT INTO messages VALUES('111@lid','old','111@lid','1796300000000',0,'fixture')").execute(&mut c).unwrap();
        let p=json!({"mode":"on_request","paused":true,"confirmed_by_user":false,"scope":""});
        sql_query("INSERT INTO conversation_policies VALUES('111@lid',?)").bind::<Text,_>(p.to_string()).execute(&mut c).unwrap();
        sql_query("INSERT INTO dispatch VALUES('old-request','dispatching','')").execute(&mut c).unwrap();
    }
    for _ in 0..2{
        let st=Store::open(&path).unwrap();
        assert_eq!(st.counts().unwrap(),(1,1));
        assert_eq!(st.policy("111@lid").unwrap()["paused"],true);
        assert_eq!(st.policy("111@lid").unwrap()["mode"],"on_request");
        assert_eq!(st.activity_batch(&["111@lid".to_string()],1796300001000).unwrap()["111@lid"].total,1);
        assert!(!st.claim("old-request").unwrap());
    }
    std::fs::remove_dir_all(root).unwrap();
}
