#!/usr/bin/env python3
"""Musique originale du film du démonstrateur, synthétisée (numpy seul) et calée sur ses instants.

    python3 tools/musique.py cues.json sortie.wav

cues.json (écrit par tools/film.js), en secondes de vidéo :
  keys      instants des lettres tapées de l'accroche (un clic de clavier chacune)
  line2     début de la 2e ligne ; hook_end : flash de fin d'accroche
  start     premier paquet reçu (le « drop ») ; final : fichier vérifié (impact, accord majeur)
  outro     carton de fin ; outro_lines : apparition de ses lignes ; end / total : fin
  spb       secondes par temps (sinon choisi ici) ; freeze, resume : arrêt sur image (zoom
            expliqué) ; zoom_steps, zoom_events : ses étapes et ce qui apparaît à l'écran

Structure : nappe et battement étouffé pendant l'accroche, montée jusqu'au flash ; roulement
de caisse claire jusqu'au premier paquet ; groove électro (128 BPM environ, la mineur) pendant
le transfert, le tempo étant choisi pour que l'instant « fichier vérifié » tombe pile sur une
mesure ; impact et passage en do majeur à la fin ; carton de fin en demi-temps. Pendant l'arrêt
sur image, le groove s'arrête net : nappe, pulsation sourde, tic-tac discret, une note par
étape et un petit son par élément qui apparaît, puis montée et reprise du groove.
"""
import json
import sys
import wave

import numpy as np

SR = 48000
rng = np.random.default_rng(7)
cues = json.load(open(sys.argv[1]))
T = cues['total']
N = int(T * SR) + SR
drums = np.zeros((2, N))   # bus non compressé par le kick
music = np.zeros((2, N))   # bus « pompé » par le kick (sidechain)
verb = np.zeros((2, N))    # envoi vers la réverbération


def tt(d):
    return np.arange(int(d * SR)) / SR


def place(bus, x, t, gain=1.0, pan=0.0, send=0.0):
    """Pose un son (mono ou stéréo) à l'instant t ; pan −1…1 à puissance constante."""
    i = int(round(t * SR))
    if i >= N or gain == 0:
        return
    x = np.atleast_2d(x)
    if x.shape[0] == 1:
        a = (pan + 1) * np.pi / 4
        x = np.vstack([x[0] * np.cos(a), x[0] * np.sin(a)]) * np.sqrt(2)
    j0 = max(0, -i)
    n = min(x.shape[1], N - i)
    if n <= j0:
        return
    bus[:, i + j0:i + n] += gain * x[:, j0:n]
    if send:
        verb[:, i + j0:i + n] += gain * send * x[:, j0:n]


def filt(x, lo=None, hi=None, order=2):
    """Filtre de Butterworth (module seulement, phase nulle) par FFT."""
    n = len(x)
    m = 1 << int(np.ceil(np.log2(n + 1024)))
    X = np.fft.rfft(x, m)
    f = np.fft.rfftfreq(m, 1 / SR) + 1e-9
    H = np.ones_like(f)
    if hi:
        H /= np.sqrt(1 + (f / hi) ** (2 * order))
    if lo:
        H /= np.sqrt(1 + (lo / f) ** (2 * order))
    return np.fft.irfft(X * H, m)[:n]


def lp_sweep(x, fc):
    """Passe-bas à 2 pôles dont la coupure varie (fc : un tableau, en Hz)."""
    a = 1 - np.exp(-2 * np.pi * np.asarray(fc) / SR)
    y = np.empty_like(x)
    s1 = s2 = 0.0
    for i in range(len(x)):
        s1 += a[i] * (x[i] - s1)
        s2 += a[i] * (s1 - s2)
        y[i] = s2
    return y


def noise(d):
    return rng.standard_normal(int(d * SR))


def hz(m):
    return 440 * 2 ** ((m - 69) / 12)


