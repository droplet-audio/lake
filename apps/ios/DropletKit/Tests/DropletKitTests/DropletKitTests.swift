import DropletKitChecks
import XCTest

final class DropletKitTests: XCTestCase {
    func testProtocolAndFetching() async throws {
        for check in protocolChecks {
            do { try await check.run() } catch { XCTFail("\(check.name): \(error)") }
        }
    }

    func testLakeCore() async throws {
        for check in lakeChecks {
            do { try await check.run() } catch { XCTFail("\(check.name): \(error)") }
        }
    }
}
