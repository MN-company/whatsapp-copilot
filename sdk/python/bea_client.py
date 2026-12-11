"""Bea REST v1 alpha: dependency-free client, no automatic retries."""
import json
from urllib.parse import urlsplit, urlencode
from urllib.request import Request, build_opener, HTTPRedirectHandler
from urllib.error import HTTPError

class ApiError(Exception):
    def __init__(self, status):
        self.status = status
        super().__init__(f"Bea HTTP {status}; reconcile writes before retry")

class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None

class BeaClient:
    def __init__(self, base_url, token, timeout=100):
        u = urlsplit(base_url)
        if u.scheme != "https" or not u.hostname or u.username or u.password or u.query or u.fragment or u.path not in ("", "/"):
            raise ValueError("Use an HTTPS origin without credentials or path")
        if not token or any(ord(c) < 33 or ord(c) > 126 for c in token):
            raise ValueError("Invalid bearer token")
        self._base = base_url.rstrip("/")
        self._token = token
        self._timeout = timeout
        self._opener = build_opener(NoRedirect())

    def _open(self, path, query=None, data=None, content_type=None, method="GET"):
        url = self._base + "/api/v1/" + path
        if query:
            url += "?" + urlencode(query)
        headers = {"Authorization": "Bearer " + self._token}
        if content_type:
            headers["Content-Type"] = content_type
        try:
            return self._opener.open(Request(url, data=data, headers=headers, method=method), timeout=self._timeout)
        except HTTPError as exc:
            exc.close()
            raise ApiError(exc.code) from None

    def _json(self, *args, **kwargs):
        with self._open(*args, **kwargs) as response:
            data = response.read(8 * 1024 * 1024 + 1)
            if len(data) > 8 * 1024 * 1024:
                raise ValueError("Response exceeds client bound")
            return json.loads(data)

    def status(self):
        return self._json("status")

    def messages(self, chat, limit=30):
        return self._json("messages", {"chat": chat, "limit": limit})

    def send_text(self, recipient, text, request_id):
        body = json.dumps(dict(recipient=recipient, text=text, request_id=request_id)).encode()
        return self._json("messages", data=body, content_type="application/json", method="POST")

    def download_to(self, chat, message_id, destination):
        with self._open("media", {"chat": chat, "message_id": message_id}) as response:
            total = 0
            while chunk := response.read(64 * 1024):
                total += len(chunk)
                if total > 5_000_000:
                    raise ValueError("Attachment exceeds client bound")
                destination.write(chunk)
            return total

    def send_document(self, recipient, filename, request_id, source):
        # source is a binary file/iterator; urllib can send a chunked body.
        return self._json("media", dict(recipient=recipient, filename=filename, request_id=request_id),
                          data=source, content_type="application/octet-stream", method="POST")

    def webhook_status(self):
        return self._json("webhooks/status")

    def usage(self):
        return self._json("usage")

    def openapi(self):
        return self._json("openapi.json")
