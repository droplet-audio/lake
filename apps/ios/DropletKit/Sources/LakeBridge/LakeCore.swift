// Lake's core (crates/lake-ffi) from Swift. Every call is a method name and
// JSON each way; docs/FFI.md lists them. Calls block: make them off the main
// thread.
import CLakeFFI
import DropletKit
import Foundation

public struct LakeError: Error, CustomStringConvertible, Equatable {
    public let message: String
    public var description: String { message }
}

/// What the recogniser heard, in the shape `lake_ffi.h` asks for (it is the
/// shape of Lake's transcript.json).
public struct HeardTranscript: Codable, Equatable, Sendable {
    public struct Word: Codable, Equatable, Sendable {
        public var startMs: Int
        public var endMs: Int
        public var text: String
        public var confidence: Float?

        public init(startMs: Int, endMs: Int, text: String, confidence: Float? = nil) {
            self.startMs = startMs
            self.endMs = endMs
            self.text = text
            self.confidence = confidence
        }
    }

    public struct Segment: Codable, Equatable, Sendable {
        public var startMs: Int
        public var endMs: Int
        public var text: String
        public var speaker: String?
        public var words: [Word]

        public init(startMs: Int, endMs: Int, text: String, words: [Word]) {
            self.startMs = startMs
            self.endMs = endMs
            self.text = text
            self.words = words
        }
    }

    public var language: String?
    public var segments: [Segment]

    public init(language: String?, segments: [Segment]) {
        self.language = language
        self.segments = segments
    }

    /// Words to segments: a new one after a pause, or after a sentence that
    /// has run long enough. Lake's desktop engine cuts at pauses too.
    public init(language: String?, words: [Word], pauseMs: Int = 700, longMs: Int = 12_000) {
        var segments: [Segment] = []
        var current: [Word] = []
        func close() {
            guard let first = current.first, let last = current.last else { return }
            segments.append(
                Segment(
                    startMs: first.startMs, endMs: last.endMs,
                    text: current.map(\.text).joined(separator: " "), words: current))
            current = []
        }
        for word in words where !word.text.trimmingCharacters(in: .whitespaces).isEmpty {
            if let last = current.last, let first = current.first {
                let ended = last.text.hasSuffix(".") || last.text.hasSuffix("?") || last.text.hasSuffix("!")
                if word.startMs - last.endMs >= pauseMs || (ended && last.endMs - first.startMs >= longMs) {
                    close()
                }
            }
            current.append(word)
        }
        close()
        self.init(language: language, segments: segments)
    }
}

/// The app's speech recogniser, as Lake's pipeline calls it: mono 16 kHz in,
/// transcript out, on the calling thread (it may block).
public protocol Transcribing: Sendable {
    /// What `memory.json` records as the engine and the model.
    var engine: String { get }
    var model: String { get }
    func transcribe(_ samples: UnsafeBufferPointer<Float>) throws -> HeardTranscript
}

/// A memory as a list row or a notification needs it.
public struct MemoryBrief: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var labels: [String]
    public var tags: [String]
    /// RFC 3339, UTC.
    public var when: String
    public var startEstimated: Bool
    public var durationMs: Int
    public var status: String
    public var source: String
    public var text: String
}

public struct MemoryDetail: Codable, Sendable {
    public struct Transcript: Codable, Sendable {
        public var engine: String
        public var model: String
        public var segments: [HeardTranscript.Segment]
    }

    public var brief: MemoryBrief
    /// The memory's audio file, in the library.
    public var audio: String?
    public var transcript: Transcript?
}

/// How long the stages took, from the core.
public struct CoreTimings: Codable, Equatable, Sendable {
    public var totalMs: Double
    /// Inside the app's recogniser.
    public var recogniserMs: Double
    public var stagesMs: [String: Double]
    public var storeMs: Double?
}

public struct ImportedClip: Codable, Sendable {
    public var memory: MemoryBrief
    /// The same audio was in the library already.
    public var duplicate: Bool
    public var whole: Bool
    public var timings: CoreTimings
}

struct ClipArgs: Encodable {
    var id: UInt32
    var start: UInt32
    var durationMs: UInt32
    var bytes: UInt32
    var flags: UInt8

    init(_ c: ClipInfo) {
        id = c.id
        start = c.start
        durationMs = c.durationMs
        bytes = c.bytes
        flags = c.flags
    }
}

struct BootArgs: Encodable {
    var bootId: UInt32
    var bootMs: UInt64
}

private final class TranscriberBox {
    let transcriber: Transcribing
    var failure: Error?
    init(_ t: Transcribing) { transcriber = t }
}

private let encoder: JSONEncoder = {
    let e = JSONEncoder()
    e.keyEncodingStrategy = .convertToSnakeCase
    return e
}()

private let decoder: JSONDecoder = {
    let d = JSONDecoder()
    d.keyDecodingStrategy = .convertFromSnakeCase
    return d
}()

public final class LakeCore: @unchecked Sendable {
    public let library: URL

    /// Opens (or makes) the library folder.
    public init(library: URL) throws {
        self.library = library
        struct Opened: Decodable { var lakeVersion: String }
        struct Args: Encodable { var library: String }
        let _: Opened = try call("library.open", Args(library: library.path))
    }

    struct Answer<T: Decodable>: Decodable {
        var ok: T?
        var error: String?
    }

    struct Nothing: Decodable {
        init() {}
        init(from decoder: Decoder) throws {}
    }

