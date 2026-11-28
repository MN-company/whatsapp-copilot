"""Stable error codes; existing text remains available for compatibility."""
import secrets

# Do not expose arbitrary upstream exception strings or identifiers.
RULES=(
    ("CONTEXT_STALE",("conversation changed","context changed","chat changed","identity changed","conversazione è cambiata")),
    ("RECIPIENT_AMBIGUOUS",("ambiguous","recipient unresolved")),
    ("MEDIA_UNAVAILABLE",("media unavailable","attachment unavailable","view-once","voice note or image","unsupported media type","media source changed")),
    ("MODEL_TIMEOUT",("gemini processing deadline","gemini transport unavailable")),
    ("POLICY_BLOCKED",("authorization revoked","permission","outside approved","not authorized")),
    ("VOICE_NOT_READY",("voice is disabled","not paired","gemini live is not verified","benchmark in corso")),
    ("INVALID_ARGUMENT",("invalid","out of bounds","required","too large")),
    ("TOOL_UNAVAILABLE",("tool unavailable",)),
)
def error(exc,name=None):
    text=str(exc) if isinstance(exc,ValueError) else ""
    normalized=text.lower()
    code=next((code for code,terms in RULES if any(t in normalized for t in terms)),
              "INVALID_ARGUMENT" if isinstance(exc,ValueError) else "OPERATION_UNAVAILABLE")
    return {"error":text[:500] if text else "Operation unavailable; no automatic retry of sends or calls.",
            "code":code,"correlation_id":secrets.token_hex(12),
            "retry_safe":False if name in {"send_reply","send_draft","start_call","end_call","prepare_send","prepare_reply"} else (False if isinstance(name,str) and name.startswith("extended_") else None)}