def saw(f, d, top=6000, decay=None):
    """Dent de scie additive (sans repliement) ; decay : amortissement plus rapide des aigus."""
    t = tt(d)
    K = max(1, int(top / f))
    k = np.arange(1, K + 1)[:, None]
    amp = 1 / k
    if decay is not None:
        amp = amp * np.exp(-t[None, :] * (decay[0] + decay[1] * k))
    return (amp * np.sin(2 * np.pi * f * k * t[None, :])).sum(0) * 0.6


# ---- instruments --------------------------------------------------------------------------
def kick(muffled=False):
    t = tt(0.45)
    f = 47 + 100 * np.exp(-t * 30)
    x = np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 7)
    x += 0.6 * filt(noise(0.45), lo=1500, hi=6000) * np.exp(-t * 500)
    x += 0.3 * np.sin(2 * np.pi * 180 * t) * np.exp(-t * 40)
    x = np.tanh(1.8 * x)
    return filt(x, hi=160) if muffled else x


def clap():
    t = tt(0.35)
    env = sum(np.where(t >= o, np.exp(-(t - o) * 260), 0) for o in (0, 0.011, 0.023))
    env += 0.6 * np.where(t >= 0.03, np.exp(-(t - 0.03) * 15), 0)
    return filt(noise(0.35), lo=900, hi=3800) * env + 0.25 * np.sin(2 * np.pi * 185 * t) * np.exp(-t * 35)


def snare(bright=1.0):
    t = tt(0.22)
    return (filt(noise(0.22), lo=1400, hi=7000 * bright) * np.exp(-t * 32)
            + 0.4 * np.sin(2 * np.pi * 205 * t) * np.exp(-t * 28))


def hat(open_=False):
    d = 0.3 if open_ else 0.05
    t = tt(d)
    return filt(noise(d), lo=7500, order=3) * np.exp(-t * (13 if open_ else 95))


def shaker():
    t = tt(0.06)
    return filt(noise(0.06), lo=4500, hi=11000) * np.minimum(1, t / 0.006) * np.exp(-t * 70)


def bass(m, d):
    f = hz(m)
    t = tt(d)
    x = saw(f, d, top=2600) + 0.35 * np.sin(2 * np.pi * f * t)
    env = np.minimum(1, t / 0.004) * (0.55 + 0.45 * np.exp(-t * 9)) * np.minimum(1, (d - t) / 0.02)
    return np.tanh(1.4 * x * env)


def pluck(m, d=0.28):
    x = saw(hz(m), d, top=9000, decay=(7, 0.55))
    t = tt(d)
    return x * np.minimum(1, t / 0.002) * np.minimum(1, (d - t) / 0.01)


def pad(ms, d, bright=1.0):
    """Nappe : trois voix désaccordées par note, attaque lente ; une voix de plus à droite."""
    t = tt(d)
    env = np.minimum(1, t / 0.45) * np.minimum(1, np.maximum(0, d - t) / 0.6)
    L = np.zeros(len(t))
    R = np.zeros(len(t))
    for m in ms:
        for c, side in ((-9, 0), (0, 2), (9, 1)):
            x = saw(hz(m) * 2 ** (c / 1200), d, top=4000 * bright)
            if side != 1:
                L += x
            if side != 0:
                R += x
    return np.vstack([L, R]) * env / len(ms)


def bell(m, d=1.6):
    t = tt(d)
    f = hz(m)
    x = sum(a * np.sin(2 * np.pi * f * p * t) * np.exp(-t * k)
            for p, a, k in ((1, 1, 2.5), (2.0, 0.5, 4), (2.76, 0.35, 6), (5.4, 0.2, 9)))
    return x * np.minimum(1, t / 0.002)


def key_click():
    t = tt(0.05)
    g = rng.uniform(0.75, 1.1)
    return g * (filt(noise(0.05), lo=1800, hi=6500) * np.exp(-t * 420)
                + 0.35 * np.sin(2 * np.pi * rng.uniform(130, 170) * t) * np.exp(-t * 90))


