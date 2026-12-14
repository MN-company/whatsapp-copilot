"use strict";
self.addEventListener("install",event=>event.waitUntil(self.skipWaiting()));
self.addEventListener("activate",event=>event.waitUntil(self.clients.claim()));

self.addEventListener("fetch", event => {
  if (event.request.mode !== "navigate" || new URL(event.request.url).origin !== self.location.origin) return;
  event.respondWith(fetch(event.request,{cache:"no-store"}).catch(() => new Response(
    "WhatsApp Copilot è offline. Riconnettiti a Internet e riapri l’app.",
    {status:503, headers:{"Content-Type":"text/plain; charset=utf-8","Cache-Control":"no-store"}}
  )));
});

self.addEventListener("push",event=>{
  event.waitUntil(self.registration.showNotification("WhatsApp Copilot",{
    body:"Nuova attività del tuo assistente. Apri Copilot per i dettagli.",
    icon:"/icon-192.png",tag:"copilot-activity",data:{path:"/#native-notices"}
  }));
});
self.addEventListener("notificationclick",event=>{
  event.notification.close();
  event.waitUntil((async()=>{
    const url=new URL("/#native-notices",self.location.origin).href;
    for(const client of await self.clients.matchAll({type:"window",includeUncontrolled:true})){
      if(new URL(client.url).origin===self.location.origin){
        await client.navigate(url);
        return client.focus();
      }
    }
    return self.clients.openWindow(url);
  })());
});
