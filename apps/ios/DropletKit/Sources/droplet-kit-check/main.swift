// Runs the package's checks without XCTest: `swift run droplet-kit-check`.
import DropletKitChecks
import Foundation

var failed = 0
let all = protocolChecks + lakeChecks
for check in all {
    do {
        try await check.run()
        print("ok    \(check.name)")
    } catch {
        failed += 1
        print("FAIL  \(check.name): \(error)")
    }
}
print("\(all.count - failed) of \(all.count) checks passed")
exit(failed == 0 ? 0 : 1)
