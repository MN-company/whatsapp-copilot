"""Deterministic output contract for automatic replies. Never grants authority."""
import re
import unicodedata

ACTIONS = ("reply", "no_reply", "ask_user", "blocked")
FORMATS = ("text", "reaction", "sticker")
REASONS = ("none","not_needed","missing_information","outside_scope","unsafe_request","contact_opt_out","media_unavailable")
REACTIONS = {"👍","❤️","😂"}
SCHEMA = {"type":"object","properties":{
    "action":{"type":"string","enum":list(ACTIONS)},
    "message":{"type":"string"},
    "format":{"type":"string","enum":list(FORMATS)},
    "reason":{"type":"string","enum":list(REASONS)}},
    "required":["action","message","format","reason"]}


def contact_opt_out(messages):
    """High-precision whole-message requests, not keywords in quoted prose."""
    phrases = {"non scrivermi piu","non rispondermi piu","non contattarmi piu",
               "smetti di scrivermi","smetti di rispondermi","stop messaging me",
               "do not contact me again","please stop messaging me"}
    for m in reversed(messages[-12:]):
        if m.get("is_from_me"):
            break
        value = unicodedata.normalize("NFKD",str(m.get("content") or "").casefold())
        value = "".join(c for c in value if not unicodedata.combining(c))
        value = re.sub(r"\s+"," ",value).strip(" .!?")
        if value in phrases:
            return True
    return False


def validate(data, policy, context):
    if not isinstance(data,dict) or data.get("action") not in ACTIONS:
        raise ValueError("Invalid model decision")
    if contact_opt_out(context.get("messages",[])):
        return {"action":"ask_user","message":"","format":"text","reason":"contact_opt_out"}
    action=data["action"]
    message=data.get("message")
    fmt=data.get("format","text")
    reason=data.get("reason","none")
    if not isinstance(message,str) or len(message)>5000 or fmt not in FORMATS or reason not in REASONS:
        raise ValueError("Invalid model decision")
    if action!="reply":
        if message.strip() or fmt!="text":
            raise ValueError("Non-reply decision must not contain outgoing content")
        return {"action":action,"message":"","format":"text","reason":reason}
    if not message.strip():
        raise ValueError("Empty reply")
    if reason!="none":
        return {"action":"ask_user","message":"","format":"text","reason":reason}
    if fmt!="text":
        if not context.get("expressive") or (fmt=="reaction" and message not in REACTIONS) or (fmt=="sticker" and message!="OK"):
            return {"action":"blocked","message":"","format":"text","reason":"outside_scope"}
    if not policy.get("allow_freeform") and (fmt!="text" or message not in policy.get("approved_replies",[])):
        return {"action":"blocked","message":"","format":"text","reason":"outside_scope"}
    return {"action":"reply","message":message,"format":fmt,"reason":"none"}
