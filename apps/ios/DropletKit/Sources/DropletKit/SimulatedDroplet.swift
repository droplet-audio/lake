// A Droplet that lives inside the app: it speaks docs/BLE.md over a
// `PacketLink` and serves clips it was given. The demo's "Simulate a press"
// and the checks use it; everything above the link is the code that talks to
// a real one.
import Foundation

public final class SimulatedDroplet: PacketLink, @unchecked Sendable {
    public let packetSize: Int
    /// Paces notifications as a radio link would; nil sends at once.
    public var bitsPerSecond: Double?
    /// Called when a clip is "saved" (the Event notification).
    public var onEvent: (@Sendable (DropletEvent) -> Void)?

    private let lock = NSLock()
    private let queue = PacketQueue()
    private var stored: [Data]
    private var saved: [(info: ClipInfo, data: Data)] = []
    private var nextStored = 0
    private var lastId: UInt32 = 0
    private let bootId: UInt32
    private let booted = Date()
    private var clockOffset: TimeInterval?
    private var connected = true
    private var generation = 0
    private var packetsUntilDrop: Int?
    /// Answers READ_CHANNEL as firmware without command 12 would.
    public var withoutReadChannel = false
    /// Requests it received, by command (for the checks).
    public private(set) var received: [UInt8] = []

    /// `clips`: recordings as a Droplet stores them (Lake's `raw/*.drp`).
    public init(clips: [Data], packetSize: Int = 244, bootId: UInt32 = 1) {
        stored = clips
        self.packetSize = max(20, packetSize)
        self.bootId = bootId
    }

    // ---- what a person does to it ----

    /// Other clips to serve from the next press on. The ones already saved
    /// stay as they are.
    public func load(_ clips: [Data]) {
        lock.lock()
        stored = clips
        lock.unlock()
    }

    /// Button 1 of the stand-in: the next stored clip is "saved" as a new
    /// clip (new number, new stamp, recorded just now) and the event is sent.
    @discardableResult
    public func press() -> DropletEvent? {
        lock.lock()
        guard !stored.isEmpty else {
            lock.unlock()
            return nil
        }
        var data = stored[nextStored % stored.count]
        nextStored += 1
        lastId += 1
        let bootMs = UInt64(Date().timeIntervalSince(booted) * 1000) + UInt64(lastId)
        data = SimulatedDroplet.stamped(data, bootId: bootId, bootMs: bootMs)
        let durationMs = UInt32(SimulatedDroplet.framePairs(in: data) * 20)
        let now = unixNowLocked()
        var flags: UInt8 = 0
        if clockOffset == nil { flags |= ClipInfo.flagTimeApprox }
        let info = ClipInfo(
            id: lastId, start: now &- durationMs / 1000, durationMs: durationMs,
            bytes: UInt32(data.count), flags: flags)
        saved.append((info, data))
        let event = DropletEvent(kind: DropletEvent.clipSaved, clipId: info.id, start: info.start)
        let handler = connected ? onEvent : nil
        lock.unlock()
        handler?(event)
        return event
    }

    /// The link drops after this many more notifications (a walk out of range).
    public func dropLink(afterPackets n: Int) {
        lock.lock()
        packetsUntilDrop = n
        lock.unlock()
    }

    public func reconnect() {
        lock.lock()
        connected = true
        packetsUntilDrop = nil
        generation += 1
        lock.unlock()
        queue.reset()
    }

    public var isConnected: Bool {
        lock.lock()
        defer { lock.unlock() }
        return connected
    }

    // ---- PacketLink ----

    public func send(_ request: Data) async throws {
        lock.lock()
        guard connected else {
            lock.unlock()
            throw LinkError.lost
        }
        // a new request abandons the answer in flight
        generation += 1
        let mine = generation
        guard let parsed = Request(parsing: request) else {
            lock.unlock()
            return  // a write of the wrong length starts nothing
        }
        received.append(parsed.command)
        let bytes = answerLocked(parsed).bytes
        let pace = bitsPerSecond
        lock.unlock()
        queue.drain()
        Task.detached { [self] in
            var at = 0
            while at < bytes.count {
                let end = min(at + packetSize, bytes.count)
                if let pace = pace {
                    let seconds = Double(end - at) * 8 / pace
                    try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                }
                lock.lock()
                if generation != mine || !connected {
                    lock.unlock()
                    return
                }
                if let left = packetsUntilDrop {
                    if left <= 0 {
                        connected = false
                        packetsUntilDrop = nil
                        lock.unlock()
                        queue.fail(.lost)
                        return
                    }
                    packetsUntilDrop = left - 1
                }
                lock.unlock()
                queue.push(bytes.subdata(in: at..<end))
                at = end
            }
        }
    }

    public func nextPacket(timeout: TimeInterval) async throws -> Data {
        try await queue.next(timeout: timeout)
    }

    // ---- the device side of the protocol ----

    private func unixNowLocked() -> UInt32 {
        // before SET_TIME the clock counts from 1970, as the stand-in's does
        UInt32(max(0, (clockOffset ?? 0) + Date().timeIntervalSince(booted)))
    }

