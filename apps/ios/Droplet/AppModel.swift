// The app's state: the library, the speech model, the Droplet (real or
// simulated) and the passes that fetch clips from it.
import DropletKit
import Foundation
import LakeBridge
import DropletSpeech
import SwiftUI
import UIKit

@MainActor
final class AppModel: ObservableObject {
    enum Ready: Equatable {
        case preparing, ready, noModel
        case failed(String)
    }

    enum Page: Hashable {
        case today, droplet, timings
    }

    enum Scenario: String, CaseIterable, Identifiable {
        case instant, radio
        var id: String { rawValue }
        var name: String { self == .instant ? Strings.scenarioInstant : Strings.scenarioRadio }
    }

    @Published var ready: Ready = .preparing
    @Published var tab: Page = .today
    @Published var memories: [MemoryBrief] = []
    /// Clips whose first words are here and whose memory is not yet.
    @Published var arriving: [ClipNotice] = []
    @Published var rows: [TimingRow] = []
    @Published var link: BluetoothLink.State = .idle
    @Published var paired = false
    @Published var fetching = false
    @Published var problem: String?
    @Published var scenario: Scenario = .radio
    @Published var speechFirst = true
    @Published var opened: [String] = []
    @Published var demoClips = 0
    /// What the last "Add clips" did, in words.
    @Published var clipsNote: String?

    let bluetooth = BluetoothLink()
    private let pairing = Pairing()
    private let notifier = Notifier()
    private var core: LakeCore?
    private var flow: ClipFlow?
    private var simulated: SimulatedDroplet?
    private var log: TimingLog?
    /// One pass at a time; a press during a pass asks for another.
    private var passes: [String: Task<Void, Never>] = [:]
    private var again: Set<String> = []

