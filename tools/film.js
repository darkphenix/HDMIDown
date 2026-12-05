// Filme le démonstrateur (http://127.0.0.1:8790/insta) en vidéo verticale 1080×1920 (Instagram)
// pendant un transfert. Trois temps :
//  1. enregistrement : pendant le transfert, /stats et /frame sont relevés toutes les 100 ms
//     (avec leur heure), et gardés dans un dossier (--garder, par défaut <sortie>.enr/) ;
//  2. rendu : la page est rejouée dans Chrome sans fenêtre, image par image (?replay) : à chaque
//     1/30 s on lui donne l'état enregistré, on fait avancer ses animations d'autant, et on
//     photographie. Montage : accroche tapée à la machine (~4 s) → démonstrateur (le transfert)
//     → carton de fin (~4 s) ;
//  3. musique originale synthétisée et calée sur ces instants (tools/musique.py), mixée à −14 LUFS.
// Lancer avant le transfert (ou `hdmidown get … --film sortie.mp4`, qui fait tout) :
//   node tools/film.js sortie.mp4 [--attente 120] [--avant 1.5] [--apres 2.5] [--port 8790] [--fps 30]
//                                 [--garder DOSSIER] [--sans-musique]
// Refaire le montage d'un enregistrement gardé, sans nouveau transfert (--son-seul : ne refait
// que la musique, sur l'image déjà rendue) :
//   node tools/film.js sortie.mp4 --rejouer DOSSIER [--son-seul]
const {spawn, spawnSync} = require('child_process'), fs = require('fs'), os = require('os'), path = require('path'), http = require('http');
const args = process.argv.slice(2), out = path.resolve(args[0] || 'hdmidown-insta.mp4');
const opt = (k, d) => { const i = args.indexOf('--' + k); return i >= 0 ? args[i + 1] : d; };
const WAIT = +opt('attente', 120), BEFORE = +opt('avant', 1.5), AFTER = +opt('apres', 2.5), PORT = +opt('port', 8790), FPS = +opt('fps', 30);
const KEEP = path.resolve(opt('garder', out.replace(/\.mp4$/i, '') + '.enr')), REPLAY = opt('rejouer', null);
const MUSIC = !args.includes('--sans-musique'), SOUND_ONLY = args.includes('--son-seul'), RECORD_ONLY = args.includes('--sans-rendu');
const FREEZE = +opt('figer', 3.6);   // secondes après le premier paquet : image figée (zoom expliqué)
const NO_ZOOM = args.includes('--sans-zoom');
// --apercu 12.5,20 : seulement ces instants (en secondes de vidéo), en JPEG à côté de la sortie.
const STILLS = opt('apercu', null) ? opt('apercu').split(',').map(Number) : null;
const W = 1080, H = 1920;
const ROOT = path.join(__dirname, '..');
const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'hdmidown-film-'));
const sleep = (ms) => new Promise(r => setTimeout(r, ms));
const base = `http://127.0.0.1:${PORT}`;
const log = (m) => console.error('film : ' + m);
const nf = (v, d) => v.toLocaleString('fr-FR', {minimumFractionDigits: d, maximumFractionDigits: d});
const mo = (b) => nf(b / 1e6, b >= 1e8 ? 0 : 1) + ' Mo';

