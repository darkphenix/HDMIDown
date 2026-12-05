//! hdmirecv : reçoit les images de la carte (flux du keeper, format HDMF), en
//! extrait les paquets (voir sender/codec.js) et reconstruit le fichier.
//!
//!   hdmirecv --c 1 --b 4 --r 24 --nsym 16 --eq 1.445,-0.224 --out DOSSIER \
//!            --cmd envoi.json [--chroma 4,4] [--stream 127.0.0.1:9101] [--hub 127.0.0.1:8777]
//!
//! --chroma bcb,bcr : bits portés par Cb et Cr de chaque paire de pixels (yuvs).
//! --pair ly,lcb,lcr --lo L --hi H --ac acb,acr --pre c,s [--shift 0] : mode paire
//!   expérimental (voir sender/codec.js) : index mixte (y0, y1, cb, cr) par paire,
//!   chroma centrée selon la luminance affichée, recalculée depuis les Y décidés.
//!
//! --cmd : modèle de commande pour l'émetteur ({"file": …, "hold": …}) ; le
//! récepteur y ajoute la géométrie et la session, l'écrit sur le PC A par le
//! canal texte de CPC (put_file), puis y met la liste des paquets manquants
//! (« need ») après le premier passage, et {"mode": "idle"} à la fin.

mod rs;
mod view;

use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::FileExt;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PRE_REP: usize = 4;
const HDR: usize = 16;

#[derive(Clone, Debug)]
struct Geo {
    m: usize,
    w: usize,
    h: usize,
    c: usize,
    b: usize,
    r: usize,
    nsym: usize,
    l: usize,
    gw: usize,
    p: usize,
    pre: usize,
    ncw: usize,
    n: usize,
    k: usize,
    cap: usize,
    pcap: usize,
    // Couleur : bits et niveaux Cb/Cr par paire, paires par rangée, préambule.
    bcb: usize,
    bcr: usize,
    lcb: usize,
    lcr: usize,
    pw: usize,
    prec: usize,
    // Mode paire : niveaux de Y, bits par paire (le préambule fait `prec` paires).
    pair: bool,
    ly: usize,
    kb: usize,
}

#[allow(clippy::too_many_arguments)]
fn pair_geometry(w: usize, h: usize, r: usize, nsym: usize, m: usize, ly: usize, lcb: usize, lcr: usize) -> Geo {
    let gw = w - 2 * m;
    assert!(m % 2 == 0 && gw % 2 == 0, "mode paire : marge et largeur paires");
    let all = (ly * ly * lcb * lcr) as u64;
    let mut kb = 0;
    while (1u64 << (kb + 1)) <= all {
        kb += 1;
    }
    let pw = gw / 2;
    let p0 = (2 * ly).max(4 * lcb).max(4 * lcr);
    let dp = r * pw - p0;
    let raw = dp * kb / 8;
    let ncw = raw.div_ceil(255);
    let n = raw / ncw;
    let k = n - nsym;
    let cap = ncw * k;
    Geo {
        m, w, h, c: 1, b: 0, r, nsym, l: ly, gw, p: h / r, pre: 2 * p0, ncw, n, k, cap, pcap: cap - HDR - 4,
        bcb: 0, bcr: 0, lcb, lcr, pw, prec: p0, pair: true, ly, kb,
    }
}

/// Paramètres du mode paire connus des deux côtés.
struct PairOpt {
    lo: f32,
    hi: f32,
    acb: f32,
    acr: f32,
    shift: bool,
    tinv: Option<Eq>,
}

/// Centre (cb, cr) de la boîte de chroma d'une paire de luminance affichée lo…hi
/// (même règle que center() de codec.js).
fn center(lo: f32, hi: f32, acb: f32, acr: f32) -> (f32, f32) {
    let (kr, kb) = (0.2126f32, 0.0722f32);
    let kg = 1.0 - kr - kb;
    let (cr_r, cb_b, cb_g, cr_g) = (2.0 * (1.0 - kr), 2.0 * (1.0 - kb), 2.0 * kb * (1.0 - kb) / kg, 2.0 * kr * (1.0 - kr) / kg);
    let gw = cb_g * acb + cr_g * acr;
    let (cb0, cb1) = (-lo / cb_b + acb, (255.0 - hi) / cb_b - acb);
    let (cr0, cr1) = (-lo / cr_r + acr, (255.0 - hi) / cr_r - acr);
    let (g0, g1) = (hi - 255.0 + gw, lo - gw);
    let (mut cb, mut cr) = ((cb0 + cb1) / 2.0, (cr0 + cr1) / 2.0);
    let gv = cb_g * cb + cr_g * cr;
    let gt = gv.max(g0).min(g1);
    let kk = (gt - gv) / (cb_g * cb_g + cr_g * cr_g);
    cb += kk * cb_g;
    cr += kk * cr_g;
    (cb.max(cb0.min(cb1)).min(cb0.max(cb1)), cr.max(cr0.min(cr1)).min(cr0.max(cr1)))
}

/// Brouillage du mode paire (XOR d'une suite xorshift32 fixe, comme renderPairs de codec.js).
fn whiten(buf: &mut [u8]) {
    let mut x: u32 = 0x2545_F491;
    for b in buf.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b ^= x as u8;
    }
}

/// Symbole de chroma du préambule (mode paire), comme preSym de codec.js.
fn pre_sym(q: usize, l: usize, a: usize, b: usize) -> usize {
    (a * q + b * (q / l)) % l
}

// BT.709 : R = Y + CR_R·cr, G = Y − CB_G·cb − CR_G·cr, B = Y + CB_B·cb.
const CR_R: f32 = 2.0 * (1.0 - 0.2126);
const CB_B: f32 = 2.0 * (1.0 - 0.0722);
const CB_G: f32 = 2.0 * 0.0722 * (1.0 - 0.0722) / (1.0 - 0.2126 - 0.0722);
const CR_G: f32 = 2.0 * 0.2126 * (1.0 - 0.2126) / (1.0 - 0.2126 - 0.0722);

/// Droite y = a·x + b par moindres carrés.
fn linfit(pts: impl Iterator<Item = (f64, f64)>) -> (f64, f64) {
    let (mut sx, mut sy, mut sxx, mut sxy, mut n) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (x, y) in pts {
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
        n += 1.0;
    }
    let a = (n * sxy - sx * sy) / (n * sxx - sx * sx);
    (a, (sy - a * sx) / n)
}

#[allow(clippy::too_many_arguments)]
fn geometry(w: usize, h: usize, c: usize, b: usize, r: usize, nsym: usize, m: usize, bcb: usize, bcr: usize) -> Geo {
    let l = 1 << b;
    let gw = (w - 2 * m) / c;
    let gh = h / c;
    let p = gh / r;
    let pre = l * PRE_REP;
    let d = r * gw - pre;
    let color = bcb + bcr > 0;
    assert!(!color || (c == 1 && m % 2 == 0 && gw % 2 == 0), "couleur : cases de 1 px, marge et largeur paires");
    let (lcb, lcr) = (1usize << bcb, 1usize << bcr);
    let pw = if color { gw / 2 } else { 0 };
    let prec = if color { PRE_REP * lcb.max(lcr) } else { 0 };
    assert!(!color || prec <= pw, "préambule de chroma plus long qu'une rangée");
    let dc = if color { r * pw - prec } else { 0 };
    let raw = (d * b + dc * (bcb + bcr)) / 8;
    let ncw = raw.div_ceil(255);
    let n = raw / ncw;
    let k = n - nsym;
    let cap = ncw * k;
    let pcap = cap - HDR - 4;
    Geo { m, w, h, c, b, r, nsym, l, gw, p, pre, ncw, n, k, cap, pcap, bcb, bcr, lcb, lcr, pw, prec, pair: false, ly: 0, kb: 0 }
}

