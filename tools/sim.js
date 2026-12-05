// Simulation de la chaîne sans matériel : émetteur (codec.js) → « carte »
// (BT.709 → Y avec filtre de netteté, Cb/Cr 4:2:2 filtrés (¼, ½, ¼) ×1,08, bruit,
// écrêtage, sortie yuvs) → flux HDMF sur TCP,
// au même format que le keeper. Le récepteur s'y branche avec --stream.
//
//   node sim.js --file F --c 1 --b 4 --r 24 --nsym 16 --lo 54 --hi 189 \
//               [--pre 1] [--m 2] [--bcb 4 --bcr 4 --acb 37 --acr 43.5]
//               [--noise 0.6] [--cnoise 0.45] [--loss 0.1] [--fps 10] [--port 9201]
const net = require('net'), fs = require('fs'), path = require('path'), crypto = require('crypto');
const HDM = require(path.join(__dirname, '..', 'sender', 'codec.js'));
const a = {}; for (let i = 2; i < process.argv.length; i += 2) a[process.argv[i].slice(2)] = process.argv[i + 1];
const W = 1920, H = 1080, num = (k, d) => (a[k] !== undefined ? Number(a[k]) : d);
const g = HDM.geometry({W, H, c: num('c', 1), b: num('b', 2), r: num('r', 24), nsym: num('nsym', 0), m: num('m', 0),
                        bcb: num('bcb', 0), bcr: num('bcr', 0), ly: num('ly', 0), lcb: num('lcb', 0), lcr: num('lcr', 0)});
const ac = [num('acb', 0), num('acr', 0)], cnoise = num('cnoise', 0.45);
const buf = fs.readFileSync(a.file), total = Math.ceil(buf.length / g.pcap), session = num('session', 7);
const meta = Buffer.from(JSON.stringify({name: path.basename(a.file), size: buf.length,
  sha256: crypto.createHash('sha256').update(buf).digest('hex'), total, pcap: g.pcap, W, H}));
const pal = g.pair ? null : HDM.palette32(g.L, num('lo', 0), num('hi', 255));
const opt = {lo: num('lo', 0), hi: num('hi', 255), shift: num('shift', 1) !== 0, smart: num('smart', 0) === 1};
const noise = num('noise', 0.6), loss = num('loss', 0), fps = num('fps', 10);
const center = 1.445, side = -0.224, off = 6.4;
console.error(`sim : ${total} paquets de ${g.pcap} o, ${g.P} par image`);

function packet(i) {
  if (i === 0) return HDM.buildPacket(g, 1, session, 0, meta);
  const s = (i - 1) * g.pcap;
  return HDM.buildPacket(g, 0, session, i, buf.subarray(s, Math.min(s + g.pcap, buf.length)));
}
function gauss() { let u = 0, v = 0; while (!u) u = Math.random(); v = Math.random(); return Math.sqrt(-2 * Math.log(u)) * Math.cos(2 * Math.PI * v); }

const px = new Uint32Array(W * H), Yl = new Float64Array(W), cbl = new Float64Array(W), crl = new Float64Array(W);
let qi = 0, seq = 0;
function frame() {
  const pre = a.pre ? [center, side] : null, rows = g.r * g.c;
  for (let p = 0; p < g.P; p++) px.set(HDM.renderStripe(g, packet(qi++ % (total + 1)), pal, pre, ac, opt), p * rows * W);
  const out = Buffer.alloc(64 + W * H * 2);
  out.write('HDMF', 0); out.writeUInt32LE(1, 4); out.writeUInt32LE(0x79757673, 8); // 'yuvs'
  out.writeUInt32LE(W, 12); out.writeUInt32LE(H, 16); out.writeUInt32LE(1, 20);
  out.writeUInt32LE(W * 2, 24); out.writeUInt32LE(H, 28);
  out.writeBigUInt64LE(BigInt(++seq), 40);
  const q8 = (v) => Math.max(0, Math.min(255, Math.round(v)));
  for (let y = 0; y < H; y++) {
    const row = y * W;
    for (let x = 0; x < W; x++) {
      const c = px[row + x], R = c & 255, G = (c >>> 8) & 255, B = (c >>> 16) & 255;
      const Y = 0.2126 * R + 0.7152 * G + 0.0722 * B;
      Yl[x] = Y; cbl[x] = (B - Y) / 1.8556; crl[x] = (R - Y) / 1.5748;
    }
    const at = (arr, k) => arr[Math.min(W - 1, Math.max(0, k))];
    for (let x = 0; x < W; x++) {
      const o = 64 + (row + x) * 2;
      out[o] = q8(center * Yl[x] + side * (at(Yl, x - 1) + at(Yl, x + 1)) + off + noise * gauss());
      const ch = x & 1 ? crl : cbl;  // yuvs : Y0 Cb Y1 Cr — Cb sur le pixel pair, Cr sur l'impair
      out[o + 1] = q8(128 + 1.08 * (0.25 * at(ch, x - 1) + 0.5 * ch[x] + 0.25 * at(ch, x + 1)) + cnoise * gauss());
    }
  }
  return out;
}

net.createServer((sock) => {
  console.error('sim : récepteur branché');
  let alive = true;
  sock.on('close', () => { alive = false; }); sock.on('error', () => { alive = false; });
  (function loop() {
    if (!alive) return;
    const t = Date.now();
    const f = frame();
    if (Math.random() >= loss) sock.write(f);
    setTimeout(loop, Math.max(0, 1000 / fps - (Date.now() - t)));
  })();
}).listen(num('port', 9201), '127.0.0.1', () => console.error('sim : prêt'));
