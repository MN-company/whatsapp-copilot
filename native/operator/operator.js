'use strict';
const $=id=>document.getElementById(id);
let token='',timer=null,qrUrl=null,active=false;
function clearQr(){if(qrUrl)URL.revokeObjectURL(qrUrl);qrUrl=null;$('qr').hidden=true;$('qr').removeAttribute('src');}
function stop(){active=false;token='';if(timer)clearTimeout(timer);timer=null;clearQr();$('details').textContent='';$('status').textContent='Interfaccia disconnessa.';$('stop').hidden=true;$('connect').disabled=false;}
async function req(path){return fetch(path,{headers:{Authorization:'Bearer '+token},cache:'no-store',credentials:'omit',redirect:'error'});}
async function poll(){if(!active)return;try{
 const r=await req('/v12/health');if(r.status===401){stop();$('status').textContent='Token non valido.';return;}if(!r.ok)throw Error();
 const v=await r.json();if(!active)return;
 $('details').textContent=JSON.stringify(v,null,2);$('status').textContent=v.connected?'Dispositivo collegato.':v.client_running===false?'Client WhatsApp arrestato: il servizio HTTP è attivo, ma la sessione deve essere riavviata.':'In attesa di associazione.';
 if(v.connected)clearQr();else{const q=await req('/v12/pair.svg');if(!active)return;if(q.ok){const blob=await q.blob();if(!active)return;clearQr();qrUrl=URL.createObjectURL(blob);$('qr').src=qrUrl;$('qr').hidden=false;}else clearQr();}
}catch{clearQr();$('status').textContent='Connessione non disponibile.';}finally{if(active)timer=setTimeout(poll,3000);}}
$('connect').addEventListener('click',()=>{token=$('token').value;$('token').value='';if(token.length<32){$('status').textContent='Token mancante o troppo corto.';token='';return;}active=true;$('connect').disabled=true;$('stop').hidden=false;poll();});
$('stop').addEventListener('click',stop);window.addEventListener('pagehide',stop);
