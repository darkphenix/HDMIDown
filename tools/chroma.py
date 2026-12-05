#!/usr/bin/env python3
"""Analyse une capture yuvs de la mire couleur (sender/chroma.html).

  chroma.py capture.npz [--seed 1]

Mesure : bruit temporel Y/Cb/Cr, matrice RGB → Y/Cb/Cr et filtre horizontal
(régression sur les pixels voisins), fuite de la chroma dans Y, et pour chaque
bandeau « chroma par bloc » la réponse et le résidu une fois l'ISI modélisée.
"""
import argparse
import numpy as np

W, H = 1920, 1080
BANDS = [('rgb',), ('c', 128, 2, 48), ('c', 128, 4, 48), ('c', 'r', 2, 32), ('c', 128, 2, 64),
         ('c', 128, 1, 48), ('gray',), ('c', 64, 2, 32), ('c', 192, 2, 32)]


def fmix(i, seed):
    h = (i.astype(np.uint32) * np.uint32(0x9E3779B1) + np.uint32(seed)).astype(np.uint32)
    h ^= h >> np.uint32(16); h = (h * np.uint32(0x85EBCA6B)).astype(np.uint32)
    h ^= h >> np.uint32(13); h = (h * np.uint32(0xC2B2AE35)).astype(np.uint32)
    h ^= h >> np.uint32(16)
    return h


def jround(v):
    return np.floor(v + 0.5)