def blip(f):
    t = tt(0.18)
    return np.sin(2 * np.pi * f * t) * np.exp(-t * 28) * np.minimum(1, t / 0.002)


def riser(d):
    t = tt(d)
    u = t / d
    x = lp_sweep(noise(d), 250 * (40 ** u)) * u ** 2
    x += 0.25 * np.sin(2 * np.pi * np.cumsum(180 * 8 ** u) / SR) * u ** 3
    return x


def impact(big=True):
    d = 2.2 if big else 1.0
    t = tt(d)
    boom = np.sin(2 * np.pi * np.cumsum(45 + 60 * np.exp(-t * 9)) / SR) * np.exp(-t * (2.4 if big else 5))
    crash = filt(noise(d), lo=2500, hi=12000) * np.exp(-t * (2.6 if big else 6))
    return np.tanh(1.5 * boom) * 0.6 + crash * (0.6 if big else 0.35)


def swell(d=0.5):
    """Souffle inversé qui monte jusqu'à l'impact."""
    t = tt(d)
    return filt(noise(d), lo=2000, hi=9000) * (t / d) ** 3


# ---- harmonie et tempo ----------------------------------------------------------------------
start, final = cues['start'], cues['final']
D = final - start
if cues.get('spb'):   # choisi par film.js (l'arrêt sur image dure un nombre entier de temps)
    spb = cues['spb']
    nb = round(D / spb)
else:
    # Nombre de temps entre le premier paquet et la fin : multiple de 4 (une mesure pile), tempo 116–134.
    cands = [nb for nb in range(4, 200, 4) if 116 <= nb * 60 / D <= 134] or \
            [nb for nb in range(2, 200, 2) if 110 <= nb * 60 / D <= 140] or [max(2, round(D * 2))]
    nb = min(cands, key=lambda b: abs(b * 60 / D - 126))
    spb = D / nb
freeze, resume = cues.get('freeze'), cues.get('resume')


def in_zoom(t):
    return freeze is not None and freeze - 1e-6 <= t < resume - 1e-6
bpm = 60 / spb
beat = lambda k: start + k * spb  # noqa: E731

AM, F, C, G = (45, [57, 60, 64]), (41, [53, 57, 60]), (36, [55, 60, 64]), (43, [55, 59, 62])
PRE = [AM, F, C, G]          # pendant le transfert (la mineur)
POST = [C, F, G, C]          # après la vérification (do majeur)


def chord_at(t):
    if t < start:
        return AM
    if t < final:
        return PRE[int((t - start) / (4 * spb)) % 4]
    return POST[min(3, int((t - final) / (4 * spb)))]


# ---- accroche --------------------------------------------------------------------------------
hook_end, line2, outro, end = cues['hook_end'], cues['line2'], cues['outro'], cues['end']
place(music, pad([57, 60, 64, 69], hook_end + 0.3, bright=0.45), 0, 0.30, send=0.5)
for t in cues['keys']:
    place(drums, key_click(), t, 0.30, pan=rng.uniform(-0.25, 0.25), send=0.08)
k = int(np.floor((0.6 - start) / spb))
while beat(k) < hook_end - 0.2:
    if beat(k) > 0.5 and (beat(k) > line2 or k % 2 == 0):
        place(drums, kick(muffled=True), beat(k), 0.45)
    k += 1
place(drums, riser(hook_end - line2), line2, 0.32, send=0.2)
place(drums, impact(big=False), hook_end, 0.85, send=0.3)
place(drums, clap(), hook_end, 0.4, send=0.5)

# ---- avant le premier paquet : roulement ----------------------------------------------------
k = int(np.ceil((hook_end + 0.05 - start) / spb * 2)) / 2
while beat(k) < start - 1e-6:
    left = start - beat(k)
    step = 0.25 if left <= spb + 1e-6 else 0.5
    place(drums, snare(), beat(k), 0.10 + 0.25 * (1 - min(1, left / 1.6)), send=0.15)
    k += step