async function record() {
  const t0 = Date.now();
  for (;;) {
    try { if ((await fetch(base + '/insta')).ok) break; } catch (e) {}
    if (Date.now() - t0 > WAIT * 1000) throw new Error('tableau de bord introuvable');
    await sleep(100);
  }
  log('enregistrement…');
  fs.rmSync(KEEP, {recursive: true, force: true}); fs.mkdirSync(KEEP, {recursive: true});
  const stats = [], frames = [], ts = Date.now();
  let finalAt = null, lastFrame = null, fails = 0, zoom = null;
  for (;;) {
    const t = (Date.now() - ts) / 1000;
    const [s, f] = await Promise.all([
      fetch(base + '/stats').then(r => r.text()).catch(() => null),
      fetch(base + '/frame').then(r => r.arrayBuffer()).then(b => Buffer.from(b)).catch(() => null)]);
    if (s == null) { if (++fails > 5) break; } else fails = 0;
    if (s && s !== 'null') {
      const st = JSON.parse(s);
      delete st.map;   // carte des paquets : inutile ici et volumineuse
      stats.push([t, st]);
      if (st.final && finalAt == null) finalAt = t;
      // Image figée pour le zoom expliqué : le récepteur garde la prochaine image décodée,
      // en pleine résolution, avec le détail de ses calculs (voir /zoom dans recv/src/view.rs).
      if (!zoom && st.got > 0 && st.elapsed >= FREEZE && !st.final) {
        zoom = {armAt: t};
        await fetch(base + '/zoom/arm').catch(() => {});
      }
    }
    if (zoom && zoom.at == null) {
      const z = await fetch(base + '/zoom').then(r => r.text()).catch(() => null);
      if (z && z !== 'null') {
        const fr = Buffer.from(await (await fetch(base + '/zoom/frame')).arrayBuffer());
        fs.writeFileSync(path.join(KEEP, 'zoom.json'), z); fs.writeFileSync(path.join(KEEP, 'zoom.bin'), fr);
        zoom.at = t; zoom.elapsed = JSON.parse(z).elapsed;
        log(`image figée à ${nf(zoom.elapsed, 2)} s du premier paquet`);
      }
    }
    if (f && f.length > 8 && !(lastFrame && f.equals(lastFrame))) {
      const name = `f${frames.length}.bin`;
      fs.writeFileSync(path.join(KEEP, name), f); frames.push([t, name]); lastFrame = f;
    }
    if (finalAt != null && t > finalAt + 0.5) break;
    if (t > WAIT * 10) break;
    await sleep(Math.max(0, 100 - (Date.now() - ts - t * 1000)));
  }
  if (finalAt == null) throw new Error('fin du transfert non vue (récepteur arrêté ?)');
  fs.writeFileSync(path.join(KEEP, 'enr.json'), JSON.stringify({stats, frames, finalAt, zoom: zoom && zoom.at != null ? zoom : null}));
  log(`enregistrement gardé : ${KEEP}`);
  return {stats, frames, finalAt, dir: KEEP};
}

function load(dir) {
  const r = JSON.parse(fs.readFileSync(path.join(dir, 'enr.json'), 'utf8'));
  return {...r, dir};
}

// La page du démonstrateur, prise dans le source du récepteur (toujours la dernière version).
function page() {
  const src = fs.readFileSync(path.join(ROOT, 'recv', 'src', 'view.rs'), 'utf8');
  const i = src.indexOf('const INSTA: &str = r#"') + 'const INSTA: &str = r#"'.length;
  return src.slice(i, src.indexOf('"#;', i));
}

