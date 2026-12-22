import SwiftUI

struct DropletView: View {
    @EnvironmentObject var model: AppModel

    private var status: String {
        if !model.paired { return Strings.notPaired }
        switch model.link {
        case .off: return Strings.bluetoothOff
        case .connected: return model.fetching ? Strings.fetching : Strings.connected
        case .idle, .waiting: return Strings.waiting
        }
    }

    var body: some View {
        List {
            Section {
                HStack {
                    Image(systemName: model.link == .connected ? "drop.fill" : "drop")
                        .foregroundStyle(model.link == .connected ? Color.accentColor : .secondary)
                    Text(status)
                }
                if model.paired {
                    Button(Strings.forget, role: .destructive) { model.forget() }
                } else {
                    Button(Strings.pair) { model.pair() }
                }
            } footer: {
                if !model.paired { Text(Strings.pairBody) }
            }
            Section {
                Picker(Strings.scenario, selection: $model.scenario) {
                    ForEach(AppModel.Scenario.allCases) { Text($0.name).tag($0) }
                }
                Toggle(Strings.wholeFirst, isOn: Binding(
                    get: { !model.speechFirst }, set: { model.speechFirst = !$0 }))
                Button(Strings.simulate) { model.simulatePress() }
                    .disabled(model.ready != .ready)
            } header: {
                Text(Strings.stillSimulated)
            } footer: {
                Text(model.demoClips == 0 && model.ready == .ready ? Strings.noDemoClips : Strings.simulateBody)
            }
            if let problem = model.problem {
                Section(Strings.lastProblem) {
                    Text(problem).font(.callout).foregroundStyle(.secondary)
                }
            }
        }
        .navigationTitle(Strings.droplet)
    }
}
