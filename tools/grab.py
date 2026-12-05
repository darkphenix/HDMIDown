#!/usr/bin/env python3
"""Capture de quelques images brutes de la carte (via HDMI Capture.app).

  grab.py <yuvs|420v> <i/s> <nb images> <sortie.npz> [--png apercu.png] [--skip N]

Enregistre Y (pleine résolution) et, selon le mode, Cb/Cr, plus les numéros
d'image et horodatages. Dépendances : numpy.
"""
import argparse, os, socket, struct, subprocess, sys, time, zlib
import numpy as np

APP = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "build", "HDMI Capture.app")
CARD = "UGREEN 25854"


def recv_exact(conn, n, buf=None):
    buf = buf if buf is not None else bytearray(n)
    mv, got = memoryview(buf), 0
    while got < n:
        k = conn.recv_into(mv[got:], n - got)
        if k == 0:
            raise EOFError
        got += k
    return buf


def open_stream(mode, fps, w=1920, h=1080, log="/tmp/hdmicap.log"):
    """Lance l'appli de capture et rend (connexion, processus open)."""
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(1)
    port = srv.getsockname()[1]
    proc = subprocess.Popen(["open", "-n", "-W", APP, "--stderr", log, "--stdout", log,
                             "--args", CARD, mode, str(w), str(h), str(fps), str(port)])
    srv.settimeout(15)
    conn, _ = srv.accept()
    srv.close()
    conn.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 16 << 20)
    conn.settimeout(10)
    return conn, proc


def frames(conn):
    """Itère sur (en-tête dict, Y, Cb, Cr) ; Cb/Cr à la résolution native du mode."""
    hdr = bytearray(64)
    body = None
    while True:
        recv_exact(conn, 64, hdr)
        magic, ver, fcc, w, h, npl, b0, r0, b1, r1, seq, dropped, pts = struct.unpack("<4sIIIIIIIIIQQd", hdr)
        assert magic == b"HDMF", magic
        size = b0 * r0 + (b1 * r1 if npl > 1 else 0)
        if body is None or len(body) != size:
            body = bytearray(size)
        recv_exact(conn, size, body)
        a = np.frombuffer(body, np.uint8)
        fourcc = struct.pack(">I", fcc).decode()
        info = dict(fourcc=fourcc, w=w, h=h, seq=seq, dropped=dropped, pts=pts, raw=(hdr, body))
        if fourcc == "yuvs":  # Y0 Cb Y1 Cr
            p = a.reshape(h, w * 2)
            yield info, p[:, 0::2], p[:, 1::4], p[:, 3::4]
        elif fourcc == "2vuy":  # Cb Y0 Cr Y1
            p = a.reshape(h, w * 2)
            yield info, p[:, 1::2], p[:, 0::4], p[:, 2::4]
        else:  # 420v / 420f : Y puis CbCr entrelacés à demi-résolution
            y = a[: b0 * r0].reshape(r0, b0)
            c = a[b0 * r0:].reshape(r1, b1)
            yield info, y, c[:, 0::2], c[:, 1::2]


def write_png(path, gray):
    h, w = gray.shape
    raw = b"".join(b"\x00" + gray[y].tobytes() for y in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("mode"); ap.add_argument("fps", type=int); ap.add_argument("n", type=int); ap.add_argument("out")
    ap.add_argument("--png"); ap.add_argument("--skip", type=int, default=5)
    a = ap.parse_args()
    conn, proc = open_stream(a.mode, a.fps)
    Ys, Cbs, Crs, infos = [], [], [], []
    t0 = time.time()
    try:
        for i, (info, y, cb, cr) in enumerate(frames(conn)):
            if i < a.skip:
                continue
            Ys.append(y.copy()); Cbs.append(cb.copy()); Crs.append(cr.copy()); infos.append(info)
            if len(Ys) >= a.n:
                break
    finally:
        conn.close()
        proc.wait(timeout=10)
    dt = time.time() - t0
    np.savez(a.out, Y=np.array(Ys), Cb=np.array(Cbs), Cr=np.array(Crs),
             seq=np.array([i["seq"] for i in infos]), dropped=np.array([i["dropped"] for i in infos]),
             pts=np.array([i["pts"] for i in infos]))
    print(f"{len(Ys)} images {infos[0]['fourcc']} {infos[0]['w']}x{infos[0]['h']} en {dt:.1f} s, "
          f"perdues {infos[-1]['dropped']}, seq {infos[0]['seq']}…{infos[-1]['seq']}")
    if a.png:
        write_png(a.png, Ys[0])


if __name__ == "__main__":
    main()
