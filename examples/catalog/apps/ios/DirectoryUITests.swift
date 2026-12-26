import XCTest

final class DirectoryUITests: XCTestCase {
    // The second launch of each driver starts from the cached rows, which the
    // first window replaces while the list is on screen.
    @MainActor
    func testListStartsAtItsAnchor() {
        continueAfterFailure = false
        for driver in ["-observed", "-observed", "-manual", "-manual"] {
            let app = XCUIApplication()
            app.launchArguments = [driver]
            app.launch()
            let anchor = row(100_500, app)
            XCTAssertTrue(anchor.waitForExistence(timeout: 30), driver)
            // Leave time for a window loaded around the wrong row.
            Thread.sleep(forTimeInterval: 2)
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved away from its anchor")
        }
    }

    // Ten new rows above the visible ones must not move them.
    @MainActor
    func testListKeepsItsPlaceAfterASync() {
        continueAfterFailure = false
        for driver in ["-observed", "-manual"] {
            let app = XCUIApplication()
            app.launchArguments = [driver]
            app.launch()
            let anchor = row(100_500, app)
            XCTAssertTrue(anchor.waitForExistence(timeout: 30), driver)
            sleep(2)
            let y = anchor.frame.minY
            app.buttons["Sync +10"].tap()
            sleep(2)
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved after the sync")
            XCTAssertEqual(anchor.frame.minY, y, accuracy: 1, driver)
        }
    }

    // The window moves near row 100595. The rows after it must follow, not
    // the ones about a window further on.
    @MainActor
    func testListKeepsItsRowsWhenItsWindowMovesDuringAScroll() {
        continueAfterFailure = false
        for driver in ["-observed", "-manual"] {
            let app = XCUIApplication()
            app.launchArguments = [driver]
            app.launch()
            XCTAssertTrue(row(100_500, app).waitForExistence(timeout: 30), driver)
            sleep(2)
            let list = app.scrollViews.firstMatch
            for id in [100_560, 100_620, 100_680] {
                let next = row(id, app)
                for _ in 0..<15 where !next.exists { list.swipeUp(velocity: .slow) }
                XCTAssertTrue(next.exists, "\(driver) skipped \(id)")
            }
        }
    }

    @MainActor
    private func row(_ id: Int, _ app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'Product \(id)'")).firstMatch
    }
}
