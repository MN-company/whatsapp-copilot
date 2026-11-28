"use strict";

self.addEventListener("fetch", event => {
  if (event.request.mode !== "navigate" || new URL(event.request.url).origin !== self.location.origin) return;
  event.respondWith(fetch(event.request).catch(() => new Response(
    "WhatsApp Copilot è offline. Riconnettiti a Internet e riapri l’app.",
    {status:503, headers:{"Content-Type":"text/plain; charset=utf-8","Cache-Control":"no-store"}}
  )));
});
