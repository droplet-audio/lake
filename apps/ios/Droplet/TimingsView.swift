import DropletKit
import SwiftUI

/// What every arrival took. The same rows are in a file to share
/// (docs/IOS.md says what each number is).
struct TimingsView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        List {
            if model.rows.isEmpty {
                Text(Strings.timingsEmpty).foregroundStyle(.secondary)
            }
            ForEach(Array(model.rows.enumerated()), id: \.offset) { _, row in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(row.at, format: .dateTime.hour().minute().second())
                        Text("\(row.link) · \(row.scenario)").foregroundStyle(.secondary)
                        Spacer()
                        Text(String(format: "%.0f s clip", row.clipSeconds)).foregroundStyle(.secondary)
                    }
                    .font(.caption)
                    Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 2) {
                        GridRow {
                            Text(Strings.firstText)
                            Text(Strings.seconds(row.firstTextMs)).bold()
                        }
                        GridRow {
                            Text(Strings.total)
                            Text(Strings.seconds(row.totalMs))
                        }
                        GridRow {
                            Text(Strings.recogniser)
                            Text(Strings.seconds(row.previewRecogniserMs ?? row.importRecogniserMs))
                        }
                        if let speed = row.kilobitsPerSecond {
                            GridRow {
                                Text(Strings.speed)
                                Text(String(format: "%.0f kbit/s, %d-byte packets", speed, row.packetSize))
                            }
                        }
                    }
                    .font(.callout)
                    if let failure = row.failure {
                        Text(failure).font(.caption).foregroundStyle(.red)
                    }
                }
            }
        }
        .navigationTitle(Strings.timings)
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Button(Strings.clearTimings) { model.clearTimings() }.disabled(model.rows.isEmpty)
            }
            ToolbarItem(placement: .topBarTrailing) {
                ShareLink(item: model.timingsFile) {
                    Image(systemName: "square.and.arrow.up")
                }
                .accessibilityLabel(Strings.shareTimings)
                .disabled(model.rows.isEmpty)
            }
        }
        .onAppear { model.reload() }
    }
}