/// Octets d'un flux de symboles (poids fort d'abord), tronqué à `cap` octets.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    nb: usize,
    cap: usize,
}

impl Bits {
    fn new(cap: usize) -> Bits {
        Bits { out: Vec::with_capacity(cap), acc: 0, nb: 0, cap }
    }
    fn push(&mut self, v: u32, w: usize) {
        self.acc = (self.acc << w) | v as u64;
        self.nb += w;
        while self.nb >= 8 {
            self.nb -= 8;
            if self.out.len() < self.cap {
                self.out.push((self.acc >> self.nb) as u8);
            }
        }
        self.acc &= (1u64 << self.nb) - 1;
    }
    fn full(&self) -> bool {
        self.out.len() >= self.cap
    }
}

/// Lecture de symboles dans des octets (poids fort d'abord).
struct BitRd<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u64,
    nb: usize,
}

impl BitRd<'_> {
    fn get(&mut self, w: usize) -> Option<u32> {
        while self.nb < w {
            if self.pos >= self.d.len() {
                return None;
            }
            self.acc = (self.acc << 8) | self.d[self.pos] as u64;
            self.pos += 1;
            self.nb += 8;
        }
        self.nb -= w;
        let v = (self.acc >> self.nb) as u32 & ((1u32 << w) - 1);
        self.acc &= (1u64 << self.nb) - 1;
        Some(v)
    }
}

/// Gain et décalage d'un canal de chroma sur le préambule (niveau q % lc sur la
/// paire q), compte tenu du quart de la paire voisine (gauche pour Cb, droite pour Cr).
fn fit_chroma(meas: &[f32], lc: usize, left: bool) -> Option<(f32, f32)> {
    let n = meas.len();
    let neutral = (lc as f64 - 1.0) / 2.0;
    let s = |q: usize| (q % lc) as f64;
    let (mut sx, mut sy, mut sxx, mut sxy, mut nn) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (q, &y) in meas.iter().enumerate() {
        let nb = if left {
            if q == 0 { neutral } else { s(q - 1) }
        } else if q + 1 < n {
            s(q + 1)
        } else {
            continue;
        };
        let x = 0.75 * s(q) + 0.25 * nb;
        let y = y as f64;
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
        nn += 1.0;
    }
    let a = (nn * sxy - sx * sy) / (nn * sxx - sx * sx);
    let b = (sy - a * sx) / nn;
    if !(a * (lc as f64 - 1.0) > 10.0) {
        return None;
    }
    Some((a as f32, b as f32))
}

/// Décision avec retour (DFE) sur un canal de chroma, rangée par rangée : on
/// retire le quart de la paire voisine déjà décidée (gauche → droite pour Cb,
/// droite → gauche pour Cr) ; les marges sont neutres, le préambule est connu.
fn dfe(meas: &[f32], out: &mut [u8], pw: usize, prec: usize, lc: usize, (a, b): (f32, f32), left: bool) {
    let ia = 1.0 / a;
    let lmax = (lc - 1) as f32;
    for row in 0..meas.len() / pw {
        let mut nb = lmax / 2.0;
        for i in 0..pw {
            let q = row * pw + if left { i } else { pw - 1 - i };
            let s = if q < prec {
                (q % lc) as f32
            } else {
                (((meas[q] - b) * ia - 0.25 * nb) / 0.75).round().clamp(0.0, lmax)
            };
            out[q] = s as u8;
            nb = s;
        }
    }
}

/// Image reçue du keeper.
struct Frame {
    fourcc: [u8; 4],
    w: usize,
    stride0: usize,
    data: Vec<u8>,
}

impl Frame {
    fn y_row(&self, y: usize, out: &mut [f32]) {
        match &self.fourcc {
            b"yuvs" => {
                let row = &self.data[y * self.w * 2..(y + 1) * self.w * 2];
                for (x, o) in out.iter_mut().enumerate() {
                    *o = row[2 * x] as f32;
                }
            }
            b"2vuy" => {
                let row = &self.data[y * self.w * 2..(y + 1) * self.w * 2];
                for (x, o) in out.iter_mut().enumerate() {
                    *o = row[2 * x + 1] as f32;
                }
            }
            _ => {
                let row = &self.data[y * self.stride0..y * self.stride0 + self.w];
                for (x, o) in out.iter_mut().enumerate() {
                    *o = row[x] as f32;
                }
            }
        }
    }
    /// Cb et Cr des paires k0… de la rangée y (4:2:2 entrelacé seulement).
    fn c_row(&self, y: usize, k0: usize, cb: &mut [f32], cr: &mut [f32]) -> bool {
        let (ob, or) = match &self.fourcc {
            b"yuvs" => (1, 3),
            b"2vuy" => (0, 2),
            _ => return false,
        };
        let row = &self.data[y * self.w * 2..(y + 1) * self.w * 2];
        for (i, (b, r)) in cb.iter_mut().zip(cr.iter_mut()).enumerate() {
            let k = k0 + i;
            *b = row[4 * k + ob] as f32;
            *r = row[4 * k + or] as f32;
        }
        true
    }
}

fn read_frames(addr: &str, tx: mpsc::SyncSender<Frame>) {
    let mut s = TcpStream::connect(addr).unwrap_or_else(|e| panic!("flux {addr} : {e} (keeper lancé ?)"));
    let mut hdr = [0u8; 64];
    loop {
        if s.read_exact(&mut hdr).is_err() {
            eprintln!("flux fermé");
            std::process::exit(2);
        }
        assert_eq!(&hdr[0..4], b"HDMF");
        let u = |o: usize| u32::from_le_bytes(hdr[o..o + 4].try_into().unwrap()) as usize;
        let fcc = u(8) as u32;
        let (w, npl, b0, r0, b1, r1) = (u(12), u(20), u(24), u(28), u(32), u(36));
        let size = b0 * r0 + if npl > 1 { b1 * r1 } else { 0 };
        let mut data = vec![0u8; size];
        if s.read_exact(&mut data).is_err() {
            std::process::exit(2);
        }
        let f = Frame { fourcc: fcc.to_be_bytes(), w, stride0: b0, data };
        // Décodeur en retard : on jette plutôt que d'accumuler.
        let _ = tx.try_send(f);
    }
}

/// Résolution d'un système tridiagonal constant (filtre de netteté de la carte :
/// y[x] = side·g[x-1] + center·g[x] + side·g[x+1]) ; bords : voisin = soi-même.
struct Eq {
    side: f32,
    cp: Vec<f32>,
    inv: Vec<f32>,
}

impl Eq {
    fn new(n: usize, center: f32, side: f32) -> Eq {
        let mut cp = vec![0f32; n];
        let mut inv = vec![0f32; n];
        let diag = |i: usize| if i == 0 || i == n - 1 { center + side } else { center };
        let mut m = diag(0);
        inv[0] = 1.0 / m;
        cp[0] = side / m;
        for i in 1..n {
            m = diag(i) - side * cp[i - 1];
            inv[i] = 1.0 / m;
            cp[i] = side / m;
        }
        Eq { side, cp, inv }
    }
    fn solve(&self, y: &mut [f32]) {
        let n = y.len();
        y[0] *= self.inv[0];
        for i in 1..n {
            y[i] = (y[i] - self.side * y[i - 1]) * self.inv[i];
        }
        for i in (0..n - 1).rev() {
            y[i] -= self.cp[i] * y[i + 1];
        }
    }
}

