#!/usr/bin/env python3
"""Test du canal audio HDMI (sender/audio.html joue la suite connue sur le PC A).

  audio.py [--secondes 10] [--brut capture.f32]

Capture l'entrée audio de la carte (ffmpeg, float32 stéréo 48 kHz), retrouve la
suite pseudo-aléatoire émise, et mesure : échantillons identiques au bit près,
gain/décalage sinon, trames perdues ou dupliquées (dérive d'horloge HDMI ↔ USB).
"""
import argparse, subprocess
import numpy as np

N = 48000  # trames stéréo par tour de boucle


def reference():
    out = np.empty(2 * N, np.int64)
    x = 12345
    for i in range(2 * N):
        x = (x * 1103515245 + 12345) & 0x7FFFFFFF
        out[i] = ((x >> 15) & 0xFFFF) - 32768
    return out.reshape(N, 2)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--secondes', type=float, default=10)
    ap.add_argument('--brut', default='/tmp/hdmidown-audio.f32')
    ap.add_argument('--carte', default='UGREEN 25854')
    a = ap.parse_args()
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-f', 'avfoundation', '-i', f':{a.carte}',
                    '-t', str(a.secondes), '-f', 'f32le', '-c:a', 'pcm_f32le', a.brut], check=True)
    c = np.fromfile(a.brut, np.float32).reshape(-1, 2).astype(np.float64)
    print(f"{len(c)} trames capturées ({len(c) / 48000:.2f} s), crête {np.abs(c).max():.4f}, non nulles {(c != 0).any(1).mean():.1%}")
    ref = reference()
    v = np.round(c * 32768).astype(np.int64)
    frac = np.abs(c * 32768 - v).max()
    print(f"écart à la grille 16 bits : max {frac:.2e} (0 = échantillons 16 bits exacts)")
    # Alignement : 3 trames consécutives → position dans la boucle.
    key = {}
    for i in range(N):
        key.setdefault(tuple(ref[[i, (i + 1) % N, (i + 2) % N]].ravel()), i)
    pos, exact, slips, lost, i = None, 0, [], 0, 0
    while i < len(v) - 2:
        if pos is None:
            k = key.get(tuple(v[i:i + 3].ravel()))
            if k is None:
                lost += 1; i += 1; continue
            if slips or exact:
                slips.append((i, k))
            pos = k
        if (v[i] == ref[pos % N]).all():
            exact += 1; pos += 1; i += 1
        else:
            pos = None
    n = len(v) - 2
    print(f"trames identiques au bit près : {exact}/{n} ({exact / max(1, n):.4%}) ; non retrouvées {lost} ; recalages {len(slips)}")
    if slips[:5]:
        print('  premiers recalages (trame capturée, position dans la boucle) :', slips[:5])
    if exact < n * 0.99 and lost < n:
        # Gain et décalage par corrélation avec la référence au meilleur décalage.
        seg = c[:N, 0]
        best = max(range(0, N, 1), key=lambda o: abs(np.dot(seg[:4800], ref[(np.arange(4800) + o) % N, 0])))
        r = ref[(np.arange(N) + best) % N, 0] / 32768
        A = np.c_[r, np.ones(N)]
        coef, *_ = np.linalg.lstsq(A, seg, rcond=None)
        print(f"modèle linéaire (canal G, décalage {best}) : gain {coef[0]:.5f}, décalage {coef[1]:.2e}, "
              f"résidu σ {np.std(seg - A @ coef) * 32768:.2f} pas de 16 bits")


if __name__ == '__main__':
    main()
