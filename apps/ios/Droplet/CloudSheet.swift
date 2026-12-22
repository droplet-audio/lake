import SwiftUI

/// Asking before anything leaves the phone. In this demo nothing can: the
/// app makes no network request, and "Send once" says so.
struct CloudSheet: View {
    let text: String
    @State private var answered = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(Strings.cloudTitle).font(.title3.weight(.semibold))
            Text(Strings.cloudBody)
            Text(Strings.cloudWhat).font(.caption).foregroundStyle(.secondary)
            ScrollView {
                Text(text.isEmpty ? Strings.noTranscript : text)
                    .font(.callout)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(Color.secondary.opacity(0.1))
                    .clipShape(RoundedRectangle(cornerRadius: 8))
            }
            if answered {
                Label(Strings.cloudNotConnected, systemImage: "wifi.slash").foregroundStyle(.secondary)
            }
            HStack {
                Button(Strings.cloudNotNow) { dismiss() }.buttonStyle(.bordered)
                Spacer()
                Button(Strings.cloudOnce) { answered = true }.buttonStyle(.borderedProminent)
            }
        }
        .padding()
    }
}