#[derive(Debug)]
enum Fail {
    NoSignal,
    Rs,
    Header,
    Session,
    Crc,
}

struct Packet {
    typ: u8,
    index: u32,
    payload: Vec<u8>,
    corrected: usize,
    noise: Noise,
    /// Détail de la bande (mesures, décisions, erreurs), seulement quand le démonstrateur
    /// fige une image (/zoom/arm) : voir stripe_pairs.
    zoom: Option<Value>,
}

/// Écart entre la valeur mesurée d'une case et le niveau émis (connu une fois
/// le paquet corrigé), en niveaux.
#[derive(Default, Clone)]
struct Noise {
    ss: f64,
    n: u64,
    err: u64,
    err_x: [u64; 16],
    // Chroma (en niveaux de chroma, après retrait du voisin) et décisions fausses.
    css: f64,
    cn: u64,
    cerr: u64,
}

impl Noise {
    fn add(&mut self, o: &Noise) {
        self.ss += o.ss;
        self.n += o.n;
        self.err += o.err;
        self.css += o.css;
        self.cn += o.cn;
        self.cerr += o.cerr;
        for i in 0..16 {
            self.err_x[i] += o.err_x[i];
        }
    }
}

enum Out {
    Ok(Packet),
    Dup,
    Fail(Fail),
}

struct Dec {
    g: Geo,
    gf: rs::Gf,
    eq: Option<Eq>,
    session: u32,
    po: Option<PairOpt>,
}

impl Dec {
    /// Reed-Solomon, en-tête, session, doublon, CRC : (données, flux corrigé, octets
    /// corrigés, index, longueur utile).
    #[allow(clippy::type_complexity)]
    fn unpack(&self, bytes: &[u8], have: &Mutex<HashSet<u32>>) -> Result<(Vec<u8>, Vec<u8>, usize, u32, usize), Out> {
        let g = &self.g;
        let need = g.ncw * g.n;
        // Mot 0 d'abord : il porte l'en-tête, de quoi écarter un doublon tôt.
        let mut data = vec![0u8; g.cap];
        let mut cw = vec![0u8; g.n];
        let mut fixed = vec![0u8; need];
        let mut corrected = 0;
        let mut word = |w: usize, data: &mut [u8], fixed: &mut [u8]| -> Result<usize, Fail> {
            for j in 0..g.n {
                cw[j] = bytes[j * g.ncw + w];
            }
            let e = self.gf.correct(&mut cw, g.nsym).ok_or(Fail::Rs)?;
            data[w * g.k..(w + 1) * g.k].copy_from_slice(&cw[..g.k]);
            for j in 0..g.n {
                fixed[j * g.ncw + w] = cw[j];
            }
            Ok(e)
        };
        match word(0, &mut data, &mut fixed) {
            Ok(e) => corrected += e,
            Err(e) => return Err(Out::Fail(e)),
        }
        if &data[0..3] != b"HD\x01" {
            return Err(Out::Fail(Fail::Header));
        }
        if rd(&data, 4) != self.session {
            return Err(Out::Fail(Fail::Session));
        }
        let index = rd(&data, 8);
        if have.lock().unwrap().contains(&index) {
            return Err(Out::Dup);
        }
        for w in 1..g.ncw {
            match word(w, &mut data, &mut fixed) {
                Ok(e) => corrected += e,
                Err(e) => return Err(Out::Fail(e)),
            }
        }
        let crc = rd(&data, g.cap - 4);
        if crc32fast::hash(&data[..g.cap - 4]) != crc {
            return Err(Out::Fail(Fail::Crc));
        }
        let len = (rd(&data, 12) as usize).min(g.pcap);
        Ok((data, fixed, corrected, index, len))
    }

