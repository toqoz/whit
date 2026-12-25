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
            let anchor = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Product 100500'")).firstMatch
            XCTAssertTrue(anchor.waitForExistence(timeout: 30), driver)
            // Leave time for a window loaded around the wrong row.
            Thread.sleep(forTimeInterval: 2)
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved away from its anchor")
        }
    }
}
