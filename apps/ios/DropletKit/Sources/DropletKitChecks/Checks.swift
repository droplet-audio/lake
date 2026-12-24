// The checks of DropletKit and LakeBridge, as plain functions, so that they
// run under XCTest (Tests/DropletKitTests) and, where XCTest is not to be
// had, from `swift run droplet-kit-check`.
import DropletKit
import Foundation
import LakeBridge

public struct CheckFailure: Error, CustomStringConvertible {
    public let description: String
}

func expect(
    _ condition: @autoclosure () throws -> Bool, _ what: @autoclosure () -> String,
    file: StaticString = #fileID, line: UInt = #line
) throws {
    if try !condition() {
        throw CheckFailure(description: "\(file):\(line): \(what())")
    }
}

func expectEqual<T: Equatable>(
    _ a: T, _ b: T, _ what: @autoclosure () -> String = "", file: StaticString = #fileID,
    line: UInt = #line
) throws {
    if a != b {
        throw CheckFailure(description: "\(file):\(line): \(what()) \(a) is not \(b)")
    }
}

func scratchFolder(_ name: String) throws -> URL {
    let url = FileManager.default.temporaryDirectory
        .appendingPathComponent("droplet-kit-\(name)-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

/// A recogniser that always hears the same sentence.
struct FixedTranscriber: Transcribing {
    let engine = "check"
    let model = "fixed"
    var sentence = "Remind me to call the dentist tomorrow."

    func transcribe(_ samples: UnsafeBufferPointer<Float>) throws -> HeardTranscript {
        let words = sentence.split(separator: " ").enumerated().map { i, w in
            HeardTranscript.Word(startMs: i * 300, endMs: i * 300 + 250, text: String(w))
        }
        return HeardTranscript(language: "en", words: words)
    }
}

struct BrokenTranscriber: Transcribing {
    struct Broke: Error {}
    let engine = "check"
    let model = "broken"
    func transcribe(_ samples: UnsafeBufferPointer<Float>) throws -> HeardTranscript {
        throw Broke()
    }
}

final class Notices: Notifying, @unchecked Sendable {
    private let lock = NSLock()
    private var all: [ClipNotice] = []
    func show(_ notice: ClipNotice) async { add(notice) }
    private func add(_ notice: ClipNotice) {
        lock.lock()
        all.append(notice)
        lock.unlock()
    }
    var seen: [ClipNotice] {
        lock.lock()
        defer { lock.unlock() }
        return all
    }
}

/// A sink that keeps nothing: for checks of the fetching alone.
final class CountingSink: ClipSink, @unchecked Sendable {
    private let lock = NSLock()
    private var keptFiles: [Data] = []
    private var previewFiles: [Data] = []
    private var heldKeys: Set<String> = []

    var kept: [Data] { lock.lock(); defer { lock.unlock() }; return keptFiles }
    var previews: [Data] { lock.lock(); defer { lock.unlock() }; return previewFiles }

    func held(_ clips: [(clip: ClipInfo, stamp: ClipStamp?)]) async throws -> [Bool] {
        lock.lock()
        defer { lock.unlock() }
        return clips.map { heldKeys.contains(clipKey($0.clip, $0.stamp)) }
    }

    func preview(channel file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
    {
        let data = try Data(contentsOf: file)
        lock.lock()
        previewFiles.append(data)
        lock.unlock()
        return nil
    }

    func keep(clip file: URL, key: String, clip: ClipInfo, device: DeviceState?)
        async throws -> Double?
    {
        let data = try Data(contentsOf: file)
        lock.lock()
        keptFiles.append(data)
        heldKeys.insert(key)
        lock.unlock()
        return nil
    }
}

// ---- the protocol ----

func checkCRC() throws {
    // the CRC-32 every zip file uses
    try expectEqual(crc32(Data("123456789".utf8)), 0xCBF4_3926, "crc32")
    try expectEqual(crc32(Data()), 0, "crc32 of nothing")
}

func checkRequestBytes() throws {
    let q = Request(.readChannel, seq: 7, [3, 1_800_000_000, 16_384, 1 << 24 | 16_384])
    let b = q.bytes
    try expectEqual(b.count, Wire.requestLength, "request length")
    try expectEqual(Array(b.prefix(4)), Array("DRQ1".utf8), "magic")
    try expectEqual(b[4], 12, "command")
    try expectEqual(Request(parsing: b), q, "round trip")
    try expect(Request(parsing: b.dropLast()) == nil, "a short write is no request")
}

func checkAssemblerAtEveryPacketSize() throws {
    var payload = Data()
    for i in 0..<5000 { payload.append(UInt8(truncatingIfNeeded: i &* 31)) }
    let q = Request(.read, seq: 9, [1, 2, 0, 5000])
    let answer = Response(command: q.command, seq: q.seq, status: 0, payload: payload)
    for size in [20, 23, 100, 182, 244, 247, 495, 512, 6000] {
        var assembler = ResponseAssembler(expecting: q)
        var got: Response?
        var at = 0
        let bytes = answer.bytes
        while at < bytes.count {
            let end = min(at + size, bytes.count)
            got = try assembler.feed(bytes.subdata(in: at..<end))
            at = end
            if at < bytes.count { try expect(got == nil, "whole too early at \(size)") }
        }
        try expectEqual(got, answer, "packets of \(size)")
    }
}

func checkAssemblerSkipsAnAbandonedAnswer() throws {
    // packets of an earlier answer still in the air are not ours
    let old = Response(command: 3, seq: 4, status: 0, payload: Data(repeating: 1, count: 600))
    let q = Request(.read, seq: 5, [1, 2, 0, 10])
    let mine = Response(command: 3, seq: 5, status: 0, payload: Data(repeating: 2, count: 10))
    var assembler = ResponseAssembler(expecting: q)
    let stale = old.bytes
    try expect(try assembler.feed(stale.subdata(in: 244..<488)) == nil, "stale packet taken")
    try expect(try assembler.feed(stale.subdata(in: 488..<stale.count)) == nil, "stale tail taken")
    try expectEqual(try assembler.feed(mine.bytes), mine, "our answer after stale packets")
}

func checkAssemblerCatchesDamage() throws {
    let q = Request(.read, seq: 2, [1, 2, 0, 100])
    var bytes = Response(
        command: 3, seq: 2, status: 0, payload: Data(repeating: 7, count: 100)
    ).bytes
    bytes[40] ^= 0x10
    var assembler = ResponseAssembler(expecting: q)
    do {
        _ = try assembler.feed(bytes)
        throw CheckFailure(description: "a damaged answer was accepted")
    } catch let e as ProtocolError {
        try expectEqual(e, .checksum, "damage")
    }
}

func checkChannelStream() throws {
    // stamp, then two frame pairs: left 3+2 bytes, right 1+4 bytes
    var clip = SimulatedDroplet.silentClip(seconds: 0)
    let stamp = clip
    func pair(_ l: [UInt8], _ r: [UInt8]) {
        clip.append(contentsOf: [UInt8(l.count), 0, UInt8(r.count), 0])
        clip.append(contentsOf: l)
        clip.append(contentsOf: r)
    }
    pair([1, 2, 3], [9])
    pair([4, 5], [8, 7, 6, 5])
    var left = stamp
    left.append(contentsOf: [3, 0, 0, 0, 1, 2, 3, 2, 0, 0, 0, 4, 5])
    var right = stamp
    right.append(contentsOf: [1, 0, 0, 0, 9, 4, 0, 0, 0, 8, 7, 6, 5])
    try expectEqual(channelStream(of: clip, channel: 0), left, "left")
    try expectEqual(channelStream(of: clip, channel: 1), right, "right")
    // a torn last pair is left out
    try expectEqual(channelStream(of: clip.dropLast(2), channel: 0), left.dropLast(6), "torn")
}

func checkEventBytes() throws {
    let bytes = Data([1, 0, 0, 0, 5, 0, 0, 0, 0x00, 0x5E, 0x4A, 0x6B])
    let e = DropletEvent(parsing: bytes)
    try expectEqual(e, DropletEvent(kind: 1, clipId: 5, start: 0x6B4A_5E00), "event")
    try expect(DropletEvent(parsing: bytes.dropLast()) == nil, "short event")
}

// ---- fetching ----

func waitUntil(_ seconds: Double = 5, _ done: () -> Bool) async {
    let end = Date().addingTimeInterval(seconds)
    while !done() && Date() < end {
        try? await Task.sleep(nanoseconds: 2_000_000)
    }
}

func checkPullWholeAndChannel() async throws {
    let clip = SimulatedDroplet.silentClip(seconds: 400)  // 120 kB: several pieces
    for size in [20, 244, 495] {
        let droplet = SimulatedDroplet(clips: [clip], packetSize: size)
        droplet.press()
        let client = DropletClient(link: droplet)
        let folder = try scratchFolder("pull")
        let puller = Puller(folder: folder, piece: size == 20 ? 4096 : Wire.piece)
        let info = try await client.clips()[0]
        let stamp = try await client.stamp(of: info)
        try expect(stamp != nil, "stamp")
        let key = clipKey(info, stamp)
        let whole = try Data(contentsOf: try await puller.pull(.whole, of: info, key: key, from: client))
        try expectEqual(whole.count, Int(info.bytes), "whole length at \(size)")
        try expectEqual(whole.dropFirst(36), clip.dropFirst(36), "whole bytes at \(size)")
        let left = try Data(
            contentsOf: try await puller.pull(.channel(0), of: info, key: key, from: client))
        try expectEqual(left, channelStream(of: whole, channel: 0), "left at \(size)")
        try expect(!droplet.received.contains(4), "DELETE was sent")
        try? FileManager.default.removeItem(at: folder)
    }
}

func checkResumeAfterTheLinkDrops() async throws {
    let clip = SimulatedDroplet.silentClip(seconds: 400)
    let droplet = SimulatedDroplet(clips: [clip])
    droplet.press()
    let client = DropletClient(link: droplet)
    await client.setPacketTimeout(2)
    let folder = try scratchFolder("resume")
    let puller = Puller(folder: folder)
    let info = try await client.clips()[0]
    let key = clipKey(info, try await client.stamp(of: info))

    droplet.dropLink(afterPackets: 200)  // about 48 kB in
    do {
        _ = try await puller.pull(.whole, of: info, key: key, from: client)
        throw CheckFailure(description: "the pull survived a dropped link")
    } catch let e as LinkError {
        try expectEqual(e, .lost, "what a dropped link throws")
    }
    let had = puller.have(key, .whole)
    try expect(had > 0 && had < Int(info.bytes), "nothing kept of the interrupted pull: \(had)")
    try expectEqual(had % Wire.piece, 0, "only whole, checked pieces are kept")

    droplet.reconnect()
    let before = droplet.received.count
    let whole = try Data(contentsOf: try await puller.pull(.whole, of: info, key: key, from: client))
    try expectEqual(whole.dropFirst(36), clip.dropFirst(36), "the resumed clip")
    let reads = droplet.received.count - before
    let needed = (Int(info.bytes) - had + Wire.piece - 1) / Wire.piece
    try expect(reads <= needed + 1, "resume fetched again what it had: \(reads) reads for \(needed)")
    try? FileManager.default.removeItem(at: folder)
}

func checkSyncFetchesNewClipsOnce() async throws {
    let droplet = SimulatedDroplet(clips: [
        SimulatedDroplet.silentClip(seconds: 3), SimulatedDroplet.silentClip(seconds: 5),
    ])
    droplet.press()
    droplet.press()
    let client = DropletClient(link: droplet)
    let folder = try scratchFolder("sync")
    let puller = Puller(folder: folder)
    let sink = CountingSink()
    let log = TimingLog(file: folder.appendingPathComponent("timings.jsonl"))
    let rows = try await syncOnce(
        client: client, puller: puller, sink: sink,
        options: SyncOptions(scenario: "check", link: "simulated"), log: log)
    try expectEqual(rows.count, 2, "rows")
    try expectEqual(sink.kept.count, 2, "kept")
    try expectEqual(sink.previews.count, 2, "previews")
    try expectEqual(sink.previews[0], channelStream(of: sink.kept[0], channel: 0), "preview is mic one")
    try expect(rows.allSatisfy { $0.failure == nil && $0.firstTextMs != nil }, "\(rows)")
    try expectEqual(log.rows().count, 2, "logged rows")
    try expect(droplet.received.contains(Command.setTime.rawValue), "the clock was not set")
    // nothing waits in the folder but the log
    let left = try FileManager.default.contentsOfDirectory(atPath: folder.path)
    try expectEqual(left, ["timings.jsonl"], "left behind")

    // again: nothing new, nothing fetched
    let again = try await syncOnce(
        client: client, puller: puller, sink: sink,
        options: SyncOptions(scenario: "check", link: "simulated"))
    try expectEqual(again.count, 0, "second pass")
    droplet.press()
    let third = try await syncOnce(
        client: client, puller: puller, sink: sink,
        options: SyncOptions(scenario: "check", link: "simulated"))
    try expectEqual(third.count, 1, "third pass")
    try expect(!droplet.received.contains(4), "DELETE was sent")
    try? FileManager.default.removeItem(at: folder)
}

func checkSyncWithoutReadChannel() async throws {
    let droplet = SimulatedDroplet(clips: [SimulatedDroplet.silentClip(seconds: 3)])
    droplet.withoutReadChannel = true
    droplet.press()
    let folder = try scratchFolder("old")
    let sink = CountingSink()
    let rows = try await syncOnce(
        client: DropletClient(link: droplet), puller: Puller(folder: folder), sink: sink,
        options: SyncOptions(scenario: "check", link: "simulated"))
    try expectEqual(rows.count, 1, "rows")
    try expect(rows[0].failure == nil, "\(rows[0].failure ?? "")")
    try expectEqual(sink.previews.count, 0, "previews")
    try expectEqual(sink.kept.count, 1, "kept")
    try? FileManager.default.removeItem(at: folder)
}

func checkAddedClipsAreServed() async throws {
    let root = try scratchFolder("shelf")
    let shelf = ClipShelf(folder: root.appendingPathComponent("DemoClips"))
    try expectEqual(shelf.clips().count, 0, "an empty shelf")
    // a file that is no recording is refused and leaves nothing behind
    let other = root.appendingPathComponent("notes.txt")
    try Data("not a clip".utf8).write(to: other)
    do {
        try shelf.add(other)
        throw CheckFailure(description: "a text file was taken for a clip")
    } catch ClipShelf.Refusal.notAClip {}
    try expectEqual(shelf.clips().count, 0, "after a refusal")
    // a clip is kept once, however often it is added
    let long = SimulatedDroplet.silentClip(seconds: 3)
    let file = root.appendingPathComponent("0001.drp")
    try long.write(to: file)
    try expect(try shelf.add(file), "a new clip")
    try expect(try !shelf.add(file), "the same clip again")
    try expectEqual(shelf.clips(), [long], "what the shelf holds")
    // the firmware's host tool saves the same recording behind a "DRP1"
    // header: it is taken, and kept as the Droplet stores it
    func hostFile(_ recording: Data) -> Data {
        func le(_ v: UInt32, _ bytes: Int) -> [UInt8] { (0..<bytes).map { UInt8(v >> (8 * UInt32($0)) & 0xff) } }
        // version, header length, id, start, duration, bytes, flags, channels, frame ms, rate, spare
        let head: [(UInt32, Int)] = [
            (1, 2), (32, 2), (7, 4), (1_700_000_000, 4), (2000, 4), (UInt32(recording.count), 4), (0, 1), (2, 1),
            (20, 2), (16000, 4), (0, 4),
        ]
        return Data("DRP1".utf8) + Data(head.flatMap { le($0.0, $0.1) }) + recording
    }
    let short = SimulatedDroplet.silentClip(seconds: 2)
    let host = root.appendingPathComponent("1700000000_7.drp")
    try hostFile(short).write(to: host)
    let fromHost = ClipShelf(folder: root.appendingPathComponent("FromTheHostTool"))
    try expect(try fromHost.add(host), "a clip saved by the host tool")
    try expectEqual(fromHost.clips(), [short], "the recording kept")
    try short.write(to: host)
    try expect(try !fromHost.add(host), "the same clip, in the other file form")
    // a header with nothing behind it is no clip
    try hostFile(Data()).write(to: host)
    do {
        try fromHost.add(host)
        throw CheckFailure(description: "an empty host file was taken for a clip")
    } catch ClipShelf.Refusal.notAClip {}

    // a Droplet that had only silence serves the added clip from the next press on
    let droplet = SimulatedDroplet(clips: [SimulatedDroplet.silentClip(seconds: 1)])
    droplet.press()
    droplet.load(shelf.clips())
    droplet.press()
    let client = DropletClient(link: droplet)
    let clips = try await client.clips()
    try expectEqual(clips.map(\.durationMs), [1000, 3000], "the clips' lengths")
    let puller = Puller(folder: root.appendingPathComponent("pull"))
    try FileManager.default.createDirectory(at: puller.folder, withIntermediateDirectories: true)
    let stamp = try await client.stamp(of: clips[1])
    let whole = try Data(
        contentsOf: try await puller.pull(.whole, of: clips[1], key: clipKey(clips[1], stamp), from: client))
    try expectEqual(whole.dropFirst(36), long.dropFirst(36), "the added clip's bytes")
    try? FileManager.default.removeItem(at: root)
}

func checkEventReachesTheApp() async throws {
    let droplet = SimulatedDroplet(clips: [SimulatedDroplet.silentClip(seconds: 1)])
    let box = Notices()
    droplet.onEvent = { e in
        Task { await box.show(ClipNotice(id: "\(e.clipId)", stage: .final, label: "", title: "", text: "")) }
    }
    let sent = droplet.press()
    await waitUntil { box.seen.count == 1 }
    try expectEqual(box.seen.first?.id, sent.map { "\($0.clipId)" }, "event")
}

// ---- Lake's core ----

func checkWordsBecomeSegments() throws {
    func w(_ s: Int, _ e: Int, _ t: String) -> HeardTranscript.Word {
        .init(startMs: s, endMs: e, text: t)
    }
    let t = HeardTranscript(
        language: "en",
        words: [w(0, 200, "Call"), w(250, 500, "Sam."), w(1500, 1700, "Then"), w(1750, 1900, "lunch.")])
    try expectEqual(t.segments.map(\.text), ["Call Sam.", "Then lunch."], "segments")
    try expectEqual(t.segments[1].startMs, 1500, "start")
    try expectEqual(t.segments[1].words.count, 2, "words")
    try expectEqual(HeardTranscript(language: nil, words: []).segments.count, 0, "silence")
}

func checkAClipBecomesAMemory() async throws {
    let root = try scratchFolder("lake")
    let core = try LakeCore(library: root.appendingPathComponent("Lake"))
    let notices = Notices()
    let flow = ClipFlow(
        core: core, transcriber: FixedTranscriber(), notifier: notices, serial: "CHECK0001",
        scratch: root.appendingPathComponent("preview"))
    let droplet = SimulatedDroplet(clips: [SimulatedDroplet.silentClip(seconds: 4)])
    droplet.press()
    let client = DropletClient(link: droplet)
    let puller = Puller(folder: root.appendingPathComponent("incoming"))
    try FileManager.default.createDirectory(at: puller.folder, withIntermediateDirectories: true)
    let rows = try await syncOnce(
        client: client, puller: puller, sink: flow,
        options: SyncOptions(scenario: "check", link: "simulated"))
    try expectEqual(rows.count, 1, "rows")
    try expect(rows[0].failure == nil, "sync failed: \(rows[0].failure ?? "")")

    // shown twice: first from one microphone, then the kept memory
    let seen = notices.seen
    try expectEqual(seen.map(\.stage), [.preview, .final], "notices")
    try expectEqual(seen[0].id, seen[1].id, "the final notice replaces the preview")
    try expectEqual(seen[0].label, "reminder", "preview label, from Lake's rules")
    try expectEqual(seen[1].label, "reminder", "final label")
    try expect(seen[1].text.contains("dentist"), "text: \(seen[1].text)")
    try expect(seen[0].memoryId == nil && seen[1].memoryId != nil, "memory ids")

    // the preview left nothing in the library
    let list = try core.memories()
    try expectEqual(list.count, 1, "memories")
    try expectEqual(list[0].id, seen[1].memoryId ?? "", "the memory")
    try expectEqual(list[0].source, "droplet", "source")
    try expect(list[0].durationMs > 3500 && list[0].durationMs < 4500, "duration \(list[0].durationMs)")
    let detail = try core.memory(list[0].id)
    try expectEqual(detail.transcript?.engine, "check", "engine")
    try expect(detail.audio.map { FileManager.default.fileExists(atPath: $0) } ?? false, "audio file")

    // the library holds it now: a second pass asks for nothing
    let before = droplet.received.filter { $0 == Command.read.rawValue }.count
    let again = try await syncOnce(
        client: client, puller: puller, sink: flow,
        options: SyncOptions(scenario: "check", link: "simulated"))
    try expectEqual(again.count, 0, "second pass")
    // (the stamp of each listed clip is one small READ)
    try expectEqual(droplet.received.filter { $0 == Command.read.rawValue }.count, before + 1, "reads")

    // the person's edits
    let renamed = try core.setTitle(list[0].id, "Dentist")
    try expectEqual(renamed.title, "Dentist", "title")
    let unlabelled = try core.setLabel(list[0].id, "reminder", on: false)
    try expect(!unlabelled.labels.contains("reminder"), "labels \(unlabelled.labels)")
    try core.delete(list[0].id)
    try expectEqual(try core.memories().count, 0, "after delete")
    try expect(!droplet.received.contains(4), "DELETE was sent")
    try? FileManager.default.removeItem(at: root)
}

func checkAFailingRecogniserIsAnAnswer() async throws {
    let root = try scratchFolder("lake-fail")
    let core = try LakeCore(library: root.appendingPathComponent("Lake"))
    let file = root.appendingPathComponent("clip.drp")
    let clip = SimulatedDroplet.silentClip(seconds: 2)
    try clip.write(to: file)
    let info = ClipInfo(id: 1, start: 1_800_000_000, durationMs: 2000, bytes: UInt32(clip.count))
    do {
        _ = try core.importClip(
            file, clip: info, serial: nil, device: nil, transcriber: BrokenTranscriber())
        throw CheckFailure(description: "a failing recogniser made a memory")
    } catch let e as LakeError {
        try expect(e.message.contains("Broke"), "the reason is lost: \(e.message)")
    }
    // the clip itself was kept all the same: it is held, and nothing is lost
    try expectEqual(try core.held(serial: nil, [(info, ClipStamp(parsing: clip))]), [true], "held")
    do {
        _ = try core.memory("nope")
        throw CheckFailure(description: "a memory that is not there was found")
    } catch is LakeError {}
    try? FileManager.default.removeItem(at: root)
}

public struct Check: Sendable {
    public let name: String
    public let run: @Sendable () async throws -> Void
}

/// Checks that need nothing but this package.
public let protocolChecks: [Check] = [
    Check(name: "crc", run: checkCRC),
    Check(name: "request bytes", run: checkRequestBytes),
    Check(name: "answers assemble at every packet size", run: checkAssemblerAtEveryPacketSize),
    Check(name: "an abandoned answer is skipped", run: checkAssemblerSkipsAnAbandonedAnswer),
    Check(name: "a damaged answer is refused", run: checkAssemblerCatchesDamage),
    Check(name: "one microphone's stream", run: checkChannelStream),
    Check(name: "event bytes", run: checkEventBytes),
    Check(name: "words become segments", run: checkWordsBecomeSegments),
    Check(name: "whole clip and one channel arrive intact", run: checkPullWholeAndChannel),
    Check(name: "a fetch resumes after the link drops", run: checkResumeAfterTheLinkDrops),
    Check(name: "sync fetches each new clip once", run: checkSyncFetchesNewClipsOnce),
    Check(name: "sync without READ_CHANNEL", run: checkSyncWithoutReadChannel),
    Check(name: "a press reaches the app", run: checkEventReachesTheApp),
    Check(name: "clips a person adds are served", run: checkAddedClipsAreServed),
]

/// Checks that run Lake's core (liblake_ffi).
public let lakeChecks: [Check] = [
    Check(name: "a clip becomes a memory", run: checkAClipBecomesAMemory),
    Check(name: "a failing recogniser is an answer", run: checkAFailingRecogniserIsAnAnswer),
]