    fn stripe(&self, f: &Frame, p: usize, have: &Mutex<HashSet<u32>>, detail: bool) -> Out {
        if self.g.pair {
            return self.stripe_pairs(f, p, have, detail);
        }
        let g = &self.g;
        let c = g.c;
        let m = if c >= 4 { 1 } else { 0 };
        let x0 = g.m;
        let mut row = vec![0f32; g.w];
        let mut cells = vec![0f32; g.r * g.gw];
        let y0 = p * g.r * c;
        let cnt = ((c - 2 * m) * (c - 2 * m)) as f32;
        for cy in 0..g.r {
            let acc = &mut cells[cy * g.gw..(cy + 1) * g.gw];
            for py in m..c - m {
                f.y_row(y0 + cy * c + py, &mut row);
                if let Some(eq) = &self.eq {
                    eq.solve(&mut row);
                }
                if c == 1 {
                    acc.copy_from_slice(&row[x0..x0 + g.gw]);
                } else {
                    for (cx, a) in acc.iter_mut().enumerate() {
                        *a += row[x0 + cx * c + m..x0 + cx * c + c - m].iter().sum::<f32>();
                    }
                }
            }
            if c > 1 {
                acc.iter_mut().for_each(|a| *a /= cnt);
            }
        }
        // Préambule : droite v = α·s + β par moindres carrés.
        let l = g.l;
        let (mut sx, mut sy, mut sxx, mut sxy) = (0f64, 0f64, 0f64, 0f64);
        for (i, &v) in cells[..g.pre].iter().enumerate() {
            let s = (i % l) as f64;
            sx += s;
            sy += v as f64;
            sxx += s * s;
            sxy += s * v as f64;
        }
        let nn = g.pre as f64;
        let alpha = (nn * sxy - sx * sy) / (nn * sxx - sx * sx);
        let beta = (sy - alpha * sx) / nn;
        if !(alpha * (l as f64 - 1.0) > 40.0) {
            return Out::Fail(Fail::NoSignal);
        }
        let (ia, b0) = (1.0 / alpha as f32, beta as f32);
        // Chroma : mesure, calibration sur le préambule, décisions.
        let color = g.bcb + g.bcr > 0;
        let np = g.r * g.pw;
        let (mut cbm, mut crm) = (vec![0f32; np], vec![0f32; np]);
        let (mut sb, mut sr) = (vec![0u8; np], vec![0u8; np]);
        let (mut cal_b, mut cal_r) = ((1f32, 0f32), (1f32, 0f32));
        if color {
            for cy in 0..g.r {
                let span = cy * g.pw..(cy + 1) * g.pw;
                if !f.c_row(y0 + cy, g.m / 2, &mut cbm[span.clone()], &mut crm[span]) {
                    return Out::Fail(Fail::NoSignal);
                }
            }
            if g.lcb > 1 {
                match fit_chroma(&cbm[..g.prec], g.lcb, true) {
                    Some(c) => cal_b = c,
                    None => return Out::Fail(Fail::NoSignal),
                }
                dfe(&cbm, &mut sb, g.pw, g.prec, g.lcb, cal_b, true);
            }
            if g.lcr > 1 {
                match fit_chroma(&crm[..g.prec], g.lcr, false) {
                    Some(c) => cal_r = c,
                    None => return Out::Fail(Fail::NoSignal),
                }
                dfe(&crm, &mut sr, g.pw, g.prec, g.lcr, cal_r, false);
            }
        }
        // Symboles → octets (poids fort d'abord) : Y, puis Cb et Cr de chaque paire.
        let need = g.ncw * g.n;
        let lmax = (l - 1) as f32;
        let mut bits = Bits::new(need);
        for &v in &cells[g.pre..] {
            if bits.full() {
                break;
            }
            bits.push(((v - b0) * ia).round().clamp(0.0, lmax) as u32, g.b);
        }
        for q in g.prec..np {
            if bits.full() {
                break;
            }
            bits.push(sb[q] as u32, g.bcb);
            bits.push(sr[q] as u32, g.bcr);
        }
        let mut bytes = bits.out;
        bytes.resize(need, 0);
        let (data, fixed, corrected, index, len) = match self.unpack(&bytes, have) {
            Ok(x) => x,
            Err(o) => return o,
        };
        // Bruit : cases mesurées contre symboles émis (flux corrigé).
        let mut noise = Noise::default();
        let mut rdr = BitRd { d: &fixed, pos: 0, acc: 0, nb: 0 };
        for (ci, &v) in cells.iter().enumerate().skip(g.pre) {
            let Some(sym) = rdr.get(g.b) else { break };
            let r = (v - b0) * ia - sym as f32;
            noise.ss += (r * r) as f64;
            noise.n += 1;
            if r.abs() > 0.5 {
                noise.err += 1;
                noise.err_x[(ci % g.gw) * 16 / g.gw] += 1;
            }
        }
        if color {
            let (mut tb, mut tr, mut known) = (vec![0u8; np], vec![0u8; np], vec![false; np]);
            for q in 0..g.prec {
                tb[q] = (q % g.lcb) as u8;
                tr[q] = (q % g.lcr) as u8;
                known[q] = true;
            }
            for q in g.prec..np {
                match (rdr.get(g.bcb), rdr.get(g.bcr)) {
                    (Some(x), Some(y)) => {
                        tb[q] = x as u8;
                        tr[q] = y as u8;
                        known[q] = true;
                    }
                    _ => break,
                }
            }
            for (lc, meas, dec, tru, (a, b), left) in
                [(g.lcb, &cbm, &sb, &tb, cal_b, true), (g.lcr, &crm, &sr, &tr, cal_r, false)]
            {
                if lc < 2 {
                    continue;
                }
                let neutral = (lc - 1) as f32 / 2.0;
                for q in g.prec..np {
                    let kk = q % g.pw;
                    let nq = if left {
                        if kk == 0 { None } else { Some(q - 1) }
                    } else if kk + 1 == g.pw {
                        None
                    } else {
                        Some(q + 1)
                    };
                    if !known[q] || nq.map(|j| !known[j]).unwrap_or(false) {
                        continue;
                    }
                    let nbv = nq.map(|j| tru[j] as f32).unwrap_or(neutral);
                    let r = ((meas[q] - b) / a - 0.25 * nbv) / 0.75 - tru[q] as f32;
                    noise.css += (r * r) as f64;
                    noise.cn += 1;
                    if dec[q] != tru[q] {
                        noise.cerr += 1;
                    }
                }
            }
        }
        Out::Ok(Packet { typ: data[3], index, payload: data[HDR..HDR + len].to_vec(), corrected, noise, zoom: None })
    }
    /// Mode paire : Y décidés, luminance affichée recalculée (T⁻¹), centres de chroma,
    /// chroma décidée avec retour (DFE), index mixte de K bits par paire.
    fn stripe_pairs(&self, f: &Frame, p: usize, have: &Mutex<HashSet<u32>>, detail: bool) -> Out {
        let g = &self.g;
        let po = self.po.as_ref().unwrap();
        let (w, gw, pw, ly) = (g.w, g.gw, g.pw, g.ly);
        let np = g.r * pw;
        let k0 = g.m / 2;
        let y0r = p * g.r;
        let mut row = vec![0f32; w];
        let mut cells = vec![0f32; g.r * gw];
        for cy in 0..g.r {
            f.y_row(y0r + cy, &mut row);
            cells[cy * gw..(cy + 1) * gw].copy_from_slice(&row[g.m..g.m + gw]);
        }
        let (a, b) = linfit(cells[..g.pre].iter().enumerate().map(|(i, &v)| ((i % ly) as f64, v as f64)));
        if !(a * (ly as f64 - 1.0) > 40.0) {
            return Out::Fail(Fail::NoSignal);
        }
        let (ia, b0) = (1.0 / a as f32, b as f32);
        let lmax = (ly - 1) as f32;
        let ys: Vec<u8> = cells.iter().map(|&v| ((v - b0) * ia).round().clamp(0.0, lmax) as u8).collect();
        // Centres de chroma depuis la luminance affichée.
        let (mut ccb, mut ccr) = (vec![0f32; np], vec![0f32; np]);
        let mut yp0: Vec<(f32, f32)> = Vec::new(); // luminance affichée des paires de la 1re rangée
        if po.shift {
            let mid = (po.lo + po.hi) / 2.0;
            for cy in 0..g.r {
                row.iter_mut().for_each(|x| *x = mid);
                for i in 0..gw {
                    row[g.m + i] = po.lo + ys[cy * gw + i] as f32 * (po.hi - po.lo) / lmax;
                }
                if let Some(t) = &po.tinv {
                    t.solve(&mut row);
                }
                for kk in 0..pw {
                    let (u, v) = (row[2 * (k0 + kk)], row[2 * (k0 + kk) + 1]);
                    if cy == 0 {
                        yp0.push((u, v));
                    }
                    let (c1, c2) = center(u.min(v), u.max(v), po.acb, po.acr);
                    ccb[cy * pw + kk] = c1;
                    ccr[cy * pw + kk] = c2;
                }
            }
        }
        let (mut cbm, mut crm) = (vec![0f32; np], vec![0f32; np]);
        for cy in 0..g.r {
            let span = cy * pw..(cy + 1) * pw;
            if !f.c_row(y0r + cy, k0, &mut cbm[span.clone()], &mut crm[span]) {
                return Out::Fail(Fail::NoSignal);
            }
        }
        let (lcb, lcr) = (g.lcb, g.lcr);
        let (dcb, dcr) = (2.0 * po.acb / (lcb - 1) as f32, 2.0 * po.acr / (lcr - 1) as f32);
        let (mcb, mcr) = ((lcb - 1) as f32 / 2.0, (lcr - 1) as f32 / 2.0);
        let vcb = |q: usize, s: f32| ccb[q] + (s - mcb) * dcb;
        let vcr = |q: usize, s: f32| ccr[q] + (s - mcr) * dcr;
        let p0 = g.prec;
        let pcb = |q: usize| pre_sym(q, lcb, 7, 3) as f32;
        let pcr = |q: usize| pre_sym(q, lcr, 5, 11) as f32;
        // Paires du préambule dont l'émetteur a dû écrêter R, G ou B : hors du calage.
        let inside = |q: usize| -> bool {
            let Some(&(u, v)) = yp0.get(q) else { return true };
            let (cb, cr) = (vcb(q, pcb(q)), vcr(q, pcr(q)));
            [u, v].iter().all(|&y| {
                [y + CR_R * cr, y - CB_G * cb - CR_G * cr, y + CB_B * cb].iter().all(|&c| (-0.5..255.5).contains(&c))
            })
        };
        let (acb_, bcb_) = linfit((0..p0).filter(|&q| inside(q) && (q == 0 || inside(q - 1))).map(|q| {
            let prev = if q == 0 { 0.0 } else { vcb(q - 1, pcb(q - 1)) };
            ((0.75 * vcb(q, pcb(q)) + 0.25 * prev) as f64, cbm[q] as f64)
        }));
        let (acr_, bcr_) = linfit((0..p0 - 1).filter(|&q| inside(q) && inside(q + 1)).map(|q| {
            ((0.75 * vcr(q, pcr(q)) + 0.25 * vcr(q + 1, pcr(q + 1))) as f64, crm[q] as f64)
        }));
        if !(acb_ > 0.5 && acr_ > 0.5) {
            return Out::Fail(Fail::NoSignal);
        }
        let (iacb, bcb_, iacr, bcr_) = (1.0 / acb_ as f32, bcb_ as f32, 1.0 / acr_ as f32, bcr_ as f32);
        let (mut sb, mut sr) = (vec![0u8; np], vec![0u8; np]);
        for cy in 0..g.r {
            let mut prev = 0f32;
            for kk in 0..pw {
                let q = cy * pw + kk;
                let s = if q < p0 {
                    pcb(q)
                } else {
                    let v = ((cbm[q] - bcb_) * iacb - 0.25 * prev) / 0.75;
                    ((v - ccb[q]) / dcb + mcb).round().clamp(0.0, (lcb - 1) as f32)
                };
                sb[q] = s as u8;
                prev = vcb(q, s);
            }
            let mut next = 0f32;
            for kk in (0..pw).rev() {
                let q = cy * pw + kk;
                let s = if q < p0 {
                    pcr(q)
                } else {
                    let v = ((crm[q] - bcr_) * iacr - 0.25 * next) / 0.75;
                    ((v - ccr[q]) / dcr + mcr).round().clamp(0.0, (lcr - 1) as f32)
                };
                sr[q] = s as u8;
                next = vcr(q, s);
            }
        }
        let need = g.ncw * g.n;
        let maxi = (1u64 << g.kb) - 1;
        let mut bits = Bits::new(need);
        for q in p0..np {
            if bits.full() {
                break;
            }
            let (cy, kk) = (q / pw, q % pw);
            let (y0, y1) = (ys[cy * gw + 2 * kk] as u64, ys[cy * gw + 2 * kk + 1] as u64);
            let idx = y0 + ly as u64 * (y1 + ly as u64 * (sb[q] as u64 + lcb as u64 * sr[q] as u64));
            bits.push(idx.min(maxi) as u32, g.kb);
        }
        let mut bytes = bits.out;
        bytes.resize(need, 0);
        whiten(&mut bytes);
        let (data, fixed, corrected, index, len) = match self.unpack(&bytes, have) {
            Ok(x) => x,
            Err(o) => return o,
        };
        // Bruit : mesures contre symboles émis (flux corrigé).
        let mut noise = Noise::default();
        let mut fixed = fixed;
        whiten(&mut fixed);
        let mut rdr = BitRd { d: &fixed, pos: 0, acc: 0, nb: 0 };
        let (mut tb, mut tr, mut known) = (vec![0u8; np], vec![0u8; np], vec![false; np]);
        let mut ty = if detail { vec![255u8; g.r * gw] } else { vec![] };   // niveaux émis (détail)
        for q in 0..np {
            let (cy, kk) = (q / pw, q % pw);
            let (y0, y1) = if q < p0 {
                tb[q] = pcb(q) as u8;
                tr[q] = pcr(q) as u8;
                known[q] = true;
                continue;
            } else {
                let Some(mut idx) = rdr.get(g.kb).map(|x| x as usize) else { break };
                let y0 = idx % ly;
                idx /= ly;
                let y1 = idx % ly;
                idx /= ly;
                tb[q] = (idx % lcb) as u8;
                tr[q] = (idx / lcb) as u8;
                known[q] = true;
                (y0, y1)
            };
            for (j, t) in [y0, y1].into_iter().enumerate() {
                let ci = cy * gw + 2 * kk + j;
                if detail {
                    ty[ci] = t as u8;
                }
                let r = (cells[ci] - b0) * ia - t as f32;
                noise.ss += (r * r) as f64;
                noise.n += 1;
                if r.abs() > 0.5 {
                    noise.err += 1;
                    noise.err_x[(ci % gw) * 16 / gw] += 1;
                }
            }
        }
        for q in p0..np {
            let kk = q % pw;
            if !known[q] {
                continue;
            }
            if kk > 0 && known[q - 1] {
                let r = (((cbm[q] - bcb_) * iacb - 0.25 * vcb(q - 1, tb[q - 1] as f32)) / 0.75 - vcb(q, tb[q] as f32)) / dcb;
                noise.css += (r * r) as f64;
                noise.cn += 1;
                noise.cerr += (sb[q] != tb[q]) as u64;
            }
            if kk + 1 < pw && known[q + 1] {
                let r = (((crm[q] - bcr_) * iacr - 0.25 * vcr(q + 1, tr[q + 1] as f32)) / 0.75 - vcr(q, tr[q] as f32)) / dcr;
                noise.css += (r * r) as f64;
                noise.cn += 1;
                noise.cerr += (sr[q] != tr[q]) as u64;
            }
        }
        // Détail pour le démonstrateur : étalonnage (préambule mesuré, droite niveau → code),
        // premières paires de données (mesures, décisions, symboles émis) et décisions fausses,
        // toutes corrigées ensuite par Reed-Solomon. Coordonnées en pixels de l'image.
        let zoom = detail.then(|| {
            let xy = |ci: usize| (g.m + ci % gw, y0r + ci / gw);
            let yerr: Vec<Value> = (0..g.r * gw)
                .filter(|&ci| ty[ci] != 255 && ys[ci] != ty[ci])
                .take(60)
                .map(|ci| { let (x, y) = xy(ci); json!([x, y, cells[ci], ys[ci], ty[ci]]) })
                .collect();
            let mut cerr: Vec<Value> = vec![];
            for q in p0..np {
                if !known[q] || cerr.len() >= 60 {
                    continue;
                }
                let (x, y) = xy((q / pw) * gw + 2 * (q % pw));
                if sb[q] != tb[q] {
                    cerr.push(json!([x, y, "cb", cbm[q], sb[q], tb[q]]));
                }
                if sr[q] != tr[q] {
                    cerr.push(json!([x, y, "cr", crm[q], sr[q], tr[q]]));
                }
            }
            let pairs: Vec<Value> = (p0..(p0 + 16).min(np))
                .filter(|&q| known[q])
                .map(|q| {
                    let ci = (q / pw) * gw + 2 * (q % pw);
                    let (x, y) = xy(ci);
                    json!({"x": x, "y": y, "m": [cells[ci], cells[ci + 1]], "d": [ys[ci], ys[ci + 1]],
                           "c": [cbm[q], crm[q]], "s": [sb[q], sr[q]], "t": [ty[ci], ty[ci + 1], tb[q], tr[q]]})
                })
                .collect();
            json!({"band": p, "y0": y0r, "index": index, "corrected": corrected, "fit": [a, b],
                   "pre": cells[..g.pre].to_vec(), "pairs": pairs, "yerr": yerr, "cerr": cerr,
                   "nyerr": noise.err, "ncerr": noise.cerr, "ny": noise.n, "nc": noise.cn})
        });
        Out::Ok(Packet { typ: data[3], index, payload: data[HDR..HDR + len].to_vec(), corrected, noise, zoom })
    }
}

