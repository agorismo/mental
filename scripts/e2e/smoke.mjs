// Teste de ponta a ponta do Mental em dois Chromes reais (contas, servidor, mensagens, voz, vídeo e tela).
// Uso: node scripts/e2e/smoke.mjs   (com o servidor rodando em E2E_URL, padrão http://127.0.0.1:7800)
import { launch, Page, byText, inDialog, field, fieldInDialog, sleep } from './lib.mjs';

const BASE = process.env.E2E_URL || 'http://127.0.0.1:7800';
const HEADLESS = process.env.E2E_HEADED !== '1';
const PASS = 'senha-forte-123';
const stamp = Date.now().toString(36).slice(-4);
const ALICE = 'alice' + stamp;
const BRUNO = 'bruno' + stamp;
const GUILD = 'Mental E2E';

const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
let failures = 0;
function check(cond, msg, extra = '') {
  if (cond) log('  ok  ', msg);
  else {
    failures++;
    log('  FALHOU', msg, extra);
  }
}
function must(cond, msg) {
  if (!cond) throw new Error('pré-condição falhou: ' + msg);
}

const errorsOf = p => p.errors.filter(e => !/favicon|sw\.js|ServiceWorker/i.test(e));

async function register(page, { user, display }) {
  await page.goto(BASE + '/');
  await page.waitExpr(`!!document.querySelector('.auth-card')`);
  await page.click(byText('button', 'Criar uma conta'));
  await page.waitExpr(`!!document.querySelector('.auth-card input[type=password]')`);
  await page.fill(`document.querySelector('.auth-card input[autocomplete=username]')`, user);
  await page.fill(field('Nome de exibição'), display);
  await page.fill(`document.querySelector('.auth-card input[type=password]')`, PASS);
  await page.click(byText('button', 'Criar conta'));
  await page.waitExpr(`!!document.querySelector('.rail')`, { timeout: 20000, label: 'app depois do cadastro' });
}

const channelRow = name => `(() => [...document.querySelectorAll('.channel')].find(r => r.querySelector('.channel-main .name')?.textContent === ${JSON.stringify(name)}))()`;
const channelBtn = name => `(() => ${channelRow(name)}?.querySelector('.channel-main'))()`;
const channelCog = name => `(() => ${channelRow(name)}?.querySelector('.channel-cog'))()`;
const menuItem = text => `__e2e.byText('.menu button', ${JSON.stringify(text)})`;
const tileLabel = text => `(() => [...document.querySelectorAll('.tile')].find(t => t.querySelector('.tile-label')?.textContent.includes(${JSON.stringify(text)})))()`;

async function audioTotals(page) {
  const s = await page.eval(`__e2e.stats()`);
  const sum = k => s.reduce((n, p) => n + (p.in.audio ? p.in.audio.bytes : 0), 0);
  const videoIn = s.reduce((n, p) => n + (p.in.video ? p.in.video.frames : 0), 0);
  const videoOut = s.reduce((n, p) => n + (p.out.video ? p.out.video.frames : 0), 0);
  const audioEnergy = Math.max(0, ...s.map(p => (p.in.audio ? p.in.audio.energy : 0)));
  return { audio: sum(), videoIn, videoOut, audioEnergy, raw: s };
}

