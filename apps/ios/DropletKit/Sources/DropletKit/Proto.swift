// The Droplet's offload protocol as the phone speaks it over Bluetooth:
// droplet-device docs/BLE.md and firmware/droplet/include/offload_proto.h.
// All integers are little-endian.
import Foundation

/// The GATT service of docs/BLE.md.
public enum DropletUUID {
    public static let service = "49340001-06F3-487D-88B0-D09F8783301E"
    public static let request = "49340002-06F3-487D-88B0-D09F8783301E"
    public static let response = "49340003-06F3-487D-88B0-D09F8783301E"
    public static let event = "49340004-06F3-487D-88B0-D09F8783301E"
}

/// The commands the phone sends. DELETE (4) is deliberately not here: the
/// app has no way to ask a Droplet to delete a clip.
public enum Command: UInt8, Sendable {
    case hello = 1
    case list = 2
    case read = 3
    case setTime = 5
    case status = 6
    case readChannel = 12
}

/// Status codes the device answers with (negative errno values of its C library).
public enum DeviceStatusCode {
    public static let ok: Int32 = 0
    public static let noSuchClip: Int32 = -2
    public static let invalid: Int32 = -22
    public static let notSupported: Int32 = -134
}

public enum Wire {
    public static let requestLength = 24
    public static let headerLength = 16
    public static let trailerLength = 12
    public static let requestMagic: UInt32 = 0x3151_5244  // "DRQ1"
    public static let responseMagic: UInt32 = 0x3153_5244  // "DRS1"
    public static let maxChunk = 65_536
    /// What the phone asks for at a time: a dropped link costs at most this.
    public static let piece = 16_384
}

extension Data {
    func u16(_ at: Int) -> UInt16 {
        let i = startIndex + at
        return UInt16(self[i]) | UInt16(self[i + 1]) << 8
    }

    func u32(_ at: Int) -> UInt32 {
        let i = startIndex + at
        return UInt32(self[i]) | UInt32(self[i + 1]) << 8 | UInt32(self[i + 2]) << 16
            | UInt32(self[i + 3]) << 24
    }

    func u64(_ at: Int) -> UInt64 {
        UInt64(u32(at)) | UInt64(u32(at + 4)) << 32
    }

    /// The same bytes counted from 0 (a slice keeps its parent's indices).
    var rebased: Data { startIndex == 0 ? self : Data(self) }

    mutating func put16(_ v: UInt16) {
        append(UInt8(v & 0xff))
        append(UInt8(v >> 8))
    }

    mutating func put32(_ v: UInt32) {
        put16(UInt16(v & 0xffff))
        put16(UInt16(v >> 16))
    }

    mutating func put64(_ v: UInt64) {
        put32(UInt32(v & 0xffff_ffff))
        put32(UInt32(v >> 32))
    }
}

/// CRC-32/IEEE, as zlib: what the response trailer carries over the payload.
public func crc32(_ data: Data, seed: UInt32 = 0) -> UInt32 {
    var crc = ~seed
    for byte in data {
        crc ^= UInt32(byte)
        for _ in 0..<8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (0 &- (crc & 1)))
        }
    }
    return ~crc
}

/// One 24-byte request.
public struct Request: Equatable, Sendable {
    public var command: UInt8
    public var seq: UInt16
    public var args: [UInt32]

    public init(_ command: Command, seq: UInt16, _ args: [UInt32] = []) {
        self.command = command.rawValue
        self.seq = seq
        self.args = args
    }

    public var bytes: Data {
        var d = Data(capacity: Wire.requestLength)
        d.put32(Wire.requestMagic)
        d.append(command)
        d.append(0)
        d.put16(seq)
        for i in 0..<4 {
            d.put32(i < args.count ? args[i] : 0)
        }
        return d
    }

    /// For a device (the simulated one): nil unless `data` is a request.
    public init?(parsing data: Data) {
        let data = data.rebased
        guard data.count == Wire.requestLength, data.u32(0) == Wire.requestMagic else {
            return nil
        }
        command = data[data.startIndex + 4]
        seq = data.u16(6)
        args = (0..<4).map { data.u32(8 + 4 * $0) }
    }
}

/// One whole response, checked.
public struct Response: Equatable, Sendable {
    public var command: UInt8
    public var seq: UInt16
    /// Known before the payload was sent.
    public var status: Int32
    public var payload: Data
    /// Found while the payload was being sent (a bad page on the device).
    public var finalStatus: Int32
    public var validLength: UInt32

