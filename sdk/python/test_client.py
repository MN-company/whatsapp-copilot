import io
import json
import unittest
from urllib.error import HTTPError
from urllib.parse import urlsplit, parse_qs
from bea_client import BeaClient, ApiError, NoRedirect

class FakeOpener:
    def __init__(self):
        self.calls = []
        self.data = b'{"ok":true}'
        self.fail = None
    def open(self, request, timeout):
        self.calls.append((request, timeout))
        if self.fail:
            raise HTTPError(request.full_url, self.fail, 'fixture', {}, io.BytesIO(b''))
        return io.BytesIO(self.data)

class ClientTests(unittest.TestCase):
    def setUp(self):
        self.c = BeaClient('https://example.test', 'fixture-token')
        self.mock = FakeOpener()
        self.c._opener = self.mock
    def check_request(self, path, method='GET'):
        req, timeout = self.mock.calls[-1]
        self.assertEqual(urlsplit(req.full_url).path, '/api/v1/' + path)
        self.assertEqual(req.get_method(), method)
        self.assertEqual(req.get_header('Authorization'), 'Bearer fixture-token')
        self.assertEqual(timeout, 100)
        return req
    def test_read_endpoints(self):
        for path, func in [('status', self.c.status), ('usage', self.c.usage), ('openapi.json', self.c.openapi), ('webhooks/status', self.c.webhook_status)]:
            self.assertEqual(func(), {'ok': True})
            self.check_request(path)
        self.c.messages('123@s.whatsapp.net', 5)
        req = self.check_request('messages')
        self.assertEqual(parse_qs(urlsplit(req.full_url).query), {'chat':['123@s.whatsapp.net'], 'limit':['5']})
    def test_text_and_document(self):
        self.c.send_text('123@s.whatsapp.net','ciao','fixture-request-01')
        req = self.check_request('messages','POST')
        self.assertEqual(json.loads(req.data), {'recipient':'123@s.whatsapp.net','text':'ciao','request_id':'fixture-request-01'})
        self.assertEqual(req.get_header('Content-type'), 'application/json')
        source = io.BytesIO(b'fixture')
        self.c.send_document('123@s.whatsapp.net','test.txt','fixture-request-02',source)
        req = self.check_request('media','POST')
        self.assertIs(req.data, source)
        self.assertEqual(req.get_header('Content-type'),'application/octet-stream')
    def test_download(self):
        self.mock.data = b'x' * 100000
        dest = io.BytesIO()
        self.assertEqual(self.c.download_to('123@s.whatsapp.net','fixture-id',dest),100000)
        self.assertEqual(dest.getvalue(),self.mock.data)
        self.check_request('media')
    def test_http_failure_never_retries(self):
        self.mock.fail = 503
        with self.assertRaises(ApiError) as ctx:
            self.c.send_text('123@s.whatsapp.net','ciao','fixture-request-01')
        self.assertEqual(ctx.exception.status,503)
        self.assertEqual(len(self.mock.calls),1)
    def test_reject_unsafe_origin_or_token(self):
        for url in ['http://example.test','https://user:pass@example.test','https://example.test/path','https://example.test/?q=1']:
            with self.assertRaises(ValueError):
                BeaClient(url,'fixture')
        with self.assertRaises(ValueError):
            BeaClient('https://example.test','fixture\nsecret')
        self.assertIsNone(NoRedirect().redirect_request(None,None,None,None,None,None))
    def test_json_response_bound(self):
        self.mock.data = b'x' * (8*1024*1024+1)
        with self.assertRaises(ValueError):
            self.c.status()

if __name__ == '__main__':
    unittest.main()
