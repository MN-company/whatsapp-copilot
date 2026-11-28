"""Pure recovery policy: never replace a WhatsApp session or retry sends."""
def actions(report,failures,paused=False):
 if paused:return []
 if report is None:
  return ['gateway'] if failures>=3 else []
 components=report.get('components',{})
 if components.get('async_jobs',{}).get('status') in ('stale','unavailable') and failures>=3:return ['gateway']
 audio=components.get('transcription',{})
 # Missing model and low disk space need intervention, not restart loops.
 if audio.get('status') in ('stale','queue_stalled') and failures>=3:return ['transcriber']
 return []