// Arrêt sur image : zoom expliqué dans l'image figée par le récepteur (zoom.json : ses mesures,
// son étalonnage, ses décisions et ses erreurs, bande par bande). Durées en temps musicaux
// (spb : secondes par temps) pour que la musique reste calée. Rend les étapes (textes), la
// caméra (images clés, en pixels de l'image) et les données affichées.
function zoomPlan(z, spb, fin) {
  const fmt = (v) => String(v).replace(/\B(?=(\d{3})+(?!\d))/g, '\u202f'), bin = (v, n) => v.toString(2).padStart(n, '0');
  // Bande expliquée : celle d'une erreur de luminosité (hors niveaux extrêmes, que la carte
  // écrête) proche du début de bande et du milieu de l'image, pour un trajet de caméra court.
  let best = null;
  for (const b of z.bands) for (const [x, y, m, dec, tru] of b.yerr) {
    if (Math.min(dec, tru) === 0 || Math.max(dec, tru) === z.ly - 1) continue;
    const score = Math.hypot(x - z.m - 2 * z.p0, (y - b.y0) * 8) + Math.abs(b.band - z.bands_n / 2) * 6;
    if (!best || score < best.score) best = {b, e: {x, y, m, dec, tru}, score};
  }
  const b = best ? best.b : z.bands.slice().sort((p, q) => Math.abs(p.band - z.bands_n / 2) - Math.abs(q.band - z.bands_n / 2))[0];
  const pr = b.pairs.find(q => q.d[0] === q.t[0] && q.d[1] === q.t[1] && q.s[0] === q.t[2] && q.s[1] === q.t[3]) || b.pairs[0];
  const col = pr.s[0] + z.lcb * pr.s[1];   // couleur : index Cb + 16·Cr, 8 bits (bits émis : Cr, Cb, Y2, Y1)
  const [fa, fb] = b.fit;
  const d = {w: z.w, h: z.h, r: z.r, m: z.m, bands: z.bands_n, band: b.band, y0: b.y0, index: b.index, indexTxt: fmt(b.index), corrected: b.corrected,
    pre: b.pre, fit: b.fit, ly: z.ly,
    pair: {x: pr.x, y: pr.y, m: pr.m, d: pr.d, s: [col, z.lcb * z.lcr], b: [bin(col, 8).replace(/(....)/, '$1 '), bin(pr.d[1], 5), bin(pr.d[0], 5)]},
    err: best ? {...best.e, v0: fa * best.e.dec + fb, v1: fa * best.e.tru + fb} : null};
  const pairs = z.r * z.pw - z.p0;
  const steps = [
    {id: 'bandes', beats: 6, title: `1 image = ${z.bands_n} bandes`,
      text: `Chaque bande porte un paquet du fichier : <b>${fmt(z.pcap)} octets</b>.`},
    {id: 'regle', beats: 10, title: 'Une règle par bande',
      text: `Elle commence par un motif connu : les <b>${z.ly} niveaux</b> de luminosité. Le Mac les mesure et s'étalonne.`},
    {id: 'paire', beats: 12, title: `2 pixels = ${z.kb} bits`,
      text: `La luminosité de chaque pixel (${z.ly} niveaux = <b>5 bits</b>) et une couleur commune (${z.lcb * z.lcr} nuances = <b>8 bits</b>).`},
    ...(best ? [{id: 'erreur', beats: 12, title: 'Une erreur\u00a0? Réparée.',
      text: `Ici le Mac a lu ${best.e.dec} au lieu de ${best.e.tru}. Le code correcteur répare, puis le CRC valide le paquet n° ${fmt(b.index)} <span class="ok">✓</span>`}] : []),
    {id: 'debit', beats: 8, title: `${z.bands_n} paquets × 10 images/s`,
      text: `${fmt(pairs)} paires par bande, toutes lues ainsi : <b>${nf(fin.rate, 1)} Mo/s</b>, chaque octet vérifié.`},
  ];
  for (const st of steps) st.text = st.text.replace(/ ([:?!])/g, '\u00a0$1');   // espaces insécables
  let t = 0;
  for (const st of steps) { st.t0 = t; t += st.beats * spb; }
  const len = t, T = Object.fromEntries(steps.map(st => [st.id, st.t0]));
  const whole = {cx: z.w / 2, cy: z.h / 2, s: 1040 / z.w, ax: 540, ay: 700};
  const k = (t, o) => ({t, ...o});
  const cam = [k(0, {cap: true}), k(0.6, whole), k(T.regle, whole),
    k(T.regle + 1.2, {cx: z.m + z.p0, cy: b.y0 + 6, s: 7.5, ax: 540, ay: 560}),
    k(T.paire, {cx: z.m + z.p0, cy: b.y0 + 6, s: 7.5, ax: 540, ay: 560}),
    k(T.paire + 1.2, {cx: pr.x + 1, cy: pr.y + 0.5, s: 110, ax: 540, ay: 560})];
  if (best) {
    const e = best.e, near = {cx: pr.x + 1, cy: pr.y + 0.5, s: 110, ax: 540, ay: 560};
    cam.push(k(T.erreur, near), k(T.erreur + 0.7, {cx: (pr.x + 1 + e.x + 0.5) / 2, cy: (pr.y + e.y + 1) / 2, s: 16, ax: 540, ay: 560}),
      k(T.erreur + 1.45, {cx: e.x + 0.5, cy: e.y + 0.5, s: 110, ax: 540, ay: 560}));
  }
  const {t: _, ...last} = cam[cam.length - 1];   // reste en place jusqu'à la dernière étape
  cam.push(k(T.debit, last), k(T.debit + 1.3, whole), k(len - 1.1, whole), k(len - 0.15, {cap: true}));
  const ev = {bandes: [0.35, 1.25, 1.45], regle: [0.9, 1.3, 2.75], paire: [1.1, 1.3, 1.9, 2.6, 3.4], erreur: [1.5, 2.4, 3.3], debit: [0.3]};
  const events = steps.flatMap(st => (ev[st.id] || []).map(x => st.t0 + x));
  return {len, page: {len, cam, steps: steps.map(({id, t0, title, text}) => ({id, t0, title, text})), d, flash: 0, flashA: 0.6}, events,
    stepTimes: steps.map(st => st.t0)};
}

