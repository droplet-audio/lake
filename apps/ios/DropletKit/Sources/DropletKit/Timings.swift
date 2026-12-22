// What each stage of a clip's way to the lock screen took. The demo exists
// to replace the spec's estimates with these.
import Foundation

/// One clip, one row. Holds no words of the recording.
public struct TimingRow: Codable, Equatable, Sendable {
    public var at: Date
    /// What the person was testing: "App open", "Phone locked"...
    public var scenario: String
    /// "simulated" or "bluetooth".
    public var link: String
    /// Bytes per notification the link carried.
    public var packetSize: Int
    public var clip: String
    public var clipSeconds: Double
    /// One microphone's stream, fetched first.
    public var speechBytes: Int?
    public var speechTransferMs: Double?
    /// Decode, clean up, transcribe and label that microphone alone.
    public var previewMs: Double?
    public var previewRecogniserMs: Double?
    /// From the Droplet's "clip saved" (or the connection) to words shown.
    public var firstTextMs: Double?
    public var wholeBytes: Int?
    public var wholeTransferMs: Double?
    /// Keep the whole clip and make it a memory (transcribed again from both
    /// microphones).
    public var importMs: Double?
    public var importRecogniserMs: Double?
    public var totalMs: Double?
    /// What went wrong, if the clip did not make it this time.
    public var failure: String?

    public init(scenario: String, link: String, packetSize: Int, clip: String, clipSeconds: Double) {
        at = Date()
        self.scenario = scenario
        self.link = link
        self.packetSize = packetSize
        self.clip = clip
        self.clipSeconds = clipSeconds
    }

    /// Transfer speed of the larger of the two fetches, kbit/s.
    public var kilobitsPerSecond: Double? {
        if let b = wholeBytes, let ms = wholeTransferMs, ms > 0 {
            return Double(b) * 8 / ms
        }
        if let b = speechBytes, let ms = speechTransferMs, ms > 0 {
            return Double(b) * 8 / ms
        }
        return nil
    }
}

/// The rows, one JSON object per line, in a file the person can copy out.
public final class TimingLog: @unchecked Sendable {
    public let file: URL
    private let lock = NSLock()

    public init(file: URL) {
        self.file = file
    }

    private static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        e.keyEncodingStrategy = .convertToSnakeCase
        e.outputFormatting = [.sortedKeys]
        return e
    }()

    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .iso8601
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    public func append(_ row: TimingRow) {
        lock.lock()
        defer { lock.unlock() }
        guard var line = try? TimingLog.encoder.encode(row) else { return }
        line.append(0x0a)
        if let handle = try? FileHandle(forWritingTo: file) {
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: line)
        } else {
            try? FileManager.default.createDirectory(
                at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? line.write(to: file)
        }
    }

    /// Oldest first. A line that does not parse is skipped.
    public func rows() -> [TimingRow] {
        lock.lock()
        defer { lock.unlock() }
        guard let text = try? String(contentsOf: file, encoding: .utf8) else { return [] }
        return text.split(separator: "\n").compactMap {
            try? TimingLog.decoder.decode(TimingRow.self, from: Data($0.utf8))
        }
    }
}

func milliseconds(since start: Date) -> Double {
    Date().timeIntervalSince(start) * 1000
}
