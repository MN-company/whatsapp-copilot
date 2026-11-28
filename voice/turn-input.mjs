// Bounded ephemeral turn buffer. Stream while speech is active; explicitly
// close the stream at a local turn boundary. If the provider stalls, submit
// the same utterance once as a complete audio turn, then use that path for
// subsequent turns in this call. No audio is stored on disk.
export class TurnInput {
  constructor({send,clock=()=>performance.now(),metric=()=>{},mode='stream'}){
    Object.assign(this,{send,clock,metric,mode});
    this.pre=[];this.preBytes=0;this.parts=[];this.bytes=0;this.overflow=false;
    this.active=false;this.pending=null;this.activeResponded=false;this.limit=16000*2*25;
  }
  audio(data){this.send({realtimeInput:{audio:{mimeType:'audio/pcm;rate=16000',data:data.toString('base64')}}});}
  explicit(data){
    this.send({clientContent:{turns:[{role:'user',parts:[{inlineData:{mimeType:'audio/pcm;rate=16000',data:data.toString('base64')}}]}],turnComplete:true}});
  }
  add(data){
    if(this.bytes+data.length>this.limit){this.overflow=true;return;}
    this.parts.push(data);this.bytes+=data.length;
  }
  frame(data,speaking){
    if(!this.active){
      this.pre.push(data);this.preBytes+=data.length;
      while(this.preBytes>6400&&this.pre.length>1)this.preBytes-=this.pre.shift().length;
      if(!speaking)return;
      this.active=true;this.activeResponded=false;this.pending=null;this.parts=[];this.bytes=0;this.overflow=false;
      for(const frame of this.pre){this.add(frame);if(this.mode==='stream')this.audio(frame);}
      this.pre=[];this.preBytes=0;return;
    }
    this.add(data);if(this.mode==='stream')this.audio(data);
  }
  end(){
    if(!this.active)return;
    this.active=false;
    const complete=!this.overflow&&this.bytes>0?Buffer.concat(this.parts,this.bytes):null;
    this.parts=[];this.bytes=0;
    this.pending={data:this.activeResponded?null:complete,at:this.clock(),retry:false,responded:this.activeResponded,transcribed:false};
    if(this.mode==='stream'){
      this.send({realtimeInput:{audioStreamEnd:true}});
      this.metric('audio_stream_end');
    }else if(complete){
      this.explicit(complete);this.pending.retry=true;this.pending.data=null;
      this.metric('explicit_audio_turn');
    }else{
      // Do not silently submit a truncated utterance.
      this.metric('audio_turn_too_long');
      this.pending.retry=true;
    }
  }
  heard(){if(this.pending)this.pending.transcribed=true;}
  output(){if(this.active)this.activeResponded=true;if(this.pending){this.pending.responded=true;this.pending.data=null;}}
  tick(){
    const p=this.pending;
    if(!p||p.retry||p.responded||!p.data||this.active||this.clock()-p.at<1600)return;
    p.retry=true;this.mode='explicit';
    this.explicit(p.data);p.data=null;
    this.metric('audio_turn_fallback');
  }
  reset(){this.pre=[];this.preBytes=0;this.parts=[];this.bytes=0;this.pending=null;this.active=false;}
}
