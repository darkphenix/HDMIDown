//! Tableau de bord en direct du récepteur : http://127.0.0.1:8790/
//!   /        la page
//!   /insta   version démonstrateur, verticale (9:16), à filmer pour les réseaux
//!   /frame   dernière image (réduite de moitié, 960×540 pixels RGB bruts)
//!   /stats   état en JSON (progression, débit, échecs, bruit, état des bandes)
//!   /map     paquets reçus (un octet par paquet : 0 manquant, 1 reçu)

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub struct View {
    pub frame: Vec<u8>,
    pub fw: usize,
    pub fh: usize,
    pub stats: Value,
    pub map: Vec<u8>,
}

pub type Shared = Arc<Mutex<View>>;

pub fn serve(port: u16) -> Shared {
    let v: Shared = Arc::new(Mutex::new(View { frame: vec![], fw: 0, fh: 0, stats: Value::Null, map: vec![] }));
    let sv = v.clone();
    let l = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("tableau de bord indisponible (port {port} : {e})");
            return v;
        }
    };
    eprintln!("tableau de bord : http://127.0.0.1:{port}/");
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let sv = sv.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(&s);
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
                let (ctype, body): (&str, Vec<u8>) = {
                    let v = sv.lock().unwrap();
                    match path.as_str() {
                        "/frame" => {
                            let mut b = Vec::with_capacity(8 + v.frame.len());
                            b.extend((v.fw as u32).to_le_bytes());
                            b.extend((v.fh as u32).to_le_bytes());
                            b.extend(&v.frame);
                            ("application/octet-stream", b)
                        }
                        "/stats" => ("application/json; charset=utf-8", v.stats.to_string().into_bytes()),
                        "/map" => ("application/octet-stream", v.map.clone()),
                        "/insta" => ("text/html; charset=utf-8", INSTA.as_bytes().to_vec()),
                        _ => ("text/html; charset=utf-8", PAGE.as_bytes().to_vec()),
                    }
                };
                let mut w = &s;
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = w.write_all(&body);
            });
        }
    });
    v
}

