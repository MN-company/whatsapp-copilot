"""Bounded context selection with explicit evidence, never inferred answers."""
def pending_questions(messages,receipts=()):
 answered={r.get('reply_to') for r in receipts if r.get('status')=='sent'}
 last_own=max((i for i,m in enumerate(messages) if m.get('is_from_me')),default=-1)
 result=[]
 for i,m in enumerate(messages):
  if m.get('is_from_me') or m.get('id') in answered:continue
  text=str(m.get('content') or '')
  if '?' not in text:continue
  result.append(dict(message_id=m['id'],text=text[:1200],timestamp=m.get('timestamp'),state='awaiting_reply' if i>last_own else 'needs_review',evidence='No later outgoing message in this snapshot' if i>last_own else 'A later outgoing message exists; semantic resolution is unknown'))
 return result[-10:]