// Plan du montage : instants (en secondes de vidéo) de chaque scène et des événements.
function plan(rec) {
  const {stats, finalAt} = rec;
  const fin = stats.find(([, st]) => st.final)[1].final;
  const first = stats.find(([, st]) => st.got > 0);
  const ta = Math.max(0, (first ? first[0] : 0) - BEFORE), tb = finalAt + AFTER;
  // Accroche : deux lignes tapées à la machine, une sous-ligne, puis sortie et flash.
  const l1 = `Copier ${mo(fin.size)} d'un PC à un Mac…`, l2 = 'avec un câble HDMI ?';
  const lines = [{text: l1, t0: 0.25, cps: 30}];
  lines.push({text: l2, t0: lines[0].t0 + l1.length / 30 + 0.3, cps: 16});
  const sub = {text: 'Pas de réseau. Pas de clé USB. Juste des images.', t0: lines[1].t0 + l2.length / 16 + 0.2};
  const hookLen = sub.t0 + 1.05;
  const hook = {lines, sub, out: hookLen - 0.3, flash: hookLen};
  const outro = {o1: `${mo(fin.size)} en ${nf(fin.secs, 1)} s`, o2: 'par un simple câble HDMI.',
    o3: 'Le PC dessine des images, la carte de capture les filme, le Mac les relit.',
    o4: `✓ identique au bit près · ${nf(fin.rate, 1)} Mo/s`, flash: 0};
  // Tempo : un nombre entier de mesures du premier paquet à la fin du transfert (116–134 BPM).
  const D = finalAt - first[0];
  const fits = (lo, hi, step) => { const r = []; for (let n = step; n < 400; n += step) if (n * 60 / D >= lo && n * 60 / D <= hi) r.push(n); return r; };
  const cands = fits(116, 134, 4).length ? fits(116, 134, 4) : fits(110, 140, 2);
  const nb = cands.length ? cands.reduce((a, b) => Math.abs(b * 60 / D - 126) < Math.abs(a * 60 / D - 126) ? b : a) : Math.max(2, Math.round(D * 2));
  const spb = D / nb;
  // Arrêt sur image sur un temps (le plus proche de l'image figée), si le récepteur en a figé une.
  let Z = null, freezeRec = tb;
  if (rec.zoom && !NO_ZOOM && fs.existsSync(path.join(rec.dir, 'zoom.json'))) {
    const j = Math.max(2, Math.round((rec.zoom.at - first[0]) / spb));
    if (first[0] + j * spb < finalAt - 1) {
      freezeRec = first[0] + j * spb;
      Z = zoomPlan(JSON.parse(fs.readFileSync(path.join(rec.dir, 'zoom.json'), 'utf8')), spb, fin);
    }
  }
  const zLen = Z ? Z.len : 0;
  const outroLen = 4.2, liveLen = tb - ta, live1 = Math.min(liveLen, freezeRec - ta);
  const total = hookLen + liveLen + zLen + outroLen;
  const freezeV = hookLen + live1, resumeV = freezeV + zLen;
  const vt = (tr) => hookLen + (tr - ta) + (tr >= freezeRec ? zLen : 0);   // temps enregistré → vidéo
  const keys = [];
  for (const l of lines) for (let i = 0; i < l.text.length; i++) if (l.text[i] !== ' ') keys.push(+(l.t0 + i / l.cps).toFixed(3));
  const outroAt = hookLen + liveLen + zLen;
  const cues = {fps: FPS, total, keys, line2: lines[1].t0, sub: sub.t0, hook_end: hookLen,
    start: vt(first[0]), final: vt(finalAt), outro: outroAt, end: total, spb,
    outro_lines: [0.05, 0.35, 0.8, 1.3].map(x => outroAt + x)};
  if (Z) Object.assign(cues, {freeze: freezeV, resume: resumeV, zoom_steps: Z.stepTimes.map(x => freezeV + x), zoom_events: Z.events.map(x => freezeV + x)});
  return {ta, tb, hook, hookLen, outro, outroLen, liveLen, live1, zLen, freezeV, resumeV, total, cues, fin, Z};
}

