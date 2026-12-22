import AVFoundation
import LakeBridge
import SwiftUI

/// Plays a memory's audio and says where it is, for the highlight.
@MainActor
final class Playback: ObservableObject {
    @Published var playing = false
    @Published var positionMs = 0
    private var player: AVAudioPlayer?
    private var timer: Timer?

    func load(_ path: String) {
        try? AVAudioSession.sharedInstance().setCategory(.playback)
        player = try? AVAudioPlayer(contentsOf: URL(fileURLWithPath: path))
        player?.prepareToPlay()
    }

    var available: Bool { player != nil }

    func toggle() {
        guard let player = player else { return }
        if player.isPlaying {
            player.pause()
        } else {
            player.play()
        }
        watch()
    }

    func jump(toMs ms: Int) {
        guard let player = player else { return }
        player.currentTime = Double(ms) / 1000
        if !player.isPlaying { player.play() }
        watch()
    }

    func stop() {
        player?.stop()
        timer?.invalidate()
        playing = false
    }

    private func watch() {
        timer?.invalidate()
        playing = player?.isPlaying ?? false
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self = self, let player = self.player else { return }
                self.positionMs = Int(player.currentTime * 1000)
                if !player.isPlaying {
                    self.playing = false
                    self.timer?.invalidate()
                }
            }
        }
    }
}

struct MemoryView: View {
    let id: String
    @EnvironmentObject var model: AppModel
    @StateObject private var playback = Playback()
    @State private var detail: MemoryDetail?
    @State private var cloud = false
    @State private var renaming = false
    @State private var deleting = false
    @State private var title = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            if let detail = detail {
                VStack(alignment: .leading, spacing: 16) {
                    HStack {
                        ForEach(detail.brief.labels, id: \.self) { LabelChip(label: $0) }
                        Spacer()
                        if let date = memoryDate(detail.brief.when) {
                            Text(date, format: .dateTime.weekday().hour().minute())
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Text(detail.brief.title).font(.title2.weight(.semibold))
                    if detail.brief.startEstimated {
                        Text(Strings.estimatedTime).font(.caption).foregroundStyle(.secondary)
                    }
                    if playback.available {
                        Button {
                            playback.toggle()
                        } label: {
                            Label(
                                playback.playing ? Strings.pause : Strings.play,
                                systemImage: playback.playing ? "pause.fill" : "play.fill"
                            )
                            .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent)
                    }
                    let segments = detail.transcript?.segments ?? []
                    if segments.isEmpty {
                        Text(Strings.noTranscript).foregroundStyle(.secondary)
                    }
                    ForEach(Array(segments.enumerated()), id: \.offset) { _, segment in
                        segmentText(segment)
                            .onTapGesture { playback.jump(toMs: segment.startMs) }
                    }
                    Button(Strings.askCloud) { cloud = true }
                        .buttonStyle(.bordered)
                }
                .padding()
            } else {
                ProgressView().padding(.top, 60)
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Menu {
                Button(Strings.rename) {
                    title = detail?.brief.title ?? ""
                    renaming = true
                }
                Button(Strings.delete, role: .destructive) { deleting = true }
            } label: {
                Image(systemName: "ellipsis.circle")
            }
        }
        .alert(Strings.rename, isPresented: $renaming) {
            TextField(Strings.title, text: $title)
            Button(Strings.save) {
                model.rename(id, to: title)
                detail?.brief.title = title
            }
            Button(Strings.cancel, role: .cancel) {}
        }
        .confirmationDialog(Strings.deleteQuestion, isPresented: $deleting, titleVisibility: .visible) {
            Button(Strings.delete, role: .destructive) {
                playback.stop()
                model.delete(id)
                dismiss()
            }
        }
        .sheet(isPresented: $cloud) {
            CloudSheet(text: detail?.brief.text ?? "").presentationDetents([.medium, .large])
        }
        .task {
            detail = await model.detail(id)
            if let audio = detail?.audio { playback.load(audio) }
        }
        .onDisappear { playback.stop() }
    }

    /// The words of a segment, the one being spoken marked.
    private func segmentText(_ segment: HeardTranscript.Segment) -> Text {
        guard playback.playing, !segment.words.isEmpty else { return Text(segment.text) }
        var out = Text("")
        for (i, word) in segment.words.enumerated() {
            let now = playback.positionMs >= word.startMs && playback.positionMs < word.endMs
            let piece = Text(word.text + (i + 1 < segment.words.count ? " " : ""))
            out = out + (now ? piece.bold().foregroundColor(.accentColor) : piece)
        }
        return out
    }
}
