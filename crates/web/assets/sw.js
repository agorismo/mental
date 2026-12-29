// Service worker mínimo: permite instalar como app. Não faz cache de nada,
// para que uma versão nova do servidor apareça imediatamente.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));
self.addEventListener("fetch", () => {});
