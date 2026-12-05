#!/usr/bin/env python3
"""Garde la carte ouverte en permanence (sinon elle coupe son entrée HDMI et le
PC A perd l'écran) et fournit des images à la demande.

  keeper.py [--mode 420v --fps 60] [--w 1920 --h 1080] [--port 9100]

Commandes (une ligne sur 127.0.0.1:9100, réponse une ligne) :
  grab N chemin.npz [skip]   enregistre les N images suivantes
  png chemin.png             enregistre Y de l'image suivante
  mode yuvs|420v FPS [W H]   relance la capture dans un autre mode (1920×1080 par défaut)
  stats                      état courant
  quit

Flux : chaque client connecté au port+1 (9101) reçoit les images brutes au format
de hdmicap (en-tête HDMF de 64 octets + plans) ; un client trop lent perd des images.
"""
import argparse, queue, socket, threading, time
import numpy as np
from grab import open_stream, frames, write_png

lock = threading.Condition()
state = dict(frame=None, info=None, n=0, fps=0.0, mode=None, err=None)
want = None  # (n, liste) en cours de remplissage
subs = []    # clients du flux : (socket, file d'attente)


def stream_server(port):
    srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(('127.0.0.1', port)); srv.listen(4)
    while True:
        c, _ = srv.accept()
        c.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 16 << 20)
        q = queue.Queue(maxsize=6)
        sub = [c, q, 0]
        def pump(sub=sub):
            try:
                while True:
                    sub[0].sendall(sub[1].get())
            except Exception:
                pass
            finally:
                with lock:
                    if sub in subs: subs.remove(sub)
                sub[0].close()
        with lock:
            subs.append(sub)
        threading.Thread(target=pump, daemon=True).start()


def capture_loop(mode, fps, stop, w=1920, h=1080):
    global want
    try:
        conn, proc = open_stream(mode, fps, w, h)
    except Exception as e:
        state['err'] = f"capture impossible : {e}"; return
    state['mode'] = f"{mode} {fps} {w}x{h}"; state['err'] = None
    t0, k = time.time(), 0
    try:
        for info, y, cb, cr in frames(conn):
            if stop.is_set():
                break
            k += 1
            t = time.time()
            if subs:
                raw = b''.join(info['raw'])
                for sub in list(subs):
                    try:
                        sub[1].put_nowait(raw)
                    except queue.Full:
                        sub[2] += 1
            with lock:
                state['frame'] = (y, cb, cr); state['info'] = info; state['n'] += 1
                if t - t0 >= 1:
                    state['fps'] = k / (t - t0); t0, k = t, 0
                if want is not None:
                    if want[2] > 0:
                        want[2] -= 1
                    else:
                        want[1].append((info, y.copy(), cb.copy(), cr.copy()))
                lock.notify_all()
    except Exception as e:
        state['err'] = f"capture arrêtée : {e}"
    finally:
        conn.close()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass


def main():
    global want
    ap = argparse.ArgumentParser()
    ap.add_argument('--mode', default='420v'); ap.add_argument('--fps', type=int, default=60)
    ap.add_argument('--w', type=int, default=1920); ap.add_argument('--h', type=int, default=1080)
    ap.add_argument('--port', type=int, default=9100)
    a = ap.parse_args()
    stop = threading.Event()
    th = threading.Thread(target=capture_loop, args=(a.mode, a.fps, stop, a.w, a.h), daemon=True); th.start()
    threading.Thread(target=stream_server, args=(a.port + 1,), daemon=True).start()
    srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(('127.0.0.1', a.port)); srv.listen(4)
    print(f"keeper prêt sur {a.port}", flush=True)
    while True:
        c, _ = srv.accept()
        f = c.makefile('rw')
        line = f.readline().split()
        reply = 'commande inconnue'
        try:
            if not line:
                pass
            elif line[0] == 'grab':
                n, path = int(line[1]), line[2]
                skip = int(line[3]) if len(line) > 3 else 0
                with lock:
                    want = [n, [], skip]
                    ok = lock.wait_for(lambda: len(want[1]) >= n, timeout=60 + n)
                    got, want = want[1], None
                infos = [g[0] for g in got]
                np.savez(path, Y=np.array([g[1] for g in got]), Cb=np.array([g[2] for g in got]),
                         Cr=np.array([g[3] for g in got]), seq=np.array([i['seq'] for i in infos]),
                         dropped=np.array([i['dropped'] for i in infos]), pts=np.array([i['pts'] for i in infos]))
                reply = f"ok {len(got)} images {infos[0]['fourcc'] if infos else '?'}" + ('' if ok else ' (délai dépassé)')
            elif line[0] == 'png':
                with lock:
                    n0 = state['n']; lock.wait_for(lambda: state['n'] > n0, timeout=5)
                    y = state['frame'][0].copy()
                write_png(line[1], y); reply = 'ok'
            elif line[0] == 'mode':
                stop.set(); th.join(timeout=15)
                stop = threading.Event()
                wh = (int(line[3]), int(line[4])) if len(line) > 4 else (1920, 1080)
                th = threading.Thread(target=capture_loop, args=(line[1], int(line[2]), stop) + wh, daemon=True); th.start()
                time.sleep(3); reply = f"ok {state['mode']} {state['err'] or ''}"
            elif line[0] == 'stats':
                y = state['frame'][0] if state['frame'] else None
                reply = (f"mode {state['mode']} {state['fps']:.1f} i/s, images {state['n']}, "
                         f"perdues {state['info']['dropped'] if state['info'] else '?'}, "
                         f"Y moy {y.mean():.1f} " if y is not None else '') + f"flux {[s[2] for s in subs]} " + (state['err'] or '')
            elif line[0] == 'quit':
                f.write('ok\n'); f.flush(); c.close(); stop.set(); th.join(timeout=10); return
        except Exception as e:
            reply = f"erreur : {e}"
        f.write(reply + '\n'); f.flush(); c.close()


if __name__ == '__main__':
    main()