    /// The bytes as a device sends them: header, payload, trailer.
    public var bytes: Data {
        var d = Data(capacity: Wire.headerLength + payload.count + Wire.trailerLength)
        d.put32(Wire.responseMagic)
        d.append(command)
        d.append(0)
        d.put16(seq)
        d.put32(UInt32(bitPattern: status))
        d.put32(UInt32(payload.count))
        d.append(payload)
        d.put32(crc32(payload))
        d.put32(UInt32(bitPattern: finalStatus))
        d.put32(validLength)
        return d
    }

    public init(
        command: UInt8, seq: UInt16, status: Int32, payload: Data = Data(),
        finalStatus: Int32? = nil, validLength: UInt32? = nil
    ) {
        self.command = command
        self.seq = seq
        self.status = status
        self.payload = payload
        self.finalStatus = finalStatus ?? status
        self.validLength = validLength ?? UInt32(payload.count)
    }
}

public enum ProtocolError: Error, Equatable, CustomStringConvertible {
    /// The payload does not match its checksum: asked again, never kept.
    case checksum
    /// The header promised more than any answer may hold.
    case tooLong(UInt32)

    public var description: String {
        switch self {
        case .checksum: return "what arrived does not match its checksum"
        case .tooLong(let n): return "the Droplet announced an answer of \(n) bytes"
        }
    }
}

/// Rebuilds the response to one request from notifications.
///
/// Every response starts in a new notification, whose first 8 bytes are
/// "DRS1", the command and the request's seq. Anything before that (the rest
/// of an abandoned response, an answer to an older request) is ignored.
public struct ResponseAssembler {
    let command: UInt8
    let seq: UInt16
    private var buffer = Data()
    private var started = false
    private var total = 0
    /// Bytes of the answer received so far, for progress.
    public var received: Int { started ? buffer.count : 0 }

    public init(expecting request: Request) {
        command = request.command
        seq = request.seq
    }

    private func isOurHeader(_ p: Data) -> Bool {
        p.count >= Wire.headerLength && p.u32(0) == Wire.responseMagic
            && p[p.startIndex + 4] == command && p.u16(6) == seq
    }

    /// Feed one notification. Returns the response once it is whole.
    public mutating func feed(_ packet: Data) throws -> Response? {
        let packet = packet.rebased
        if !started {
            guard isOurHeader(packet) else { return nil }
            let length = packet.u32(12)
            // PCM answers can be larger, but the phone never asks for them
            guard length <= UInt32(Wire.maxChunk) else { throw ProtocolError.tooLong(length) }
            started = true
            total = Wire.headerLength + Int(length) + Wire.trailerLength
            buffer.reserveCapacity(total)
        }
        buffer.append(packet)
        guard buffer.count >= total else { return nil }
        let length = total - Wire.headerLength - Wire.trailerLength
        let payload = buffer.subdata(in: Wire.headerLength..<(Wire.headerLength + length))
        let trailer = Wire.headerLength + length
        guard crc32(payload) == buffer.u32(trailer) else { throw ProtocolError.checksum }
        return Response(
            command: command, seq: seq, status: Int32(bitPattern: buffer.u32(8)),
            payload: payload, finalStatus: Int32(bitPattern: buffer.u32(trailer + 4)),
            validLength: buffer.u32(trailer + 8))
    }
}

/// One LIST entry.
public struct ClipInfo: Codable, Hashable, Sendable {
    public var id: UInt32
    /// Unix seconds by the device clock.
    public var start: UInt32
    public var durationMs: UInt32
    public var bytes: UInt32
    public var flags: UInt8

    public static let flagDamaged: UInt8 = 0x02
    public static let flagOpen: UInt8 = 0x04
    public static let flagTimeApprox: UInt8 = 0x08

    /// Being recorded right now: never pulled.
    public var isOpen: Bool { flags & ClipInfo.flagOpen != 0 }

    public init(id: UInt32, start: UInt32, durationMs: UInt32, bytes: UInt32, flags: UInt8 = 0) {
        self.id = id
        self.start = start
        self.durationMs = durationMs
        self.bytes = bytes
        self.flags = flags
    }

    public static func parseList(_ p: Data) -> [ClipInfo]? {
        let p = p.rebased
        guard p.count >= 4 else { return nil }
        let n = Int(p.u32(0))
        guard p.count >= 4 + 20 * n else { return nil }
        return (0..<n).map { i in
            let b = 4 + 20 * i
            return ClipInfo(
                id: p.u32(b), start: p.u32(b + 4), durationMs: p.u32(b + 8), bytes: p.u32(b + 12),
                flags: p[p.startIndex + b + 16])
        }
    }
}

