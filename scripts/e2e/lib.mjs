// Cliente CDP mínimo (sem dependências) para testar o Mental num Chrome de verdade.
import { spawn } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import fs from 'node:fs';
import path from 'node:path';

export const CHROME = process.env.CHROME_PATH || 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
export const TMP = process.env.E2E_TMP || path.join(process.env.TEMP || '.', 'opencode', 'e2e');

const BRIDGE = `(() => {
  if (window.__pcs) return;
  window.__pcs = [];
  const Orig = window.RTCPeerConnection;
  function PC(...a) { const pc = new Orig(...a); window.__pcs.push(pc); return pc; }
  PC.prototype = Orig.prototype;
  PC.generateCertificate = Orig.generateCertificate && Orig.generateCertificate.bind(Orig);
  window.RTCPeerConnection = PC;
  // diário de chamadas WebRTC para depuração (E2E_RTCLOG=1)
  window.__rtclog = [];
  const note = (pc, name, extra) => window.__rtclog.push([Math.round(performance.now()), window.__pcs.indexOf(pc), name, extra || '']);
  const proto = Orig.prototype;
  const wrap = (name, summarize) => {
    const orig = proto[name] || (window.RTCRtpSender && RTCRtpSender.prototype[name]);
    if (!orig) return;
    const target = proto[name] ? proto : RTCRtpSender.prototype;
    target[name] = function(...a) {
      try { note(this, name, summarize ? summarize(a) : ''); } catch {}
      return orig.apply(this, a);
    };
  };
  wrap('addTransceiver', a => String(a[0] && (a[0].kind || a[0].constructor.name)));
  wrap('createOffer', () => '');
  wrap('setLocalDescription', a => a[0] ? a[0].type + ' ' + (a[0].sdp || '').split('\\r\\n').filter(l => l.startsWith('m=') || l === 'a=inactive' || l === 'a=recvonly' || l === 'a=sendonly' || l === 'a=sendrecv').join('|') : '');
  wrap('setRemoteDescription', a => a[0] ? a[0].type + ' ' + (a[0].sdp || '').split('\\r\\n').filter(l => l.startsWith('m=') || l === 'a=inactive' || l === 'a=recvonly' || l === 'a=sendonly' || l === 'a=sendrecv').join('|') : '');
  wrap('replaceTrack', a => a[0] ? 'track' : 'null');
  window.__e2e = {
    all(sel, root) { return [...(root || document).querySelectorAll(sel)]; },
    byText(sel, text, root) {
      return this.all(sel, root).find(e => (e.textContent || '').trim() === text) || null;
    },
    hasText(sel, text, root) {
      return this.all(sel, root).some(e => (e.textContent || '').includes(text));
    },
    fill(el, value) {
      if (!el) return false;
      const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, value);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    },
    async stats() {
      const out = [];
      for (const pc of window.__pcs) {
        let report;
        try { report = await pc.getStats(); } catch (e) { continue; }
        const item = { state: pc.connectionState, ice: pc.iceConnectionState, in: {}, out: {}, src: [] };
        report.forEach(s => {
          const kind = s.kind || (s.mediaType) || '';
          const t = s.type;
          if (t === 'inbound-rtp' && !s.isRemote) {
            const prev = item.in[kind] || (item.in[kind] = { bytes: 0, frames: 0, fps: 0, w: 0, h: 0, level: 0, energy: 0, lost: 0 });
            prev.bytes = Math.max(prev.bytes, s.bytesReceived || 0);
            prev.frames = Math.max(prev.frames, s.framesDecoded || 0);
            prev.fps = Math.max(prev.fps, s.framesPerSecond || 0);
            prev.w = Math.max(prev.w, s.frameWidth || 0);
            prev.h = Math.max(prev.h, s.frameHeight || 0);
            prev.level = Math.max(prev.level, s.audioLevel || 0);
            prev.energy = Math.max(prev.energy, s.totalAudioEnergy || 0);
            prev.lost = (prev.lost || 0) + (s.packetsLost || 0);
          } else if (t === 'outbound-rtp' && !s.isRemote) {
            const prev = item.out[kind] || (item.out[kind] = { bytes: 0, frames: 0, w: 0, h: 0 });
            prev.bytes = Math.max(prev.bytes, s.bytesSent || 0);
            prev.frames = Math.max(prev.frames, s.framesEncoded || 0);
            prev.w = Math.max(prev.w, s.frameWidth || 0);
            prev.h = Math.max(prev.h, s.frameHeight || 0);
          } else if (t === 'media-source') {
            item.src.push({ kind: s.kind, w: s.width || 0, h: s.height || 0, fps: s.framesPerSecond || 0 });
          }
        });
        out.push(item);
      }
      return out;
    },
    videoElements() {
      return this.all('video').map(v => ({
        w: v.videoWidth, h: v.videoHeight, paused: v.paused, t: v.currentTime,
        ready: v.readyState, src: !!v.srcObject,
      }));
    },
  };
})();`;

