# Installare Bea V18

Servono un host Linux dedicato, Git, Python 3.10+, Docker Compose v2 e un dominio HTTPS configurato sul proprio host.

~~~sh
git clone https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
python3 scripts/setup_v15.py install --domain bea.example.com
~~~

Sostituisci il dominio di esempio. L'installer genera credenziali indipendenti e un link privato per il primo accesso. Collega il tuo WhatsApp dalla dashboard. Gli invii automatici sono disabilitati inizialmente. La V18 è una versione alpha. Leggi la [guida completa](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V17-SELFHOST.md).

L'installer genera una chiave indipendente per il vault e abilita le passkey. Configura le integrazioni dalla dashboard; l'elaborazione retrospettiva presso provider esterni è disattivata inizialmente.
