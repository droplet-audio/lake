import LakeBridge
import SwiftUI

struct LabelChip: View {
    let label: String

    var body: some View {
        Text(Strings.label(label))
            .font(.caption.weight(.semibold))
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(label == "reminder" ? Color.orange.opacity(0.2) : Color.secondary.opacity(0.15))
            .clipShape(Capsule())
    }
}

func memoryDate(_ when: String) -> Date? {
    let plain = ISO8601DateFormatter()
    if let d = plain.date(from: when) { return d }
    let fractional = ISO8601DateFormatter()
    fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return fractional.date(from: when)
}

struct TodayView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        List {
            switch model.ready {
            case .preparing:
                Section {
                    HStack(spacing: 12) {
                        ProgressView()
                        VStack(alignment: .leading) {
                            Text(Strings.preparing)
                            Text(Strings.preparingFirstTime).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            case .noModel:
                Section { Text(Strings.noModel).foregroundStyle(.red) }
            case .failed(let why):
                Section { Text(Strings.failed(why)).foregroundStyle(.red) }
            case .ready:
                EmptyView()
            }
            if !model.arriving.isEmpty {
                Section(Strings.arriving) {
                    ForEach(model.arriving, id: \.id) { notice in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                LabelChip(label: notice.label)
                                Spacer()
                                ProgressView()
                            }
                            Text(notice.text.isEmpty ? Strings.noTranscript : notice.text)
                            Text(Strings.firstWords).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            if model.memories.isEmpty && model.arriving.isEmpty && model.ready == .ready {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(Strings.emptyTitle).font(.headline)
                        Text(model.demoClips == 0 ? Strings.emptyBodyNoClips : Strings.emptyBody)
                            .foregroundStyle(.secondary)
                        if model.demoClips == 0 {
                            Button(Strings.goAddClips) { model.tab = .droplet }
                        }
                    }
                }
            }
            Section {
                ForEach(model.memories) { memory in
                    NavigationLink(value: memory.id) { MemoryRow(memory: memory) }
                }
                .onDelete { offsets in
                    for i in offsets { model.delete(model.memories[i].id) }
                }
            }
        }
        .navigationTitle(Strings.today)
        .refreshable { model.reload() }
    }
}

struct MemoryRow: View {
    let memory: MemoryBrief

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                ForEach(memory.labels.filter { $0 != "memory" || memory.labels.count == 1 }, id: \.self) {
                    LabelChip(label: $0)
                }
                Spacer()
                if let date = memoryDate(memory.when) {
                    Text(date, style: .time).font(.caption).foregroundStyle(.secondary)
                }
            }
            Text(memory.title).font(.headline).lineLimit(2)
            if !memory.text.isEmpty {
                Text(memory.text).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            }
        }
        .padding(.vertical, 2)
    }
}
