// Fetching clips from a Droplet: in pieces, each checked, kept on disk as
// they arrive so that a dropped link (or iOS suspending the app) costs one
// piece and the fetch goes on from the same byte next time.
import Foundation

/// What tells a clip from every other: its stamp, since numbers come round.
public func clipKey(_ clip: ClipInfo, _ stamp: ClipStamp?) -> String {
    if let s = stamp {
        return "\(clip.start)_\(clip.id)_\(s.bootId)_\(s.bootMs)"
    }
    return "\(clip.start)_\(clip.id)_nostamp_\(clip.bytes)"
}

public struct Puller: Sendable {
    public enum Part: Equatable, Sendable {
        /// One microphone's stream (READ_CHANNEL).
        case channel(UInt8)
        /// The clip as the Droplet stores it (READ).
        case whole

        var ending: String {
            switch self {
            case .channel(let c): return "ch\(c)"
            case .whole: return "drp"
            }
        }
    }

    /// Where pieces wait until their clip is whole.
    public let folder: URL
    public var piece: Int

    public init(folder: URL, piece: Int = Wire.piece) {
        self.folder = folder
        self.piece = piece
    }

    public func file(_ key: String, _ part: Part) -> URL {
        folder.appendingPathComponent("\(key).\(part.ending)")
    }

    func partial(_ key: String, _ part: Part) -> URL {
        folder.appendingPathComponent("\(key).\(part.ending).part")
    }

    /// Bytes of this part already here from an earlier, interrupted fetch.
    public func have(_ key: String, _ part: Part) -> Int {
        let attributes = try? FileManager.default.attributesOfItem(atPath: partial(key, part).path)
        return (attributes?[.size] as? NSNumber)?.intValue ?? 0
    }

    /// Fetches one part of a clip, resuming what an earlier call left, and
    /// returns the finished file. Throws `LinkError.lost` when the link
    /// drops: what arrived stays for the next call.
    public func pull(
        _ part: Part, of clip: ClipInfo, key: String, from client: DropletClient,
        onBytes: (@Sendable (Int) -> Void)? = nil
    ) async throws -> URL {
        let done = file(key, part)
        if FileManager.default.fileExists(atPath: done.path) {
            return done
        }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let partialFile = partial(key, part)
        if !FileManager.default.fileExists(atPath: partialFile.path) {
            try Data().write(to: partialFile)
        }
        var offset = have(key, part)
        let handle = try FileHandle(forWritingTo: partialFile)
        defer { try? handle.close() }
        try handle.seekToEnd()
        var finished = part == .whole && offset >= Int(clip.bytes)
        while !finished {
            let data: Data
            switch part {
            case .channel(let channel):
                data = try await client.readChannel(
                    clip, channel: channel, offset: UInt32(offset), length: piece)
                // fewer bytes than asked: the stream ends here
                finished = data.count < piece
            case .whole:
                let left = Int(clip.bytes) - offset
                data = try await client.read(clip, offset: UInt32(offset), length: min(piece, left))
                if data.isEmpty || data.count > left {
                    throw LinkError.malformed("the clip ends at byte \(offset) of \(clip.bytes)")
                }
                finished = data.count == left
            }
            // every piece passed its checksum in the client before it got here
            try handle.write(contentsOf: data)
            offset += data.count
            onBytes?(offset)
        }
        try handle.synchronize()
        try FileManager.default.moveItem(at: partialFile, to: done)
        return done
    }

    /// Removes what was fetched of a clip (it is in the library now).
    public func forget(_ key: String) {
        for part in [Part.channel(0), .channel(1), .whole] {
            try? FileManager.default.removeItem(at: file(key, part))
            try? FileManager.default.removeItem(at: partial(key, part))
        }
    }
}