/// The clip stamp record at the start of every clip (clip_meta.h): what
/// tells one clip from every other, since clip numbers come round again.
public struct ClipStamp: Codable, Hashable, Sendable {
    public var bootId: UInt32
    public var bootMs: UInt64
    /// Where the button press falls, ms from the clip's first sample.
    public var pressMs: UInt32?
    /// Bytes the record takes.
    public var size: Int

    public static let magic: UInt32 = 0x314D_4344  // "DCM1"
    /// Enough of a clip's head to hold its stamp.
    public static let maxLength = 36

    public init(bootId: UInt32, bootMs: UInt64, pressMs: UInt32? = nil, size: Int = 36) {
        self.bootId = bootId
        self.bootMs = bootMs
        self.pressMs = pressMs
        self.size = size
    }

    public init?(parsing s: Data) {
        let s = s.rebased
        guard s.count >= 32, s.u16(0) == 0 else { return nil }
        let length = Int(s.u16(2))
        guard length >= 28, s.u32(4) == ClipStamp.magic, s.count >= 4 + length else { return nil }
        bootId = s.u32(8)
        bootMs = s.u64(12)
        let press = length >= 32 ? s.u32(32) : UInt32.max
        pressMs = press == UInt32.max ? nil : press
        size = 4 + length
    }
}

public struct Hello: Equatable, Sendable {
    public var protocolVersion: UInt16
    public var firmware: String
    public var clipCount: UInt32
    public var unixNow: UInt32
    public var timeValid: Bool

    public init?(parsing p: Data) {
        let p = p.rebased
        guard p.count >= 44 else { return nil }
        protocolVersion = p.u16(0)
        let name = p.subdata(in: 4..<20)
        firmware = String(decoding: name.prefix { $0 != 0 }, as: UTF8.self)
        clipCount = p.u32(28)
        unixNow = p.u32(36)
        timeValid = p[p.startIndex + 40] != 0
    }
}

/// What the phone needs of GET_STATUS: the device's boot clock, which places
/// a clip stamped before the clock was set.
public struct DeviceState: Codable, Equatable, Sendable {
    public var unixNow: UInt32
    public var batteryMillivolts: Int16
    public var bootId: UInt32?
    public var bootMs: UInt64?

    public init(unixNow: UInt32, batteryMillivolts: Int16 = -1, bootId: UInt32?, bootMs: UInt64?) {
        self.unixNow = unixNow
        self.batteryMillivolts = batteryMillivolts
        self.bootId = bootId
        self.bootMs = bootMs
    }

    public init?(parsing p: Data) {
        let p = p.rebased
        guard p.count >= 32 else { return nil }
        batteryMillivolts = Int16(bitPattern: p.u16(4))
        unixNow = p.u32(28)
        if p.count >= 60 {
            bootId = p.u32(48)
            bootMs = p.u64(52)
        }
    }
}

/// The 12 bytes of the Event characteristic.
public struct DropletEvent: Equatable, Sendable {
    public static let clipSaved: UInt8 = 1
    public var kind: UInt8
    public var clipId: UInt32
    public var start: UInt32

    public init(kind: UInt8, clipId: UInt32, start: UInt32) {
        self.kind = kind
        self.clipId = clipId
        self.start = start
    }

    public init?(parsing p: Data) {
        let p = p.rebased
        guard p.count >= 12 else { return nil }
        kind = p[p.startIndex]
        clipId = p.u32(4)
        start = p.u32(8)
    }

    public var bytes: Data {
        var d = Data([kind, 0, 0, 0])
        d.put32(clipId)
        d.put32(start)
        return d
    }
}

/// One microphone of a clip, as READ_CHANNEL sends it: stamp records as they
/// are, each frame pair as `u16 len | u16 0 | frame`. For a device (the
/// simulated one); the phone hands the stream to Lake's core as it arrived.
public func channelStream(of clip: Data, channel: Int) -> Data {
    let clip = clip.rebased
    var out = Data()
    var pos = 0
    while pos + 4 <= clip.count {
        let left = Int(clip.u16(pos)), right = Int(clip.u16(pos + 2))
        if left == 0 {
            guard let stamp = ClipStamp(parsing: clip.subdata(in: pos..<clip.count)) else { break }
            out.append(clip.subdata(in: pos..<(pos + stamp.size)))
            pos += stamp.size
            continue
        }
        guard right != 0, left <= 1275, right <= 1275, pos + 4 + left + right <= clip.count else {
            break
        }
        let frame =
            channel == 0
            ? clip.subdata(in: (pos + 4)..<(pos + 4 + left))
            : clip.subdata(in: (pos + 4 + left)..<(pos + 4 + left + right))
        out.put16(UInt16(frame.count))
        out.put16(0)
        out.append(frame)
        pos += 4 + left + right
    }
    return out
}
