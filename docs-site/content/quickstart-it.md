# Guida rapida in italiano

WhatsApp Copilot è un'integrazione non ufficiale per collegare il proprio WhatsApp agli agenti AI. Il sito pubblico non contiene la sessione personale. Servono Git, Python 3, Docker con Compose v2 e accesso al repository pubblico.

~~~sh
git clone https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
git checkout v11.0.0
python3 scripts/setup.py install
python3 scripts/setup.py pair
python3 scripts/setup.py doctor
~~~

L'installazione genera due token distinti nel file privato .env e crea un unico servizio. Il proprietario deve effettuare personalmente la scansione del QR nella schermata Dispositivi collegati. Non inviare il QR o i token a un agente.

L'endpoint locale è http://127.0.0.1:8090/mcp. Utilizzare il token MCP come Bearer nel client, o un tunnel autenticato per un client cloud. /mcp/compact riduce il catalogo. Gemini e iCloud sono opzionali e richiedono credenziali proprie; leggere voice-calendar.md. Per arrestare senza perdere dati: python3 scripts/setup.py stop.

La procedura non prevede acquisti automatici, invii, chiamate o prenotazioni di prova.
