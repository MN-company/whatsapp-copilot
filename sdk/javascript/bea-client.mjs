// Node 22+ / compatible server-side fetch. No retries or cross-origin redirects.
export class BeaClient {
  #origin; #token; #timeout;
  constructor(origin, token, timeout = 100_000) {
    const u = new URL(origin);
    if (u.protocol !== "https:" || u.username || u.password || u.search || u.hash || u.pathname !== "/")
      throw new TypeError("Use a plain HTTPS origin");
    if (typeof token !== "string" || !/^[!-~]+$/.test(token)) throw new TypeError("Invalid bearer token");
    this.#origin = u.origin; this.#token = token; this.#timeout = timeout;
  }
  async #request(path, {query, body, contentType, method = "GET"} = {}) {
    const u = new URL("/api/v1/" + path, this.#origin);
    if (query) u.search = new URLSearchParams(query);
    const headers = {Authorization: "Bearer " + this.#token};
    if (contentType) headers["Content-Type"] = contentType;
    const init = {method, headers, body, redirect: "error", signal: AbortSignal.timeout(this.#timeout)};
    if (body && typeof body === "object" && (typeof body.pipe === "function" || typeof body.getReader === "function" || typeof body[Symbol.asyncIterator] === "function")) init.duplex = "half";
    const r = await fetch(u, init);
    if (!r.ok) {
      await r.body?.cancel();
      const error = new Error("Bea HTTP " + r.status + "; reconcile writes before retry");
      error.status = r.status;
      throw error;
    }
    return r;
  }
  async status() { return (await this.#request("status")).json(); }
  async messages(chat, limit = 30) { return (await this.#request("messages", {query: {chat, limit}})).json(); }
  async sendText(recipient, text, requestId) {
    return (await this.#request("messages", {method:"POST", contentType:"application/json", body:JSON.stringify({recipient,text,request_id:requestId})})).json();
  }
  async download(chat, messageId) {
    return (await this.#request("media", {query:{chat,message_id:messageId}})).body;
  }
  async sendDocument(recipient, filename, requestId, body) {
    return (await this.#request("media", {method:"POST",contentType:"application/octet-stream",query:{recipient,filename,request_id:requestId},body})).json();
  }
  async webhookStatus() { return (await this.#request("webhooks/status")).json(); }
  async usage() { return (await this.#request("usage")).json(); }
  async openapi() { return (await this.#request("openapi.json")).json(); }
}
