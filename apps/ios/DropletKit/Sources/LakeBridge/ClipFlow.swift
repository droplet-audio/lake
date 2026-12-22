// What happens to a clip once its bytes are on the phone: first words from
// one microphone, shown at once; then the whole clip, kept and made a memory
// by Lake's own pipeline. The app gives it a recogniser and a way to notify.
import DropletKit
import Foundation

/// What the person is shown about a clip. The same `id` again replaces the
/// earlier one (the preview becomes the final memory).
public struct ClipNotice: Equatable, Sendable {
    public enum Stage: Equatable, Sendable {
        /// From one microphone, before the clip is in the library.
        case preview
        /// The memory, as kept.
        case final
    }

    public var id: String
    public var stage: Stage
    /// The label that names it best: "reminder", "memory"...
    public var label: String
    public var title: String
    public var text: String
    /// The memory to open, once it exists.
    public var memoryId: String?

    public init(
        id: String, stage: Stage, label: String, title: String, text: String,
        memoryId: String? = nil
    ) {
        self.id = id
        self.stage = stage
        self.label = label
        self.title = title
        self.text = text
        self.memoryId = memoryId
    }
}

public protocol Notifying: Sendable {
    func show(_ notice: ClipNotice) async
}

/// The label a notification leads with: the most specific one that is on.
public func leadingLabel(_ labels: [String]) -> String {
    for known in ["reminder", "research", "conversation"] where labels.contains(known) {
        return known
    }
    return labels.first { $0 != "memory" } ?? "memory"
}

public final class ClipFlow: ClipSink, @unchecked Sendable {
    public let core: LakeCore
    let transcriber: Transcribing
    let notifier: Notifying
    /// The Droplet's serial number, when the link knows it.
    public var serial: String?
    let scratch: URL
    /// Called after the library changed.
    public var onChange: (@Sendable () -> Void)?
    /// Lake's calls block (the recogniser runs inside them), so they get a
    /// thread of their own, one at a time.
    private let queue = DispatchQueue(label: "audio.droplet.lake-core")

    private func onQueue<T>(_ work: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<T, Error>) in
            queue.async {
                done.resume(with: Result { try work() })
            }
        }
    }

    /// `scratch`: a folder outside the library that previews may empty.
    public init(
        core: LakeCore, transcriber: Transcribing, notifier: Notifying, serial: String?,
        scratch: URL
    ) {
        self.core = core
        self.transcriber = transcriber
        self.notifier = notifier
        self.serial = serial
        self.scratch = scratch
    }

    public func held(_ clips: [(clip: ClipInfo, stamp: ClipStamp?)]) async throws -> [Bool] {
        let (core, serial) = (core, serial)
        return try await onQueue { try core.held(serial: serial, clips) }
    }

    public func preview(channel file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
    {
        let (core, serial, scratch, transcriber) = (core, serial, scratch, transcriber)
        let p = try await onQueue {
            try core.preview(
                channel: file, clip: clip, serial: serial, device: device, scratch: scratch,
                transcriber: transcriber)
        }
        await notifier.show(
            ClipNotice(
                id: key, stage: .preview, label: leadingLabel(p.labels), title: p.title,
                text: p.text, memoryId: nil))
        return p.timings.recogniserMs
    }

    public func keep(clip file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
    {
        let (core, serial, transcriber) = (core, serial, transcriber)
        let kept = try await onQueue {
            try core.importClip(
                file, clip: clip, serial: serial, device: device, transcriber: transcriber)
        }
        await notifier.show(
            ClipNotice(
                id: key, stage: .final, label: leadingLabel(kept.memory.labels),
                title: kept.memory.title, text: kept.memory.text, memoryId: kept.memory.id))
        onChange?()
        return kept.timings.recogniserMs
    }
}
