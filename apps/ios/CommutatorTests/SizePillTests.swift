import XCTest
@testable import Commutator

final class SizePillTests: XCTestCase {
    func testThousandsReadAsK() {
        XCTAssertEqual(SizePill.short(980), "980")
        XCTAssertEqual(SizePill.short(4_100), "4.1k")
        XCTAssertEqual(SizePill.short(12_368), "12k")
    }

    func testASmallSideOfTheRingStillShows() {
        XCTAssertEqual(SizePill.addedShare(4_100, 72), 0.9)
        XCTAssertEqual(SizePill.addedShare(72, 4_100), 0.1)
        XCTAssertEqual(SizePill.addedShare(5, 0), 1)
        XCTAssertEqual(SizePill.addedShare(0, 5), 0)
    }
}