fn rd(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

fn hub_post(hub: &str, body: &Value) -> Result<Value, String> {
    let body = body.to_string();
    let mut s = TcpStream::connect(hub).map_err(|e| format!("hub {hub} : {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(60))).ok();
    write!(
        s,
        "POST /agent HTTP/1.1\r\nHost: {hub}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).map_err(|e| e.to_string())?;
    let json = resp.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    serde_json::from_str(json).map_err(|e| format!("réponse du hub illisible : {e} ({resp})"))
}

fn ranges(missing: &BTreeSet<u32>) -> Vec<[u32; 2]> {
    let mut out: Vec<[u32; 2]> = Vec::new();
    for &i in missing {
        match out.last_mut() {
            Some(r) if r[1] + 1 == i => r[1] = i,
            _ => out.push([i, i]),
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut opt: HashMap<String, String> = HashMap::new();
    let mut i = 1;
    while i < args.len() {
        if let Some(k) = args[i].strip_prefix("--") {
            opt.insert(k.to_string(), args.get(i + 1).cloned().unwrap_or_default());
            i += 2;
        } else {
            i += 1;
        }
    }
    let get = |k: &str, d: &str| opt.get(k).cloned().unwrap_or_else(|| d.to_string());
    let num = |k: &str, d: usize| get(k, &d.to_string()).parse::<usize>().unwrap();
    let chroma: Vec<usize> = get("chroma", "0,0").split(',').map(|x| x.parse().unwrap()).collect();
    let fl = |k: &str| -> Vec<f32> { get(k, "0,0").split(',').map(|x| x.parse().unwrap()).collect() };
    let pair: Option<Vec<usize>> = opt.get("pair").map(|s| s.split(',').map(|x| x.parse().unwrap()).collect());
    let g = match &pair {
        Some(pv) => pair_geometry(num("W", 1920), num("H", 1080), num("r", 24), num("nsym", 0), num("m", 0), pv[0], pv[1], pv[2]),
        None => geometry(num("W", 1920), num("H", 1080), num("c", 1), num("b", 2), num("r", 24), num("nsym", 0), num("m", 0),
                         chroma[0], chroma[1]),
    };
    let po = pair.as_ref().map(|_| {
        let (ac, pre) = (fl("ac"), fl("pre"));
        PairOpt {
            lo: get("lo", "0").parse().unwrap(),
            hi: get("hi", "255").parse().unwrap(),
            acb: ac[0],
            acr: ac[1],
            shift: get("shift", "1") != "0",
            tinv: if pre[0] != 0.0 { Some(Eq::new(num("W", 1920), pre[0], pre[1])) } else { None },
        }
    });
    let eq = match get("eq", "none").as_str() {
        "none" => None,
        s => {
            let v: Vec<f32> = s.split(',').map(|x| x.parse().unwrap()).collect();
            Some(Eq::new(g.w, v[0], v[1]))
        }
    };
    let session: u32 = opt.get("session").map(|s| s.parse().unwrap()).unwrap_or_else(|| {
        (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u32) | 1
    });
    let out_dir = get("out", ".");
    let hub = get("hub", "127.0.0.1:8777");
    let target = get("target", "pc-a");
    let remote_cmd = get("remote-cmd", r"C:\hdmidown\cmd.json");
    let timeout = num("timeout", 600);
    eprintln!(
        "géométrie : {}×{} cases de {} px, {} bits/case{}, {} paquets/image de {} o utiles (RS {}+{} ×{}) → {:.0} Ko/image",
        g.gw, g.h / g.c, g.c, g.b,
        if g.pair { format!(" — mode paire {}×{}×{}×{} → {} bits/paire", g.ly, g.ly, g.lcb, g.lcr, g.kb) }
        else if g.bcb + g.bcr > 0 { format!(" + chroma {}+{} bits/paire", g.bcb, g.bcr) } else { String::new() },
        g.p, g.pcap, g.k, g.nsym, g.ncw,
        (g.p * g.pcap) as f64 / 1024.0
    );

    // Commande de l'émetteur.
    let template: Option<Value> = opt.get("cmd").map(|p| serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap());
    // then : paquets déjà manqués pendant le premier passage, que l'émetteur enchaîne dès la
    // fin de sa file (au lieu de tout reprendre au début en attendant « need »).
    let mk_cmd = |need: Option<Vec<[u32; 2]>>, phase: u32, then: &Vec<[u32; 2]>| -> Value {
        let mut c = template.clone().unwrap();
        c["mode"] = json!("send");
        c["session"] = json!(session);
        c["c"] = json!(g.c);
        c["b"] = json!(g.b);
        c["r"] = json!(g.r);
        c["nsym"] = json!(g.nsym);
        c["m"] = json!(g.m);
        c["bcb"] = json!(g.bcb);
        c["bcr"] = json!(g.bcr);
        if g.pair {
            c["ly"] = json!(g.ly);
            c["lcb"] = json!(g.lcb);
            c["lcr"] = json!(g.lcr);
        }
        c["need"] = json!(need);
        c["phase"] = json!(phase);
        c["then"] = if then.is_empty() { Value::Null } else { json!(then) };
        c
    };
    let (push_tx, push_rx) = mpsc::channel::<Value>();
    {
        let (hub, target, remote_cmd) = (hub.clone(), target.clone(), remote_cmd.clone());
        std::thread::spawn(move || {
            while let Ok(mut cmd) = push_rx.recv() {
                while let Ok(c) = push_rx.try_recv() {
                    cmd = c; // seule la plus récente compte
                }
                let t = Instant::now();
                let r = hub_post(&hub, &json!({"op": "put_file", "target": target, "path": remote_cmd, "content": cmd.to_string()}));
                match r {
                    Ok(v) if v["ok"].as_bool() != Some(false) => {
                        eprintln!("  → commande envoyée au PC A en {:.1} s ({})", t.elapsed().as_secs_f32(),
                                  cmd["need"].as_array().map(|a| format!("{} plage(s) à renvoyer", a.len())).unwrap_or_else(|| cmd["mode"].to_string()))
                    }
                    Ok(v) => eprintln!("  → commande refusée : {v}"),
                    Err(e) => eprintln!("  → commande impossible : {e}"),
                }
            }
        });
    }
    // Tableau de bord avant le départ de l'émetteur (le démonstrateur filmé voit tout le
    // transfert) ; --start-delay : quelques secondes d'attente en plus, pour le film.
    let view = view::serve(get("view-port", "8790").parse().unwrap());
    let delay: f64 = get("start-delay", "0").parse().unwrap();
    if delay > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(delay));
    }
    if template.is_some() {
        push_tx.send(mk_cmd(None, 0, &vec![])).unwrap();
    }

    let (tx, rx) = mpsc::sync_channel::<Frame>(3);
    let stream = get("stream", "127.0.0.1:9101");
    std::thread::spawn(move || read_frames(&stream, tx));

    let dec = Dec { g: g.clone(), gf: rs::Gf::new(), eq, session, po };
    let have: Mutex<HashSet<u32>> = Mutex::new(HashSet::new());
    std::fs::create_dir_all(&out_dir).unwrap();
    let part = format!("{out_dir}/{session}.part");
    let file = OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&part).unwrap();
    let mut meta: Option<Value> = None;
    let (mut frames, mut ok, mut dup, mut corr, mut bytes_ok) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut fails: HashMap<String, usize> = HashMap::new();
    let t0 = Instant::now();
    let mut t_first: Option<Instant> = None;
    let mut last_print = Instant::now();
    let (mut last_frames, mut last_ok) = (0usize, 0usize);
    let mut max_idx = 0u32;
    let mut pass1 = false;
    let mut last_push = Instant::now();
    let mut last_need: Vec<[u32; 2]> = vec![];
    let mut last_new = Instant::now();
    let mut noise = Noise::default();
    let mut last_view = Instant::now() - Duration::from_secs(1);
    let mut last_map = Instant::now() - Duration::from_secs(1);
    let mut fps_win: std::collections::VecDeque<Instant> = Default::default();
    let geo_txt = format!(
        "{} px/case, Y {} bits{}, RS {}/{}, {} Ko/image",
        g.c, g.b,
        if g.pair { format!(" — paire {}²×{}×{} = {} bits", g.ly, g.lcb, g.lcr, g.kb) }
        else if g.bcb + g.bcr > 0 { format!(" + Cb {} + Cr {} bits/paire", g.bcb, g.bcr) } else { String::new() },
        g.k, g.n, g.p * g.pcap / 1024
    );
    let mut stripes = vec![0u8; g.p];
    // Phase émetteur ↔ capture : si l'émetteur change d'image tout près de l'instant où la
    // carte capture, le moindre décalage fait voir une image deux fois (et en saute une).
    // Une image en double pendant le premier passage → on demande à l'émetteur de
    // décaler sa cadence d'une demi-période (« phase » dans sa commande).
    let mut phase = 0u32;
    let mut dup_frames: std::collections::VecDeque<Instant> = Default::default();
    let mut last_phase = Instant::now();
    let mut then: Vec<[u32; 2]> = vec![];
    // Essai : --test-perte N fait comme si un paquet sur N était perdu au premier passage.
    let test_loss: u32 = get("test-perte", "0").parse().unwrap();
    let mut last_then = Instant::now();

    loop {
        let f = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(f) => f,
            Err(_) => {
                eprintln!("aucune image depuis 5 s");
                continue;
            }
        };
        frames += 1;
        // Démonstrateur : image figée demandée (/zoom/arm) → détail de chaque bande décodée.
        let want_zoom = view.lock().unwrap().zoom_arm;
        let outs: Vec<Out> = (0..g.p).into_par_iter().map(|p| dec.stripe(&f, p, &have, want_zoom)).collect();
        let mut zbands: Vec<Value> = vec![];
        let mut wrap = false;
        for (si, o) in outs.into_iter().enumerate() {
            stripes[si] = match &o {
                Out::Ok(_) => 1,
                Out::Dup => 2,
                Out::Fail(Fail::NoSignal) | Out::Fail(Fail::Session) => 0,
                Out::Fail(_) => 3,
            };
            match o {
                Out::Ok(pk) if test_loss > 0 && !pass1 && pk.index % test_loss == test_loss / 2 => {
                    stripes[si] = 3;
                    *fails.entry("TestPerte".into()).or_default() += 1;
                }
                Out::Ok(pk) => {
                    if !have.lock().unwrap().insert(pk.index) {
                        dup += 1;
                        stripes[si] = 2;
                        continue;
                    }
                    noise.add(&pk.noise);
                    if let Some(z) = &pk.zoom {
                        zbands.push(z.clone());
                    }
                    ok += 1;
                    corr += pk.corrected;
                    last_new = Instant::now();
                    t_first.get_or_insert_with(Instant::now);
                    if pk.index + (4 * g.p as u32) < max_idx {
                        wrap = true;
                    }
                    max_idx = max_idx.max(pk.index);
                    if pk.typ == 1 {
                        let m: Value = serde_json::from_slice(&pk.payload).unwrap_or(json!({}));
                        eprintln!("méta : {m}");
                        meta = Some(m);
                    } else {
                        bytes_ok += pk.payload.len();
                        file.write_all_at(&pk.payload, (pk.index as u64 - 1) * g.pcap as u64).unwrap();
                    }
                }
                Out::Dup => dup += 1,
                Out::Fail(e) => *fails.entry(format!("{e:?}")).or_default() += 1,
            }
        }
        if want_zoom && zbands.len() * 2 >= g.p {
            // Image pleine résolution en couleur (même conversion que l'image réduite).
            let mut rgb = vec![0u8; g.w * g.h * 3];
            let mut row = vec![0f32; g.w];
            let (mut cb, mut cr) = (vec![0f32; g.w / 2], vec![0f32; g.w / 2]);
            for y in 0..g.h {
                f.y_row(y, &mut row);
                let col = f.c_row(y, 0, &mut cb, &mut cr);
                for x in 0..g.w {
                    let (u, v) = if col { ((cb[x / 2] - 126.8) / 1.08, (cr[x / 2] - 126.8) / 1.08) } else { (0.0, 0.0) };
                    let o = 3 * (y * g.w + x);
                    rgb[o] = (row[x] + CR_R * v).clamp(0.0, 255.0) as u8;
                    rgb[o + 1] = (row[x] - CB_G * u - CR_G * v).clamp(0.0, 255.0) as u8;
                    rgb[o + 2] = (row[x] + CB_B * u).clamp(0.0, 255.0) as u8;
                }
            }
            let po = dec.po.as_ref();
            let mut v = view.lock().unwrap();
            v.zoom = json!({
                "w": g.w, "h": g.h, "r": g.r, "m": g.m, "pw": g.pw, "bands_n": g.p, "p0": g.prec, "kb": g.kb,
                "ly": g.ly, "lcb": g.lcb, "lcr": g.lcr, "ncw": g.ncw, "n": g.n, "k": g.k, "pcap": g.pcap,
                "lo": po.map(|o| o.lo), "hi": po.map(|o| o.hi),
                "elapsed": t_first.map(|t| t.elapsed().as_secs_f64()), "corrected": corr, "got": have.lock().unwrap().len(),
                "bands": zbands,
            });
            v.zoom_rgb = rgb;
            v.zoom_arm = false;
            eprintln!("démonstrateur : image figée ({} bandes détaillées)", v.zoom["bands"].as_array().map_or(0, |a| a.len()));
        }
        let total = meta.as_ref().and_then(|m| m["total"].as_u64()).map(|t| t as u32);
        if let Some(t) = total {
            if max_idx >= t || wrap {
                pass1 = true;
            }
        }
        if wrap {
            pass1 = true;
        }
        let complete = total.map(|t| have.lock().unwrap().len() as u32 == t + 1).unwrap_or(false);
        let now = Instant::now();
        // (pas dans les 0,3 s du début : l'émetteur peut encore hésiter sur ses premières images)
        if !pass1 && t_first.map(|t| now.duration_since(t) > Duration::from_millis(300)).unwrap_or(false)
            && stripes.iter().filter(|&&s| s == 2).count() * 4 >= g.p * 3
        {
            dup_frames.push_back(now);
        }
        while dup_frames.front().map(|t| now.duration_since(*t) > Duration::from_millis(2000)).unwrap_or(false) {
            dup_frames.pop_front();
        }
        if template.is_some() && !pass1 && !dup_frames.is_empty() && now.duration_since(last_phase) > Duration::from_millis(2000) {
            phase += 1;
            eprintln!("  images en double : décalage de phase n° {phase} demandé à l'émetteur");
            push_tx.send(mk_cmd(None, phase, &then)).unwrap();
            last_phase = now;
            dup_frames.clear();
        }
        fps_win.push_back(now);
        while fps_win.front().map(|t| now.duration_since(*t) > Duration::from_secs(2)).unwrap_or(false) {
            fps_win.pop_front();
        }
        // Tableau de bord.
        if now.duration_since(last_view) >= Duration::from_millis(100) || complete {
            // Image réduite de moitié, en couleur (une paire de pixels → un pixel : Y moyen,
            // Cb et Cr de la paire, BT.709 avec le gain et le décalage mesurés de la carte).
            let (fw, fh) = (g.w / 2, g.h / 2);
            let mut small = vec![0u8; fw * fh * 3];
            let mut row = vec![0f32; g.w];
            let (mut cb, mut cr) = (vec![0f32; fw], vec![0f32; fw]);
            for y in 0..fh {
                f.y_row(2 * y, &mut row);
                let col = f.c_row(2 * y, 0, &mut cb, &mut cr);
                for x in 0..fw {
                    let yy = (row[2 * x] + row[2 * x + 1]) / 2.0;
                    let (u, v) = if col { ((cb[x] - 126.8) / 1.08, (cr[x] - 126.8) / 1.08) } else { (0.0, 0.0) };
                    let o = 3 * (y * fw + x);
                    small[o] = (yy + CR_R * v).clamp(0.0, 255.0) as u8;
                    small[o + 1] = (yy - CB_G * u - CR_G * v).clamp(0.0, 255.0) as u8;
                    small[o + 2] = (yy + CB_B * u).clamp(0.0, 255.0) as u8;
                }
            }
            let got = have.lock().unwrap().len();
            let el = t_first.map(|t| now.duration_since(t).as_secs_f64());
            let rate = el.filter(|&e| e > 0.0).map(|e| bytes_ok as f64 / e / 1e6);
            let eta = match (total, rate, meta.as_ref()) {
                (Some(t), Some(r), Some(m)) if r > 0.0 => {
                    let left = (t as usize + 1).saturating_sub(got) as f64 * g.pcap as f64;
                    Some(left.min(m["size"].as_f64().unwrap_or(0.0)) / (r * 1e6))
                }
                _ => None,
            };
            let mut v = view.lock().unwrap();
            v.frame = small;
            v.fw = fw;
            v.fh = fh;
            v.stats = json!({
                "state": if complete { "terminé" } else if t_first.is_some() { "réception" } else { "en attente des données" },
                "name": meta.as_ref().map(|m| m["name"].clone()), "size": meta.as_ref().map(|m| m["size"].clone()),
                "total": total, "got": got, "ok": ok, "dup": dup, "fails": fails, "corrected": corr,
                "rate": rate, "elapsed": el, "eta": eta,
                "fps": fps_win.len() as f64 / 2.0,
                "noise": if noise.n > 0 { Some((noise.ss / noise.n as f64).sqrt()) } else { None },
                "ser": if noise.n > 0 { noise.err as f64 / noise.n as f64 } else { 0.0 },
                "noise_c": if noise.cn > 0 { Some((noise.css / noise.cn as f64).sqrt()) } else { None },
                "ser_c": if noise.cn > 0 { noise.cerr as f64 / noise.cn as f64 } else { 0.0 },
                "geo": geo_txt, "stripes": stripes, "stripe_px": g.r * g.c,
                "bits_pair": if g.pair { g.kb } else { 2 * g.b + g.bcb + g.bcr }, "img_bytes": g.p * g.pcap, "pcap": g.pcap,
            });
            if let Some(t) = total {
                if now.duration_since(last_map) >= Duration::from_millis(400) || complete {
                    let h = have.lock().unwrap();
                    v.map = (0..=t).map(|i| h.contains(&i) as u8).collect();
                    last_map = now;
                }
            }
            last_view = now;
        }
        if now.duration_since(last_print) >= Duration::from_secs(1) || complete {
            let dt = now.duration_since(last_print).as_secs_f64();
            let el = t_first.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
            let got = have.lock().unwrap().len();
            eprintln!(
                "{:6.1}s  {:4.1} i/s  paquets +{} (doublons {}, échecs {:?}, octets corrigés {})  reçus {}/{}  {:.2} Mo/s",
                now.duration_since(t0).as_secs_f64(),
                (frames - last_frames) as f64 / dt,
                ok - last_ok,
                dup,
                fails,
                corr,
                got,
                total.map(|t| (t + 1).to_string()).unwrap_or("?".into()),
                if el > 0.0 { bytes_ok as f64 / el / 1e6 } else { 0.0 }
            );
            last_print = now;
            last_frames = frames;
            last_ok = ok;
        }
        if complete {
            let m = meta.clone().unwrap();
            let size = m["size"].as_u64().unwrap();
            file.set_len(size).unwrap();
            file.sync_all().unwrap();
            let name = m["name"].as_str().unwrap_or("recu.bin").replace(['/', '\\'], "_");
            let dest = format!("{out_dir}/{name}");
            std::fs::rename(&part, &dest).unwrap();
            let el = t_first.unwrap().elapsed().as_secs_f64();
            let sha = std::process::Command::new("shasum").args(["-a", "256", &dest]).output().unwrap();
            let sha = String::from_utf8_lossy(&sha.stdout).split_whitespace().next().unwrap_or("").to_string();
            let good = sha == m["sha256"].as_str().unwrap_or("");
            if template.is_some() {
                push_tx.send(json!({"mode": "idle"})).unwrap();
            }
            let msg = format!(
                "{} : {} octets en {:.1} s = {:.2} Mo/s · SHA-256 {}",
                dest,
                size,
                el,
                size as f64 / el / 1e6,
                if good { "identique ✔" } else { "DIFFÉRENT ✘" }
            );
            println!("{msg}");
            if noise.n > 0 {
                eprintln!(
                    "bruit après égalisation : σ = {:.3} niveau, {} symboles faux sur {} ({:.0} ppm), par 16e de largeur : {:?}",
                    (noise.ss / noise.n as f64).sqrt(), noise.err, noise.n, noise.err as f64 / noise.n as f64 * 1e6, noise.err_x
                );
            }
            if noise.cn > 0 {
                eprintln!(
                    "chroma : σ = {:.3} niveau, {} décisions fausses sur {} ({:.0} ppm)",
                    (noise.css / noise.cn as f64).sqrt(), noise.cerr, noise.cn, noise.cerr as f64 / noise.cn as f64 * 1e6
                );
            }
            {
                let mut v = view.lock().unwrap();
                v.stats["result"] = json!(format!("{} — {:.1} Mo en {:.1} s = {:.2} Mo/s · SHA-256 {}", name, size as f64 / 1e6, el, size as f64 / el / 1e6, if good { "identique" } else { "DIFFÉRENT" }));
                v.stats["good"] = json!(good);
                v.stats["final"] = json!({"size": size, "secs": el, "rate": size as f64 / el / 1e6, "good": good});
            }
            std::thread::sleep(Duration::from_secs(get("linger", "2").parse().unwrap()));
            std::process::exit(if good { 0 } else { 1 });
        }
        // Premier passage : paquets déjà manqués (l'émetteur envoie dans l'ordre : tout ce qui
        // manque sous le plus grand index vu est perdu) → annoncés d'avance (« then »).
        if template.is_some() && !pass1 && now.duration_since(last_then) > Duration::from_millis(400) {
            if total.is_some() {
                let h = have.lock().unwrap();
                let missing: BTreeSet<u32> = (0..max_idx).filter(|i| !h.contains(i)).collect();
                drop(h);
                let r = ranges(&missing);
                if r != then {
                    then = r;
                    push_tx.send(mk_cmd(None, phase, &then)).unwrap();
                }
            }
            last_then = now;
        }
        // Paquets manquants → l'émetteur ne renvoie qu'eux.
        let stalled = now.duration_since(last_new) > Duration::from_secs(3) && total.is_some();
        if template.is_some() && (pass1 || stalled) && now.duration_since(last_push) > Duration::from_millis(1500) {
            if let Some(t) = total {
                let h = have.lock().unwrap();
                let missing: BTreeSet<u32> = (0..=t).filter(|i| !h.contains(i)).collect();
                drop(h);
                let need = ranges(&missing);
                // (déjà annoncés en « then » à la fin du premier passage : l'émetteur les a)
                if need != last_need && !(last_need.is_empty() && need == then && !stalled) {
                    push_tx.send(mk_cmd(Some(need.clone()), phase, &vec![])).unwrap();
                }
                last_need = need;
                last_push = now;
            }
        }
        if now.duration_since(t0) > Duration::from_secs(timeout as u64) {
            eprintln!("délai dépassé");
            if template.is_some() {
                push_tx.send(json!({"mode": "idle"})).unwrap();
                std::thread::sleep(Duration::from_secs(2));
            }
            std::process::exit(3);
        }
    }
}

#[allow(dead_code)]
fn _unused(_: File) {}
