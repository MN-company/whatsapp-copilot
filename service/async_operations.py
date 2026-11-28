"""Adapters for queued MCP work. No WhatsApp transport or credentials in model code."""
import asyncio,hashlib,json,time
from jsonschema import validate
from service import async_jobs,semantic

def enqueue(app,arguments,catalog=None):
    items=arguments['items'];prepared=[];catalog={t['name']:t for t in (catalog if catalog is not None else asyncio.run(app.tools()))}
    if not isinstance(items,list) or not 1<=len(items)<=25:raise ValueError('Use 1-25 jobs')
    for item in items:
        if not isinstance(item,dict) or set(item)!={'operation','arguments'}:raise ValueError('Each item requires operation and arguments')
        name=item['operation'];a=dict(item['arguments'])
        if name not in async_jobs.PUBLIC_OPERATIONS:raise ValueError('Operation is not supported asynchronously')
        if name=='generate_reply':
            validate(a,{'type':'object','properties':{'chat_jid':{'type':'string'},'instructions':{'type':'string','minLength':1,'maxLength':4000}},'required':['chat_jid','instructions'],'additionalProperties':False})
        else:validate(a,catalog[name]['inputSchema'])
        w=app.copilot()
        if 'recipient' in a or name=='identity_lookup':
            found=w.resolve_contact(a.get('recipient',a.get('query')))
            if found['ambiguous']:raise ValueError('Recipient is ambiguous or not found; resolve identity before submitting any jobs')
            jid=w.canon(found['matches'][0]['chat_jid'])
            if 'recipient' in a:a['recipient']=jid
        else:jid=w.canon(a['chat_jid']);a['chat_jid']=jid
        prepared.append({'operation':name,'arguments':a,'chat_jid':jid})
    return async_jobs.enqueue(app.STATE,arguments['request_id'],prepared,arguments.get('ttl_s',900))

def handler(app,name,args,ctx):
    if ctx.cancelled():raise InterruptedError()
    if name=='policy_analysis':
        import engine
        w=app.copilot();policy=w.get('policy',args['policy_id'])
        if not policy or policy.get('updated_at')!=args['policy_version']:return {'status':'cancelled_policy_changed'}
        def send(payload):
            ctx.dispatch()
            return app.send_reply(payload)
        return engine.analyze_contact(w,policy,send,cancelled=ctx.cancelled)
    if name=='generate_reply':
        import engine
        context=app.assistant.conversation_context(app.copilot().canon(args['chat_jid']),30)
        previous=json.loads(ctx.job.get('checkpoint') or '{}')
        ctx.checkpoint('context_ready',{'fingerprint':context['context_fingerprint'],'context':context})
        w=app.copilot();jid=w.canon(args['chat_jid'])
        facts=[m for m in w.records('memory',jid=jid,limit=100) if m.get('shareable') and jid in m.get('allowed_chat_jids',[])]
        answer=previous['answer'] if previous.get('answer') and previous.get('fingerprint')==context['context_fingerprint'] else engine.local_model({'policy':{'mode':'draft','scope':args['instructions']},'allowed_facts':facts,'context':context})
        ctx.checkpoint('generated',{'answer':answer,'fingerprint':context['context_fingerprint']})
        if ctx.cancelled():raise InterruptedError()
        fresh=app.assistant.conversation_context(jid,30)
        if fresh['context_fingerprint']!=context['context_fingerprint']:return {'status':'stale','sent':False,'reason':'Conversation changed while generating; request fresh context'}
        return {'status':'proposal','sent':False,'proposal':answer,'chat_jid':jid,'reply_to':context['suggested_reply_to'],'context_fingerprint':context['context_fingerprint']}
    ctx.checkpoint('executing',{'operation':name})
    response=asyncio.run(app.dispatch({'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}}))
    result=response['result']
    if result.get('isError'):raise ValueError('Queued operation failed: '+next((c.get('text','') for c in result.get('content',[]) if c['type']=='text'),'Unknown error')[:180])
    return json.loads(next(c['text'] for c in result['content'] if c['type']=='text'))

def schedule_policies(w,policies):
    for policy in policies:
        if policy.get('paused') or policy.get('mode')=='on_request':continue
        with w.db() as c:
            last=c.execute('SELECT message_id,is_from_me FROM events WHERE jid=? ORDER BY julianday(at) DESC,seq DESC LIMIT 1',(policy['chat_jid'],)).fetchone()
        if not last or last['is_from_me']:continue
        key='policy_'+hashlib.sha256((policy['id']+last['message_id']+policy.get('updated_at','')).encode()).hexdigest()[:48]
        async_jobs.enqueue(w.root,key,[{'operation':'policy_analysis','chat_jid':w.canon(policy['chat_jid']),
                            'arguments':{'policy_id':policy['id'],'policy_version':policy.get('updated_at')}}],ttl_s=900,internal=True)
