# Install Bea V18

Use a dedicated Linux host, Git, Python 3.10+, Docker Compose v2 and a DNS hostname pointing at the host. Ports 80 and 443 must be available.

~~~sh
git clone https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
python3 scripts/setup_v15.py install --domain bea.example.com
~~~

Replace the example domain. The installer generates independent credentials and a private first-login URL. Enter your own Gemini API key only locally. Pair your own WhatsApp device from the dashboard. Automatic writes start disabled.

Run `python3 scripts/setup_v15.py doctor` to inspect containers. Verify pairing and authenticated MCP separately. See the [complete self-host guide](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V17-SELFHOST.md).

The installer generates a separate vault master key and enables passkeys. Configure integrations in Settings → Connections; retrospective provider processing remains disabled by default.