async function render(rec, P) {
  const {stats, frames, dir} = rec, html = page();
  const srv = http.createServer((q, r) => {
    if (q.url.startsWith('/insta')) { r.writeHead(200, {'content-type': 'text/html; charset=utf-8'}); r.end(html); return; }
    const m = q.url.match(/^\/f\/(\d+)$/);
    if (m && frames[+m[1]]) { r.writeHead(200, {'content-type': 'application/octet-stream'}); r.end(fs.readFileSync(path.join(dir, frames[+m[1]][1]))); return; }
    if (q.url === '/z/frame') { r.writeHead(200, {'content-type': 'application/octet-stream'}); r.end(fs.readFileSync(path.join(dir, 'zoom.bin'))); return; }
    r.writeHead(404); r.end();
  });
  await new Promise(ok => srv.listen(0, '127.0.0.1', ok));
  const dbg = 9333;
  const ch = spawn(CHROME, ['--headless=new', `--remote-debugging-port=${dbg}`, `--user-data-dir=${tmp}/profil`, '--hide-scrollbars',
    '--force-device-scale-factor=1', `--window-size=${W},${H}`, '--no-first-run', '--mute-audio', 'about:blank'], {stdio: 'ignore'});
  let ws;
  for (let i = 0; ; i++) {
    try {
      const pg = (await (await fetch(`http://127.0.0.1:${dbg}/json/list`)).json()).find(t => t.type === 'page');
      if (pg) { ws = new WebSocket(pg.webSocketDebuggerUrl); break; }
    } catch (e) {}
    if (i > 100) throw new Error('Chrome ne répond pas');
    await sleep(100);
  }
  await new Promise(r => ws.addEventListener('open', r, {once: true}));
  let id = 0; const waiters = new Map();
  ws.addEventListener('message', (ev) => {
    const m = JSON.parse(ev.data);
    if (m.id && waiters.has(m.id)) { const w = waiters.get(m.id); waiters.delete(m.id); m.error ? w.ko(new Error(m.error.message)) : w.ok(m.result); }
  });
  const send = (method, params = {}) => new Promise((ok, ko) => { const i = ++id; waiters.set(i, {ok, ko}); ws.send(JSON.stringify({id: i, method, params})); });
  const ev = async (expr) => {
    const r = await send('Runtime.evaluate', {expression: expr, awaitPromise: true});
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  };
  await send('Emulation.setDeviceMetricsOverride', {width: W, height: H, deviceScaleFactor: 1, mobile: false});
  await send('Page.enable');
  await send('Page.navigate', {url: `http://127.0.0.1:${srv.address().port}/insta?replay`});
  for (let i = 0; !(await ev('!!window.R && document.fonts.status === "loaded"')); i++) { if (i > 100) throw new Error('page rejouée muette'); await sleep(100); }
  if (P.Z) await ev(`R.zoomLoad('/z/frame')`);
  const seq = path.join(tmp, 'seq'); fs.mkdirSync(seq);
  const n = Math.round(P.total * FPS);
  // Images du milieu du transfert : fond animé des cartons (une nouvelle tous les 1/10 s).
  const mid = frames.map((f, i) => i).filter(i => frames[i][0] > P.ta + BEFORE + 1 && frames[i][0] < rec.finalAt - 0.5);
  let si = -1, fi = -1, bg = -1;
  log(`rendu de ${n} images (${nf(P.total, 1)} s)…`);
  for (let k = 0; k < n; k++) {
    const tv = k / FPS;
    let scene, ts, sp, t = null;   // t : instant enregistré montré (scènes « live »)
    if (tv < P.hookLen) { scene = 'hook'; ts = tv; sp = P.hook; }
    else if (tv < P.freezeV) { scene = 'live'; ts = tv - P.hookLen; sp = {flash: 0}; t = P.ta + ts; }
    else if (tv < P.resumeV) { scene = 'zoom'; ts = tv - P.freezeV; sp = P.Z.page; }
    else if (tv < P.hookLen + P.liveLen + P.zLen) { scene = 'live'; ts = tv - P.resumeV; sp = P.Z ? {flash: 0, flashA: 0.5} : {}; t = P.ta + tv - P.hookLen - P.zLen; }
    else { scene = 'outro'; ts = tv - P.hookLen - P.liveLen - P.zLen; sp = P.outro; }
    if ((scene === 'hook' || scene === 'outro') && mid.length) {
      const b = mid[Math.floor(tv * 10) % mid.length];
      if (b !== bg) { bg = b; await ev(`R.scBg('/f/${b}')`); }
    }
    if (scene === 'live') {
      // Dernier état enregistré à l'instant t (tous les états intermédiaires sont rejoués,
      // pour que la courbe de débit ait tous ses points).
      while (si + 1 < stats.length && stats[si + 1][0] <= t) { si++; await ev(`R.stats(${JSON.stringify(stats[si][1])})`); }
      let nfi = fi; while (nfi + 1 < frames.length && frames[nfi + 1][0] <= t) nfi++;
      if (nfi !== fi) { fi = nfi; await ev(`R.frame('/f/${fi}')`); }
    }
    await ev(`R.scene('${scene}', ${ts}, ${JSON.stringify(sp)})`);
    await ev(`R.step(${1 / FPS})`);
    if (STILLS) {
      const hit = STILLS.find(x => Math.round(x * FPS) === k);
      if (hit != null) {
        const shot = await send('Page.captureScreenshot', {format: 'jpeg', quality: 90});
        const dirA = out.replace(/\.mp4$/i, '') + '.apercu'; fs.mkdirSync(dirA, {recursive: true});
        fs.writeFileSync(path.join(dirA, `t${nf(hit, 2).replace(',', '_')}.jpg`), Buffer.from(shot.data, 'base64'));
      }
      if (k > Math.max(...STILLS) * FPS) break;
      continue;
    }
    const shot = await send('Page.captureScreenshot', {format: 'jpeg', quality: 95});
    fs.writeFileSync(path.join(seq, `${String(k).padStart(6, '0')}.jpg`), Buffer.from(shot.data, 'base64'));
    if (k % (FPS * 5) === 0) log(`${k}/${n}`);
  }
  ws.close(); ch.kill(); srv.close();
  await new Promise(r => { ch.once('exit', r); setTimeout(r, 3000); });   // avant d'effacer son profil
  return seq;
}

