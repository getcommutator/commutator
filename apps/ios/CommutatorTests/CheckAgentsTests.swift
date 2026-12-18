import XCTest
@testable import Commutator

/// What Check Agents says, read off the catalog alone.
final class CheckAgentsTests: XCTestCase {
    func testSaysWhoWaitsAndCounts() {
        let now = Date()
        var c = AppCatalog(at: now)
        c.chats = [
            .init(id: "1", title: "Fix login", project: "web", status: "awaiting"),
            .init(id: "2", title: "Docs", project: nil, status: "working"),
            .init(id: "3", title: "CI", project: nil, status: "working"),
            .init(id: "4", title: "Migrate", project: nil, status: "errored"),
            .init(id: "5", title: "Old", project: nil, status: "idle"),
        ]
        XCTAssertEqual(CheckAgentsIntent.summary(c, now: now, ru: false), "Waiting for you: “Fix login”. Working: 2. Failed: 1.")
        XCTAssertEqual(CheckAgentsIntent.summary(c, now: now, ru: true), "Ждут ответа: «Fix login». Работают: 2. С ошибкой: 1.")
        XCTAssertTrue(CheckAgentsIntent.summary(c, now: now.addingTimeInterval(3600), ru: false).contains("As of"))
        XCTAssertEqual(CheckAgentsIntent.summary(AppCatalog(), ru: false), "Commutator hasn't synced yet. Open it once.")
    }
}
