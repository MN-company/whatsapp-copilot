"""Owner-facing MCP catalog and compatibility aliases. Not used by Gemini."""
HIDDEN_ALIASES=frozenset({"get_chat","list_chats","list_messages","get_message_context","get_direct_chat_by_contact","search_contacts","extended_search_contacts","extended_download_media","media_transcribe"})
LEGACY_READS=frozenset({"get_chat","list_chats","list_messages","get_message_context","get_direct_chat_by_contact","search_contacts","get_contact_chats","get_last_interaction","extended_search_contacts","extended_download_media"})
OWNER_WORKSPACE=frozenset({"media_search","action_history","receive_status","copilot_runtime","backup_status","outbound_status","set_outbound_pause","icloud_calendar_discover","icloud_calendar_probe","icloud_calendar_status","google_calendar_status","google_calendar_connect","google_calendar_disconnect","copilot_records","copilot_save","copilot_forget","memory_retrieve","memory_history","knowledge_neighbors","project_context","copilot_activity","meeting_export","prepare_send","prepare_reply","send_draft","draft_status","cancel_draft","upload_attachment","conversation_context","assistant_guide","assistant_inbox","set_conversation_task","refresh_read_state","document_extract","stage_document"})
def available(name, extended_names):
    return name in LEGACY_READS or name in OWNER_WORKSPACE or name in extended_names
def advertise(entries, essential):
    hidden=HIDDEN_ALIASES if essential else HIDDEN_ALIASES-{"media_transcribe"}
    return [t for t in entries if t["name"] not in hidden]
def normalize(name,args):
    a=dict(args)
    if name=="extended_download_media":name="download_media"
    if name=="get_message_context" and "chat_jid" in a:a["jid"]=a.pop("chat_jid")
    return name,a
