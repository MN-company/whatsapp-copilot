// Pin and audit this patch against the upstream commit in Dockerfile.
// No phone numbers, QR payloads or credentials are written to logs.
import { readFileSync, writeFileSync } from 'node:fs';
const path='src/vendor/baileys-caller/src/index.mts';
let source=readFileSync(path,'utf8');
function replace(a,b){
  if(source.split(a).length!==2)throw Error('Upstream instrumentation anchor mismatch');
  source=source.replace(a,b);
}
const stage=(s)=>'console.log("[copilot-voice-stage] '+s+'");';
replace('import { resolve } from "node:path";','import { resolve } from "node:path";\nimport { open, rename, rm } from "node:fs/promises";');
replace('    this.#baileys = await loadBaileys();','    '+stage('loading_baileys')+'\n    this.#baileys = await loadBaileys();');
replace("    const { state, saveCreds } = await useMultiFileAuthState(authDir);","    const { state } = await useMultiFileAuthState(authDir);\n    // Persist credential changes atomically and in order, before reconnect.\n    let savePending = Promise.resolve();\n    const persistAuth = (update: any = {}) => {\n      Object.assign(state.creds, update);\n      const snapshot = JSON.stringify(state.creds, this.#baileys.BufferJSON.replacer);\n      savePending = savePending.then(async () => {\n        const temp = resolve(authDir, \"creds.json.tmp\");\n        const handle = await open(temp, \"w\", 0o600);\n        try {\n          await handle.writeFile(snapshot, \"utf8\");\n          await handle.sync();\n        } finally {\n          await handle.close();\n        }\n        await rename(temp, resolve(authDir, \"creds.json\"));\n      });\n      return savePending;\n    };");
const start=source.indexOf('    // Connect with auto-reconnect on the post-QR 515 stream-error path.');
const end=source.indexOf('    this.#signaling = new SignalingBridge({ sock: this.#sock });',start);
if(start<0||end<0)throw Error('Upstream pairing block not found');
const handshake="    // Persist the post-QR login before the 515 reconnect; voice readiness\n    // is a separate stage and cannot erase the authenticated session.\n    await new Promise<void>((resolveOpen, rejectOpen) => {\n      let done = false;\n      let retries = 0;\n      let generation = 0;\n      let restartScheduled = false;\n      let timer: ReturnType<typeof setTimeout> | undefined;\n      let qrGeneration = 0;\n      const qrPath = resolve(authDir, \"qr.png\");\n      const cleanup = () => {\n        if (timer) clearTimeout(timer);\n        process.removeListener(\"uncaughtException\", onException);\n      };\n      const fail = (err: any) => {\n        if (done) return;\n        done = true;\n        qrGeneration++;\n        cleanup();\n        rejectOpen(err instanceof Error ? err : new Error(\"socket closed before open\"));\n      };\n      const finish = () => {\n        if (done) return;\n        done = true;\n        qrGeneration++;\n        cleanup();\n        resolveOpen();\n      };\n      const scheduleRestart = (g: number) => {\n        if (done || restartScheduled || g !== generation) return;\n        if (retries >= 5) { fail(new Error(\"WhatsApp restart limit\")); return; }\n        restartScheduled = true;\n        retries++;\n        console.log(\"[copilot-voice-stage] post_qr_reconnect\");\n        void persistAuth().then(() => {\n          if (done || g !== generation) return;\n          timer = setTimeout(() => {\n            void savePending.then(() => {\n              if (done || g !== generation) return;\n              restartScheduled = false;\n              connectSocket();\n            }).catch(fail);\n          }, 1000);\n        }).catch(fail);\n      };\n      const onException = (err: any) => {\n        const code = Number(err?.output?.statusCode ?? err?.data?.attrs?.code);\n        if (code === 515) scheduleRestart(generation);\n        else fail(err);\n      };\n      const connectSocket = () => {\n        if (done) return;\n        const g = ++generation;\n        let sock: any;\n        try {\n          sock = createSocket();\n          this.#sock = sock;\n        } catch (error) { fail(error); return; }\n        let loginConfirmed = false;\n        sock.ev.on(\"creds.update\", (update: any) => {\n          if (g !== generation) return;\n          void persistAuth(update).catch(error => {\n            if (!done) fail(error);\n            else console.log(\"[copilot-voice-stage] credential_write_failed\");\n          });\n        });\n        sock.ev.on(\"connection.update\", (update: any) => {\n          if (done || g !== generation) return;\n          if (update.qr && !loginConfirmed) {\n            console.log(\"[copilot-voice-stage] qr_required\");\n            if (process.env.COPILOT_VOICE_RECOVER === \"1\") {\n              fail(new Error(\"saved session requires QR\")); return;\n            }\n            const qg = ++qrGeneration;\n            const temp = resolve(authDir, \"qr-\"+qg+\".tmp.png\");\n            void import(\"qrcode\").then(async (QR: any) => {\n              const QRCode = QR.default ?? QR;\n              await QRCode.toFile(temp, update.qr, { width: 480, margin: 2 });\n              if (!done && !loginConfirmed && g === generation && qg === qrGeneration) {\n                await rename(temp, qrPath);\n              }\n            }).catch(() => { console.log(\"[copilot-voice-stage] qr_write_failed\"); }).finally(() => {\n              void rm(temp, {force:true}).catch(() => {});\n            });\n          }\n          if (update.isNewLogin) {\n            loginConfirmed = true;\n            qrGeneration++;\n            void rm(qrPath, {force:true}).catch(() => {});\n            console.log(\"[copilot-voice-stage] login_confirmed\");\n            void persistAuth().then(() => { console.log(\"[copilot-voice-stage] credentials_saved\"); }).catch(fail);\n          }\n          if (update.connection === \"open\") {\n            loginConfirmed = true;\n            qrGeneration++;\n            void rm(qrPath, {force:true}).catch(() => {});\n            void persistAuth().then(() => {\n              if (done || restartScheduled || g !== generation) return;\n              if (!state.creds.me?.id && state.creds.registered !== true) {\n                fail(new Error(\"missing credentials\")); return;\n              }\n              console.log(\"[copilot-voice-stage] authenticated\");\n              finish();\n            }).catch(fail);\n          }\n          if (update.connection === \"close\") {\n            const error = update.lastDisconnect?.error;\n            const statusCode = Number(error?.output?.statusCode);\n            if (statusCode === 515 || statusCode === DisconnectReason?.restartRequired) {\n              scheduleRestart(g);\n            } else {\n              fail(error ?? new Error(\"socket closed before open\"));\n            }\n          }\n        });\n      };\n      process.on(\"uncaughtException\", onException);\n      connectSocket();\n    });\n\n";
source=source.slice(0,start)+handshake+source.slice(end);
replace('    this.#signaling = new SignalingBridge({ sock: this.#sock });','    '+stage('signaling')+'\n    this.#signaling = new SignalingBridge({ sock: this.#sock });');
replace('    this.#relay = new RelayRtcTransport({','    '+stage('relay')+'\n    this.#relay = new RelayRtcTransport({');
replace('    await this.#engine.initialize();','    '+stage('wasm_initialize')+'\n    await this.#engine.initialize();');
replace('    this.#engine.initVoipStack(selfPnJid, toBareJid(selfPnJid), selfLidJid);','    '+stage('voip_stack')+'\n    this.#engine.initVoipStack(selfPnJid, toBareJid(selfPnJid), selfLidJid);');
replace('    await this.#engine.waitForVoipStackReady();','    await this.#engine.waitForVoipStackReady();\n    '+stage('voip_ready'));
writeFileSync(path,source);