place(drums, riser(max(0.3, start - hook_end)), hook_end, 0.18)
place(music, pad([57, 60, 64], start - hook_end + 0.4, bright=0.6), hook_end, 0.22, send=0.4)

# ---- groove : du premier paquet à la fin ------------------------------------------------------
kicks = []
k = 0
groove_end = end - 0.7
while beat(k) < groove_end:
    t = beat(k)
    half = t >= outro           # carton de fin : demi-temps
    root, ch = chord_at(t + 1e-6)
    if in_zoom(t):
        # Arrêt sur image : nappe et basse tenues par mesure, pulsation sourde, tic-tac.
        if k % 4 == 0:
            place(music, pad([n + 12 for n in ch], 4 * spb + 0.4, bright=0.55), t, 0.24, send=0.55)
            place(music, filt(bass(root, 4 * spb * 0.95), hi=400), t, 0.16)
        if k % 2 == 0 and t < resume - 4 * spb:
            place(drums, kick(muffled=True), t, 0.42)
        place(drums, hat(), t + spb / 2, 0.07, pan=0.35)
        for s_ in (0.25, 0.75):
            place(drums, shaker(), t + s_ * spb, 0.035, pan=-0.3)
        k += 1
        continue
    if not half or k % 2 == 0:
        place(drums, kick(), t, 0.72)
        kicks.append(t)
    if k % 4 in (1, 3) and not half:
        place(drums, clap(), t, 0.55, pan=0.05, send=0.25)
    elif k % 4 == 2 and half:
        place(drums, clap(), t, 0.36, send=0.35)
    place(drums, hat(open_=(k % 4 == 3)), t + spb / 2, 0.26 if k % 4 == 3 else 0.22, pan=0.3)
    if not half:
        for s in (0.25, 0.75):
            place(drums, shaker(), t + s * spb, 0.12, pan=-0.35)
    # basse : croches, octave au contretemps
    for s, o in ((0, 0), (0.5, 12)):
        place(music, bass(root + o, spb / 2 * 0.9), t + s * spb, 0.22)
    # arpège : doubles croches sur deux octaves, écho ping-pong
    seq = [ch[0], ch[1], ch[2], ch[0] + 12, ch[2], ch[1] + 12, ch[0] + 12, ch[2] + 12]
    for i in range(4):
        m = seq[(k * 4 + i) % 8] + 12
        tn = t + i * spb / 4
        pan = -0.4 if i % 2 == 0 else 0.4
        g = 0.19 if not half else 0.15
        place(music, pluck(m), tn, g, pan=pan, send=0.3)
        for r in (1, 2):
            place(music, pluck(m), tn + r * 0.75 * spb, g * 0.35 ** r, pan=-pan, send=0.3)
    if k % 4 == 0:   # nappe : un accord par mesure
        place(music, pad([n + 12 for n in ch], 4 * spb + 0.3, bright=0.8), t, 0.2, send=0.45)
    k += 1

# Arrêt sur image : impact au gel de l'image, une note par étape, un petit son par élément
# affiché, puis roulement et montée jusqu'à la reprise du transfert.
if freeze is not None:
    place(drums, impact(big=False), freeze, 0.75, send=0.35)
    place(drums, clap(), freeze, 0.3, send=0.6)
    place(music, bell(81), freeze, 0.12, send=0.7)
    for i, t in enumerate(cues.get('zoom_steps', [])):
        place(music, bell(76 + (0, 3, 5, 7, 10, 12)[i % 6]), t, 0.11, send=0.6)
    for i, t in enumerate(cues.get('zoom_events', [])):
        place(music, blip(hz(88 + (0, 5, 7, 12)[i % 4])), t, 0.06, pan=(-0.25, 0.25)[i % 2], send=0.4)
    for i in range(16):
        place(drums, snare(), resume - 4 * spb + i * spb / 4, 0.05 + 0.2 * i / 15, send=0.15)
    place(drums, riser(4 * spb), resume - 4 * spb, 0.3, send=0.2)
    place(drums, impact(big=False), resume, 0.7, send=0.3)
    place(drums, clap(), resume, 0.35, send=0.4)

