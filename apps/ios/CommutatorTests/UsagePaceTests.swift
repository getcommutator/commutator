import XCTest
@testable import Commutator

/// Usage pace: use against the share of the window gone by.
final class UsagePaceTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)

    /// A week window that resets `left` seconds from now.
    private func week(_ used: Float, left: Double) -> (expected: Float, text: String)? {
        UsageViewController.pace(used: used, label: "Week", resetsAtMs: Int64((now.timeIntervalSince1970 + left) * 1000), now: now)
    }

    func testPace() {
        let half = 3.5 * 86400
        XCTAssertEqual(week(0.5, left: half)?.text, "on pace")
        XCTAssertEqual(week(0.5, left: half)?.expected ?? 0, 0.5, accuracy: 0.001)
        XCTAssertEqual(week(0.3, left: half)?.text, "20% in reserve")
        // 80% used halfway: the rest goes in under a day, before the reset.
        XCTAssertEqual(week(0.8, left: half)?.text, "runs out in 21h")
        XCTAssertNil(week(1, left: half), "spent: nothing to pace")
        XCTAssertNil(UsageViewController.pace(used: 0.5, label: "Cursor", resetsAtMs: 2_000_000_000, now: now), "unknown length")
        XCTAssertEqual(UsageViewController.windowLength("Claude & GPT Session"), 5 * 3600)
        XCTAssertEqual(UsageViewController.windowLength("5-hour"), 5 * 3600)
    }
}