    private func answerLocked(_ q: Request) -> Response {
        func answer(_ status: Int32, _ payload: Data = Data()) -> Response {
            Response(command: q.command, seq: q.seq, status: status, payload: payload)
        }
        func clip(_ id: UInt32, _ start: UInt32) -> Data? {
            saved.first { $0.info.id == id && $0.info.start == start }?.data
        }
        switch q.command {
        case Command.hello.rawValue:
            var p = Data()
            p.put16(1)
            p.put16(48)
            var name = Data("sim-0.1".utf8)
            name.append(Data(count: 16 - name.count))
            p.append(name)
            p.put64(0)
            p.put32(UInt32(saved.count))
            p.put32(UInt32(Wire.maxChunk))
            p.put32(unixNowLocked())
            p.append(clockOffset == nil ? 0 : 1)
            p.append(0)
            p.put16(1024)
            p.append(Data(count: 48 - p.count))
            return answer(0, p)
        case Command.list.rawValue:
            var p = Data()
            p.put32(UInt32(saved.count))
            for (info, _) in saved {
                p.put32(info.id)
                p.put32(info.start)
                p.put32(info.durationMs)
                p.put32(info.bytes)
                p.append(contentsOf: [info.flags, 0, 0, 0])
            }
            return answer(0, p)
        case Command.read.rawValue:
            guard let data = clip(q.args[0], q.args[1]) else {
                return answer(DeviceStatusCode.noSuchClip)
            }
            let offset = Int(q.args[2])
            guard offset <= data.count else { return answer(DeviceStatusCode.invalid) }
            let n = min(Int(q.args[3]), data.count - offset, Wire.maxChunk)
            return answer(0, data.subdata(in: offset..<(offset + n)))
        case Command.readChannel.rawValue:
            if withoutReadChannel { return answer(DeviceStatusCode.notSupported) }
            guard let data = clip(q.args[0], q.args[1]) else {
                return answer(DeviceStatusCode.noSuchClip)
            }
            let channel = Int(q.args[3] >> 24), length = Int(q.args[3] & 0x00ff_ffff)
            let stream = channelStream(of: data, channel: channel)
            let offset = Int(q.args[2])
            guard channel <= 1, length <= Wire.maxChunk, offset <= stream.count else {
                return answer(DeviceStatusCode.invalid)
            }
            let n = min(length, stream.count - offset)
            return answer(0, stream.subdata(in: offset..<(offset + n)))
        case Command.setTime.rawValue:
            clockOffset = Double(q.args[0]) - Date().timeIntervalSince(booted)
            return answer(0)
        case Command.status.rawValue:
            var p = Data(count: 68)
            func put(_ v: UInt32, _ at: Int) {
                for i in 0..<4 { p[at + i] = UInt8(v >> (8 * UInt32(i)) & 0xff) }
            }
            p[4] = 0xff
            p[5] = 0xff  // battery unknown
            put(unixNowLocked(), 28)
            put(bootId, 48)
            let ms = UInt64(Date().timeIntervalSince(booted) * 1000) + UInt64(lastId) + 1
            put(UInt32(ms & 0xffff_ffff), 52)
            put(UInt32(ms >> 32), 56)
            return answer(0, p)
        case 4:
            return answer(-1)  // DELETE: refused, as the stand-in refuses it
        default:
            return answer(DeviceStatusCode.notSupported)
        }
    }

    // ---- clips ----

    static func framePairs(in clip: Data) -> Int {
        var n = 0, pos = 0
        while pos + 4 <= clip.count {
            let left = Int(clip.u16(pos)), right = Int(clip.u16(pos + 2))
            if left == 0 {
                guard let s = ClipStamp(parsing: clip.subdata(in: pos..<clip.count)) else { break }
                pos += s.size
                continue
            }
            guard right != 0, pos + 4 + left + right <= clip.count else { break }
            n += 1
            pos += 4 + left + right
        }
        return n
    }

    static func stampRecord(bootId: UInt32, bootMs: UInt64, pressMs: UInt32) -> Data {
        var d = Data()
        d.put16(0)
        d.put16(32)
        d.put32(ClipStamp.magic)
        d.put32(bootId)
        d.put64(bootMs)
        d.put32(0)
        d.put32(0)
        d.put32(0)
        d.put32(pressMs)
        return d
    }

    /// The clip with its stamp saying it began at `bootMs` of boot `bootId`.
    static func stamped(_ clip: Data, bootId: UInt32, bootMs: UInt64) -> Data {
        let clip = clip.rebased
        guard let old = ClipStamp(parsing: clip) else {
            return stampRecord(bootId: bootId, bootMs: bootMs, pressMs: UInt32.max) + clip
        }
        var head = clip.subdata(in: 0..<old.size)
        var id = Data(), ms = Data()
        id.put32(bootId)
        ms.put64(bootMs)
        head.replaceSubrange(8..<12, with: id)
        head.replaceSubrange(12..<20, with: ms)
        return head + clip.subdata(in: old.size..<clip.count)
    }

    /// A clip of silence: every frame is an Opus packet that carries no audio
    /// (the TOC byte alone), so it decodes anywhere and says nothing.
    public static func silentClip(seconds: Double) -> Data {
        var d = stampRecord(bootId: 0, bootMs: 0, pressMs: UInt32.max)
        for _ in 0..<Int(seconds * 50) {
            d.put16(1)
            d.put16(1)
            d.append(contentsOf: [0xB8, 0xB8])
        }
        return d
    }
}
