"""Identity views reuse authoritative PN/LID mapping; never merge on name similarity."""
import hashlib
import aliasdb

def lookup(w,query):
    found=w.resolve_contact(query)
    entries=[]
    for contact in found['matches']:
        jid=w.canon(contact['chat_jid'])
        entries.append({'identity_id':hashlib.sha256(jid.encode()).hexdigest()[:24],
                        'canonical_chat_jid':jid,'jid_aliases':aliasdb.chat_aliases(jid,w.messages),
                        'name':contact.get('name'),'names':list(dict.fromkeys([n for n in [contact.get('name'),*contact.get('whatsapp_names',[]),*contact.get('aliases',[])] if n])),
                        'identity_source':'authoritative WhatsApp PN/LID map; synchronized or user-confirmed names'})
    return {'identities':entries,'ambiguous':found['ambiguous'],'suggestions':found.get('suggestions',[]),
            'rule':'Names never authorize a merge; ambiguous matches require user selection.'}