// The upstream preallocates 20 separate Node isolates even for one call.
// Bound the initial pool for the single-call Railway container.
const enginePath='src/vendor/baileys-caller/src/wasm-engine.mts';
let engine=readFileSync(enginePath,'utf8');
function engineReplace(a,b){
  if(engine.split(a).length!==2)throw Error('Upstream WASM patch anchor mismatch');
  engine=engine.replace(a,b);
}
engineReplace('const PTHREAD_POOL_SIZE = 20;', 'const PTHREAD_POOL_SIZE = 4;');
engineReplace('    await Promise.all(this.#unusedWorkers.map((w) => this.#loadWasmModuleToWorker(w)));', '    for (const worker of this.#unusedWorkers) await this.#loadWasmModuleToWorker(worker);');
// Don't silently report ready if the native stack never emits its readiness callback.
engineReplace('this.#voipStackInitialized = true; r();','r();');
engineReplace('const VOIP_READY_TIMEOUT_MS = 15_000;', 'const VOIP_READY_TIMEOUT_MS = 35_000;');
engineReplace('    if (callbacks.onCallEvent) {', '    WasmEngine.registerGlobalCallbackListener("onVoipReady", () => {\n      this.#voipReadyResolver?.();\n      callbacks.onVoipReady?.();\n    });\n    if (callbacks.onCallEvent) {');
engineReplace('    } else {\n      await new Promise((r) => setTimeout(r, 100));\n    }\n  };\n\n  isVoipStackReady', '    } else {\n      await new Promise((r) => setTimeout(r, 100));\n    }\n    if (!this.#voipStackInitialized) throw new Error("voip stack not ready");\n  };\n\n  isVoipStackReady');
writeFileSync(enginePath,engine);

// The native readiness notification can originate on a pthread. The original
// worker callback table omitted it, and the parent only handled main-thread
// readiness. Forward the actual event, never infer readiness from a timeout.
const workerPath='src/vendor/baileys-caller/src/worker-bootstrap.mts';
let worker=readFileSync(workerPath,'utf8');
const callbackAnchor='(global as any).self.WhatsAppVoipWasmWorkerCompatibleCallbacks = {';
if(worker.split(callbackAnchor).length!==2)throw Error('Worker callback anchor mismatch');
worker=worker.replace(callbackAnchor,callbackAnchor+'\n  onVoipReady: function () {\n    e.postMessage({type:"waWasmWorkerCompatibleCallback", __name:"onVoipReady"});\n  },');
writeFileSync(workerPath,worker);

