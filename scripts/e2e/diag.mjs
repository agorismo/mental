import { launch, Page, byText, inDialog, fieldInDialog, sleep } from './lib.mjs';
const BASE = process.env.E2E_URL || 'http://127.0.0.1:7800';
const user = 'diag' + Date.now().toString(36).slice(-5);
const host = new URL(BASE).hostname;
const extra = ['--auto-select-tab-capture-source-by-title=Mental'];
if (!/^(127\.|localhost$)/.test(host)) extra.push('--unsafely-treat-insecure-origin-as-secure=' + new URL(BASE).origin);
const a = await launch({ name: 'diag', port: 9340, headless: process.env.E2E_HEADED !== '1', extra });
const p = await Page.open(9340);
await p.init();
try {
  await p.goto(BASE + '/');
  await p.waitExpr(`!!document.querySelector('.auth-card')`);
  await p.click(byText('button', 'Criar uma conta'));
  await p.waitExpr(`!!document.querySelector('.auth-card input[type=password]')`);
  await p.fill(`document.querySelector('.auth-card input[autocomplete=username]')`, user);
  await p.fill(fieldInDialog('Nome de exibição', '.auth-card'), 'Diag');
  await p.fill(`document.querySelector('.auth-card input[type=password]')`, 'senha-forte-123');
  await p.click(byText('button', 'Criar conta'));
  await p.waitExpr(`!!document.querySelector('.rail')`);
  await p.click(`document.querySelector('.rail-item.add')`);
  await p.waitExpr(`!!document.querySelector('.dialog')`);
  await p.click(inDialog('button', 'Criar servidor'));
  await p.waitExpr(`__e2e.byText('.channel-main .name', 'Geral')`);
  await sleep(400);
  await p.click(`(() => [...document.querySelectorAll('.channel')].find(r => r.querySelector('.channel-main .name')?.textContent === 'Geral')?.querySelector('.channel-main'))()`);
  await sleep(6000);
  const info = await p.eval(`(async () => {
    const out = [];
    for (const pc of window.__pcs) {
      const s = { state: pc.connectionState, ice: pc.iceConnectionState, gather: pc.iceGatheringState, sig: pc.signalingState };
      s.local = (pc.localDescription?.sdp || '').split('\\n').filter(l => /candidate|mid|m=|ice-ufrag|setup|fingerprint/.test(l)).slice(0, 20);
      s.remote = (pc.remoteDescription?.sdp || '').split('\\n').filter(l => /candidate|mid|m=|ice-ufrag|setup|fingerprint/.test(l)).slice(0, 20);
      const rep = await pc.getStats();
      s.pairs = [];
      rep.forEach(x => { if (x.type === 'candidate-pair') s.pairs.push({ state: x.state, nom: x.nominated, req: x.requestsSent, resp: x.responsesReceived, sent: x.bytesSent, recv: x.bytesReceived, err: x.lastPacketSentTimestamp ? undefined : x.consentRequestsSent }); });
      s.localCands = []; s.remoteCands = [];
      rep.forEach(x => { if (x.type === 'local-candidate') s.localCands.push(x.candidateType + ' ' + x.address + ':' + x.port + ' ' + x.protocol + ' ' + (x.url || '')); if (x.type === 'remote-candidate') s.remoteCands.push(x.candidateType + ' ' + x.address + ':' + x.port + ' ' + x.protocol); });
      out.push(s);
    }
    return out;
  })()`);
  console.log(JSON.stringify(info, null, 1));
  console.log('errors', p.errors);
} catch (e) { console.log('ERR', e.message); console.log('errors', p.errors); }
p.close(); a.proc.kill();
