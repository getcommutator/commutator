import XCTest
@testable import Commutator

/// The server's lists replace only the machines it names.
final class PhoneWidgetRemoteTests: XCTestCase {
    func testMergeReplacesOnlyTheMachinesTheServerNames() throws {
        let local = try JSONSerialization.data(withJSONObject: [
            ["id": "a", "deviceId": "mac"],
            ["id": "b", "deviceId": "linux"],
        ])
        let merged = try XCTUnwrap(PhoneWidgetRemote.merge(local: local, lists: ["mac": [["id": "c", "deviceId": "mac"]]]))
        let ids = (try JSONSerialization.jsonObject(with: merged) as? [[String: Any]])?.compactMap { $0["id"] as? String }
        XCTAssertEqual(ids, ["b", "c"])
        let emptied = try XCTUnwrap(PhoneWidgetRemote.merge(local: local, lists: ["linux": []]))
        XCTAssertEqual((try JSONSerialization.jsonObject(with: emptied) as? [[String: Any]])?.count, 1, "linux has none now")
    }
}
