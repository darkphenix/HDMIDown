// hdmicap : capture brute de la carte d'acquisition, envoyée image par image
// sur une socket TCP locale (le décodeur écoute).
//
// Pourquoi une appli à part (HDMI Capture.app) : un programme lancé depuis un
// outil en ligne de commande dépend d'un paquet sans « raison d'usage Caméra »,
// et macOS lui refuse alors la caméra sans rien demander. Lancée par `open`, cette appli est
// responsable d'elle-même et macOS lui demande l'autorisation une fois.
// Elle ne change pas d'une expérience à l'autre (un nouveau binaire redemande
// l'autorisation) : tout le décodage est ailleurs.
//
//   hdmicap --modes <carte>
//   hdmicap <carte> <yuvs|420v> <largeur> <hauteur> <i/s> <port TCP>
//
// Trame (petit-boutiste), 64 octets d'en-tête puis les plans sans remplissage :
//   "HDMF", version, fourcc, largeur, hauteur, nb plans,
//   octets/ligne plan 0, lignes plan 0, octets/ligne plan 1, lignes plan 1,
//   n° d'image (u64), images perdues par AVFoundation (u64), horodatage (f64), 0…

import AVFoundation
import CoreMedia
import Foundation

signal(SIGPIPE, SIG_IGN)
setvbuf(stdout, nil, _IOLBF, 0)

func log(_ s: String) { FileHandle.standardError.write("hdmicap : \(s)\n".data(using: .utf8)!) }
func fail(_ s: String) -> Never { log(s); exit(1) }

func fourcc(_ v: FourCharCode) -> String {
    String(bytes: [24, 16, 8, 0].map { UInt8((v >> $0) & 0xff) }, encoding: .ascii) ?? "?"
}
func fourccValue(_ s: String) -> FourCharCode {
    s.utf8.reduce(0) { ($0 << 8) | FourCharCode($1) }
}

func findDevice(_ name: String) -> AVCaptureDevice {
    var types: [AVCaptureDevice.DeviceType] = [.builtInWideAngleCamera]
    if #available(macOS 14.0, *) { types.append(.external) } else { types.append(.externalUnknown) }
    let devices = AVCaptureDevice.DiscoverySession(deviceTypes: types, mediaType: .video, position: .unspecified).devices
    if let d = devices.first(where: { $0.localizedName == name })
        ?? devices.first(where: { $0.localizedName.lowercased().contains(name.lowercased()) }) { return d }
    fail("carte « \(name) » introuvable (présentes : \(devices.map { $0.localizedName }.joined(separator: ", ")))")
}

func authorize() {
    switch AVCaptureDevice.authorizationStatus(for: .video) {
    case .authorized: return
    case .notDetermined:
        let sem = DispatchSemaphore(value: 0)
        var ok = false
        AVCaptureDevice.requestAccess(for: .video) { ok = $0; sem.signal() }
        sem.wait()
        if !ok { fail("accès Caméra refusé") }
    default:
        fail("accès Caméra refusé (Réglages Système › Confidentialité et sécurité › Caméra › HDMI Capture)")
    }
}

let args = CommandLine.arguments
authorize()

if args.count == 3 && args[1] == "--modes" {
    let d = findDevice(args[2])
    for f in d.formats {
        let dim = CMVideoFormatDescriptionGetDimensions(f.formatDescription)
        let rates = f.videoSupportedFrameRateRanges.map { String(format: "%.2f", $0.maxFrameRate) }.joined(separator: ",")
        print("\(fourcc(CMFormatDescriptionGetMediaSubType(f.formatDescription))) \(dim.width)x\(dim.height) @ \(rates)")
    }
    exit(0)
}
if args.count == 2 && args[1] == "--auth" {
    print("autorisé")
    exit(0)
}

guard args.count == 7, let width = Int32(args[3]), let height = Int32(args[4]),
      let fps = Double(args[5]), let port = UInt16(args[6]) else {
    fail("usage : hdmicap <carte> <yuvs|420v> <largeur> <hauteur> <i/s> <port>")
}
let wantFourcc = fourccValue(args[2])

// --- socket vers le décodeur
let sock = socket(AF_INET, SOCK_STREAM, 0)
var addr = sockaddr_in()
addr.sin_family = sa_family_t(AF_INET)
addr.sin_port = port.bigEndian
addr.sin_addr.s_addr = inet_addr("127.0.0.1")
let rc = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(sock, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) } }
if rc != 0 { fail("connexion au décodeur 127.0.0.1:\(port) impossible") }
var big: Int32 = 8 << 20
setsockopt(sock, SOL_SOCKET, SO_SNDBUF, &big, socklen_t(MemoryLayout<Int32>.size))

func sendAll(_ p: UnsafeRawPointer, _ n: Int) {
    var off = 0
    while off < n {
        let w = write(sock, p + off, n - off)
        if w <= 0 { log("décodeur parti, arrêt"); exit(0) }
        off += w
    }
}