// The pinned WhatsApp bundle's WAWebVoipWorkerHandler explicitly treats
// voipInit as a synchronous RPC (calls initVoipStack then posts result).
// There is no onVoipReady callback in that native bundle. Verify the actual
// contract using the native return, a network configuration operation and
// a read-only native getCallInfo RPC. Never synthesize readiness on timeout.
const initStart=engine.indexOf('  initVoipStack = (');
const initEnd=engine.indexOf('  isVoipStackReady = ',initStart);
if(initStart<0||initEnd<0)throw Error('Native readiness anchor mismatch');
const checkedInit = `  initVoipStack = (selfJid: string, meUserJid: string, selfLid: string): void => {
    this.#ensureInitialized();
    if (this.#voipStackInitialized) return;
    if (!selfJid || !meUserJid || !selfLid) throw new Error("voip stack identity missing");
    this.#applyDefaultAbProps();
    try {
      this.#instance.initVoipStack(selfJid, meUserJid, selfLid);
    } catch (modernErr: any) {
      if (modernErr?.name === "BindingError" &&
          (String(modernErr?.message ?? "").includes("expected 8 args") ||
           String(modernErr?.message ?? "").includes("takes 8"))) {
        this.#instance.initVoipStack(selfJid, meUserJid, selfLid, true, 5, 0, 8, 16);
      } else {
        throw modernErr;
      }
    }
    console.log("[copilot-voice-stage] native_init_ack");
    if (typeof this.#instance.updateNetworkMedium !== "function" ||
        typeof this.#instance.getCallInfo !== "function") {
      throw new Error("voip stack native probe unavailable");
    }
    this.#instance.updateNetworkMedium(2, 0);
    // A null or empty result is normal with no active call. Never log the payload.
    this.#instance.getCallInfo();
    console.log("[copilot-voice-stage] native_probe_ok");
    this.#voipStackInitialized = true;
    this.#config.callbacks?.onVoipReady?.();
  };

  waitForVoipStackReady = async (): Promise<void> => {
    if (!this.#voipStackInitialized) throw new Error("voip stack not ready");
  };

`;
engine=engine.slice(0,initStart)+checkedInit+engine.slice(initEnd);
writeFileSync(enginePath,engine);


// Phase markers are fixed strings, no user data. Identical markers in baseline
// and candidate make it possible to measure the native path stage by stage.
engine=readFileSync(enginePath,'utf8');
engineReplace('    this.#wasmModule = await WebAssembly.compile(wasmBuffer);','    console.log("[copilot-voice-stage] wasm_compile_begin");\n    this.#wasmModule = await WebAssembly.compile(wasmBuffer);\n    console.log("[copilot-voice-stage] wasm_compile_end");');
engineReplace('    await this.#initPThreadPool();','    console.log("[copilot-voice-stage] wasm_pool_begin");\n    await this.#initPThreadPool();');
engineReplace('    const readyPromise = wasmLoader({','    console.log("[copilot-voice-stage] wasm_instantiate_begin");\n    const readyPromise = wasmLoader({');
engineReplace('    const [instance] = await Promise.all([readyPromise, workersLoadingPromise]);','    const [instance] = await Promise.all([readyPromise, workersLoadingPromise]);\n    console.log("[copilot-voice-stage] wasm_instantiate_end");\n    console.log("[copilot-voice-stage] wasm_pool_end");');
writeFileSync(enginePath,engine);


// Native workers already receive the precompiled WebAssembly.Module. Reuse
// that same module for the main instance instead of compiling the raw
// bytes again inside Emscripten. Keep the same memory, ABI and four workers.
// The callback contract is the pinned loader's receiveInstance(instance,module).
engine=readFileSync(enginePath,'utf8');
engineReplace('    const readyPromise = wasmLoader({\n      wasmBinary: wasmBuffer,',`    const compiled = this.#wasmModule!;
    const readyPromise = wasmLoader({
      instantiateWasm: (imports: WebAssembly.Imports, receiveInstance: (instance: WebAssembly.Instance, module: WebAssembly.Module) => void) => {
        const instance = new WebAssembly.Instance(compiled, imports);
        receiveInstance(instance, compiled);
        console.log("[copilot-voice-stage] wasm_reused");
        return instance.exports;
      },`);
writeFileSync(enginePath,engine);


// Keep four native pthreads (the tested calling configuration). Reduce
// short-lived V8 allocation overhead, not the native thread capacity.
engine=readFileSync(enginePath,'utf8');
engineReplace('    const wasmBuffer = this.#config.wasmBinary','    let wasmBuffer = this.#config.wasmBinary');
engineReplace('    this.#wasmModule = await WebAssembly.compile(wasmBuffer);','    this.#wasmModule = await WebAssembly.compile(wasmBuffer);\n    wasmBuffer = Buffer.alloc(0);');
writeFileSync(enginePath,engine);
