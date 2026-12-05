#!/usr/bin/env python3
"""Analyse une capture de la mire fixe (sender/test.html, mode still).

  mires.py capture.npz [--seed 1]

Pour chaque bandeau : taux d'erreur de symbole avec des seuils optimaux
(milieu entre niveaux mesurés), écart-type du bruit par niveau, et pour le
bandeau RGB aléatoire la conversion RGB → Y mesurée (régression) et son résidu.
"""
import argparse
import numpy as np

W, H = 1920, 1080
BANDS = [('rgb', 1, 256), ('gray', 1, 2), ('gray', 1, 4), ('gray', 2, 2), ('gray', 2, 4),
         ('gray', 4, 4), ('gray', 4, 8), ('color', 4, 2), ('color', 8, 4)]


def fmix(i, seed):
    h = (i.astype(np.uint32) * np.uint32(0x9E3779B1) + np.uint32(seed)).astype(np.uint32)
    h ^= h >> np.uint32(16); h = (h * np.uint32(0x85EBCA6B)).astype(np.uint32)
    h ^= h >> np.uint32(13); h = (h * np.uint32(0xC2B2AE35)).astype(np.uint32)
    h ^= h >> np.uint32(16)
    return h


def expected(seed):
    """Image RGB attendue (H, W, 3), sans les compteurs."""
    img = np.zeros((H, W, 3), np.uint8)
    yy, xx = np.mgrid[0:120, 0:W]
    for b, (typ, c, L) in enumerate(BANDS):
        s = (seed * 16 + b) & 0xFFFFFFFF
        y0 = b * 120
        if typ == 'rgb':
            h = fmix(((yy + y0) * W + xx).ravel(), s).reshape(120, W)
            img[y0:y0 + 120, :, 0] = h & 255; img[y0:y0 + 120, :, 1] = (h >> 8) & 255; img[y0:y0 + 120, :, 2] = (h >> 16) & 255
        else:
            ci = (yy // c) * (W // c) + xx // c
            h = fmix(ci.ravel(), s).reshape(120, W)
            if typ == 'gray':
                v = np.round((h % L) * 255 / (L - 1)).astype(np.uint8)
                img[y0:y0 + 120] = v[..., None]
            else:
                for k in range(3):
                    img[y0:y0 + 120, :, k] = np.round((((h >> (8 * k)) & 255) % L) * 255 / (L - 1)).astype(np.uint8)
    return img


def symbols(seed, b):
    typ, c, L = BANDS[b]
    s = (seed * 16 + b) & 0xFFFFFFFF
    n = (120 // c) * (W // c)
    h = fmix(np.arange(n, dtype=np.uint32), s).reshape(120 // c, W // c)
    if typ == 'gray':
        return (h % L)[None]
    return np.stack([((h >> (8 * k)) & 255) % L for k in range(3)])


def decide(meas, sym, L):
    """Erreurs de décision avec seuils au milieu des moyennes mesurées par niveau."""
    means = np.array([meas[sym == l].mean() for l in range(L)])
    order = np.argsort(means)
    thr = (means[order][:-1] + means[order][1:]) / 2
    dec = order[np.searchsorted(thr, meas)]
    err = (dec != sym).mean()
    sd = np.array([meas[sym == l].std() for l in range(L)])
    return err, means, sd


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('npz'); ap.add_argument('--seed', type=int, default=1)
    a = ap.parse_args()
    d = np.load(a.npz)
    Y = d['Y'].astype(np.float32)
    Cb = d['Cb'].astype(np.float32); Cr = d['Cr'].astype(np.float32)
    n, h, w = Y.shape
    sub_x = W // Cb.shape[2]; sub_y = H // Cb.shape[1]
    print(f"{n} images, Y {w}x{h}, chroma /{sub_x}×/{sub_y}")
    print("bruit temporel (écart-type Y entre images) :", float(Y.std(axis=0).mean()) if n > 1 else '—')
    y = Y[0]
    rgb = expected(a.seed).astype(np.float32)

    # Alignement : décalage qui colle le mieux au bandeau RGB.
    best = None
    ref = rgb[8:112, 8:W - 8].astype(np.float64) @ np.array([0.2126, 0.7152, 0.0722])
    for dy in range(-3, 4):
        for dx in range(-3, 4):
            m = y[8 + dy:112 + dy, 8 + dx:W - 8 + dx]
            cc = np.corrcoef(m.ravel(), ref.ravel())[0, 1]
            if best is None or cc > best[0]:
                best = (cc, dx, dy)
    print(f"alignement : décalage ({best[1]}, {best[2]}) px, corrélation {best[0]:.4f}")

    # Conversion RGB → Y mesurée sur le bandeau RGB (pixel par pixel).
    band = slice(0, 120)
    X = np.c_[rgb[band].reshape(-1, 3).astype(np.float64), np.ones(120 * W)]
    coef, *_ = np.linalg.lstsq(X, y[band].ravel(), rcond=None)
    res = y[band].ravel() - X @ coef
    print(f"Y ≈ {coef[0]:.4f} R + {coef[1]:.4f} G + {coef[2]:.4f} B + {coef[3]:.2f} ; résidu σ = {res.std():.2f}"
          f" (BT.709 limité : 0.1826 0.6142 0.0620 +16 ; BT.601 limité : 0.2568 0.5041 0.0979 +16)")

    for b, (typ, c, L) in enumerate(BANDS[1:], start=1):
        y0 = b * 120
        sym = symbols(a.seed, b)
        # Valeur d'une case : moyenne de son intérieur (marge 1 px si c ≥ 4).
        m = 1 if c >= 4 else 0
        def cells(plane, sx=1, sy=1):
            p = plane[y0 // sy:(y0 + 120) // sy]
            cy, cx = max(c // sy, 1), max(c // sx, 1)
            p = p.reshape(p.shape[0] // cy, cy, p.shape[1] // cx, cx)
            mm = m if cy > 2 * m and cx > 2 * m else 0
            return p[:, mm:cy - mm, :, mm:cx - mm].mean(axis=(1, 3))
        if typ == 'gray':
            err, means, sd = decide(cells(y), sym[0], L)
            print(f"bandeau {b} gris case {c} {L} niv. : erreurs {err:.2e}  niveaux {np.round(means, 1)}  σ {np.round(sd, 2)}")
        else:
            # Couleur : on décide R, G, B à partir de (Y, Cb, Cr) par plus proche voisin des 2^(3·bits) moyennes.
            yc = cells(y)
            cbc = cells(Cb[0].astype(np.float32), sub_x, sub_y); crc = cells(Cr[0].astype(np.float32), sub_x, sub_y)
            if cbc.shape != yc.shape:
                print(f"bandeau {b} couleur case {c} : chroma trop sous-échantillonnée pour cette case"); continue
            code = sym[0] * L * L + sym[1] * L + sym[2]
            feats = np.stack([yc, cbc, crc], -1).reshape(-1, 3)
            code = code.ravel()
            cent = np.array([feats[code == k].mean(0) for k in range(L ** 3)])
            dist = ((feats[:, None, :] - cent[None]) ** 2).sum(-1)
            err = (dist.argmin(1) != code).mean()
            print(f"bandeau {b} couleur case {c} {L} niv./canal : erreurs {err:.2e}  "
                  f"σ Y/Cb/Cr {np.round([feats[code == k].std(0).mean() for k in range(1)][0], 2)}")


if __name__ == '__main__':
    main()
