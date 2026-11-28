// Pure turn controller. No audio retention, provider calls, or native state.
export const VAD_CONFIG={automaticActivityDetection:{disabled:false,startOfSpeechSensitivity:'START_SENSITIVITY_HIGH',endOfSpeechSensitivity:'END_SENSITIVITY_HIGH',prefixPaddingMs:120,silenceDurationMs:350},activityHandling:'START_OF_ACTIVITY_INTERRUPTS'};
export class Dialogue {
  constructor({clock=()=>performance.now(),flush=()=>{},metric=()=>{},cue=()=>{},queue=()=>0,finish=()=>{}}={}){
    Object.assign(this,{clock,flush,metric,cue,queue,finish});
    this.lastSpeech=-Infinity;this.lastFrame=-Infinity;this.speechMs=0;this.noise=.003;
    this.speaking=false;this.generating=false;this.blocked=false;this.waitSince=null;
    this.lastEnd=null;this.lastOutput=null;this.retries=0;this.closeAt=null;
    this.closeCandidate=false;this.peerTurns=0;this.lastCue=-Infinity;this.lastTick=0;
    this.agentTurnStart=null;this.lastModelActivity=-Infinity;this.awaiting=false;this.peerGoodbyeAt=-Infinity;this.peerText='';
  }
  begin(){this.generating=true;this.lastModelActivity=this.clock();this.lastCue=this.clock();}
  frame(samples){
    const t=this.clock();this.lastFrame=t;
    if(!samples.length)return;
    let energy=0;for(let i=0;i<samples.length;i++)energy+=samples[i]*samples[i];
    const rms=Math.sqrt(energy/samples.length),duration=samples.length/16;
    const audible=this.generating||this.queue()>30;
    const threshold=Math.max(audible?.019:.010,this.noise*3.5);
    if(rms<threshold&&!this.speaking&&!audible)this.noise=.99*this.noise+.01*Math.min(rms,.015);
    if(rms>=threshold){
      this.speechMs+=duration;
      if(this.speechMs>=60||this.speaking){
        this.lastSpeech=t;
        if(!this.speaking){
          this.speaking=true;this.waitSince=null;this.closeAt=null;this.closeCandidate=false;this.retries=0;this.awaiting=false;this.lastEnd=null;this.peerText='';this.peerGoodbyeAt=-Infinity;
          this.metric('peer_speech_start');
          if(audible){this.blocked=this.generating;this.flush();this.metric('local_barge_in');}
        }
      }
    }else this.speechMs=0;
  }
  interrupted(){
    this.flush();this.metric('server_interrupted');this.generating=false;this.blocked=false;
    this.closeAt=null;this.closeCandidate=false;this.waitSince=null;
    this.lastModelActivity=this.clock();
  }
  output(){
    const t=this.clock();this.lastModelActivity=t;
    // Continue sending peer audio during playback. Drop stale output from the
    // interrupted model turn until its boundary; never queue speech over peer.
    if(this.blocked||this.speaking)return false;
    if(!this.generating||this.agentTurnStart===null){
      this.agentTurnStart=t;this.metric('agent_turn_start');
      if(this.lastEnd!==null){this.metric('peer_end_to_audio',Math.max(0,t-this.lastEnd));this.lastEnd=null;}
    }
    this.generating=true;this.awaiting=false;this.waitSince=null;this.lastOutput=t;
    return true;
  }
  turnComplete(){
    this.generating=false;this.blocked=false;this.agentTurnStart=null;
    this.lastModelActivity=this.clock();this.metric('agent_turn_complete');
    if(!this.speaking){
      this.waitSince=this.clock()+Math.max(0,this.queue());
      if(this.closeCandidate)this.closeAt=this.waitSince+900;
    }
  }
  // Outcome reporting has no authority to terminate a call. A distinct
  // request must follow actual peer speech; interruptions revoke that request.
  transcription(text){
    if(typeof text!=='string')return;
    // Ephemeral text only for explicit hangup confirmation, never log it.
    this.peerText=(this.peerText+' '+text).slice(-180);
    const normalized=this.peerText.toLowerCase().normalize('NFD').replace(/\p{Diacritic}/gu,'');
    if(/\b(?:arrivederci|ciao ciao|riattacca|chiudi pure|puoi chiudere|termina la chiamata|non voglio parlare|non mi interessa|goodbye|bye|hang up|end the call|auf wiedersehen|tschuss|au revoir|adieu|adios|hasta luego)\b/u.test(normalized))this.peerGoodbyeAt=this.clock();
  }
  requestClose(reason){
    if(!['peer_requested','mutual_goodbye'].includes(reason)||this.peerTurns===0||this.speaking||this.blocked||this.clock()-this.peerGoodbyeAt>20000)return false;
    this.closeCandidate=true;this.closeAt=null;return true;
  }
  tick(){
    const t=this.clock();
    if(this.speaking&&t-this.lastSpeech>=350){
      this.speaking=false;this.speechMs=0;this.peerTurns++;this.lastEnd=this.lastSpeech;
      this.awaiting=true;this.waitSince=t;this.metric('peer_speech_end');
    }
    if(this.speaking||this.queue()>40)return;
    if(this.closeAt!==null&&t>=this.closeAt){this.closeAt=null;this.finish();return;}
    // No cues while Gemini is actively producing audio. After a genuinely
    // stalled turn, recover without inventing a response or ending the call.
    if(this.generating){
      if(t-this.lastModelActivity<6500)return;
      this.generating=false;this.blocked=false;this.waitSince=t-4500;
      this.metric('model_stall');
    }
    if(this.waitSince===null)return;
    const wait=this.awaiting?4500:(this.retries===0?5500:9500);
    if(t-this.waitSince<wait||t-this.lastCue<wait||this.retries>=2)return;
    this.retries++;this.lastCue=t;this.waitSince=null;this.generating=true;this.lastModelActivity=t;
    this.metric('silence_reprompt');this.cue(this.awaiting?'recover':'followup');
  }
}
