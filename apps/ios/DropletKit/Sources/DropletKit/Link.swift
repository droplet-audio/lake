// A link to a Droplet, whatever carries it (CoreBluetooth in the app, the
// simulated Droplet in the demo and the checks), and the client on top.
import Foundation

public enum LinkError: Error, Equatable, CustomStringConvertible {
    /// The connection dropped. What was verified so far is kept; the pull
    /// resumes from there on the next connection.
    case lost
    case timedOut
    /// The device answered with an error status.
    case refused(command: UInt8, status: Int32)
    case malformed(String)

    public var description: String {
        switch self {
        case .lost: return "the connection to the Droplet dropped"
        case .timedOut: return "the Droplet did not answer in time"
        case .refused(let command, let status):
            return "the Droplet refused command \(command) (status \(status))"
        case .malformed(let what): return "the Droplet's answer makes no sense: \(what)"
        }
    }
}

/// What a transport gives the client: one characteristic to write requests
/// to and the notifications of another.
public protocol PacketLink: AnyObject, Sendable {
    /// Writes one request (write with response). Throws `LinkError.lost` when
    /// there is no connection.
    func send(_ request: Data) async throws
    /// The next notification of the Response characteristic. Throws
    /// `LinkError.lost` when the connection drops, `.timedOut` after `timeout`.
    func nextPacket(timeout: TimeInterval) async throws -> Data
    /// Bytes one notification carries (ATT_MTU - 3), for the timings.
    var packetSize: Int { get }
}

/// Notifications waiting to be read, for a transport that receives them in
/// callbacks: `push` from the callback, `next` from the client.
public final class PacketQueue: @unchecked Sendable {
    private let lock = NSLock()
    private var packets: [Data] = []
    private var failure: LinkError?
    private var waiter: (id: Int, continuation: CheckedContinuation<Data, Error>)?
    private var nextId = 0

    public init() {}

    public func push(_ packet: Data) {
        lock.lock()
        if let w = waiter {
            waiter = nil
            lock.unlock()
            w.continuation.resume(returning: packet)
            return
        }
        packets.append(packet)
        lock.unlock()
    }

    /// The link is gone: whoever waits, and whoever asks next, is told.
    public func fail(_ error: LinkError = .lost) {
        lock.lock()
        failure = error
        packets.removeAll()
        let w = waiter
        waiter = nil
        lock.unlock()
        w?.continuation.resume(throwing: error)
    }

    /// A new connection: forget the old one's failure and leftovers.
    public func reset() {
        lock.lock()
        failure = nil
        packets.removeAll()
        lock.unlock()
    }

    /// Drops what is waiting (the rest of an answer nobody wants any more).
    public func drain() {
        lock.lock()
        packets.removeAll()
        lock.unlock()
    }

    public func next(timeout: TimeInterval) async throws -> Data {
        lock.lock()
        if !packets.isEmpty {
            let p = packets.removeFirst()
            lock.unlock()
            return p
        }
        if let failure = failure {
            lock.unlock()
            throw failure
        }
        nextId += 1
        let id = nextId
        lock.unlock()
        let timer = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(max(0, timeout) * 1_000_000_000))
            if !Task.isCancelled { self?.expire(id) }
        }
        defer { timer.cancel() }
        return try await withCheckedThrowingContinuation { continuation in
            lock.lock()
            if !packets.isEmpty {
                let p = packets.removeFirst()
                lock.unlock()
                continuation.resume(returning: p)
            } else if let failure = failure {
                lock.unlock()
                continuation.resume(throwing: failure)
            } else {
                waiter = (id, continuation)
                lock.unlock()
            }
        }
    }

    private func expire(_ id: Int) {
        lock.lock()
        guard let w = waiter, w.id == id else {
            lock.unlock()
            return
        }
        waiter = nil
        lock.unlock()
        w.continuation.resume(throwing: LinkError.timedOut)
    }
}

/// The protocol's commands over a link. One request at a time.
public actor DropletClient {
    let link: PacketLink
    private var seq: UInt16
    /// How long to wait for the next notification of an answer.
    public var packetTimeout: TimeInterval = 5

    public init(link: PacketLink) {
        self.link = link
        // not 0 after every launch: an answer to the last launch's request
        // that is still in the air must not be taken for this one's
        seq = UInt16.random(in: 1...UInt16.max)
    }

    public var packetSize: Int { link.packetSize }

    public func setPacketTimeout(_ seconds: TimeInterval) {
        packetTimeout = seconds
    }

    /// One request and its whole, checked answer, whatever its status.
    public func call(
        _ command: Command, _ args: [UInt32] = [], onBytes: ((Int) -> Void)? = nil
    ) async throws -> Response {
        seq = seq == UInt16.max ? 1 : seq + 1
        let request = Request(command, seq: seq, args)
        var assembler = ResponseAssembler(expecting: request)
        try await link.send(request.bytes)
        while true {
            let packet = try await link.nextPacket(timeout: packetTimeout)
            do {
                if let response = try assembler.feed(packet) {
                    return response
                }
            } catch let e as ProtocolError {
                throw LinkError.malformed(e.description)
            }
            onBytes?(assembler.received)
        }
    }

    /// As `call`, for an answer that must be a success.
    func ok(_ command: Command, _ args: [UInt32] = [], onBytes: ((Int) -> Void)? = nil)
        async throws -> Data
    {
        let r = try await call(command, args, onBytes: onBytes)
        guard r.status == 0 else {
            throw LinkError.refused(command: command.rawValue, status: r.status)
        }
        guard r.finalStatus == 0, Int(r.validLength) == r.payload.count else {
            // the device could not deliver all of it: not kept as if it had
            throw LinkError.refused(command: command.rawValue, status: r.finalStatus)
        }
        return r.payload
    }

    public func hello() async throws -> Hello {
        guard let h = Hello(parsing: try await ok(.hello)) else {
            throw LinkError.malformed("HELLO")
        }
        return h
    }

    public func setTime(_ unix: UInt32) async throws {
        _ = try await ok(.setTime, [unix])
    }

    public func state() async throws -> DeviceState {
        guard let s = DeviceState(parsing: try await ok(.status)) else {
            throw LinkError.malformed("GET_STATUS")
        }
        return s
    }

    public func clips() async throws -> [ClipInfo] {
        guard let l = ClipInfo.parseList(try await ok(.list)) else {
            throw LinkError.malformed("LIST")
        }
        return l
    }

    /// Up to `length` bytes of the clip from `offset`.
    public func read(
        _ clip: ClipInfo, offset: UInt32, length: Int, onBytes: ((Int) -> Void)? = nil
    ) async throws -> Data {
        try await ok(.read, [clip.id, clip.start, offset, UInt32(length)], onBytes: onBytes)
    }

    /// Up to `length` bytes of one microphone's stream from `offset`. Fewer
    /// than asked means the stream ends there.
    public func readChannel(
        _ clip: ClipInfo, channel: UInt8, offset: UInt32, length: Int,
        onBytes: ((Int) -> Void)? = nil
    ) async throws -> Data {
        try await ok(
            .readChannel, [clip.id, clip.start, offset, UInt32(channel) << 24 | UInt32(length)],
            onBytes: onBytes)
    }

    /// The clip's stamp, from its first bytes.
    public func stamp(of clip: ClipInfo) async throws -> ClipStamp? {
        let head = try await read(clip, offset: 0, length: ClipStamp.maxLength)
        return ClipStamp(parsing: head)
    }
}
