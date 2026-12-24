// The clips a person brought onto the phone for the simulated Droplet, opened
// from Files or sent by AirDrop: files as a Droplet stores them (Lake's
// `raw/*.drp`), or as the firmware's host tool saves them (`droplet_sync.py
// --keep-raw`: the same bytes behind a "DRP1" header). They are kept in one
// folder of the app, as a Droplet stores them, and go nowhere else.
import Foundation

public struct ClipShelf: Sendable {
    public enum Refusal: Error, Equatable {
        /// The file does not hold a single frame of a Droplet's recording.
        case notAClip
    }

    /// The recording in a clip file, as a Droplet stores it. Nil when the
    /// file holds no frame of one (a FLAC, a WAV, a text file).
    public static func recording(in file: Data) -> Data? {
        var stream = file.rebased
        // the host tool's file: "DRP1", u16 version, u16 header length, three
        // u32 (id, start, duration), u32 length of the recording, and after
        // the header the recording itself (droplet-device docs/FIRMWARE.md)
        if stream.count >= 24, stream.prefix(4) == Data("DRP1".utf8) {
            let from = 4 + Int(stream.u16(6))
            guard from <= stream.count else { return nil }
            let to = min(from + Int(stream.u32(20)), stream.count)
            stream = stream.subdata(in: from..<to)
        }
        return SimulatedDroplet.framePairs(in: stream) > 0 ? stream : nil
    }

    public let folder: URL

    public init(folder: URL) {
        self.folder = folder
    }

    /// Copies a clip in. False when the same clip is here already.
    @discardableResult
    public func add(_ file: URL) throws -> Bool {
        guard let data = ClipShelf.recording(in: try Data(contentsOf: file)) else {
            throw Refusal.notAClip
        }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        // named by what it holds, so the same clip twice is one file
        let name = String(format: "%08x-%d.drp", crc32(data), data.count)
        let kept = folder.appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: kept.path) { return false }
        try data.write(to: kept, options: .atomic)
        return true
    }

    /// Every clip here, in a fixed order.
    public func clips() -> [Data] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.filter { $0.hasSuffix(".drp") }.sorted().compactMap {
            try? Data(contentsOf: folder.appendingPathComponent($0))
        }
    }
}
