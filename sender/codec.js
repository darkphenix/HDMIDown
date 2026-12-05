// HDMIDown — codec commun (navigateur et node), format v1.
//
// Image W×H découpée en cases de c×c pixels, chaque case porte b bits sur un
// niveau de gris (L = 2^b niveaux). L'image est une pile de bandes de r rangées
// de cases : une bande = un paquet, décodable seul (une image déchirée ne perd
// que la bande coupée). Une bande commence par un préambule (chaque niveau
// répété PRE_REP fois) qui donne au récepteur ses seuils de décision.
//
// Paquet : en-tête 16 octets + charge + CRC-32, réparti dans ncw mots
// Reed-Solomon (n, k) entrelacés octet par octet (octet j → mot j % ncw), pour
// qu'une rafale (bloc JPEG abîmé) se répartisse entre plusieurs mots.
//   en-tête : 'H' 'D' version type | session u32 | index u32 | longueur u32
//   type 1 = méta (index 0, JSON : nom, taille, sha256, total, pcap), 0 = données
// Le paquet de données i (1…total) porte les octets [(i-1)·pcap, i·pcap) du fichier.
//
// Couleur (c = 1, optionnelle) : chaque paire de pixels (2k, 2k+1) porte en plus
// bcb bits sur Cb et bcr bits sur Cr (BT.709, amplitudes ±acb / ±acr), ajoutés
// sans toucher à Y. La carte (4:2:2) mesure Cb sur le pixel 2k et Cr sur 2k+1
// avec un filtre (¼, ½, ¼) : Cb_k = ¾ cb_k + ¼ cb_(k-1), Cr_k = ¾ cr_k + ¼ cr_(k+1).
// Les bits de chroma suivent ceux de Y dans le paquet ; la bande commence par
// un préambule de chroma (niveau q % L sur la paire q).
//
// Mode « paire » (expérimental, cfg.ly) : chaque paire porte K bits, un index mixte
// (y0, y1, cb, cr) sur Ly·Ly·Lcb·Lcr combinaisons. La chroma de la paire est
// centrée selon sa luminance affichée (après précompensation) pour rester dans la
// gamme RGB, ce qui permet une plage de Y plus large. Préambule : P0 paires connues,
// Y = (2q, 2q+1) mod Ly et chroma preSym(q) : une permutation par bloc de L paires,
// décalée d'un bloc à l'autre, pour que le symbole de chroma ne suive pas le Y
// (sinon, avec Ly = 2·Lcb, le calage du gain de chroma devient mal posé).
// Les octets du paquet sont brouillés par une suite pseudo-aléatoire fixe (voir renderPairs).
(function (root) {
  'use strict';
  const VERSION = 1, PRE_REP = 4, HDR = 16;
  const preSym = (q, L, a, b) => (a * q + b * Math.floor(q / L)) % L;  // a premier avec L

  // --- GF(256), polynôme 0x11d, racines α^0…α^(nsym-1)
  const EXP = new Uint8Array(512), LOG = new Uint8Array(256);
  for (let i = 0, x = 1; i < 255; i++) { EXP[i] = x; LOG[x] = i; x <<= 1; if (x & 256) x ^= 0x11d; }
  for (let i = 255; i < 512; i++) EXP[i] = EXP[i - 255];
  const gmul = (a, b) => (a && b) ? EXP[LOG[a] + LOG[b]] : 0;

  const genCache = new Map();
  function rsGen(nsym) {
    if (genCache.has(nsym)) return genCache.get(nsym);
    let g = [1];
    for (let i = 0; i < nsym; i++) {
      const ng = new Array(g.length + 1).fill(0);
      for (let j = 0; j < g.length; j++) { ng[j] ^= g[j]; ng[j + 1] ^= gmul(g[j], EXP[i]); }
      g = ng;
    }
    const out = Uint8Array.from(g);
    genCache.set(nsym, out);
    return out;
  }
  // Codage systématique : rend les nsym octets de parité de msg (k octets).
  // Table mul[f][j] = f·g[j+1] précalculée : une ligne de XOR par octet.
  const mulCache = new Map();
  function rsTable(nsym) {
    if (mulCache.has(nsym)) return mulCache.get(nsym);
    const gen = rsGen(nsym), t = new Uint8Array(256 * nsym);
    for (let f = 1; f < 256; f++) for (let j = 0; j < nsym; j++) t[f * nsym + j] = gmul(f, gen[j + 1]);
    mulCache.set(nsym, t);
    return t;
  }
  function rsEncode(msg, nsym) {
    const t = rsTable(nsym), par = new Uint8Array(nsym), n1 = nsym - 1;
    for (let i = 0; i < msg.length; i++) {
      const f = msg[i] ^ par[0], o = f * nsym;
      for (let j = 0; j < n1; j++) par[j] = par[j + 1] ^ t[o + j];
      par[n1] = t[o + n1];
    }
    return par;
  }

  // --- CRC-32 (IEEE)
  const CRC = new Uint32Array(256);
  for (let n = 0; n < 256; n++) { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320 ^ (c >>> 1) : c >>> 1; CRC[n] = c >>> 0; }
  function crc32(buf, len = buf.length) {
    let c = 0xFFFFFFFF;
    for (let i = 0; i < len; i++) c = CRC[(c ^ buf[i]) & 255] ^ (c >>> 8);
    return (c ^ 0xFFFFFFFF) >>> 0;
  }

  // --- Géométrie
  function nbits(N) { let k = 0; while (2 ** (k + 1) <= N) k++; return k; }
  function pairGeometry(cfg) {
    const W = cfg.W || 1920, H = cfg.H || 1080, r = cfg.r, nsym = cfg.nsym || 0, m = cfg.m || 0;
    const Ly = cfg.ly, Lcb = cfg.lcb, Lcr = cfg.lcr, gw = W - 2 * m;
    if (m % 2 || gw % 2) throw new Error('mode paire : marge et largeur paires');
    const K = nbits(Ly * Ly * Lcb * Lcr), pw = gw / 2, P0 = Math.max(2 * Ly, 4 * Lcb, 4 * Lcr);
    const P = Math.floor(H / r), Dp = r * pw - P0, raw = Math.floor(Dp * K / 8);
    const ncw = Math.ceil(raw / 255), n = Math.floor(raw / ncw), k = n - nsym;
    const cap = ncw * k, pcap = cap - HDR - 4;
    return { W, H, c: 1, b: 0, r, nsym, m, L: Ly, gw, gh: H, P, pre: 2 * P0, D: 0, raw, ncw, n, k, cap, pcap,
             bcb: 0, bcr: 0, pair: true, Ly, Lcb, Lcr, K, pw, P0, Dp };
  }
  function geometry(cfg) {
    if (cfg.ly) return pairGeometry(cfg);
    const W = cfg.W || 1920, H = cfg.H || 1080, c = cfg.c, b = cfg.b, r = cfg.r, nsym = cfg.nsym || 0, m = cfg.m || 0;
    const L = 1 << b, gw = Math.floor((W - 2 * m) / c), gh = Math.floor(H / c);
    const P = Math.floor(gh / r), pre = L * PRE_REP;
    const D = r * gw - pre;
    const bcb = cfg.bcb || 0, bcr = cfg.bcr || 0, color = bcb + bcr > 0;
    if (color && (c !== 1 || m % 2 || gw % 2)) throw new Error('couleur : cases de 1 px, marge et largeur paires');
    const LCb = 1 << bcb, LCr = 1 << bcr, pw = color ? gw / 2 : 0;
    const prec = color ? PRE_REP * Math.max(LCb, LCr) : 0, Dc = color ? r * pw - prec : 0;
    const raw = Math.floor((D * b + Dc * (bcb + bcr)) / 8);
    const ncw = Math.ceil(raw / 255), n = Math.floor(raw / ncw), k = n - nsym;
    const cap = ncw * k, pcap = cap - HDR - 4;
    if (pcap <= 0) throw new Error('géométrie sans place pour les données');
    return { W, H, c, b, r, nsym, m, L, gw, gh, P, pre, D, raw, ncw, n, k, cap, pcap, bcb, bcr, LCb, LCr, pw, prec, Dc };
  }

  // Octets interleavés d'un paquet (ncw·n), prêts à moduler.
  function buildPacket(g, type, session, index, payload) {
    const data = new Uint8Array(g.cap);
    data[0] = 0x48; data[1] = 0x44; data[2] = VERSION; data[3] = type;
    const dv = new DataView(data.buffer);
    dv.setUint32(4, session >>> 0, true); dv.setUint32(8, index >>> 0, true); dv.setUint32(12, payload.length, true);
    data.set(payload, HDR);
    dv.setUint32(g.cap - 4, crc32(data, g.cap - 4), true);
    const out = new Uint8Array(g.ncw * g.n);
    const msg = new Uint8Array(g.k);
    for (let w = 0; w < g.ncw; w++) {
      msg.set(data.subarray(w * g.k, (w + 1) * g.k));
      const par = g.nsym ? rsEncode(msg, g.nsym) : null;
      for (let j = 0; j < g.n; j++) out[j * g.ncw + w] = j < g.k ? msg[j] : par[j - g.k];
    }
    return out;
  }

  // Niveaux de gris des L symboles, de lo à hi (la carte accentue les contours :
  // une plage resserrée évite que ses dépassements soient écrêtés).
  function levels(L, lo = 0, hi = 255) { return Array.from({ length: L }, (_, s) => Math.round(lo + s * (hi - lo) / (L - 1))); }

  // Dessine un paquet (octets de buildPacket) dans sa bande p d'une image RGBA (Uint32, petit-boutiste).
  // Les m colonnes de chaque bord (mal reproduites par la carte) restent au niveau médian.
  function drawPacket(g, px, p, bytes, pal32) {
    const { c, b, r, gw, W, L, m } = g;
    const y0 = p * r * c;
    if (m) for (let y = y0; y < y0 + r * c; y++) { px.fill(pal32[L >> 1], y * W, y * W + m); px.fill(pal32[L >> 1], y * W + m + gw * c, (y + 1) * W); }
    let cell = 0, bitpos = 0;
    const total = r * gw;
    const mask = L - 1;
    for (let cy = 0; cy < r; cy++) {
      for (let cx = 0; cx < gw; cx++, cell++) {
        let s;
        if (cell < g.pre) s = cell % L;
        else if (bitpos + b <= bytes.length * 8) {
          // b bits à partir de bitpos, poids fort d'abord
          const byte = bitpos >> 3, off = bitpos & 7;
          const two = (bytes[byte] << 8) | (byte + 1 < bytes.length ? bytes[byte + 1] : 0);
          s = (two >> (16 - off - b)) & mask;
          bitpos += b;
        } else s = 0;
        const col = pal32[s];
        const x = m + cx * c, y = y0 + cy * c;
        if (c === 1) px[y * W + x] = col;
        else for (let dy = 0; dy < c; dy++) px.fill(col, (y + dy) * W + x, (y + dy) * W + x + c);
      }
    }
    return total;
  }

  // Chroma d'une bande (c = 1) : valeurs cb, cr (unités BT.709 pleine échelle) par
  // paire de pixels de l'image entière (W/2 par rangée ; marges neutres).
  function drawChroma(g, bytes, acb, acr) {
    const PW = g.W >> 1, k0 = g.m >> 1;
    const cb = new Float32Array(g.r * PW), cr = new Float32Array(g.r * PW);
    const dcb = g.LCb > 1 ? 2 * acb / (g.LCb - 1) : 0, dcr = g.LCr > 1 ? 2 * acr / (g.LCr - 1) : 0;
    const mcb = (g.LCb - 1) / 2, mcr = (g.LCr - 1) / 2, nbits = bytes.length * 8;
    let bitpos = g.D * g.b;
    const read = (w) => {
      if (!w) return 0;
      if (bitpos + w > nbits) { bitpos += w; return 0; }
      const byte = bitpos >> 3, off = bitpos & 7;
      const two = (bytes[byte] << 8) | (byte + 1 < bytes.length ? bytes[byte + 1] : 0);
      bitpos += w;
      return (two >> (16 - off - w)) & ((1 << w) - 1);
    };
    for (let q = 0; q < g.r * g.pw; q++) {
      let sb, sr;
      if (q < g.prec) { sb = q % g.LCb; sr = q % g.LCr; }
      else { sb = read(g.bcb); sr = read(g.bcr); }
      const o = Math.floor(q / g.pw) * PW + k0 + q % g.pw;
      cb[o] = (sb - mcb) * dcb; cr[o] = (sr - mcr) * dcr;
    }
    return { cb, cr };
  }

  // Finition d'une bande dessinée en gris : précompensation du filtre de la carte
  // (y[x] = side·g[x-1] + center·g[x] + side·g[x+1]) — on affiche T⁻¹·g pour que la
  // carte restitue g ; T⁻¹ est un lissage à poids positifs, l'image reste dans la
  // plage de gris (bords : voisin = soi-même) — puis ajout de la chroma (BT.709).
  const KR = 0.2126, KB = 0.0722, KG = 1 - KR - KB;
  const CR_R = 2 * (1 - KR), CB_B = 2 * (1 - KB), CB_G = 2 * KB * (1 - KB) / KG, CR_G = 2 * KR * (1 - KR) / KG;
  const eqCache = new Map();
  function eqFor(W, center, side) {
    const key = `${W},${center},${side}`;
    let e = eqCache.get(key);
    if (!e) {
      const cp = new Float64Array(W), inv = new Float64Array(W);
      const diag = (i) => (i === 0 || i === W - 1) ? center + side : center;
      let mm = diag(0); inv[0] = 1 / mm; cp[0] = side / mm;
      for (let i = 1; i < W; i++) { mm = diag(i) - side * cp[i - 1]; inv[i] = 1 / mm; cp[i] = side / mm; }
      e = { cp, inv, side };
      eqCache.set(key, e);
    }
    return e;
  }
  function finish(px, W, rows, pre, ch) {
    const e = pre ? eqFor(W, pre[0], pre[1]) : null, row = new Float64Array(W), PW = W >> 1;
    const cl = (v) => { v = Math.round(v); return v < 0 ? 0 : v > 255 ? 255 : v; };
    for (let y = 0; y < rows; y++) {
      const o = y * W;
      if (e) {
        const { cp, inv, side } = e;
        row[0] = (px[o] & 255) * inv[0];
        for (let i = 1; i < W; i++) row[i] = ((px[o + i] & 255) - side * row[i - 1]) * inv[i];
        for (let i = W - 2; i >= 0; i--) row[i] -= cp[i] * row[i + 1];
      } else for (let i = 0; i < W; i++) row[i] = px[o + i] & 255;
      if (!ch) {
        for (let i = 0; i < W; i++) { const v = cl(row[i]); px[o + i] = (0xFF000000 | (v << 16) | (v << 8) | v) >>> 0; }
      } else {
        const co = y * PW;
        for (let i = 0; i < W; i++) {
          const v = row[i], cb = ch.cb[co + (i >> 1)], cr = ch.cr[co + (i >> 1)];
          const R = cl(v + CR_R * cr), G = cl(v - CB_G * cb - CR_G * cr), B = cl(v + CB_B * cb);
          px[o + i] = (0xFF000000 | (B << 16) | (G << 8) | R) >>> 0;
        }
      }
    }
  }
  const preEq = (px, W, rows, center, side) => finish(px, W, rows, [center, side], null);

  // Centre (cb, cr) de la boîte de chroma ±acb × ±acr d'une paire dont la luminance
  // affichée va de lo à hi : milieu des intervalles permis par B et R, puis déplacement
  // minimal pour que G reste dans 0…255, puis retour dans les intervalles B et R.
  // Résultat dans CC (évite une allocation par paire dans renderPairs).
  const CC = new Float64Array(2);
  function center(lo, hi, acb, acr) { centerInto(lo, hi, acb, acr); return [CC[0], CC[1]]; }
  function centerInto(lo, hi, acb, acr) {
    const gw = CB_G * acb + CR_G * acr;
    const cb0 = -lo / CB_B + acb, cb1 = (255 - hi) / CB_B - acb, cr0 = -lo / CR_R + acr, cr1 = (255 - hi) / CR_R - acr;
    const g0 = hi - 255 + gw, g1 = lo - gw;
    let cb = (cb0 + cb1) / 2, cr = (cr0 + cr1) / 2;
    const gv = CB_G * cb + CR_G * cr, gt = Math.min(Math.max(gv, g0), g1), kk = (gt - gv) / (CB_G * CB_G + CR_G * CR_G);
    cb += kk * CB_G; cr += kk * CR_G;
    cb = Math.min(Math.max(cb, Math.min(cb0, cb1)), Math.max(cb0, cb1));
    cr = Math.min(Math.max(cr, Math.min(cr0, cr1)), Math.max(cr0, cr1));
    CC[0] = cb; CC[1] = cr;
  }

  // Arrondi « intelligent » (opt.smart, comme gpu.js) : parmi les 8 arrondis bas/haut de
  // R, G, B, celui qui trompe le moins la carte. Erreur de luminance vue à travers son filtre
  // de netteté (×1,48) et erreurs de Cb/Cr pondérées par la part du pixel dans l'échantillon
  // (wb, wr), chacune rapportée au demi-écart entre niveaux (hy, hb, hr).
  function smartRound(tR, tG, tB, wb, wr, hy, hb, hr) {
    const fR = Math.floor(tR), fG = Math.floor(tG), fB = Math.floor(tB);
    let best = Infinity, out = 0;
    for (let m = 0; m < 8; m++) {
      let R = fR + (m & 1), G = fG + ((m >> 1) & 1), B = fB + ((m >> 2) & 1);
      R = R < 0 ? 0 : R > 255 ? 255 : R; G = G < 0 ? 0 : G > 255 ? 255 : G; B = B < 0 ? 0 : B > 255 ? 255 : B;
      const dr0 = R - tR, dg0 = G - tG, db0 = B - tB, dl = KR * dr0 + KG * dg0 + KB * db0;
      const ey = 1.479 * dl / hy, eb = wb * (db0 - dl) / CB_B * 1.08 / hb, er = wr * (dr0 - dl) / CR_R * 1.08 / hr;
      const e = ey * ey + eb * eb + er * er;
      if (e < best) { best = e; out = (0xFF000000 | (B << 16) | (G << 8) | R) >>> 0; }
    }
    return out;
  }

  // Bande en mode paire : opt = {lo, hi, acb, acr, shift, smart}.
  function renderPairs(g, bytes, pre, opt) {
    const { W, r: rows, Ly, Lcb, Lcr, K, pw, P0 } = g, PW = W >> 1, k0 = g.m >> 1;
    const { lo, hi, acb, acr } = opt, shift = opt.shift !== false, smart = !!opt.smart, cw = opt.smartw || 1;
    const LV = Float64Array.from({ length: Ly }, (_, s) => lo + s * (hi - lo) / (Ly - 1)), mid = (lo + hi) / 2;
    const ys = new Float64Array(rows * W).fill(mid), cs = new Int16Array(rows * PW * 2).fill(-1);
    // Octets brouillés (XOR d'une suite xorshift32 fixe, bourrage compris) : un paquet plein de
    // zéros donnerait sinon des paires toutes au Y le plus sombre et à la chroma extrême (écrêtées).
    let acc = 0, nb = 0, bp = 0, ks = 0x2545F491;
    const kbyte = () => { ks ^= ks << 13; ks ^= ks >>> 17; ks ^= ks << 5; return ks & 255; };
    // Lecture de K bits en entiers 32 bits (K + 7 < 31 : K ≤ 23 ; au-delà, repli en flottants).
    const read = K <= 23 ? () => {
      while (nb < K) { acc = (acc << 8) | ((bp < bytes.length ? bytes[bp] : 0) ^ kbyte()); bp++; nb += 8; }
      nb -= K; const v = acc >>> nb; acc &= (1 << nb) - 1; return v;
    } : () => {
      while (nb < K) { acc = acc * 256 + ((bp < bytes.length ? bytes[bp] : 0) ^ kbyte()); bp++; nb += 8; }
      nb -= K; const p2 = 2 ** nb, v = Math.floor(acc / p2); acc -= v * p2; return v;
    };
    for (let q = 0, y = 0, k = k0; q < rows * pw; q++, k++) {
      if (k === k0 + pw) { k = k0; y++; }
      let y0, y1, cb, cr;
      if (q < P0) { y0 = (2 * q) % Ly; y1 = (2 * q + 1) % Ly; cb = preSym(q, Lcb, 7, 3); cr = preSym(q, Lcr, 5, 11); }
      else {
        let idx = read();
        y0 = idx % Ly; idx = (idx - y0) / Ly | 0; y1 = idx % Ly; idx = (idx - y1) / Ly | 0; cb = idx % Lcb; cr = (idx - cb) / Lcb | 0;
      }
      ys[y * W + 2 * k] = LV[y0]; ys[y * W + 2 * k + 1] = LV[y1];
      cs[(y * PW + k) * 2] = cb; cs[(y * PW + k) * 2 + 1] = cr;
    }
    const px = new Uint32Array(rows * W), e = pre ? eqFor(W, pre[0], pre[1]) : null, row = new Float64Array(W);
    const dcb = 2 * acb / (Lcb - 1), dcr = 2 * acr / (Lcr - 1), mcb = (Lcb - 1) / 2, mcr = (Lcr - 1) / 2;
    const hy = (hi - lo) / (Ly - 1) / 2, hb = dcb * 0.54 / cw, hr = dcr * 0.54 / cw;
    const cl = (v) => { v = Math.round(v); return v < 0 ? 0 : v > 255 ? 255 : v; };
    for (let y = 0; y < rows; y++) {
      const o = y * W;
      if (e) {
        const { cp, inv, side } = e;
        row[0] = ys[o] * inv[0];
        for (let i = 1; i < W; i++) row[i] = (ys[o + i] - side * row[i - 1]) * inv[i];
        for (let i = W - 2; i >= 0; i--) row[i] -= cp[i] * row[i + 1];
      } else for (let i = 0; i < W; i++) row[i] = ys[o + i];
      for (let k = 0; k < PW; k++) {
        const sb = cs[(y * PW + k) * 2], sr = cs[(y * PW + k) * 2 + 1], i = 2 * k, a = row[i], b = row[i + 1];
        let cb = 0, cr = 0;
        if (sb >= 0) {
          if (shift) { if (a < b) centerInto(a, b, acb, acr); else centerInto(b, a, acb, acr); cb = CC[0]; cr = CC[1]; }
          cb += (sb - mcb) * dcb; cr += (sr - mcr) * dcr;
        }
        const dR = CR_R * cr, dG = -CB_G * cb - CR_G * cr, dB = CB_B * cb;
        if (smart) {
          px[o + i] = smartRound(a + dR, a + dG, a + dB, 0.5, 0.25, hy, hb, hr);
          px[o + i + 1] = smartRound(b + dR, b + dG, b + dB, 0.25, 0.5, hy, hb, hr);
        } else {
          px[o + i] = (0xFF000000 | (cl(a + dB) << 16) | (cl(a + dG) << 8) | cl(a + dR)) >>> 0;
          px[o + i + 1] = (0xFF000000 | (cl(b + dB) << 16) | (cl(b + dG) << 8) | cl(b + dR)) >>> 0;
        }
      }
    }
    return px;
  }

  // Bande complète (pixels RGBA d'une bande de r·c rangées) d'un paquet.
  function renderStripe(g, bytes, pal32, pre, ac, opt) {
    if (g.pair) return renderPairs(g, bytes, pre, Object.assign({ acb: ac ? ac[0] : 0, acr: ac ? ac[1] : 0 }, opt));
    const rows = g.r * g.c, px = new Uint32Array(rows * g.W);
    drawPacket(g, px, 0, bytes, pal32);
    const ch = g.bcb + g.bcr > 0 ? drawChroma(g, bytes, ac ? ac[0] : 0, ac ? ac[1] : 0) : null;
    if (pre || ch) finish(px, g.W, rows, pre, ch);
    return px;
  }

  function palette32(L, lo, hi) { return Uint32Array.from(levels(L, lo, hi), v => (0xFF000000 | (v << 16) | (v << 8) | v) >>> 0); }

  const api = { VERSION, PRE_REP, HDR, geometry, buildPacket, drawPacket, drawChroma, finish, renderStripe, center, preEq, palette32, levels, rsEncode, crc32, gmul, EXP, LOG };
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.HDM = api;
})(this);
