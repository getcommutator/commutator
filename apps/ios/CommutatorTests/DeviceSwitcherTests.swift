import XCTest
@testable import Commutator

/// The device switcher over the Sessions list: the last device on stays on.
final class DeviceSwitcherTests: XCTestCase {
    func testToggle() {
        let hosts = ["mac", "pi"]
        XCTAssertEqual(AppModel.shownHosts(hosts, hidden: []), hosts)
        let offPi = AppModel.toggleHidden([], "pi", hosts: hosts)
        XCTAssertEqual(offPi, ["pi"])
        XCTAssertEqual(AppModel.shownHosts(hosts, hidden: offPi), ["mac"])
        XCTAssertEqual(AppModel.toggleHidden(offPi, "mac", hosts: hosts), offPi, "the last one on stays on")
        XCTAssertEqual(AppModel.toggleHidden(offPi, "pi", hosts: hosts), [])
        XCTAssertEqual(AppModel.toggleHidden(["old"], "pi", hosts: hosts), ["pi"], "gone devices drop out")
    }
}
