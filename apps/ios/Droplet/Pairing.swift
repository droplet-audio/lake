// Setting up a Droplet through AccessorySetupKit: one sheet from iOS, no
// Bluetooth permission question, and iOS starts the app again for the
// Droplet's events even after the app was swiped away.
import AccessorySetupKit
import CoreBluetooth
import DropletKit
import UIKit

@MainActor
final class Pairing {
    private let session = ASAccessorySession()
    private var active = false
    /// The Droplet that is set up, or nil; called on every change.
    var onAccessory: ((UUID?) -> Void)?
    /// The session is ready: Bluetooth may start.
    var onActive: (() -> Void)?

    func start() {
        session.activate(on: DispatchQueue.main) { [weak self] event in
            MainActor.assumeIsolated { self?.handle(event) }
        }
    }

    var accessory: ASAccessory? { session.accessories.first }

    private func handle(_ event: ASAccessoryEvent) {
        switch event.eventType {
        case .activated:
            active = true
            onActive?()
            onAccessory?(accessory?.bluetoothIdentifier)
        case .accessoryAdded, .accessoryChanged, .accessoryRemoved:
            onAccessory?(accessory?.bluetoothIdentifier)
        default:
            break
        }
    }

    /// Shows iOS's sheet with the Droplet that is in range.
    func showPicker() {
        guard active else { return }
        let descriptor = ASDiscoveryDescriptor()
        descriptor.bluetoothServiceUUID = CBUUID(string: DropletUUID.service)
        let image = UIImage(systemName: "drop.fill") ?? UIImage()
        let item = ASPickerDisplayItem(name: Strings.droplet, productImage: image, descriptor: descriptor)
        session.showPicker(for: [item]) { _ in }
    }

    func forget() {
        guard let accessory = accessory else { return }
        session.removeAccessory(accessory) { _ in }
    }
}
