// The Droplet over Bluetooth LE (droplet-device docs/BLE.md) as a
// `PacketLink`. It holds one Droplet: the one set up through
// AccessorySetupKit. iOS keeps the connection request alive while the app is
// suspended or was swiped away, and starts the app again when the Droplet
// has something to say.
import CoreBluetooth
import DropletKit
import Foundation

final class BluetoothLink: NSObject, PacketLink, @unchecked Sendable {
    enum State: Equatable {
        case off, idle, waiting, connected
    }

    /// All called on the main queue.
    var onState: ((State) -> Void)?
    var onReady: (() -> Void)?
    var onEvent: ((DropletEvent) -> Void)?

    private static let restoreKey = "audio.droplet.central"
    private let service = CBUUID(string: DropletUUID.service)
    private let requestID = CBUUID(string: DropletUUID.request)
    private let responseID = CBUUID(string: DropletUUID.response)
    private let eventID = CBUUID(string: DropletUUID.event)

    // everything below is touched on the main queue only, but `packets`,
    // which is its own lock
    private var central: CBCentralManager?
    private var wanted: UUID?
    private var peripheral: CBPeripheral?
    private var request: CBCharacteristic?
    private var ready = false
    private var writing: CheckedContinuation<Void, Error>?
    private let packets = PacketQueue()
    private let sizeLock = NSLock()
    private var size = 20

    var packetSize: Int {
        sizeLock.lock()
        defer { sizeLock.unlock() }
        return size
    }

    private(set) var state: State = .idle {
        didSet { if state != oldValue { onState?(state) } }
    }

    /// Starts Bluetooth. Called once the accessory session is active (Apple
    /// asks for that order), and at a launch iOS made for a Bluetooth event.
    func start() {
        guard central == nil else { return }
        central = CBCentralManager(
            delegate: self, queue: .main,
            options: [CBCentralManagerOptionRestoreIdentifierKey: BluetoothLink.restoreKey])
    }

    /// The Droplet to hold a connection to, or nil for none.
    func use(_ identifier: UUID?) {
        if identifier == wanted, peripheral != nil || identifier == nil { return }
        if let old = peripheral, old.identifier != identifier {
            central?.cancelPeripheralConnection(old)
            peripheral = nil
        }
        wanted = identifier
        connectIfPossible()
    }

    private func connectIfPossible() {
        guard let central = central, central.state == .poweredOn else { return }
        guard let wanted = wanted else {
            state = .idle
            return
        }
        if peripheral == nil {
            peripheral = central.retrievePeripherals(withIdentifiers: [wanted]).first
        }
        guard let p = peripheral else {
            state = .idle
            return
        }
        p.delegate = self
        switch p.state {
        case .connected:
            state = .waiting
            p.discoverServices([service])
        case .connecting:
            state = .waiting
        default:
            state = .waiting
            // no timeout: it connects whenever the Droplet next shows up
            central.connect(p, options: nil)
        }
    }

    private func dropped() {
        ready = false
        request = nil
        packets.fail(.lost)
        writing?.resume(throwing: LinkError.lost)
        writing = nil
    }

    // ---- PacketLink ----

    func send(_ data: Data) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
            DispatchQueue.main.async { [self] in
                guard ready, let p = peripheral, let c = request, writing == nil else {
                    done.resume(throwing: LinkError.lost)
                    return
                }
                // a new request abandons the answer in flight
                packets.drain()
                writing = done
                p.writeValue(data, for: c, type: .withResponse)
            }
        }
    }

    func nextPacket(timeout: TimeInterval) async throws -> Data {
        try await packets.next(timeout: timeout)
    }
}

extension BluetoothLink: CBCentralManagerDelegate {
    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn {
            connectIfPossible()
        } else {
            dropped()
            state = central.state == .poweredOff ? .off : .idle
        }
    }

    func centralManager(_ central: CBCentralManager, willRestoreState dict: [String: Any]) {
        // iOS started the app again for the Droplet: pick up where it was
        let restored = dict[CBCentralManagerRestoredStatePeripheralsKey] as? [CBPeripheral]
        if let p = restored?.first {
            peripheral = p
            wanted = p.identifier
            p.delegate = self
        }
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        peripheral.discoverServices([service])
    }

    func centralManager(
        _ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?
    ) {
        connectIfPossible()
    }

    func centralManager(
        _ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?
    ) {
        dropped()
        // ask again at once: this is what brings it back when in range
        connectIfPossible()
    }
}

extension BluetoothLink: CBPeripheralDelegate {
    func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        guard let s = peripheral.services?.first(where: { $0.uuid == service }) else { return }
        peripheral.discoverCharacteristics([requestID, responseID, eventID], for: s)
    }

    func peripheral(
        _ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?
    ) {
        for c in service.characteristics ?? [] {
            switch c.uuid {
            case requestID: request = c
            // subscribing is what makes iOS pair, the first time
            case responseID, eventID: peripheral.setNotifyValue(true, for: c)
            default: break
            }
        }
    }

    func peripheral(
        _ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: Error?
    ) {
        guard error == nil, !ready, request != nil else { return }
        let subscribed = peripheral.services?
            .first { $0.uuid == service }?.characteristics?
            .filter { $0.uuid == responseID || $0.uuid == eventID }
            .allSatisfy(\.isNotifying)
        guard subscribed == true else { return }
        sizeLock.lock()
        size = peripheral.maximumWriteValueLength(for: .withoutResponse)
        sizeLock.unlock()
        packets.reset()
        ready = true
        state = .connected
        // clips saved while the phone was away are found by this pass
        onReady?()
    }

    func peripheral(
        _ peripheral: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic, error: Error?
    ) {
        guard let done = writing else { return }
        writing = nil
        if let error = error {
            done.resume(throwing: LinkError.malformed("write refused: \(error.localizedDescription)"))
        } else {
            done.resume()
        }
    }

    func peripheral(
        _ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?
    ) {
        guard let value = characteristic.value else { return }
        if characteristic.uuid == responseID {
            packets.push(value)
        } else if characteristic.uuid == eventID, let event = DropletEvent(parsing: value) {
            onEvent?(event)
        }
    }
}
