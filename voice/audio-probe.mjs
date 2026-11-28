// Real Gemini Live audio-input probe using two offline synthetic speech fixtures.
// No phone connection, real contacts, recordings or transcripts.
import { readFileSync } from 'node:fs';
import { VAD_CONFIG } from './dialogue.mjs';
import { TurnInput } from './turn-input.mjs';
const delay=ms=>new Promise(r=>setTimeout(r,ms));
function wav(path){
  const b=readFileSync(path);let fmt,data;
  for(let i=12;i+8<=b.length;){const name=b.toString('ascii',i,i+4),size=b.readUInt32LE(i+4);if(i+8+size>b.length)throw Error('wav');if(name==='fmt ')fmt=b.subarray(i+8,i+8+size);if(name==='data')data=b.subarray(i+8,i+8+size);i+=8+size+(size&1)}
  if(!fmt||!data||fmt.readUInt16LE(0)!==1||fmt.readUInt16LE(2)!==1||fmt.readUInt16LE(14)!==16)throw Error('wav format');
  const rate=fmt.readUInt32LE(4),n=data.length/2,output=Buffer.alloc(Math.ceil(n*16000/rate)*2);
  for(let i=0;i<output.length/2;i++){const j=i*rate/16000,k=Math.min(n-1,Math.floor(j)),l=Math.min(n-1,k+1);output.writeInt16LE(Math.round(data.readInt16LE(2*k)*(1-(j-k))+data.readInt16LE(2*l)*(j-k)),i*2)}
  // Strip long trailing silence; append a consistent 640ms silence in realtime.
  let end=output.length;
  while(end>1280){let loud=false;for(let i=end-1280;i<end;i+=2)if(Math.abs(output.readInt16LE(i))>300){loud=true;break}if(loud)break;end-=1280}
  return output.subarray(0,end);
}
export async function probeDialogue(WebSocket,key,model){
  let ws,current=null,ready=false,failed=false,closed=false,input;
  const turns=[];
  let setupAt=0;const start=performance.now();
  const result={ok:false,setup:false,turns,reason:'setup_failed'};
  const send=data=>{if(ws.readyState!==WebSocket.OPEN)throw Error('closed');ws.send(JSON.stringify(data))};
  const until=async (fn,limit)=>{const end=performance.now()+limit;while(!fn()&&!failed&&!closed&&performance.now()<end){input?.tick();await delay(20);}return fn()};
  try{
    input=new TurnInput({send,metric:phase=>{if(current&&phase==='audio_turn_fallback')current.fallback=true;}});
    ws=new WebSocket('wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent',{headers:{'x-goog-api-key':key},maxPayload:1024*1024,handshakeTimeout:8000});
    ws.on('error',()=>{failed=true});ws.on('close',()=>{closed=true});
    ws.on('unexpected-response',(_,r)=>{r.resume();failed=true});
    ws.on('open',()=>send({setup:{model:'models/'+model,generationConfig:{responseModalities:['AUDIO']},realtimeInputConfig:VAD_CONFIG,inputAudioTranscription:{},systemInstruction:{parts:[{text:'Rispondi subito in italiano, con una sola parola a ciascuna domanda vocale. Questo è un test sintetico; non usare strumenti.'}]}}}));
    ws.on('message',raw=>{
      try{
        const m=JSON.parse(raw.toString());
        if(m.setupComplete!==undefined){ready=true;setupAt=performance.now();return}
        if(m.goAway){failed=true;return}
        if(!current)return;
        const sc=m.serverContent||{};
        if(sc.inputTranscription?.text){current.transcription=true;input.heard();}
        for(const p of sc.modelTurn?.parts||[]){
          if(!/^audio\/pcm(?:;|$)/.test(p.inlineData?.mimeType||'')||!p.inlineData?.data)continue;
          if(current.first===null)current.first=performance.now();input.output();
          current.samples+=Buffer.from(p.inlineData.data,'base64').length/2;
        }
        if(sc.turnComplete)current.complete=true;
      }catch{failed=true}
    });
    if(!await until(()=>ready,10000))return result;
    result.setup=true;result.setup_ms=Math.round(setupAt-start);
    for(let i=1;i<=2;i++){
      current={first:null,samples:0,complete:false,transcription:false,fallback:false,mode:input.mode};
      const pcm=wav('/app/voice/probe-'+i+'.wav');
      for(let offset=0;offset<pcm.length;offset+=1280){
        input.frame(pcm.subarray(offset,offset+1280),true);
        await delay(40);
      }
      const end=performance.now();
      const zeros=Buffer.alloc(1280);
      for(let j=0;j<9&&!closed&&!failed;j++){input.frame(zeros,true);await delay(40);}
      input.end();
      await until(()=>current.complete&&current.samples>=2400,8000);
      turns.push({turn:i,ok:current.samples>=2400&&current.complete,first_audio_ms:current.first===null?null:Math.round(Math.max(0,current.first-end)),samples:Math.round(current.samples),transcription_seen:current.transcription,turn_complete:current.complete,fallback:current.fallback,mode:current.mode,early_audio:current.first!==null&&current.first<end});
      if(!turns.at(-1).ok){result.reason='audio_turn_timeout';return result;}
      current=null;await delay(250);
    }
    result.ok=true;result.reason='two_audio_turns_verified';return result;
  }catch{result.reason='probe_error';return result;}
  finally{try{ws?.terminate()}catch{}}
}
