// The clips a person brought onto the phone for the simulated Droplet: files
// as a Droplet stores them (Lake's `raw/*.drp`), opened from Files or sent by
// AirDrop. They are kept in one folder of the app and go nowhere else.
import Foundation

public struct ClipShelf: Sendable {
    public enum Refusal: Error, Equatable {
        /// The file does not hold a single frame of a Droplet's recording.
        case notAClip
    }

    public let folder: URL

    public init(folder: URL) {
        self.folder = folder
    }

    /// Copies a clip in. False when the same clip is here already.
    @discardableResult
    public func add(_ file: URL) throws -> Bool {
        let data = try Data(contentsOf: file)
        guard SimulatedDroplet.framePairs(in: data) > 0 else { throw Refusal.notAClip }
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