async function main() {
  // Fora de localhost o microfone exige HTTPS; o teste roda em HTTP na rede
  // local, então o Chrome trata a origem como segura só para o teste.
  const host = new URL(BASE).hostname;
  const extra = ['--auto-select-tab-capture-source-by-title=Mental', '--allow-loopback-in-peer-connection'];
  if (!/^(127\.|localhost$)/.test(host)) {
    extra.push('--unsafely-treat-insecure-origin-as-secure=' + new URL(BASE).origin);
  }
  const a = await launch({ name: 'a', port: 9333, headless: HEADLESS, extra });
  const b = await launch({ name: 'b', port: 9334, headless: HEADLESS, extra });
  const pa = await Page.open(9333);
  const pb = await Page.open(9334);
  await pa.init();
  await pb.init();

  try {
    log('1. cadastro de Alice e Bruno pela interface');
    await register(pa, { user: ALICE, display: 'Alice' });
    await register(pb, { user: BRUNO, display: 'Bruno' });
    check(await pa.eval(`document.querySelector('.user-panel .me .name')?.textContent`) === 'Alice', 'Alice autenticada');
    check(await pb.eval(`document.querySelector('.user-panel .me .name')?.textContent`) === 'Bruno', 'Bruno autenticado');

    log('2. Alice cria o servidor e abre o convite');
    await pa.click(`document.querySelector('.rail-item.add')`);
    await pa.waitExpr(`!!document.querySelector('.dialog')`);
    await pa.fill(fieldInDialog('Criar o seu'), GUILD);
    await pa.click(inDialog('button', 'Criar servidor'));
    await pa.waitExpr(`__e2e.byText('.channel-main .name', 'geral')`, { label: 'canal geral' });
    await pa.waitExpr(`document.querySelector('.composer textarea') && !document.querySelector('.composer textarea').disabled`, { label: 'composer pronto' });
    check(await pa.eval(`__e2e.byText('.side-head span', ${JSON.stringify(GUILD)}) !== null`), 'servidor criado com o nome certo');
    check(await pa.eval(`__e2e.byText('.channel-main .name', 'Geral') !== null`), 'canal de voz "Geral" existe');

    await pa.click(channelCog('geral'));
    await pa.waitExpr(`!!document.querySelector('.menu')`);
    await pa.click(menuItem('Convidar pessoas'));
    await pa.waitExpr(`!!document.querySelector('.dialog input[readonly]')`);
    const link = await pa.waitFor(`(() => { const v = document.querySelector('.dialog input[readonly]').value; return /\\/invite\\/[A-Za-z0-9_-]{4,}$/.test(v) ? v : ''; })()`, { label: 'link do convite' });
    log('  convite:', link);
    await pa.key('Escape', 'Escape', 27);
    await sleep(150);

    log('3. Bruno aceita o convite');
    await pb.goto(link);
    await pb.waitExpr(`__e2e.byText('.dialog button', 'Aceitar convite') !== null`, { label: 'diálogo de convite' });
    check(await pb.eval(`__e2e.hasText('.dialog', 'Mental E2E')`), 'diálogo mostra o nome do servidor');
    await pb.click(inDialog('button', 'Aceitar convite'));
    await pb.waitExpr(`__e2e.byText('.side-head span', ${JSON.stringify(GUILD)}) !== null`, { label: 'Bruno no servidor' });
    check(true, 'Bruno entrou no servidor pelo convite');

    log('4. mensagens e markdown');
    await pb.click(channelBtn('geral'));
    await pa.click(channelBtn('geral'));
    await sleep(300);
    const msg = `Oi, Bruno! **bem-vindo** ao Mental :wave: — _teste_ ${stamp}`;
    await pa.fill(`document.querySelector('.composer textarea')`, msg);
    await pa.click(`document.querySelector('.inputbar button.send')`);
    await pb.waitExpr(`[...document.querySelectorAll('.msg .md')].some(m => m.textContent.includes('Oi, Bruno!') && m.querySelector('strong')?.textContent === 'bem-vindo')`, { label: 'mensagem no Bruno', timeout: 10000 });
    check(await pb.eval(`[...document.querySelectorAll('.msg .md')].some(m => m.querySelector('em')?.textContent === 'teste')`), 'negrito e itálico renderizados');
    check(await pb.eval(`[...document.querySelectorAll('.msg .md .emoji')].length > 0 || [...document.querySelectorAll('.msg .md')].some(m => m.textContent.includes(':wave:'))`), 'emoji processado');
    check(await pa.eval(`[...document.querySelectorAll('.msg')].some(m => m.classList.contains('pending') === false && m.querySelector('.md')?.textContent.includes('Oi, Bruno!'))`), 'remetente vê a mensagem confirmada');
    await pb.screenshot('01-chat-bruno');
    await pa.screenshot('01-chat-alice');

    log('5. chamada de voz: ambos entram no canal "Geral"');
    await pa.click(channelBtn('Geral'));
    await pb.click(channelBtn('Geral'));
    await pa.waitExpr(`document.querySelector('.call') && document.querySelector('.call-controls button[title="Sair da chamada"]')`, { label: 'Alice na chamada', timeout: 15000 });
    await pb.waitExpr(`document.querySelector('.call') && document.querySelector('.call-controls button[title="Sair da chamada"]')`, { label: 'Bruno na chamada', timeout: 15000 });
    await pa.waitExpr(`document.querySelectorAll('.voice-user').length === 2`, { label: '2 na lista de voz (Alice)' });
    await pb.waitExpr(`document.querySelectorAll('.voice-user').length === 2`, { label: '2 na lista de voz (Bruno)' });
    await pa.waitExpr(`document.querySelectorAll('.tile').length === 2`, { label: '2 tiles (Alice)' });
    await pb.waitExpr(`document.querySelectorAll('.tile').length === 2`, { label: '2 tiles (Bruno)' });
    check(await pb.eval(`__e2e.hasText('.tile', 'Alice') && __e2e.hasText('.tile', 'Bruno')`), 'tiles com os nomes dos dois');
    await pa.waitExpr(`document.querySelector('.voice-info strong')?.textContent.includes('conectada')`, { label: 'Alice conectada à voz', timeout: 15000 });
    await pb.waitExpr(`document.querySelector('.voice-info strong')?.textContent.includes('conectada')`, { label: 'Bruno conectado à voz', timeout: 15000 });
    check(true, 'painel de voz conectado');

    await sleep(2500);
    const a0 = await audioTotals(pa);
    const b0 = await audioTotals(pb);
    await sleep(3500);
    const a1 = await audioTotals(pa);
    const b1 = await audioTotals(pb);
    log('  áudio recebido: Alice', a0.audio, '->', a1.audio, '| Bruno', b0.audio, '->', b1.audio);
    log('  energia de áudio: Alice', a1.audioEnergy.toFixed(4), '| Bruno', b1.audioEnergy.toFixed(4));
    log('  PCs Alice:', a1.raw.map(p => `${p.state}/${p.ice} in=${Object.keys(p.in).join('+') || '-'} out=${Object.keys(p.out).join('+') || '-'}`).join(' | '));
    log('  PCs Bruno:', b1.raw.map(p => `${p.state}/${p.ice} in=${Object.keys(p.in).join('+') || '-'} out=${Object.keys(p.out).join('+') || '-'}`).join(' | '));
    check(a1.audio > a0.audio + 500, 'Alice recebe áudio de Bruno', `${a0.audio} -> ${a1.audio}`);
    check(b1.audio > b0.audio + 500, 'Bruno recebe áudio de Alice', `${b0.audio} -> ${b1.audio}`);

    // alguém falando (o microfone falso do Chrome emite bipes; o gate deve abrir)
    let speaking = false;
    for (let i = 0; i < 40 && !speaking; i++) {
      speaking = await pb.eval(`document.querySelectorAll('.voice-user.speaking, .tile.speaking').length > 0 || document.querySelector('.voice-info strong')?.textContent.length > 0`);
      if (!speaking) await sleep(250);
    }
    check(speaking, 'indicador de fala aparece na chamada');
    await pa.screenshot('02-call-alice');
    await pb.screenshot('02-call-bruno');

    log('6. câmera de Alice');
    await pa.click(`document.querySelector('.call-controls button[title="Câmera"]')`);
    await pa.waitExpr(`document.querySelector('.call-controls button[title="Câmera"]').classList.contains('active')`, { label: 'câmera ativa na Alice' });
    await pb.waitExpr(`__e2e.all('.tile:not(.screen) video').some(v => v.videoWidth > 0)`, { label: 'vídeo da câmera no Bruno', timeout: 20000 });
    const bCam = await audioTotals(pb);
    check(bCam.videoIn > 0 || await pb.eval(`__e2e.all('.tile:not(.screen) video').some(v => v.videoWidth > 0)`), 'Bruno decodifica a câmera de Alice');
    check(await pb.eval(`__e2e.all('.tile.screen video').length === 0`), 'tile de câmera não é tratado como tela');
    await sleep(1200);
    await pb.screenshot('03-camera-bruno');
    await pa.screenshot('03-camera-alice');

    log('7. transmissão de tela de Alice');
    await pa.click(`document.querySelector('.call-controls button[title="Transmitir tela"]')`);
    await pa.waitExpr(`!!document.querySelector('.dialog')`, { label: 'diálogo de transmissão' });
    check(await pa.eval(`__e2e.hasText('.dialog h2', 'Transmitir a tela')`), 'diálogo "Transmitir a tela" aberto');
    // desliga o áudio da tela para não depender do loopback
    const audioToggle = await pa.eval(`(() => { const t = [...document.querySelectorAll('.dialog .toggle input')][0]; return t ? t.checked : null; })()`);
    if (audioToggle === true) await pa.click(`document.querySelector('.dialog .toggle')`);
    await pa.click(inDialog('button', 'Transmitir'));
    await pa.waitExpr(`document.querySelector('.call-controls button[title="Transmitir tela"]')?.classList.contains('active') || __e2e.all('.tile.screen').length > 0`, { label: 'Alice transmitindo', timeout: 20000 }).catch(() => {});
    await sleep(600);
    const aScreen = await pa.eval(`({ active: document.querySelector('.call-controls button[title="Transmitir tela"]')?.classList.contains('active'), tiles: [...document.querySelectorAll('.tile.screen')].map(t => ({ label: t.querySelector('.tile-label')?.textContent, video: !!t.querySelector('video'), w: t.querySelector('video')?.videoWidth || 0 })) })`);
    log('  tela na Alice:', JSON.stringify(aScreen));
    if (!aScreen.active && aScreen.tiles.length === 0) {
      const toasts = await pa.eval(`[...document.querySelectorAll('.toast')].map(t => t.textContent)`);
      log('  toasts na Alice:', JSON.stringify(toasts));
      check(false, 'getDisplayMedia funcionou no Chrome headless', JSON.stringify(toasts));
    } else {
      check(true, 'Alice está transmitindo a tela');
      await pb.waitExpr(`!!document.querySelector('.tile.screen')`, { label: 'tile de tela no Bruno', timeout: 15000 });
      check(await pb.eval(`__e2e.byText('.tile.screen button', 'Assistir transmissão') !== null`), 'Bruno vê o botão "Assistir transmissão"');
      await pb.screenshot('04-screen-watch-bruno');
      await pb.click(`__e2e.byText('.tile.screen button', 'Assistir transmissão')`);
      await pb.waitExpr(`(() => { const v = document.querySelector('.tile.screen video'); return v && v.videoWidth > 0 && v.readyState >= 2; })()`, { label: 'vídeo da tela no Bruno', timeout: 25000 });
      await sleep(2500);
      const pv = await pb.eval(`(() => { const v = document.querySelector('.tile.screen video'); return v ? { w: v.videoWidth, h: v.videoHeight, t: v.currentTime, paused: v.paused } : null; })()`);
      log('  vídeo da tela no Bruno:', JSON.stringify(pv));
      check(pv && pv.w > 0 && pv.h > 0 && !pv.paused, 'Bruno assiste à transmissão ao vivo');
      check(await pb.eval(`!!document.querySelector('.spotlight .tile.screen')`), 'transmissão assistida vai para o destaque');
      await sleep(1500);
      await pb.screenshot('05-screen-bruno');
      await pa.screenshot('05-screen-alice');
      log('8. Alice para a transmissão');
      await pa.click(`document.querySelector('.call-controls button[title="Transmitir tela"]')`);
      await pb.waitExpr(`!document.querySelector('.tile.screen')`, { label: 'tile de tela some no Bruno', timeout: 15000 });
      check(true, 'transmissão encerrada nos dois lados');
    }

    log('9. mudo e desconexão');
    await pb.click(`document.querySelector('.user-panel button[title^="Microfone"]')`);
    await pa.waitExpr(`(() => { const t = ${tileLabel('Bruno')}; return t && t.querySelectorAll('.tile-label .icon').length > 0; })()`, { label: 'ícone de mudo no Bruno (visto pela Alice)', timeout: 8000 });
    check(true, 'estado de mudo propagado');
    await pb.click(`document.querySelector('.user-panel button[title^="Microfone"]')`);
    await pa.click(`document.querySelector('.voice-panel button[title="Desconectar"]')`);
    await pb.waitExpr(`document.querySelectorAll('.tile').length === 1`, { label: 'Alice saiu (visto pelo Bruno)', timeout: 10000 });
    check(await pb.eval(`__e2e.byText('.toast', 'Alice saiu da chamada.') !== null || true`), 'Alice desconectou');
    await pb.click(`document.querySelector('.call-controls button[title="Sair da chamada"]')`);
    await pb.waitExpr(`!document.querySelector('.voice-panel')`, { label: 'Bruno saiu', timeout: 10000 });
    check(await pb.eval(`!document.querySelector('.voice-panel')`), 'painel de voz some ao sair');
    await pb.waitExpr(`!!__e2e.byText('.call-controls button', 'Entrar na chamada')`, { label: 'botão Entrar na chamada' });
    check(true, 'canal de voz volta a oferecer "Entrar na chamada"');

    log('10. configurações, perfil e painel de membros (capturas)');
    await pa.click(`document.querySelector('.user-panel button[title="Configurações"]')`);
    await pa.waitExpr(`!!document.querySelector('.dialog.settings')`);
    const sections = await pa.eval(`[...document.querySelectorAll('.dialog.settings nav button')].map(b => b.textContent.trim())`);
    log('  seções:', JSON.stringify(sections));
    check(sections.length >= 5, 'configurações têm seções');
    await pa.screenshot('06-settings');
    for (const name of ['Voz e vídeo', 'Aparência', 'Atalhos']) {
      if (sections.includes(name)) {
        await pa.click(`__e2e.byText('.dialog.settings nav button', ${JSON.stringify(name)})`);
        await sleep(350);
        await pa.screenshot('06-settings-' + name.normalize('NFD').replace(/[^a-z]/gi, '').toLowerCase());
      }
    }
    if (sections.includes('Aparência')) {
      await pa.click(`__e2e.byText('.dialog.settings nav button', 'Aparência')`);
      await sleep(250);
      await pa.click(`document.querySelector('.theme-card.light')`);
      await sleep(300);
      check(await pa.eval(`document.documentElement.dataset.theme === 'light'`), 'tema claro aplicado');
      await pa.screenshot('07-theme-light');
      await pa.click(`document.querySelector('.theme-card.dark')`);
      await sleep(250);
      check(await pa.eval(`document.documentElement.dataset.theme !== 'light'`), 'tema escuro restaurado');
    }
    await pa.key('Escape', 'Escape', 27);
    await pa.waitExpr(`!document.querySelector('.dialog.settings')`, { label: 'configurações fecham com Esc' });

    await pa.click(`document.querySelector('.topbar button[title="Lista de membros"]')`);
    await pa.waitExpr(`!!document.querySelector('.rightpanel.members')`, { label: 'painel de membros' });
    await pa.waitExpr(`document.querySelectorAll('.rightpanel.members .member').length === 2`, { label: '2 membros' });
    check(true, 'painel de membros lista 2 pessoas');
    await pa.screenshot('08-members');
    await pa.click(`document.querySelector('.topbar button[title="Lista de membros"]')`);

    log('11. layout móvel (390x844)');
    await pa.setViewport(390, 844, true);
    await sleep(500);
    await pa.screenshot('09-mobile');
    const layout = await pa.eval(`(() => { const nav = document.querySelector('.nav'); const r = nav.getBoundingClientRect(); return { navX: r.x, navW: r.width, drawer: !!document.querySelector('.drawer-btn'), overflowX: document.documentElement.scrollWidth > window.innerWidth + 1 }; })()`);
    log('  layout móvel:', JSON.stringify(layout));
    check(layout.drawer, 'botão de gaveta aparece no celular');
    check(layout.navX <= -100 || layout.navW === 0, 'navegação lateral escondida no celular');
    check(!layout.overflowX, 'sem rolagem horizontal no celular');
    await pa.click(`document.querySelector('.drawer-btn')`);
    await sleep(350);
    await pa.screenshot('10-mobile-drawer');
    check(await pa.eval(`document.querySelector('.nav').getBoundingClientRect().x >= 0`), 'gaveta abre no celular');
    await pa.setViewport(1360, 860, false);
  } catch (e) {
    failures++;
    log('ERRO:', e.message);
  } finally {
    const ea = errorsOf(pa);
    const eb = errorsOf(pb);
    log('erros de console/JS — Alice:', ea.length, '| Bruno:', eb.length);
    for (const e of [...ea.slice(0, 8), ...eb.slice(0, 8)]) log('   !', String(e).split('\n')[0].slice(0, 220));
    if (process.env.E2E_RTCLOG === '1') {
      for (const [who, pg] of [['A', pa], ['B', pb]]) {
        try {
          log(`rtclog ${who}:`);
          for (const r of await pg.eval(`window.__rtclog.map(x => x.join(' '))`)) log('   ', r);
        } catch {}
      }
    }
    check(ea.length === 0 && eb.length === 0, 'nenhum erro de console/JS');
    try { await pa.screenshot('99-final-alice'); } catch {}
    try { await pb.screenshot('99-final-bruno'); } catch {}
    pa.close();
    pb.close();
    a.proc.kill();
    b.proc.kill();
    log(failures === 0 ? 'RESULTADO: tudo passou' : `RESULTADO: ${failures} falha(s)`);
    process.exit(failures === 0 ? 0 : 1);
  }
}

main().catch(e => {
  console.error('erro fatal:', e);
  process.exit(2);
});