# Roulement juste avant la vérification, puis impact, carillon et passage en majeur.
for i in range(8):
    place(drums, snare(bright=1.2), final - spb * (1 - i / 8), 0.12 + 0.03 * i, send=0.2)
place(drums, swell(0.6), final - 0.6, 0.4)
place(drums, impact(big=True), final, 0.8, send=0.35)
for i, m in enumerate([72, 76, 79, 84]):
    place(music, bell(m + 12), final + i * spb / 4, 0.2, pan=(-0.3, 0.3)[i % 2], send=0.6)

# Fin d'écran : souffle, petit impact et un « blip » par ligne du carton.
place(drums, impact(big=False), outro, 0.7, send=0.3)
place(drums, kick(), outro, 0.7)
place(drums, clap(), outro, 0.35, send=0.5)
for i, t in enumerate(cues.get('outro_lines', [])):
    place(music, blip(hz(84 + (0, 4, 7, 12)[i % 4])), t, 0.10, send=0.5)
# Dernier accord tenu, qui s'éteint avec l'image.
place(music, pad([60, 64, 67, 72], end - groove_end + 0.8, bright=0.9), groove_end, 0.22, send=0.6)
place(drums, kick(), groove_end, 0.8)
place(music, bell(84), groove_end, 0.12, send=0.7)

# ---- mixage -----------------------------------------------------------------------------------
duck = np.ones(N)
for t in kicks:
    i = int(t * SR)
    n = min(int(0.35 * SR), N - i)
    duck[i:i + n] = np.minimum(duck[i:i + n], 1 - 0.6 * np.exp(-np.arange(n) / SR / 0.11))
ir_n = int(1.8 * SR)
ir_t = np.arange(ir_n) / SR
wet = np.zeros_like(verb)
for c in range(2):
    ir = filt(rng.standard_normal(ir_n), lo=300, hi=7000) * np.exp(-ir_t / 0.45)
    ir[:int(0.02 * SR)] = 0
    m = 1 << int(np.ceil(np.log2(N + ir_n)))
    wet[c] = np.fft.irfft(np.fft.rfft(verb[c], m) * np.fft.rfft(ir, m), m)[:N]
wet *= 0.25 / (np.abs(wet).max() + 1e-9) * np.abs(verb).max()
mix = drums + music * duck + wet
# Coupures (« stop-down ») juste avant le flash de fin d'accroche et le carton de fin : le
# silence fait ressortir l'impact qui tombe pile sur l'image.
gate = np.ones(N)
stops = [(hook_end, 0.28), (outro, 0.2)] + ([(freeze, 0.22), (resume, 0.12)] if freeze is not None else [])
for t, d in stops:
    i0, i1 = int((t - d) * SR), int(t * SR) - 1
    r = int(0.015 * SR)
    gate[i0:i0 + r] = np.minimum(gate[i0:i0 + r], np.linspace(1, 0, r))
    gate[i0 + r:i1] = 0
mix *= gate
mix = np.vstack([filt(mix[0], lo=28, order=3), filt(mix[1], lo=28, order=3)])
mix = mix[:, :int(T * SR)]
fade = int(0.35 * SR)
mix[:, -fade:] *= np.linspace(1, 0, fade) ** 2
mix = np.tanh(mix / np.abs(mix).max() * 1.6) / np.tanh(1.6) * 0.9
with wave.open(sys.argv[2], 'wb') as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(SR)
    w.writeframes((mix.T * 32767).astype('<i2').tobytes())
print(f'musique : {T:.1f} s, {bpm:.1f} BPM, {nb} temps du premier paquet à la vérification', file=sys.stderr)