const PAGE: &str = r#"<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8"><title>HDMIDown — réception</title>
<style>
:root{--bg:#0f1115;--card:#171a21;--ink:#e8eaf0;--mute:#8a90a0;--ok:#3fb950;--dup:#4c8dff;--bad:#f0524f;--off:#3a3f4b}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.4 -apple-system,system-ui,sans-serif}
header{display:flex;align-items:baseline;gap:16px;padding:14px 20px;border-bottom:1px solid #222733}
h1{font-size:17px;margin:0;font-weight:600}#state{color:var(--mute)}
main{display:grid;grid-template-columns:minmax(0,1fr) 340px;gap:16px;padding:16px 20px}
.card{background:var(--card);border-radius:10px;padding:14px}
#wrap{position:relative;width:100%;aspect-ratio:16/9;background:#000;border-radius:6px;overflow:hidden}
#wrap canvas{position:absolute;inset:0;width:100%;height:100%;image-rendering:pixelated}
.big{font-size:34px;font-weight:650;font-variant-numeric:tabular-nums}
.row{display:flex;justify-content:space-between;padding:5px 0;border-bottom:1px solid #222733;font-variant-numeric:tabular-nums}
.row span:first-child{color:var(--mute)}
#bar{height:10px;background:#222733;border-radius:5px;overflow:hidden;margin:8px 0 14px}#bar div{height:100%;background:var(--ok);width:0}
#map{width:100%;image-rendering:pixelated;border-radius:4px;background:#000;margin-top:8px}
.leg{display:flex;gap:12px;color:var(--mute);font-size:12px;margin-top:8px}.leg i{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:4px;vertical-align:-1px}
#done{display:none;margin-top:10px;padding:10px;border-radius:8px;font-weight:600}
@media (max-width:900px){main{grid-template-columns:1fr;padding:10px}header{flex-wrap:wrap;padding:10px}.big{font-size:28px}}
</style></head><body>
<header><h1>HDMIDown — réception en direct</h1><span id="state">connexion…</span></header>
<main>
<section class="card">
  <div id="wrap"><canvas id="img"></canvas><canvas id="ov"></canvas></div>
  <div class="leg"><span><i style="background:var(--ok)"></i>paquet neuf</span><span><i style="background:var(--dup)"></i>déjà reçu</span><span><i style="background:var(--bad)"></i>illisible</span><span><i style="background:var(--off)"></i>pas de données</span></div>
</section>
<aside class="card">
  <div class="big" id="pct">—</div><div id="bar"><div></div></div>
  <div class="row"><span>Fichier</span><span id="name">—</span></div>
  <div class="row"><span>Débit utile</span><span id="rate">—</span></div>
  <div class="row"><span>Reçu</span><span id="got">—</span></div>
  <div class="row"><span>Temps · reste</span><span id="time">—</span></div>
  <div class="row"><span>Images capturées</span><span id="fps">—</span></div>
  <div class="row"><span>Paquets neufs · doublons</span><span id="pk">—</span></div>
  <div class="row"><span>Échecs</span><span id="fail">—</span></div>
  <div class="row"><span>Octets corrigés (RS)</span><span id="corr">—</span></div>
  <div class="row"><span>Bruit · symboles faux</span><span id="noise">—</span></div>
  <div class="row" id="crow" style="display:none"><span>Chroma · décisions fausses</span><span id="noisec">—</span></div>
  <div class="row"><span>Format</span><span id="geo">—</span></div>
  <canvas id="map"></canvas>
  <div id="done"></div>
</aside></main>
<script>
const $ = (id) => document.getElementById(id);
const img = $('img'), ov = $('ov'), map = $('map');
const COL = ['#3a3f4b', '#3fb950', '#4c8dff', '#f0524f'];
let last = {};
const mo = (b) => (b / 1e6).toFixed(b >= 1e8 ? 0 : 1) + ' Mo';
const dur = (s) => s == null || !isFinite(s) ? '—' : s < 60 ? s.toFixed(1) + ' s' : Math.floor(s / 60) + ' min ' + Math.round(s % 60) + ' s';
async function frame() {
  try {
    const b = new Uint8Array(await (await fetch('/frame')).arrayBuffer());
    const dv = new DataView(b.buffer), w = dv.getUint32(0, true), h = dv.getUint32(4, true);
    if (w && h) {
      if (img.width !== w) { img.width = w; img.height = h; }
      const id = img.getContext('2d').createImageData(w, h), d = new Uint32Array(id.data.buffer);
      for (let i = 0; i < w * h; i++) d[i] = 0xFF000000 | (b[10 + 3 * i] << 16) | (b[9 + 3 * i] << 8) | b[8 + 3 * i];
      img.getContext('2d').putImageData(id, 0, 0);
    }
  } catch (e) {}
  setTimeout(frame, 120);
}
function overlay(st) {
  const s = st.stripes || [], n = s.length; if (!n) return;
  ov.width = 960; ov.height = 540;
  const c = ov.getContext('2d'), hh = 540 * (st.stripe_px || 24) * n / 1080 / n;
  for (let i = 0; i < n; i++) {
    c.fillStyle = COL[s[i]]; c.globalAlpha = 0.9; c.fillRect(0, i * hh, 14, hh - 1);
    c.globalAlpha = s[i] === 3 ? 0.35 : s[i] === 1 ? 0.12 : 0; c.fillRect(14, i * hh, 946, hh - 1);
  }
}
async function stats() {
  try {
    const st = await (await fetch('/stats')).json(); last = st;
    $('state').textContent = st.state || '';
    const tot = st.total != null ? st.total + 1 : null;
    $('pct').textContent = tot ? (100 * st.got / tot).toFixed(1) + ' %' : '—';
    $('bar').firstChild.style.width = tot ? (100 * st.got / tot) + '%' : '0';
    $('name').textContent = st.name ? st.name + ' (' + mo(st.size) + ')' : '—';
    $('rate').textContent = st.rate != null ? st.rate.toFixed(2) + ' Mo/s' : '—';
    $('got').textContent = tot ? st.got + ' / ' + tot + ' paquets' : st.got + ' paquets';
    $('time').textContent = dur(st.elapsed) + ' · ' + dur(st.eta);
    $('fps').textContent = (st.fps || 0).toFixed(1) + ' i/s';
    $('pk').textContent = st.ok + ' · ' + st.dup;
    $('fail').textContent = Object.entries(st.fails || {}).map(([k, v]) => k + ' ' + v).join(', ') || 'aucun';
    $('corr').textContent = st.corrected;
    $('noise').textContent = st.noise != null ? 'σ ' + st.noise.toFixed(3) + ' niveau · ' + (st.ser * 1e6).toFixed(0) + ' ppm' : '—';
    $('geo').textContent = st.geo || '—';
    $('crow').style.display = st.noise_c != null ? '' : 'none';
    if (st.noise_c != null) $('noisec').textContent = 'σ ' + st.noise_c.toFixed(3) + ' niveau · ' + (st.ser_c * 1e6).toFixed(0) + ' ppm';
    overlay(st);
    const d = $('done');
    if (st.result) { d.style.display = 'block'; d.textContent = st.result; d.style.background = st.good ? '#12351c' : '#3d1414'; d.style.color = st.good ? '#7ee787' : '#ff9a97'; }
    else d.style.display = 'none';
  } catch (e) { $('state').textContent = 'récepteur arrêté — en attente…'; }
  setTimeout(stats, 250);
}
async function pmap() {
  try {
    const m = new Uint8Array(await (await fetch('/map')).arrayBuffer());
    if (m.length) {
      const cols = Math.ceil(Math.sqrt(m.length * 2.5)), rows = Math.ceil(m.length / cols);
      map.width = cols; map.height = rows;
      const c = map.getContext('2d'), id = c.createImageData(cols, rows), d = new Uint32Array(id.data.buffer);
      for (let i = 0; i < cols * rows; i++) d[i] = i >= m.length ? 0xFF000000 : m[i] ? 0xFF50B93F : 0xFF4B3F3A;
      c.putImageData(id, 0, 0);
    }
  } catch (e) {}
  setTimeout(pmap, 500);
}
frame(); stats(); pmap();
</script></body></html>"#;

/// Démonstrateur vertical (9:16, conçu pour 1080×1920) : à filmer pendant un transfert.
const INSTA: &str = r#"<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8"><title>HDMIDown — démonstrateur</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
:root{--bg:#05060a;--ink:#f3f5fa;--mute:#8d95aa;--cy:#38e1ff;--mg:#ff4fd8;--ok:#3ddc84}
*{box-sizing:border-box;margin:0;padding:0}
html,body{background:var(--bg);color:var(--ink);font-family:-apple-system,"SF Pro Display","Helvetica Neue",system-ui,sans-serif;overflow:hidden}
#s{width:100vw;height:177.78vw;padding:6vw 4vw 3.5vw;display:flex;flex-direction:column;gap:2.4vw;position:relative;
  background:radial-gradient(120vw 70vw at 10% -12%,#13224f 0%,transparent 62%),radial-gradient(100vw 90vw at 115% 52%,#3b0d44 0%,transparent 58%),var(--bg)}
#s>*{flex:none}
.kick{display:flex;align-items:center;gap:1.8vw;font-size:2.6vw;letter-spacing:.4vw;text-transform:uppercase;color:var(--cy);font-weight:700}
.kick i{width:1.9vw;height:1.9vw;border-radius:50%;background:#ff3b3b;box-shadow:0 0 2.4vw #ff3b3b;animation:pulse 1.2s infinite}
.kick i.off{background:#555;box-shadow:none;animation:none}
@keyframes pulse{50%{opacity:.3}}
h1{font-size:11.5vw;font-weight:800;letter-spacing:-.45vw;line-height:1;margin-top:1.4vw;
  background:linear-gradient(92deg,#fff 0%,#c4f2ff 45%,#ffb8f0 100%);-webkit-background-clip:text;background-clip:text;color:transparent}
.sub{font-size:3.7vw;color:#c9cfdd;line-height:1.28;margin-top:1.4vw}
.sub b{color:#fff;font-weight:700}
#cap{position:relative;width:92vw;aspect-ratio:16/9;border-radius:2.6vw;overflow:hidden;background:#000;
  box-shadow:0 0 0 .3vw #ffffff16,0 3vw 9vw #38e1ff26}
#cap canvas{position:absolute;inset:0;width:100%;height:100%;image-rendering:pixelated}
.tag{position:absolute;background:#000b;padding:1vw 2.2vw;border-radius:5vw;font-size:2.5vw;font-weight:600;letter-spacing:.05vw}
#cap .t1{left:2vw;top:2vw}#cap .t2{right:2vw;bottom:2vw;color:#cfd5e3}
.rate{display:flex;align-items:flex-end;gap:3vw;margin-top:.6vw}
.ru{display:flex;flex-direction:column;gap:1vw;padding-bottom:.6vw}
#rate{font-size:22vw;font-weight:800;letter-spacing:-1.1vw;line-height:.86;font-variant-numeric:tabular-nums}
.unit{font-size:6.6vw;font-weight:750;color:var(--cy)}
.rl{font-size:3vw;color:var(--mute);line-height:1.25}
.prog .top{display:flex;justify-content:space-between;gap:3vw;font-size:3.5vw;font-weight:650}
.prog .top span:first-child{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
#bar{height:2.3vw;border-radius:2vw;background:#ffffff13;overflow:hidden;margin:1.5vw 0}
#bar div{height:100%;width:0;background:linear-gradient(90deg,var(--cy),var(--mg));border-radius:2vw;transition:width .25s linear}
.prog .bot{display:flex;justify-content:space-between;font-size:2.9vw;color:var(--mute);font-variant-numeric:tabular-nums}
#slot{position:relative;height:13vw}
#spark{position:absolute;inset:0;width:100%;height:100%}
#done{position:absolute;inset:0;border-radius:2.6vw;background:linear-gradient(100deg,#0f3d24,#0b2a33);border:.3vw solid #3ddc8466;
  display:flex;align-items:center;gap:3vw;padding:0 4vw;opacity:0;transform:translateY(2vw);transition:all .5s ease}
#done.on{opacity:1;transform:none}
#done .ck{width:10vw;height:10vw;border-radius:50%;background:var(--ok);color:#03160b;display:flex;align-items:center;justify-content:center;font-size:6.5vw;font-weight:900;flex:none}
#done b{display:block;font-size:4.6vw}#done small{font-size:3vw;color:#b8f5cf}
#done.bad{background:#3d1414;border-color:#f0524f88}#done.bad .ck{background:#f0524f}
.chain{display:flex;align-items:stretch;gap:1.2vw}
.chain div{flex:1;text-align:center;padding:1.7vw .6vw;border-radius:2vw;background:#ffffff0c;border:.25vw solid #ffffff17;font-size:2.7vw;font-weight:700;line-height:1.2}
.chain div small{display:block;color:var(--mute);font-weight:500;font-size:2.2vw;margin-top:.4vw}
.chain span{align-self:center;color:var(--cy);font-size:3.6vw;font-weight:800}
.tiles{display:grid;grid-template-columns:repeat(3,1fr);gap:2vw}
.tiles div{background:#ffffff0c;border-radius:2vw;padding:2vw 2.2vw}
.tiles b{display:block;font-size:5.6vw;font-weight:800;font-variant-numeric:tabular-nums;letter-spacing:-.2vw}
.tiles small{font-size:2.3vw;color:var(--mute);line-height:1.25;display:block;margin-top:.3vw;white-space:nowrap}
.foot{margin-top:auto;font-size:2.4vw;color:#6d7488;text-align:center;letter-spacing:.05vw}
/* Film (?replay) : accroche du début, carton de fin, flash de transition */
#sc{position:absolute;inset:0;z-index:5;display:none;overflow:hidden;background:#05060a}
#hbg{position:absolute;left:50%;top:50%;width:177.78vh;height:100vh;transform:translate(-50%,-50%);image-rendering:pixelated;opacity:.85;filter:saturate(1.6)}
#sc .sh{position:absolute;inset:0;background:radial-gradient(95vw 60vh at 50% 50%,#05060ab3 0%,#05060a80 60%,#05060ad9 100%)}
#sc .tx{position:absolute;left:7vw;right:7vw;top:50%;transform:translateY(-50%);filter:drop-shadow(0 .5vw 2.5vw #000)}
#h1{font-size:9.6vw;font-weight:800;line-height:1.1;letter-spacing:-.25vw;color:#fff;min-height:2.2em}
#h2{font-size:13vw;font-weight:900;line-height:1.02;letter-spacing:-.5vw;margin-top:2.5vw;min-height:2.04em;
  background:linear-gradient(92deg,#38e1ff 0%,#9fb6ff 45%,#ff4fd8 100%);-webkit-background-clip:text;background-clip:text;color:transparent}
#h3{font-size:4.6vw;color:#d6dbe7;margin-top:6vw;font-weight:600;line-height:1.35}
.caret{display:inline-block;width:1.2vw;height:.85em;background:var(--cy);vertical-align:-.06em;margin-left:.8vw;box-shadow:0 0 2vw var(--cy)}
#o1{font-size:15vw;font-weight:900;letter-spacing:-.6vw;line-height:1;color:#fff}
#o2{font-size:8vw;font-weight:800;line-height:1.08;letter-spacing:-.2vw;margin-top:2.5vw;
  background:linear-gradient(92deg,#38e1ff 0%,#9fb6ff 45%,#ff4fd8 100%);-webkit-background-clip:text;background-clip:text;color:transparent}
#o3{font-size:4.3vw;color:#d6dbe7;margin-top:6vw;line-height:1.4;font-weight:500}
#o4{display:inline-flex;align-items:center;gap:2vw;margin-top:7vw;padding:2vw 3.4vw;border-radius:6vw;background:#3ddc8422;border:.3vw solid #3ddc8466;color:#b8f5cf;font-size:4vw;font-weight:700}
#flash{position:absolute;inset:0;z-index:6;background:#fff;opacity:0;pointer-events:none}
</style></head><body><div id="s">
<div>
  <div class="kick"><i id="live"></i><span id="kst">Expérience · en attente</span></div>
  <h1>HDMIDown</h1>
  <p class="sub">Un fichier envoyé d'un PC à un Mac <b>par un simple câble HDMI</b>, déguisé en images.</p>
</div>
<div id="cap"><canvas id="img"></canvas><canvas id="ov"></canvas>
  <span class="tag t1">● Capture HDMI réelle</span><span class="tag t2" id="cfmt">1080p · 10 images/s</span></div>
<div class="rate"><span id="rate">0,0</span>
  <div class="ru"><span class="unit">Mo/s</span><span class="rl">débit utile<br>chaque octet vérifié</span></div></div>
<div class="prog">
  <div class="top"><span id="name">en attente du fichier…</span><span id="pct">0 %</span></div>
  <div id="bar"><div></div></div>
  <div class="bot"><span id="got">—</span><span id="time">—</span></div>
</div>
<div id="slot"><canvas id="spark"></canvas>
  <div id="done"><div class="ck">✓</div><div><b id="dt">Fichier identique au bit près</b><small id="ds"></small></div></div></div>
<div class="chain">
  <div>PC Windows<small>dessine les images</small></div><span>›</span>
  <div>Câble HDMI<small>1080p · 60 Hz</small></div><span>›</span>
  <div>Capture<small>carte USB 2.0</small></div><span>›</span>
  <div>Mac<small>décode et vérifie</small></div>
</div>
<div class="tiles">
  <div><b id="kb">—</b><small>bits par paire de pixels</small></div>
  <div><b id="ib">—</b><small>de données par image</small></div>
  <div><b id="corr">0</b><small>octets corrigés</small></div>
</div>
<div class="foot">Couleurs BT.709 · filtre de la carte précompensé · Reed-Solomon · SHA-256</div>
<div id="sc"><canvas id="hbg"></canvas><div class="sh"></div>
  <div class="tx" id="ht"><p id="h1"></p><p id="h2"></p><p id="h3"></p></div>
  <div class="tx" id="ot"><div id="o1"></div><div id="o2"></div><div id="o3"></div><div id="o4"></div></div></div>
<div id="flash"></div>
</div>
<script>
// Démonstrateur vertical (9:16) pour la vidéo. En direct : interroge /stats et /frame.
// Avec ?replay (tools/film.js) : rien n'est interrogé ni animé tout seul ; le film pousse
// les états enregistrés (R.stats, R.frame) et fait avancer le temps image par image (R.step).
const $ = (id) => document.getElementById(id);
const img = $('img'), ov = $('ov'), sp = $('spark');
const REPLAY = location.search.includes('replay');
const nf = (v, d) => v.toLocaleString('fr-FR', {minimumFractionDigits: d, maximumFractionDigits: d});
const mo = (b) => nf(b / 1e6, b >= 1e8 ? 0 : 1) + ' Mo';
let shown = 0, target = 0, hist = [], prev = null, final = null, alive = false;
function applyFrame(b) {
  const dv = new DataView(b.buffer, b.byteOffset), w = dv.getUint32(0, true), h = dv.getUint32(4, true);
  if (!w || !h || b.length < 8 + w * h * 3) return;
  if (img.width !== w) { img.width = w; img.height = h; }
  const c = img.getContext('2d'), id = c.createImageData(w, h), d = new Uint32Array(id.data.buffer);
  for (let i = 0; i < w * h; i++) d[i] = 0xFF000000 | (b[10 + 3 * i] << 16) | (b[9 + 3 * i] << 8) | b[8 + 3 * i];
  c.putImageData(id, 0, 0);
}
async function frame() {
  try { applyFrame(new Uint8Array(await (await fetch('/frame')).arrayBuffer())); } catch (e) {}
  setTimeout(frame, 100);
}
// Effet de lecture : une ligne balaie l'image capturée ; au-dessus d'elle, les bandes décodées
// (un paquet chacune) s'allument en vert, les doublons en bleu, les échecs en rouge.
let stripes = [], scan = 0, reading = false;
function overlay(st) { stripes = st.stripes || []; reading = st.got > 0 && !st.final; }
function drawOverlay(dt) {
  if (ov.width !== 960) { ov.width = 960; ov.height = 540; }
  const c = ov.getContext('2d'), n = stripes.length, hh = n ? 540 / n : 0;
  c.clearRect(0, 0, 960, 540);
  const COL = ['#3a3f4b', '#3ddc84', '#4c8dff', '#f0524f'], TINT = ['', '#3ddc8424', '#4c8dff22', '#f0524f30'];
  if (reading) {
    scan = (scan + dt / 1.1) % 1;
    const y = scan * 600 - 30;
    for (let i = 0; i < n; i++) if (TINT[stripes[i]] && (i + 1) * hh < y) { c.fillStyle = TINT[stripes[i]]; c.fillRect(0, i * hh, 960, hh - 1); }
    const g = c.createLinearGradient(0, y - 140, 0, y);
    g.addColorStop(0, 'rgba(56,225,255,0)'); g.addColorStop(1, 'rgba(56,225,255,0.38)');
    c.fillStyle = g; c.fillRect(0, y - 140, 960, 140);
    c.shadowColor = '#38e1ff'; c.shadowBlur = 18; c.fillStyle = '#eafcff'; c.fillRect(0, y - 2, 960, 4); c.shadowBlur = 0;
  }
  for (let i = 0; i < n; i++) { c.fillStyle = COL[stripes[i]]; c.fillRect(0, i * hh, 9, hh - 1); }
}
function spark() {
  const W = sp.clientWidth * devicePixelRatio, H = sp.clientHeight * devicePixelRatio;
  if (sp.width !== W) { sp.width = W; sp.height = H; }
  const c = sp.getContext('2d'); c.clearRect(0, 0, W, H);
  const top = 30, pad = 4 * devicePixelRatio;
  c.strokeStyle = '#ffffff14'; c.lineWidth = devicePixelRatio;
  c.font = `600 ${22 * W / 1000}px -apple-system,system-ui`; c.fillStyle = '#7d8498';
  for (const v of [10, 20]) { const y = H - pad - (H - 2 * pad) * v / top; c.beginPath(); c.moveTo(0, y); c.lineTo(W, y); c.stroke(); c.fillText(v + ' Mo/s', 4, y - 3 * devicePixelRatio); }
  if (hist.length < 2) return;
  const t1 = Math.max(10, hist[hist.length - 1][0]), X = (t) => W * t / t1, Y = (v) => H - pad - (H - 2 * pad) * Math.min(v, top) / top;
  const gr = c.createLinearGradient(0, 0, W, 0); gr.addColorStop(0, '#38e1ff'); gr.addColorStop(1, '#ff4fd8');
  c.beginPath(); c.moveTo(X(hist[0][0]), H);
  for (const [t, v] of hist) c.lineTo(X(t), Y(v));
  c.lineTo(X(hist[hist.length - 1][0]), H); c.closePath();
  const fill = c.createLinearGradient(0, 0, 0, H); fill.addColorStop(0, '#38e1ff40'); fill.addColorStop(1, '#38e1ff00');
  c.fillStyle = fill; c.fill();
  c.beginPath(); hist.forEach(([t, v], i) => i ? c.lineTo(X(t), Y(v)) : c.moveTo(X(t), Y(v)));
  c.strokeStyle = gr; c.lineWidth = 3 * devicePixelRatio; c.lineJoin = 'round'; c.stroke();
}
function applyStats(st) {
  if (!st) return;
  alive = true;
  if (st.final) final = st.final;
  const run = st.got > 0;
  $('live').className = run && !final ? '' : 'off';
  $('kst').textContent = final ? 'Expérience · transfert terminé' : run ? 'Expérience · transfert en direct' : 'Expérience · en attente';
  const tot = st.total != null ? st.total + 1 : null, f = tot ? st.got / tot : 0;
  $('pct').textContent = nf(100 * f, f < 1 ? 1 : 0) + ' %';
  $('bar').firstChild.style.width = (100 * f) + '%';
  $('name').textContent = st.name ? st.name + ' · ' + mo(st.size) : 'en attente du fichier…';
  if (st.size && tot) $('got').textContent = mo(Math.min(st.size, st.got * st.pcap)) + ' reçus sur ' + mo(st.size);
  const el = final ? final.secs : st.elapsed;
  $('time').textContent = el != null ? nf(el, 1) + ' s' : '—';
  // (débit sur au moins 1 s : au tout début, quelques paquets en quelques ms feraient des centaines de Mo/s)
  target = final ? final.rate : (st.rate || 0) * Math.min(1, st.elapsed || 0);
  if (st.bits_pair) $('kb').textContent = st.bits_pair;
  if (st.img_bytes) $('ib').textContent = nf(st.img_bytes / 1e6, 2) + ' Mo';
  $('corr').textContent = (st.corrected || 0).toLocaleString('fr-FR');
  overlay(st);
  if (run && st.elapsed != null) {
    const now = st.elapsed, bytes = st.got * st.pcap;
    if (prev && now > prev[0] + 0.45) { hist.push([now, (bytes - prev[1]) / (now - prev[0]) / 1e6]); prev = [now, bytes]; }
    else if (!prev) prev = [now, bytes];
  }
  const d = $('done');
  if (final) {
    d.className = final.good ? 'on' : 'on bad';
    $('dt').textContent = final.good ? 'Fichier identique au bit près' : 'Fichier différent !';
    $('ds').textContent = mo(final.size) + ' en ' + nf(final.secs, 1) + ' s · ' + nf(final.rate, 1) + ' Mo/s · SHA-256 ' + (final.good ? 'vérifié' : 'faux');
    $('bar').firstChild.style.width = '100%'; $('pct').textContent = '100 %';
  } else d.className = '';
}
async function stats() {
  try { applyStats(await (await fetch('/stats')).json()); }
  catch (e) { if (!alive) $('kst').textContent = 'Expérience · en attente'; }
  setTimeout(stats, 200);
}
function tick(dt) {   // dt en secondes ; le chiffre rejoint sa cible en ~0,3 s
  shown += (target - shown) * (1 - Math.exp(-7.7 * dt));
  if (Math.abs(target - shown) < 0.005) shown = target;
  $('rate').textContent = nf(shown, 1);
  spark();
  drawOverlay(dt);
}
if (REPLAY) {
  const vt = new WeakMap();
  window.R = {
    stats: applyStats,
    frame: async (u) => applyFrame(new Uint8Array(await (await fetch(u)).arrayBuffer())),
    // Fond des cartons : une vraie image capturée, très agrandie.
    scBg: async (u) => {
      const b = new Uint8Array(await (await fetch(u)).arrayBuffer()), dv = new DataView(b.buffer);
      const w = dv.getUint32(0, true), h = dv.getUint32(4, true), cv = $('hbg');
      cv.width = w; cv.height = h;
      const c = cv.getContext('2d'), id = c.createImageData(w, h), d = new Uint32Array(id.data.buffer);
      for (let i = 0; i < w * h; i++) d[i] = 0xFF000000 | (b[10 + 3 * i] << 16) | (b[9 + 3 * i] << 8) | b[8 + 3 * i];
      c.putImageData(id, 0, 0);
    },
    // Scène : 'live' (le démonstrateur), 'hook' (accroche tapée à la machine), 'outro'.
    // p : plan (textes et instants, voir tools/film.js), t : secondes depuis le début de la scène.
    scene(name, t, p) {
      const sc = $('sc'), fl = $('flash');
      fl.style.opacity = p && p.flash ? Math.max(0, 1 - Math.abs(t - p.flash) / 0.12) * 0.9 : 0;
      if (name === 'live') { sc.style.display = 'none'; return; }
      sc.style.display = 'block';
      $('hbg').style.transform = `translate(-50%,-50%) scale(${1 + 0.02 * t})`;
      $('ht').style.display = name === 'hook' ? '' : 'none';
      $('ot').style.display = name === 'outro' ? '' : 'none';
      const k = p.out != null && t > p.out ? Math.min(1, (t - p.out) / 0.3) : 0;   // sortie
      const tx = $(name === 'hook' ? 'ht' : 'ot');
      tx.style.opacity = 1 - k;
      tx.style.transform = `translateY(-50%) scale(${1 + 0.12 * k})`;
      if (name === 'hook') {
        const caret = '<span class="caret"></span>', esc = (x) => x.replace(/&/g, '&amp;').replace(/</g, '&lt;');
        let at = 0;   // ligne qui porte le curseur
        p.lines.forEach((l, i) => { if (t >= l.t0) at = i; });
        const L = p.lines[at], typing = t >= L.t0 && (t - L.t0) * L.cps < L.text.length;
        const on = typing || (t * 2.2) % 1 < 0.55;
        p.lines.forEach((l, i) => {
          const n = Math.max(0, Math.min(l.text.length, Math.floor((t - l.t0) * l.cps)));
          $(i ? 'h2' : 'h1').innerHTML = esc(l.text.slice(0, n)) + (i === at && on ? caret : '');
        });
        const a = Math.max(0, Math.min(1, (t - p.sub.t0) / 0.35));
        $('h3').textContent = p.sub.text; $('h3').style.opacity = a; $('h3').style.transform = `translateY(${(1 - a) * 3}vw)`;
      } else {
        const rise = (el, t0, txt) => { const a = Math.max(0, Math.min(1, (t - t0) / 0.4)); $(el).innerHTML = txt; $(el).style.opacity = a;
          $(el).style.transform = `translateY(${(1 - a) * (1 - a) * 5}vw)`; };
        rise('o1', 0.05, p.o1); rise('o2', 0.35, p.o2); rise('o3', 0.8, p.o3); rise('o4', 1.3, p.o4);
      }
    },
    step(dt) {   // fait aussi avancer les transitions et animations CSS du même pas
      tick(dt);
      for (const a of document.getAnimations()) {
        const t = (vt.get(a) || 0) + dt * 1000; vt.set(a, t); a.pause(); a.currentTime = t;
      }
    },
  };
} else {
  let last = performance.now();
  const anim = (now) => { tick(Math.min(0.1, (now - last) / 1000)); last = now; requestAnimationFrame(anim); };
  frame(); stats(); requestAnimationFrame(anim);
}
</script></body></html>"#;
