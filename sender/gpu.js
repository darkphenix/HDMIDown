// Rendu GPU (WebGL2) du mode paire : les mêmes pixels que renderPairs de codec.js, calculés
// par trois passes de shaders. Le processeur ne fait plus que Reed-Solomon (buildPacket).
//   1. symboles : chaque pixel lit ses bits dans la texture d'octets (brouillage compris) →
//      niveau de Y visé, symboles Cb/Cr de sa paire (−1 dans les marges) ;
//   2. précompensation T⁻¹ : filtre symétrique h_j = r^|j| / d (21 prises), bords en miroir,
//      exactement l'inverse de T avec bords répliqués (comme eqFor + Thomas) ;
//   3. couleur : centre de la boîte de chroma selon la luminance affichée, RGB arrondis.
// Option « smart » : au lieu d'arrondir R, G, B chacun au plus près, on choisit parmi les
// 8 arrondis (bas/haut par canal) celui qui trompe le moins la carte : erreur de luminance
// vue à travers son filtre de netteté (×1,48) et erreurs de Cb/Cr, chacune rapportée au
// demi-écart entre niveaux.
(function (root) {
  'use strict';
  const TW = 4096;  // largeur de la texture d'octets ; une bande en occupe R rangées

  const VS = `#version 300 es
in vec2 p; void main() { gl_Position = vec4(p, 0.0, 1.0); }`;

  const FS_SYM = `#version 300 es
precision highp float; precision highp int; precision highp usampler2D;
uniform usampler2D uB, uK;
uniform int uH, uRows, uP, uPw, uK0, uP0, uKb, uLy, uLcb, uLcr, uNb, uR;
uniform float uLo, uStep, uMid;
out vec4 o;
uint byteAt(int p, int i) {
  ivec2 t = ivec2(i % ${TW}, i / ${TW});
  uint d = i < uNb ? texelFetch(uB, ivec2(t.x, p * uR + t.y), 0).r : 0u;
  return d ^ texelFetch(uK, t, 0).r;
}
void main() {
  int x = int(gl_FragCoord.x), y = uH - 1 - int(gl_FragCoord.y);
  int p = y / uRows, cy = y - p * uRows, k = x >> 1;
  if (p >= uP || k < uK0 || k >= uK0 + uPw) { o = vec4(uMid, -1.0, -1.0, 0.0); return; }
  int q = cy * uPw + (k - uK0);
  uint y0, y1, cb, cr;
  if (q < uP0) {
    uint uq = uint(q);
    y0 = (2u * uq) % uint(uLy); y1 = (2u * uq + 1u) % uint(uLy);
    cb = (7u * uq + 3u * (uq / uint(uLcb))) % uint(uLcb);
    cr = (5u * uq + 11u * (uq / uint(uLcr))) % uint(uLcr);
  } else {
    int bit = (q - uP0) * uKb, i = bit >> 3, sh = bit & 7;
    uint v = (byteAt(p, i) << 24) | (byteAt(p, i + 1) << 16) | (byteAt(p, i + 2) << 8) | byteAt(p, i + 3);
    uint idx = (v >> uint(32 - sh - uKb)) & ((1u << uint(uKb)) - 1u);
    y0 = idx % uint(uLy); idx /= uint(uLy);
    y1 = idx % uint(uLy); idx /= uint(uLy);
    cb = idx % uint(uLcb); cr = idx / uint(uLcb);
  }
  uint s = (x & 1) == 0 ? y0 : y1;
  o = vec4(uLo + float(s) * uStep, float(cb), float(cr), 0.0);
}`;

  const FS_EQ = `#version 300 es
precision highp float; precision highp int;
uniform sampler2D uA; uniform int uW; uniform float uHk[11];
out vec4 o;
void main() {
  int x = int(gl_FragCoord.x), fy = int(gl_FragCoord.y);
  float s = uHk[0] * texelFetch(uA, ivec2(x, fy), 0).r;
  for (int j = 1; j <= 10; j++) {
    int a = x - j, b = x + j;
    if (a < 0) a = -1 - a;
    if (b >= uW) b = 2 * uW - 1 - b;
    s += uHk[j] * (texelFetch(uA, ivec2(a, fy), 0).r + texelFetch(uA, ivec2(b, fy), 0).r);
  }
  o = vec4(s, 0.0, 0.0, 0.0);
}`;

  const FS_COL = `#version 300 es
precision highp float; precision highp int;
uniform sampler2D uA, uY;
uniform float uAcb, uAcr, uDcb, uDcr, uMcb, uMcr, uStep, uCw;
uniform bool uShift, uSmart;
out vec4 o;
const float KR = 0.2126, KB = 0.0722, KG = 1.0 - KR - KB;
const float CR_R = 2.0 * (1.0 - KR), CB_B = 2.0 * (1.0 - KB);
const float CB_G = 2.0 * KB * (1.0 - KB) / KG, CR_G = 2.0 * KR * (1.0 - KR) / KG;
vec2 center(float lo, float hi) {
  float gw = CB_G * uAcb + CR_G * uAcr;
  float cb0 = -lo / CB_B + uAcb, cb1 = (255.0 - hi) / CB_B - uAcb;
  float cr0 = -lo / CR_R + uAcr, cr1 = (255.0 - hi) / CR_R - uAcr;
  float g0 = hi - 255.0 + gw, g1 = lo - gw;
  float cb = (cb0 + cb1) / 2.0, cr = (cr0 + cr1) / 2.0;
  float gv = CB_G * cb + CR_G * cr, gt = min(max(gv, g0), g1), kk = (gt - gv) / (CB_G * CB_G + CR_G * CR_G);
  cb += kk * CB_G; cr += kk * CR_G;
  cb = min(max(cb, min(cb0, cb1)), max(cb0, cb1));
  cr = min(max(cr, min(cr0, cr1)), max(cr0, cr1));
  return vec2(cb, cr);
}
void main() {
  int x = int(gl_FragCoord.x), fy = int(gl_FragCoord.y), xb = x & ~1;
  float a = texelFetch(uY, ivec2(xb, fy), 0).r, b = texelFetch(uY, ivec2(xb + 1, fy), 0).r;
  vec4 s = texelFetch(uA, ivec2(xb, fy), 0);
  float cb = 0.0, cr = 0.0;
  if (s.g >= 0.0) {
    vec2 c = uShift ? center(min(a, b), max(a, b)) : vec2(0.0);
    cb = c.x + (s.g - uMcb) * uDcb; cr = c.y + (s.b - uMcr) * uDcr;
  }
  float v = (x & 1) == 0 ? a : b;
  vec3 t = vec3(v + CR_R * cr, v - CB_G * cb - CR_G * cr, v + CB_B * cb);
  vec3 c8 = clamp(floor(t + 0.5), 0.0, 255.0);
  if (uSmart) {
    // Demi-écarts entre niveaux (codes de la carte) et part de chaque pixel dans Cb, Cr.
    float hy = uStep * 0.5, hb = uDcb * 0.54, hr = uDcr * 0.54;
    float wb = (x & 1) == 0 ? 0.5 : 0.25, wr = (x & 1) == 0 ? 0.25 : 0.5;
    vec3 f = floor(t);
    float best = 1e30;
    for (int m = 0; m < 8; m++) {
      vec3 cand = clamp(f + vec3(float(m & 1), float((m >> 1) & 1), float((m >> 2) & 1)), 0.0, 255.0);
      vec3 d = cand - t;
      float dl = KR * d.r + KG * d.g + KB * d.b;
      float db = (d.b - dl) / CB_B * 1.08, dr = (d.r - dl) / CR_R * 1.08;
      float ey = 1.479 * dl / hy, eb = uCw * wb * db / hb, er = uCw * wr * dr / hr, e = ey * ey + eb * eb + er * er;
      if (e < best) { best = e; c8 = cand; }
    }
  }
  o = vec4(c8 / 255.0, 1.0);
}`;

  function renderer(canvas, g, opt) {
    const gl = canvas.getContext('webgl2', {antialias: false, alpha: false, depth: false, stencil: false,
      premultipliedAlpha: false, preserveDrawingBuffer: true, powerPreference: 'high-performance'});
    if (!gl) throw new Error('WebGL2 indisponible');
    if (!gl.getExtension('EXT_color_buffer_float')) throw new Error('EXT_color_buffer_float indisponible');
    const {W, H, r: rows, P, pw, P0, K, Ly, Lcb, Lcr} = g, k0 = g.m >> 1, nb = g.ncw * g.n;
    const need = Math.ceil((rows * pw - P0) * K / 8) + 4, R = Math.ceil(need / TW);
    const {lo, hi, acb, acr, pre, shift = true, smart = false, smartw = 1} = opt;

    const prog = (fs) => {
      const sh = (type, src) => {
        const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s);
        if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
        return s;
      };
      const p = gl.createProgram();
      gl.attachShader(p, sh(gl.VERTEX_SHADER, VS)); gl.attachShader(p, sh(gl.FRAGMENT_SHADER, fs));
      gl.bindAttribLocation(p, 0, 'p'); gl.linkProgram(p);
      if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
      const u = {};
      const n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS);
      for (let i = 0; i < n; i++) { const name = gl.getActiveUniform(p, i).name.replace(/\[0\]$/, ''); u[name] = gl.getUniformLocation(p, name); }
      return {p, u};
    };
    const pSym = prog(FS_SYM), pEq = prog(FS_EQ), pCol = prog(FS_COL);

    const vb = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, vb);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    const tex = (ifmt, fmt, type, w, h, data) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texImage2D(gl.TEXTURE_2D, 0, ifmt, w, h, 0, fmt, type, data || null);
      return t;
    };
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    // Suite de brouillage (xorshift32, comme renderPairs), identique pour chaque bande.
    const ks = new Uint8Array(R * TW);
    let x = 0x2545F491;
    for (let i = 0; i < ks.length; i++) { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; ks[i] = x & 255; }
    const tB = tex(gl.R8UI, gl.RED_INTEGER, gl.UNSIGNED_BYTE, TW, P * R);
    const tK = tex(gl.R8UI, gl.RED_INTEGER, gl.UNSIGNED_BYTE, TW, R, ks);
    const tA = tex(gl.RGBA32F, gl.RGBA, gl.FLOAT, W, H), tY = tex(gl.R32F, gl.RED, gl.FLOAT, W, H);
    const fbo = (t) => {
      const f = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, f);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t, 0);
      if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) throw new Error('FBO incomplet');
      return f;
    };
    const fA = fbo(tA), fY = fbo(tY);

    // Noyau de T⁻¹ : T = c·δ + s·(δ₋₁ + δ₊₁), d = √(c² − 4s²), r = (c − d) / (−2s), h_j = r^|j| / d.
    const hk = new Float32Array(11);
    if (pre) { const [c, s] = pre, d = Math.sqrt(c * c - 4 * s * s), rr = (c - d) / (-2 * s); for (let j = 0; j <= 10; j++) hk[j] = rr ** j / d; }
    else hk[0] = 1;

    const step = (hi - lo) / (Ly - 1);
    gl.useProgram(pSym.p);
    const U = pSym.u;
    gl.uniform1i(U.uB, 0); gl.uniform1i(U.uK, 1);
    gl.uniform1i(U.uH, H); gl.uniform1i(U.uRows, rows); gl.uniform1i(U.uP, P); gl.uniform1i(U.uPw, pw);
    gl.uniform1i(U.uK0, k0); gl.uniform1i(U.uP0, P0); gl.uniform1i(U.uKb, K); gl.uniform1i(U.uLy, Ly);
    gl.uniform1i(U.uLcb, Lcb); gl.uniform1i(U.uLcr, Lcr); gl.uniform1i(U.uNb, nb); gl.uniform1i(U.uR, R);
    gl.uniform1f(U.uLo, lo); gl.uniform1f(U.uStep, step); gl.uniform1f(U.uMid, (lo + hi) / 2);
    gl.useProgram(pEq.p);
    gl.uniform1i(pEq.u.uA, 0); gl.uniform1i(pEq.u.uW, W); gl.uniform1fv(pEq.u.uHk, hk);
    gl.useProgram(pCol.p);
    const C = pCol.u;
    gl.uniform1i(C.uA, 0); gl.uniform1i(C.uY, 1);
    gl.uniform1f(C.uAcb, acb); gl.uniform1f(C.uAcr, acr);
    gl.uniform1f(C.uDcb, 2 * acb / (Lcb - 1)); gl.uniform1f(C.uDcr, 2 * acr / (Lcr - 1));
    gl.uniform1f(C.uMcb, (Lcb - 1) / 2); gl.uniform1f(C.uMcr, (Lcr - 1) / 2); gl.uniform1f(C.uStep, step);
    gl.uniform1i(C.uShift, shift ? 1 : 0); gl.uniform1i(C.uSmart, smart ? 1 : 0); gl.uniform1f(C.uCw, smartw);
    gl.viewport(0, 0, W, H);

    return {
      R, TW, stride: R * TW, smart,
      // buf : P bandes de R·TW octets, la bande p à partir de p·R·TW (sortie de buildPacket).
      draw(buf) {
        gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, tB);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, TW, P * R, gl.RED_INTEGER, gl.UNSIGNED_BYTE, buf);
        gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, tK);
        gl.bindFramebuffer(gl.FRAMEBUFFER, fA); gl.useProgram(pSym.p); gl.drawArrays(gl.TRIANGLES, 0, 3);
        gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, tA);
        gl.bindFramebuffer(gl.FRAMEBUFFER, fY); gl.useProgram(pEq.p); gl.drawArrays(gl.TRIANGLES, 0, 3);
        gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, tY);
        gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.useProgram(pCol.p); gl.drawArrays(gl.TRIANGLES, 0, 3);
      },
      black() { gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.clearColor(0, 0, 0, 1); gl.clear(gl.COLOR_BUFFER_BIT); },
      // Pixels affichés, rangée 0 en haut (pour les tests).
      read() {
        const out = new Uint8Array(W * H * 4);
        gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.readPixels(0, 0, W, H, gl.RGBA, gl.UNSIGNED_BYTE, out);
        const flip = new Uint8Array(W * H * 4);
        for (let y = 0; y < H; y++) flip.set(out.subarray((H - 1 - y) * W * 4, (H - y) * W * 4), y * W * 4);
        return flip;
      },
      gl,
    };
  }

  const api = {renderer, TW};
  if (typeof module !== 'undefined' && module.exports) module.exports = api; else root.HDMGPU = api;
})(this);