function encode(seq, P, dir) {
  const silent = path.join(dir, 'image.mp4');   // gardée avec l'enregistrement (pour --son-seul)
  let r;
  if (seq) r = spawnSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-framerate', String(FPS), '-i', path.join(seq, '%06d.jpg'),
    '-vf', `scale=${W}:${H}:in_range=pc:out_range=tv,format=yuv420p`, '-c:v', 'libx264', '-preset', 'slow', '-crf', '18', '-maxrate', '16M', '-bufsize', '32M',
    '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-color_range', 'tv', '-movflags', '+faststart', silent],
    {stdio: 'inherit'});
  if (r && r.status) throw new Error('ffmpeg (image) a échoué');
  if (!MUSIC) { fs.copyFileSync(silent, out); return; }
  const cues = path.join(tmp, 'cues.json'), wav = path.join(tmp, 'musique.wav');
  fs.writeFileSync(cues, JSON.stringify(P.cues, null, 1));
  fs.copyFileSync(cues, out.replace(/\.mp4$/i, '') + '.cues.json');
  r = spawnSync('python3', [path.join(ROOT, 'tools', 'musique.py'), cues, wav], {stdio: 'inherit'});
  if (r.status) throw new Error('musique : échec');
  // Volume : −14 LUFS intégrés, crêtes vraies sous −1 dBTP (norme des réseaux), en deux passes.
  const m = spawnSync('ffmpeg', ['-hide_banner', '-i', wav, '-af', 'loudnorm=I=-14:TP=-1.2:LRA=11:print_format=json', '-f', 'null', '-'], {encoding: 'utf8'});
  const j = JSON.parse(m.stderr.slice(m.stderr.lastIndexOf('{'), m.stderr.lastIndexOf('}') + 1));
  const ln = `loudnorm=I=-14:TP=-1.2:LRA=11:measured_I=${j.input_i}:measured_TP=${j.input_tp}:measured_LRA=${j.input_lra}:measured_thresh=${j.input_thresh}:offset=${j.target_offset}:linear=true`;
  r = spawnSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-i', silent, '-i', wav, '-map', '0:v', '-map', '1:a',
    '-c:v', 'copy', '-af', `${ln},aresample=48000`, '-c:a', 'aac', '-b:a', '192k', '-shortest', '-movflags', '+faststart', out], {stdio: 'inherit'});
  if (r.status) throw new Error('ffmpeg (son) a échoué');
}