export async function launch({ name, port, headless = true, extra = [] }) {
  fs.mkdirSync(TMP, { recursive: true });
  const dir = path.join(TMP, `chrome-${name}`);
  fs.rmSync(dir, { recursive: true, force: true });
  const args = [
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${dir}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding',
    '--disable-backgrounding-occluded-windows',
    '--autoplay-policy=no-user-gesture-required',
    '--use-fake-device-for-media-stream',
    '--use-fake-ui-for-media-stream',
    '--window-size=1360,860',
    '--window-position=0,0',
    '--disable-features=Translate,MediaRouter',
    ...(headless ? ['--headless=new'] : []),
    ...extra,
    'about:blank',
  ];
  const proc = spawn(CHROME, args, { stdio: 'ignore' });
  for (let i = 0; i < 150; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${port}/json/version`);
      if (r.ok) return { proc, port, name };
    } catch {}
    await sleep(100);
  }
  proc.kill();
  throw new Error(`Chrome ${name} não abriu a porta ${port}`);
}

export class Page {
  static async open(port) {
    const r = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' });
    const info = await r.json();
    const p = new Page(info.webSocketDebuggerUrl);
    await p.connect();
    return p;
  }

  constructor(url) {
    this.url = url;
    this.id = 0;
    this.pending = new Map();
    this.errors = [];
    this.console = [];
  }

  async connect() {
    this.ws = new WebSocket(this.url);
    await new Promise((res, rej) => {
      this.ws.addEventListener('open', res, { once: true });
      this.ws.addEventListener('error', rej, { once: true });
    });
    this.ws.addEventListener('message', ev => {
      const m = JSON.parse(ev.data);
      if (m.id && this.pending.has(m.id)) {
        const { res, rej } = this.pending.get(m.id);
        this.pending.delete(m.id);
        if (m.error) rej(new Error(`${m.error.message} (${JSON.stringify(m.error.data || '')})`));
        else res(m.result);
        return;
      }
      if (m.method === 'Runtime.exceptionThrown') {
        const d = m.params.exceptionDetails;
        this.errors.push((d.exception && (d.exception.description || d.exception.value)) || d.text);
      } else if (m.method === 'Runtime.consoleAPICalled') {
        const text = m.params.args.map(a => a.value ?? a.description ?? '').join(' ');
        this.console.push(`${m.params.type}: ${text}`);
        if (m.params.type === 'error') this.errors.push(`console.error: ${text}`);
      } else if (m.method === 'Log.entryAdded' && m.params.entry.level === 'error') {
        this.errors.push(`log: ${m.params.entry.text} ${m.params.entry.url || ''}`);
      }
    });
  }

  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((res, rej) => {
      this.pending.set(id, { res, rej });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async init() {
    await this.send('Page.enable');
    await this.send('Runtime.enable');
    await this.send('Log.enable');
    await this.send('Page.addScriptToEvaluateOnNewDocument', { source: BRIDGE });
    await this.send('Emulation.setDeviceMetricsOverride', { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
  }

  async goto(url) {
    await this.send('Page.navigate', { url });
    await sleep(300);
  }

  async eval(expression) {
    const r = await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true, userGesture: true });
    if (r.exceptionDetails) {
      const d = r.exceptionDetails;
      throw new Error(`eval falhou: ${(d.exception && (d.exception.description || d.exception.value)) || d.text}\n${expression.slice(0, 300)}`);
    }
    return r.result ? r.result.value : undefined;
  }

  async waitFor(expression, { timeout = 20000, label = expression, interval = 120 } = {}) {
    const start = Date.now();
    let last;
    while (Date.now() - start < timeout) {
      try {
        last = await this.eval(expression);
        if (last) return last;
      } catch (e) {
        last = e.message;
      }
      await sleep(interval);
    }
    throw new Error(`timeout esperando: ${label} (último: ${JSON.stringify(last)})`);
  }

  /** Espera um predicado JS sobre o documento, ex.: waitExpr('!!__e2e.byText("button","Criar")'). */
  waitExpr(expression, opts) {
    return this.waitFor(`(() => { try { return (${expression}); } catch (e) { return false; } })()`, opts);
  }

  async box(jsExpr) {
    const b = await this.eval(`(() => { const el = (${jsExpr}); if (!el) return null; el.scrollIntoView({ block: 'nearest', inline: 'center' }); const r = el.getBoundingClientRect(); if (!r.width && !r.height) return null; return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    if (!b) throw new Error(`elemento não encontrado/clicável: ${jsExpr}`);
    return b;
  }

  async click(jsExpr, { button = 'left' } = {}) {
    const { x, y } = await this.box(jsExpr);
    await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button, clickCount: 1 });
    await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button, clickCount: 1 });
    await sleep(60);
  }

  async contextClick(jsExpr) {
    const { x, y } = await this.box(jsExpr);
    await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'right', clickCount: 1 });
    await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'right', clickCount: 1 });
    await sleep(60);
  }

  async fill(jsExpr, value) {
    const ok = await this.eval(`__e2e.fill((${jsExpr}), ${JSON.stringify(value)})`);
    if (!ok) throw new Error(`campo não encontrado: ${jsExpr}`);
    await sleep(40);
  }

  async key(key, code, vk, modifiers = 0) {
    const base = { key, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers };
    await this.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...base });
    if (key === 'Enter') await this.send('Input.dispatchKeyEvent', { type: 'char', text: '\r', ...base });
    await this.send('Input.dispatchKeyEvent', { type: 'keyUp', ...base });
    await sleep(60);
  }

  async screenshot(name) {
    fs.mkdirSync(path.join(TMP, 'shots'), { recursive: true });
    const file = path.join(TMP, 'shots', `${name}.png`);
    const r = await this.send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(file, Buffer.from(r.data, 'base64'));
    return file;
  }

  async setViewport(width, height, mobile = false) {
    await this.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile });
  }

  close() {
    try { this.ws.close(); } catch {}
  }
}

export const byText = (sel, text) => `__e2e.byText(${JSON.stringify(sel)}, ${JSON.stringify(text)})`;
export const inDialog = (sel, text) => `__e2e.byText(${JSON.stringify(sel)}, ${JSON.stringify(text)}, document.querySelector('.dialog'))`;
export const fieldInDialog = (label, root = '.dialog') =>
  `(() => { const root = document.querySelector(${JSON.stringify(root)}); if (!root) return null; const l = [...root.querySelectorAll('label')].find(l => l.textContent.trim().startsWith(${JSON.stringify(label)})); return l ? l.querySelector('input, textarea, select') : null; })()`;
export const field = label =>
  `(() => { const l = [...document.querySelectorAll('label')].find(l => l.textContent.trim().startsWith(${JSON.stringify(label)})); return l ? l.querySelector('input, textarea, select') : null; })()`;

export { sleep };
