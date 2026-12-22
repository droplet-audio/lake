// What the lock screen shows when a clip arrives. The first words and the
// finished memory share an identifier, so the second replaces the first.
import Foundation
import LakeBridge
import UserNotifications

final class Notifier: NSObject, Notifying, UNUserNotificationCenterDelegate, @unchecked Sendable {
    /// Both called on the main queue.
    var onNotice: ((ClipNotice) -> Void)?
    var onOpen: ((String) -> Void)?

    func start() {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    func show(_ notice: ClipNotice) async {
        let onNotice = onNotice
        DispatchQueue.main.async { onNotice?(notice) }
        let content = UNMutableNotificationContent()
        content.title = Strings.label(notice.label)
        content.subtitle = notice.title
        content.body = notice.text.isEmpty ? Strings.noTranscript : notice.text
        // one sound per clip: at its first words
        content.sound = notice.stage == .preview ? .default : nil
        if let id = notice.memoryId { content.userInfo = ["memory": id] }
        let request = UNNotificationRequest(identifier: notice.id, content: content, trigger: nil)
        try? await UNUserNotificationCenter.current().add(request)
    }

    // with the app open, the Today screen shows it; a banner too, as proof
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list]
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        guard let id = response.notification.request.content.userInfo["memory"] as? String else { return }
        let onOpen = onOpen
        DispatchQueue.main.async { onOpen?(id) }
    }
}
