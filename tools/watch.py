#!/usr/bin/env python3
"""Garde la carte ouverte et affiche chaque seconde l'état de l'image.
  watch.py <420v|yuvs> <i/s> <secondes> [--png fichier]"""
import sys, time
import numpy as np
from grab import open_stream, frames, write_png
mode, fps, dur = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
png = sys.argv[5] if len(sys.argv) > 5 and sys.argv[4] == '--png' else None
conn, proc = open_stream(mode, fps)
t0 = last = time.time(); n = 0
try:
    for info, y, cb, cr in frames(conn):
        n += 1
        t = time.time()
        if t - last >= 1:
            print(f"{t - t0:5.1f}s  {n} images  Y min {y.min()} max {y.max()} moy {y.mean():.1f}  perdues {info['dropped']}", flush=True)
            last = t; n = 0
            if png: write_png(png, y)
        if t - t0 > dur:
            break
finally:
    conn.close(); proc.wait(timeout=10)