final class Sink: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    var seq: UInt64 = 0
    var dropped: UInt64 = 0
    var scratch = [UInt8]()

    func captureOutput(_ output: AVCaptureOutput, didDrop sample: CMSampleBuffer, from connection: AVCaptureConnection) {
        dropped += 1
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer, from connection: AVCaptureConnection) {
        guard let pb = CMSampleBufferGetImageBuffer(sample) else { return }
        seq += 1
        CVPixelBufferLockBaseAddress(pb, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pb, .readOnly) }
        let w = CVPixelBufferGetWidth(pb), h = CVPixelBufferGetHeight(pb)
        let planar = CVPixelBufferIsPlanar(pb)
        let nplanes = planar ? CVPixelBufferGetPlaneCount(pb) : 1
        var rows = [(UnsafeRawPointer, Int, Int, Int)]() // base, stride, octets utiles/ligne, lignes
        for i in 0..<nplanes {
            if planar {
                let base = CVPixelBufferGetBaseAddressOfPlane(pb, i)!
                let stride = CVPixelBufferGetBytesPerRowOfPlane(pb, i)
                let pw = CVPixelBufferGetWidthOfPlane(pb, i), ph = CVPixelBufferGetHeightOfPlane(pb, i)
                rows.append((UnsafeRawPointer(base), stride, pw * (i == 0 ? 1 : 2), ph))
            } else {
                let base = CVPixelBufferGetBaseAddress(pb)!
                rows.append((UnsafeRawPointer(base), CVPixelBufferGetBytesPerRow(pb), w * 2, h))
            }
        }
        var hdr = [UInt8](repeating: 0, count: 64)
        func put32(_ o: Int, _ v: UInt32) { for k in 0..<4 { hdr[o + k] = UInt8((v >> (8 * UInt32(k))) & 0xff) } }
        func put64(_ o: Int, _ v: UInt64) { for k in 0..<8 { hdr[o + k] = UInt8((v >> (8 * UInt64(k))) & 0xff) } }
        hdr[0] = 0x48; hdr[1] = 0x44; hdr[2] = 0x4D; hdr[3] = 0x46 // "HDMF"
        put32(4, 1)
        put32(8, CVPixelBufferGetPixelFormatType(pb))
        put32(12, UInt32(w)); put32(16, UInt32(h)); put32(20, UInt32(nplanes))
        for (i, r) in rows.prefix(2).enumerated() { put32(24 + 8 * i, UInt32(r.2)); put32(28 + 8 * i, UInt32(r.3)) }
        put64(40, seq); put64(48, dropped)
        put64(56, CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sample)).bitPattern)
        // Une seule écriture par image : en-tête + plans recopiés sans remplissage.
        let total = 64 + rows.reduce(0) { $0 + $1.2 * $1.3 }
        if scratch.count != total { scratch = [UInt8](repeating: 0, count: total) }
        scratch.withUnsafeMutableBytes { dst in
            hdr.withUnsafeBytes { dst.baseAddress!.copyMemory(from: $0.baseAddress!, byteCount: 64) }
            var off = 64
            for r in rows {
                if r.1 == r.2 {
                    (dst.baseAddress! + off).copyMemory(from: r.0, byteCount: r.2 * r.3)
                    off += r.2 * r.3
                } else {
                    for y in 0..<r.3 {
                        (dst.baseAddress! + off).copyMemory(from: r.0 + y * r.1, byteCount: r.2)
                        off += r.2
                    }
                }
            }
            sendAll(dst.baseAddress!, total)
        }
    }
}

let device = findDevice(args[1])
var chosen: (AVCaptureDevice.Format, AVFrameRateRange)?
for f in device.formats {
    let dim = CMVideoFormatDescriptionGetDimensions(f.formatDescription)
    guard dim.width == width, dim.height == height,
          CMFormatDescriptionGetMediaSubType(f.formatDescription) == wantFourcc,
          let r = f.videoSupportedFrameRateRanges.first(where: { abs($0.maxFrameRate - fps) < 0.5 }) else { continue }
    chosen = (f, r)
}
guard let (format, range) = chosen else { fail("mode \(args[2]) \(width)x\(height) à \(fps) i/s absent (voir --modes)") }

let session = AVCaptureSession()
session.beginConfiguration()
guard let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input) else { fail("carte impossible à ouvrir") }
session.addInput(input)
let output = AVCaptureVideoDataOutput()
output.alwaysDiscardsLateVideoFrames = false
output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: wantFourcc]
let sink = Sink()
output.setSampleBufferDelegate(sink, queue: DispatchQueue(label: "hdmicap"))
guard session.canAddOutput(output) else { fail("sortie vidéo impossible") }
session.addOutput(output)
session.commitConfiguration()
do { try device.lockForConfiguration() } catch { fail("carte impossible à configurer") }
device.activeFormat = format
device.activeVideoMinFrameDuration = range.minFrameDuration
device.activeVideoMaxFrameDuration = range.minFrameDuration
for name in [AVCaptureSession.runtimeErrorNotification, AVCaptureDevice.wasDisconnectedNotification] {
    NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { n in fail("capture interrompue (\(n.name.rawValue))") }
}
session.startRunning()
device.unlockForConfiguration()
log("mode \(args[2]) \(width)x\(height) à \(String(format: "%.2f", range.maxFrameRate)) i/s → 127.0.0.1:\(port)")
dispatchMain()