/// What the app does with what arrives. `LakeBridge.ClipFlow` is the real one.
public protocol ClipSink: Sendable {
    /// Which of the Droplet's clips the library already holds.
    func held(_ clips: [(clip: ClipInfo, stamp: ClipStamp?)]) async throws -> [Bool]
    /// One microphone arrived: show the words. Returns ms spent in the
    /// recogniser, if it knows.
    func preview(channel file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
    /// The whole clip arrived: keep it and make it a memory.
    func keep(clip file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
}

public struct SyncOptions: Sendable {
    public var scenario: String
    public var link: String
    /// Fetch one microphone first and show its words before the rest.
    public var speechFirst: Bool

    public init(scenario: String, link: String, speechFirst: Bool = true) {
        self.scenario = scenario
        self.link = link
        self.speechFirst = speechFirst
    }
}

/// One pass over a connected Droplet: greet it, set its clock, list its
/// clips and fetch the finished ones the library does not hold, oldest
/// first. Never deletes anything from the Droplet.
///
/// Returns a row per clip it worked on. A dropped link ends the pass with
/// `LinkError.lost` after that clip's row is logged; the next pass resumes.
@discardableResult
public func syncOnce(
    client: DropletClient, puller: Puller, sink: ClipSink, options: SyncOptions,
    log: TimingLog? = nil, began: Date = Date(),
    now: @Sendable () -> Date = { Date() }
) async throws -> [TimingRow] {
    _ = try await client.hello()
    try await client.setTime(UInt32(now().timeIntervalSince1970))
    let device = try? await client.state()
    let finished = try await client.clips().filter { !$0.isOpen }
    var listed: [(clip: ClipInfo, stamp: ClipStamp?)] = []
    for clip in finished {
        listed.append((clip, try await client.stamp(of: clip)))
    }
    let held = try await sink.held(listed)
    var rows: [TimingRow] = []
    var first = true
    for (entry, isHeld) in zip(listed, held) where !isHeld {
        let (clip, stamp) = entry
        let key = clipKey(clip, stamp)
        // the first clip is timed from the event that started this pass
        let clipBegan = first ? began : Date()
        first = false
        var row = TimingRow(
            scenario: options.scenario, link: options.link, packetSize: await client.packetSize,
            clip: key, clipSeconds: Double(clip.durationMs) / 1000)
        do {
            if options.speechFirst {
                do {
                    let had = puller.have(key, .channel(0))
                    let started = Date()
                    let file = try await puller.pull(.channel(0), of: clip, key: key, from: client)
                    let size = (try? Data(contentsOf: file).count) ?? 0
                    row.speechBytes = size - had
                    row.speechTransferMs = milliseconds(since: started)
                    let shown = Date()
                    row.previewRecogniserMs = try await sink.preview(
                        channel: file, key: key, clip: clip, device: device)
                    row.previewMs = milliseconds(since: shown)
                    row.firstTextMs = milliseconds(since: clipBegan)
                } catch LinkError.refused(_, DeviceStatusCode.notSupported) {
                    // an older device without READ_CHANNEL: the whole clip it is
                }
            }
            let had = puller.have(key, .whole)
            let started = Date()
            let file = try await puller.pull(.whole, of: clip, key: key, from: client)
            row.wholeBytes = Int(clip.bytes) - had
            row.wholeTransferMs = milliseconds(since: started)
            let kept = Date()
            row.importRecogniserMs = try await sink.keep(
                clip: file, key: key, clip: clip, device: device)
            row.importMs = milliseconds(since: kept)
            if row.firstTextMs == nil {
                row.firstTextMs = milliseconds(since: clipBegan)
            }
            row.totalMs = milliseconds(since: clipBegan)
            puller.forget(key)
        } catch let error as LinkError where error == .lost || error == .timedOut {
            row.failure = error.description
            row.totalMs = milliseconds(since: clipBegan)
            log?.append(row)
            rows.append(row)
            throw error
        } catch {
            // this clip failed; the others still get their turn
            row.failure = "\(error)"
            row.totalMs = milliseconds(since: clipBegan)
        }
        log?.append(row)
        rows.append(row)
    }
    return rows
}
