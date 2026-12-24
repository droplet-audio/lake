import SwiftUI
import UIKit

/// iOS also launches the app in the background, for a Droplet's event: the
/// model starts here, not when a window appears.
final class AppDelegate: NSObject, UIApplicationDelegate {
    let model = AppModel()

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        model.start()
        return true
    }
}

@main
struct DropletApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            RootView().environmentObject(delegate.model)
        }
    }
}

struct RootView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        TabView(selection: $model.tab) {
            NavigationStack(path: $model.opened) {
                TodayView()
                    .navigationDestination(for: String.self) { MemoryView(id: $0) }
            }
            .tabItem { Label(Strings.today, systemImage: "sun.max") }
            .tag(AppModel.Page.today)
            NavigationStack { DropletView() }
                .tabItem { Label(Strings.droplet, systemImage: "drop") }
                .tag(AppModel.Page.droplet)
            NavigationStack { TimingsView() }
                .tabItem { Label(Strings.timings, systemImage: "stopwatch") }
                .tag(AppModel.Page.timings)
        }
        // a clip file sent to the app, by AirDrop or "Open in" from Files
        .onOpenURL { model.addClips([$0]) }
    }
}