    private static var documents: URL {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    }
    private static var caches: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
    }
    var timingsFile: URL { AppModel.documents.appendingPathComponent("timings.jsonl") }
    /// Clips the person added on the phone, from Files or by AirDrop.
    private let shelf = ClipShelf(folder: AppModel.documents.appendingPathComponent("DemoClips"))

    /// Called at every launch, also the ones iOS makes in the background.
    func start() {
        notifier.onNotice = { [weak self] notice in self?.noticed(notice) }
        notifier.onOpen = { [weak self] id in
            self?.tab = .today
            self?.opened = [id]
        }
        notifier.start()
        bluetooth.onState = { [weak self] state in self?.link = state }
        bluetooth.onReady = { [weak self] in self?.sync(real: true, began: Date()) }
        bluetooth.onEvent = { [weak self] _ in self?.sync(real: true, began: Date()) }
        pairing.onActive = { [weak self] in self?.bluetooth.start() }
        pairing.onAccessory = { [weak self] id in
            self?.paired = id != nil
            self?.bluetooth.use(id)
        }
        pairing.start()
        Task { await prepare() }
    }

    private func prepare() async {
        // known before the speech model is ready, which takes a while
        demoClips = demoClipData().count
        do {
            let core = try LakeCore(library: AppModel.documents.appendingPathComponent("Lake"))
            self.core = core
            log = TimingLog(file: timingsFile)
            reload()
            guard let models = Bundle.main.resourceURL?.appendingPathComponent("Models/parakeet-v3"),
                ParakeetTranscriber.isPresent(in: models)
            else {
                ready = .noModel
                return
            }
            let transcriber = try await ParakeetTranscriber(modelFolder: models)
            let flow = ClipFlow(
                core: core, transcriber: transcriber, notifier: notifier, serial: nil,
                scratch: AppModel.caches.appendingPathComponent("preview"))
            flow.onChange = { [weak self] in
                DispatchQueue.main.async { self?.reload() }
            }
            self.flow = flow
            let clips = demoClipData()
            demoClips = clips.count
            simulated = SimulatedDroplet(clips: clips)
            ready = .ready
            // a Droplet that connected while the model loaded
            if link == .connected { sync(real: true, began: Date()) }
        } catch {
            ready = .failed("\(error)")
        }
    }

    /// Clips built into the app by a build on the person's own Mac, as a
    /// Droplet stores them. A build from GitHub carries none.
    private static func bundledClips() -> [Data] {
        guard let folder = Bundle.main.resourceURL?.appendingPathComponent("DemoClips"),
            let names = try? FileManager.default.contentsOfDirectory(atPath: folder.path)
        else { return [] }
        return names.filter { $0.hasSuffix(".drp") }.sorted().compactMap {
            try? Data(contentsOf: folder.appendingPathComponent($0))
        }
    }

    private func demoClipData() -> [Data] { AppModel.bundledClips() + shelf.clips() }

    /// Keeps clip files the person chose in Files, or sent to the app by
    /// AirDrop, for the simulated Droplet. They stay in this app.
    func addClips(_ files: [URL]) {
        let inbox = AppModel.documents.appendingPathComponent("Inbox").standardizedFileURL.path
        var added = 0, known = 0, refused = 0, unread = 0
        for file in files {
            let scoped = file.startAccessingSecurityScopedResource()
            do {
                if try shelf.add(file) { added += 1 } else { known += 1 }
            } catch ClipShelf.Refusal.notAClip {
                refused += 1
            } catch {
                unread += 1
            }
            if scoped { file.stopAccessingSecurityScopedResource() }
            // a file sent to the app arrives as a copy of the app's own
            if file.standardizedFileURL.path.hasPrefix(inbox + "/") {
                try? FileManager.default.removeItem(at: file)
            }
        }
        let clips = demoClipData()
        demoClips = clips.count
        simulated?.load(clips)
        clipsNote = Strings.clipsAdded(added, known: known, refused: refused, unread: unread)
        // where what just happened is said, also for a file sent from another app
        tab = .droplet
    }

    func reload() {
        guard let core = core else { return }
        Task.detached {
            let list = (try? core.memories()) ?? []
            await MainActor.run {
                self.memories = list
                self.rows = self.log?.rows().reversed() ?? []
            }
        }
    }

    private func noticed(_ notice: ClipNotice) {
        arriving.removeAll { $0.id == notice.id }
        if notice.stage == .preview { arriving.append(notice) }
    }

    // ---- fetching ----

    func simulatePress() {
        // nothing to play is said on the page, not recorded as a silent memory
        guard let simulated = simulated, demoClips > 0 else { return }
        // about what an iPhone gets from the Droplet's radio (docs/IOS.md)
        simulated.bitsPerSecond = scenario == .radio ? 600_000 : nil
        simulated.press()
        sync(real: false, began: Date())
    }

    private func sync(real: Bool, began: Date) {
        let name = real ? "bluetooth" : "simulated"
        if passes[name] != nil {
            again.insert(name)
            return
        }
        guard let flow = flow else { return }
        let source: PacketLink
        if real {
            source = bluetooth
        } else if let simulated = simulated {
            source = simulated
        } else {
            return
        }
        let options = SyncOptions(
            scenario: real ? "droplet" : scenario.rawValue, link: name, speechFirst: speechFirst)
        let puller = Puller(folder: AppModel.documents.appendingPathComponent("incoming/\(name)"))
        try? FileManager.default.createDirectory(at: puller.folder, withIntermediateDirectories: true)
        let log = log
        fetching = true
        // iOS gives a background launch about ten seconds; this asks for the
        // rest of what it is willing to give
        let background = UIApplication.shared.beginBackgroundTask(withName: "droplet-sync")
        passes[name] = Task {
            var failure: String?
            do {
                let rows = try await syncOnce(
                    client: DropletClient(link: source), puller: puller, sink: flow,
                    options: options, log: log, began: began)
                failure = rows.compactMap(\.failure).last
            } catch {
                failure = "\(error)"
            }
            UIApplication.shared.endBackgroundTask(background)
            self.finished(name, real: real, failure: failure)
        }
    }

    private func finished(_ name: String, real: Bool, failure: String?) {
        passes[name] = nil
        fetching = !passes.isEmpty
        if let failure = failure { problem = failure }
        // first words whose clip did not arrive whole: gone until it does
        if passes.isEmpty { arriving.removeAll() }
        reload()
        if again.remove(name) != nil, failure == nil {
            sync(real: real, began: Date())
        }
    }

    // ---- the Droplet ----

    func pair() { pairing.showPicker() }
    func forget() { pairing.forget() }

    // ---- memories ----

    func detail(_ id: String) async -> MemoryDetail? {
        guard let core = core else { return nil }
        return await Task.detached { try? core.memory(id) }.value
    }

    func rename(_ id: String, to title: String) {
        guard let core = core else { return }
        Task.detached {
            _ = try? core.setTitle(id, title)
            await self.reload()
        }
    }

    func delete(_ id: String) {
        guard let core = core else { return }
        opened.removeAll { $0 == id }
        Task.detached {
            try? core.delete(id)
            await self.reload()
        }
    }

    func clearTimings() {
        try? FileManager.default.removeItem(at: timingsFile)
        rows = []
    }
}