    /// One method of docs/FFI.md.
    func call<A: Encodable, T: Decodable>(
        _ method: String, _ args: A, transcriber: Transcribing? = nil
    ) throws -> T {
        let json = String(decoding: try encoder.encode(args), as: UTF8.self)
        let box = transcriber.map(TranscriberBox.init)
        let raw: UnsafeMutablePointer<CChar>?
        if let box = box {
            let ctx = Unmanaged.passUnretained(box).toOpaque()
            raw = withExtendedLifetime(box) {
                lake_call(
                    method, json,
                    { ctx, pcm, n in
                        guard let ctx = ctx else { return nil }
                        let box = Unmanaged<TranscriberBox>.fromOpaque(ctx).takeUnretainedValue()
                        do {
                            let heard = try box.transcriber.transcribe(
                                UnsafeBufferPointer(start: pcm, count: n))
                            let text = String(decoding: try encoder.encode(heard), as: UTF8.self)
                            // Lake frees it with free()
                            return strdup(text)
                        } catch {
                            box.failure = error
                            return nil
                        }
                    }, ctx)
            }
        } else {
            raw = lake_call(method, json, nil, nil)
        }
        guard let raw = raw else { throw LakeError(message: "\(method): no answer") }
        defer { lake_free(raw) }
        let answer = try decoder.decode(Answer<T>.self, from: Data(String(cString: raw).utf8))
        if let error = answer.error {
            if let failure = box?.failure {
                throw LakeError(message: "\(error): \(failure)")
            }
            throw LakeError(message: error)
        }
        if let ok = answer.ok { return ok }
        // a method that answers null
        if let nothing = Nothing() as? T { return nothing }
        throw LakeError(message: "\(method): empty answer")
    }

    struct HeldArgs: Encodable {
        struct Clip: Encodable {
            var id: UInt32
            var start: UInt32
            var bytes: UInt32
            var flags: UInt8
            var stamp: BootArgs?
        }

        var library: String
        var serial: String?
        var clips: [Clip]
    }

    /// Which of a Droplet's clips the library already holds.
    public func held(serial: String?, _ clips: [(clip: ClipInfo, stamp: ClipStamp?)]) throws -> [Bool] {
        try call(
            "clip.held",
            HeldArgs(
                library: library.path, serial: serial,
                clips: clips.map {
                    .init(
                        id: $0.clip.id, start: $0.clip.start, bytes: $0.clip.bytes,
                        flags: $0.clip.flags,
                        stamp: $0.stamp.map { BootArgs(bootId: $0.bootId, bootMs: $0.bootMs) })
                }))
    }

    struct ClipCallArgs: Encodable {
        var library: String
        var scratch: String?
        var path: String
        var clip: ClipArgs
        var serial: String?
        var device: BootArgs?
        var nowUnix: UInt32
        var engine: String
        var model: String
    }

    private func clipArgs(
        _ file: URL, _ clip: ClipInfo, serial: String?, device: DeviceState?, scratch: URL?,
        _ transcriber: Transcribing
    ) -> ClipCallArgs {
        var boot: BootArgs?
        if let id = device?.bootId, let ms = device?.bootMs {
            boot = BootArgs(bootId: id, bootMs: ms)
        }
        return ClipCallArgs(
            library: library.path, scratch: scratch?.path, path: file.path, clip: ClipArgs(clip),
            serial: serial, device: boot, nowUnix: UInt32(Date().timeIntervalSince1970),
            engine: transcriber.engine, model: transcriber.model)
    }

    public struct Preview: Codable, Sendable {
        public var title: String
        public var labels: [String]
        public var text: String
        public var when: String
        public var durationMs: Int
        public var timings: CoreTimings
    }

    /// What Lake makes of one microphone of a clip. Adds nothing to the
    /// library. `scratch` is a folder outside the library it may empty.
    public func preview(
        channel file: URL, clip: ClipInfo, serial: String?, device: DeviceState?, scratch: URL,
        transcriber: Transcribing
    ) throws -> Preview {
        try call(
            "clip.preview",
            clipArgs(file, clip, serial: serial, device: device, scratch: scratch, transcriber),
            transcriber: transcriber)
    }

    /// Keeps a whole clip and makes it a memory.
    public func importClip(
        _ file: URL, clip: ClipInfo, serial: String?, device: DeviceState?,
        transcriber: Transcribing
    ) throws -> ImportedClip {
        try call(
            "clip.import",
            clipArgs(file, clip, serial: serial, device: device, scratch: nil, transcriber),
            transcriber: transcriber)
    }

    struct LibraryArgs: Encodable {
        var library: String
        var limit: Int?
    }

    /// Newest first.
    public func memories(limit: Int = 200) throws -> [MemoryBrief] {
        try call("memories.list", LibraryArgs(library: library.path, limit: limit))
    }

    struct MemoryArgs: Encodable {
        var library: String
        var id: String
        var title: String?
        var label: String?
        var on: Bool?
    }

    public func memory(_ id: String) throws -> MemoryDetail {
        try call("memory.get", MemoryArgs(library: library.path, id: id))
    }

    @discardableResult
    public func setTitle(_ id: String, _ title: String) throws -> MemoryBrief {
        try call("memory.set_title", MemoryArgs(library: library.path, id: id, title: title))
    }

    /// Turns a label on or off by hand.
    @discardableResult
    public func setLabel(_ id: String, _ label: String, on: Bool) throws -> MemoryBrief {
        try call("memory.set_label", MemoryArgs(library: library.path, id: id, label: label, on: on))
    }

    public func delete(_ id: String) throws {
        let _: Nothing = try call("memory.delete", MemoryArgs(library: library.path, id: id))
    }
}