def band(seed, b):
    """(RGB float (120, W, 3), cb, cr, Y visés par pixel ou None)."""
    typ = BANDS[b][0]
    s = (seed * 16 + b) & 0xFFFFFFFF
    yy, xx = np.mgrid[0:120, 0:W]
    h = fmix((yy * W + xx).ravel(), s).reshape(120, W).astype(np.int64)
    if typ == 'rgb':
        rgb = np.stack([32 + (h & 255) % 192, 32 + ((h >> 8) & 255) % 192, 32 + ((h >> 16) & 255) % 192], -1)
        return rgb.astype(float), None, None, None
    if typ == 'gray':
        v = 32 + (h & 255) % 192
        return np.stack([v, v, v], -1).astype(float), None, None, None
    _, Y0, bw, A = BANDS[b]
    hc = fmix((yy * (W // bw) + xx // bw).ravel(), (s ^ 0x5BD1E995) & 0xFFFFFFFF).reshape(120, W).astype(np.int64)
    cb = (hc & 255) % (2 * A + 1) - A
    cr = ((hc >> 8) & 255) % (2 * A + 1) - A
    Y = 64 + h % 129 if Y0 == 'r' else np.full((120, W), Y0)
    rgb = np.stack([Y + 1.5748 * cr, Y - 0.1873 * cb - 0.4681 * cr, Y + 1.8556 * cb], -1)
    return np.clip(jround(rgb), 0, 255), cb.astype(float), cr.astype(float), Y.astype(float)


def lstsq(X, y):
    X1 = np.c_[X, np.ones(len(X))]
    coef, *_ = np.linalg.lstsq(X1, y, rcond=None)
    return coef, y - X1 @ coef


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('npz'); ap.add_argument('--seed', type=int, default=1)
    a = ap.parse_args()
    z = np.load(a.npz)
    Yf, Cbf, Crf = (z[k].astype(float) for k in ('Y', 'Cb', 'Cr'))
    print(f"{len(Yf)} images ; bruit temporel σ  Y {Yf.std(0).mean():.3f}  Cb {Cbf.std(0).mean():.3f}  Cr {Crf.std(0).mean():.3f}")
    Ym, Cbm, Crm = Yf.mean(0), Cbf.mean(0), Crf.mean(0)
    rows = slice(4, 116)  # on évite les bords de bandeau (filtres verticaux éventuels)
    T = 7  # prises horizontales : pixels 2k-T+1 … 2k+T

    # 1) Régressions sur les bandeaux à excitation par pixel : RGB aléatoire, chroma par pixel, gris.
    for b in (0, 5, 6):
        rgb, *_ = band(a.seed, b)
        rgb = rgb[rows]
        y0 = b * 120
        Yb, Cbb, Crb = Ym[y0:y0 + 120][rows], Cbm[y0:y0 + 120][rows], Crm[y0:y0 + 120][rows]
        pad = np.pad(rgb, ((0, 0), (T, T), (0, 0)), mode='edge')
        # Y : prises x-3 … x+3
        ks = range(-3, 4)
        X = np.concatenate([pad[:, T + k:T + k + W] for k in ks], -1)[:, 8:-8].reshape(-1, 3 * len(ks))
        cy, ry = lstsq(X, Yb[:, 8:-8].ravel())
        print(f"\nbandeau {b} {BANDS[b][0]} — Y : résidu σ {ry.std():.3f}, somme R,G,B {np.round(cy[:-1].reshape(-1, 3).sum(0), 4)} "
              f"+{cy[-1]:.2f} ; profil (R+G+B par prise) {np.round(cy[:-1].reshape(-1, 3).sum(1), 3)}")
        # Cb/Cr : échantillon k aligné sur le pixel 2k, prises 2k-T+1 … 2k+T
        ks = range(-T + 1, T + 1)
        X = np.concatenate([pad[:, T + k:T + k + W:2] for k in ks], -1)[:, 4:-4].reshape(-1, 3 * len(ks))
        for name, C in (('Cb', Cbb), ('Cr', Crb)):
            cc, rc = lstsq(X, C[:, 4:-4].ravel())
            w = cc[:-1].reshape(-1, 3)
            print(f"  {name} : résidu σ {rc.std():.3f}, somme R,G,B {np.round(w.sum(0), 4)} +{cc[-1]:.2f}")
            main_ch = 2 if name == 'Cb' else 0
            print(f"       profil ({'B' if name == 'Cb' else 'R'}) prises {ks.start}…{ks.stop - 1} : {np.round(w[:, main_ch], 3)}")
        if b == 0:
            M = np.array([cy[:-1].reshape(-1, 3).sum(0)])

    # 2) Bandeaux à chroma par bloc : réponse par échantillon de chroma.
    print()
    for b in (1, 2, 3, 4, 7, 8):
        rgb, cb, cr, Yt = band(a.seed, b)
        _, Y0, bw, A = BANDS[b]
        y0 = b * 120
        Yb, Cbb, Crb = Ym[y0:y0 + 120][rows], Cbm[y0:y0 + 120][rows], Crm[y0:y0 + 120][rows]
        cb, cr, Yt = cb[rows], cr[rows], Yt[rows]
        # Fuite dans Y : Y mesuré contre Y visé (filtre de netteté compris) puis contre la chroma.
        Xy = np.stack([Yt[:, 7:-9], Yt[:, 8:-8], Yt[:, 9:-7]], -1).reshape(-1, 3)
        cy, ry = lstsq(Xy, Yb[:, 8:-8].ravel())
        Xl = np.stack([cb[:, 8:-8], cr[:, 8:-8]], -1).reshape(-1, 2)
        cl, rl = lstsq(Xl, ry)
        print(f"bandeau {b} (Y {Y0}, bloc {bw} px, ±{A}) : Y résidu σ {ry.std():.3f} ; fuite Cb,Cr → Y {np.round(cl[:2], 4)} → σ {rl.std():.3f}")
        # Chroma : échantillon k (pixel 2k), modèle linéaire sur cb des pixels 2k-3 … 2k+4.
        ks = range(-3, 5)
        for name, C, c, other in (('Cb', Cbb, cb, cr), ('Cr', Crb, cr, cb)):
            padc = np.pad(c, ((0, 0), (4, 4)), mode='edge'); pado = np.pad(other, ((0, 0), (4, 4)), mode='edge')
            X = np.stack([padc[:, 4 + k:4 + k + W:2] for k in ks] + [pado[:, 4:4 + W:2]], -1)[:, 4:-4].reshape(-1, len(ks) + 1)
            cc, rc = lstsq(X, C[:, 4:-4].ravel())
            g = cc[:len(ks)].sum()
            print(f"   {name} : gain {g:.3f}, prises {np.round(cc[:len(ks)] / g, 3)}, croisé {cc[len(ks)]:.3f}, +{cc[-1]:.1f} ; "
                  f"résidu σ {rc.std():.3f} = {rc.std() / g:.3f} en unités d'entrée ; max |r| {np.abs(rc).max():.1f}")


if __name__ == '__main__':
    main()
