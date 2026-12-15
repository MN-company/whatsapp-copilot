//! Owner-facing intent contract. A resolved recipient never confers authority to act.
use axum::http::StatusCode;
use serde_json::{Value,json};
pub fn contract()->Value{json!({
 "version":14,
 "intents":{
   "identify":{"tools":["resolve_contact"],"writes":false,"example":"Chi è Filo?"},
   "read":{"tools":["reply_context","conversation_context","extended_get_contact_context"],"writes":false,"example":"Cosa mi ha scritto Filo?"},
   "draft":{"tools":["gemini_draft_reply","prepare_reply","prepare_send"],"external_writes":false,"example":"Cosa risponderesti a Filo?"},
   "send_once":{"tools":["extended_send_message","send_reply","send_draft","extended_send_file","extended_send_audio_message"],"requires":"explicit single-send instruction, exact recipient and message"},
   "call_once":{"tools":["start_call"],"requires":"explicit single-call instruction, exact recipient and objective"},
   "correct_identity":{"tools":["copilot_save"],"kind":"contact","requires":"explicit identity correction","changes_automation":false},
   "configure_automation":{"tools":["update_conversation_settings"],"requires":"explicit instruction to configure exact contact automation; read current revision first","not_inferred_from":["contact correction","one-off send","why no reply","draft request"]}
 },
 "caller_is_not_owner":true,"recipient_ranking_is_not_authorization":true,"unknown_dispatch_never_retry":true
})}
pub fn public_error(e:&str)->(StatusCode,&'static str,&'static str,&'static str){
    match e{
        "model_selection_invalid"|"model_fallback_same"=>(StatusCode::UNPROCESSABLE_ENTITY,"model_selection_invalid","Selezione dei modelli non valida.","Scegli un modello compatibile e un fallback differente."),
        "group memory permission required"=>(StatusCode::FORBIDDEN,"group_memory_permission","La memoria può essere confermata privatamente; il gruppo non è autorizzato all’uso automatico.","Abilita esplicitamente l’apprendimento della memoria nelle impostazioni del gruppo."),
        "group memory exact scope required"=>(StatusCode::FORBIDDEN,"group_memory_scope","La memoria del gruppo può essere usata soltanto nel gruppo di origine.","Conferma la memoria senza estenderne la condivisione."),
        "source must exist in exact chat"|"unknown source message"=>(StatusCode::CONFLICT,"memory_source_missing","La fonte originale della memoria non è più disponibile.","Ricarica la cronologia della conversazione prima di autorizzarne l’uso."),
        "provider_route_unqualified"=>(StatusCode::UNPROCESSABLE_ENTITY,"provider_route_unqualified","Nessun modello qualificato compatibile con il budget corrente.","Esegui i test dei modelli, verifica la chiave e i massimali."),
        "free_model_revision_conflict"|"price_revision_conflict"=>(StatusCode::CONFLICT,"settings_revision_conflict","Le impostazioni sono cambiate.","Ricarica la configurazione prima di salvare."),
        "memory_revision_conflict"=>(StatusCode::CONFLICT,"memory_conflict","La memoria è cambiata.","Ricarica la memoria prima di modificare le autorizzazioni."),
        "policy_revision_conflict"=>(StatusCode::CONFLICT,"policy_conflict","Le impostazioni sono cambiate.","Ricarica la scheda prima di salvare."),
        "explicit owner confirmation required"|"explicit confirmation required"|"explicit execution confirmation required"=>(StatusCode::FORBIDDEN,"approval_required","Serve una conferma specifica del proprietario.","Verifica i dati e autorizza soltanto questa azione."),
        "scope required"|"missing scope"=>(StatusCode::UNPROCESSABLE_ENTITY,"scope_required","Manca l'ambito delle risposte.","Indica cosa può fare Bea per questa chat."),
        "stale message"|"message is no longer the active reply target"|"stale reaction"|"context changed"=>(StatusCode::CONFLICT,"context_changed","La conversazione è cambiata.","Rileggi gli ultimi messaggi."),
        "not connected"|"WhatsApp writes unavailable"=>(StatusCode::SERVICE_UNAVAILABLE,"whatsapp_unavailable","WhatsApp non è disponibile per questa operazione.","Controlla la connessione e l'esito prima di riprovare."),
        "writes paused"|"write gate closed"=>(StatusCode::FORBIDDEN,"writes_paused","Le azioni in uscita sono sospese.","Verifica la pausa generale."),
        "calendar busy"=>(StatusCode::CONFLICT,"calendar_busy","Il calendario non risulta libero.","Scegli un altro orario."),
        "calendar writes not enabled"|"native calendar writes disabled"=>(StatusCode::FORBIDDEN,"calendar_read_only","La scrittura sul calendario non è abilitata.","Verifica i permessi di iCloud."),
        "contact not verified by WhatsApp"|"recipient not verified"=>(StatusCode::CONFLICT,"identity_unverified","L'identità WhatsApp non è verificata.","Risolvi il destinatario prima di procedere."),
        "Bark not configured"|"Bark key missing in server configuration"=>(StatusCode::UNPROCESSABLE_ENTITY,"bark_unconfigured","Bark non è configurato.","Controlla le credenziali nell'integrazione."),
        "contacts disabled"|"iCloud contacts not enabled"=>(StatusCode::FORBIDDEN,"contacts_disabled","La sincronizzazione rubrica è disattivata.","Attivala esplicitamente nelle integrazioni."),
        "provider error"|"Gemini not configured"|"Gemini drafts disabled"=>(StatusCode::SERVICE_UNAVAILABLE,"gemini_unavailable","Gemini non è disponibile per questa funzione.","Controlla la diagnostica Gemini."),
        _=>(StatusCode::UNPROCESSABLE_ENTITY,"operation_unavailable","Operazione non completata o parametri non validi.","Per un'azione in uscita verifica l'esito prima di riprovare.")
    }
}
#[cfg(test)]mod tests{use super::*;#[test]fn no_secret_leaks_and_intent_boundary(){let (_,code,msg,_)=public_error("provider secret 123");assert_eq!(code,"operation_unavailable");assert!(!msg.contains("123"));assert_eq!(contract()["intents"]["correct_identity"]["changes_automation"],false);}}