(async () => {
  try {
    const rec = REPLAY ? load(path.resolve(REPLAY)) : await record();
    if (RECORD_ONLY) return;
    const P = plan(rec);
    if (STILLS) {
      const dirA = out.replace(/\.mp4$/i, '') + '.apercu'; fs.mkdirSync(dirA, {recursive: true});
      fs.writeFileSync(path.join(dirA, 'plan.json'), JSON.stringify(P, null, 1));
      log(JSON.stringify({freeze: P.freezeV, resume: P.resumeV, total: P.total, steps: P.Z && P.Z.stepTimes.map(x => +(P.freezeV + x).toFixed(2))}));
      await render(rec, P); return;
    }
    encode(SOUND_ONLY ? null : await render(rec, P), P, rec.dir);
    log(`${out} : ${nf(P.total, 1)} s (accroche ${nf(P.hookLen, 1)} s, transfert ${nf(P.liveLen, 1)} s, `
      + (P.Z ? `arrêt sur image ${nf(P.zLen, 1)} s, ` : '') + `fin ${nf(P.outroLen, 1)} s, ${nf(60 / P.cues.spb, 1)} BPM)`);
  } finally { fs.rmSync(tmp, {recursive: true, force: true}); }
})().catch(e => { console.error('film : ' + (e.message || e)); process.exit(1); });
