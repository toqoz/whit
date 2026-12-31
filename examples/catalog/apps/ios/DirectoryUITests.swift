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

    // The window moves near row 100595 and, on the way back, near 100500.
    // Each drag moves the rows by less than the screen, including the few rows
    // they glide on, so the rows after it must include some of the rows before it.
    @MainActor
    func testListKeepsItsRowsWhenItsWindowMovesDuringADrag() {
        continueAfterFailure = false
        for arguments in [["-observed"], ["-manual"], ["-observed", "-tall"]] {
            let app = launch(arguments)
            var rows = settled(app, arguments)
            for (target, towardEnd) in [(100_660, true), (100_470, false)] {
                for _ in 0..<60 where !rows.contains(target) {
                    drag(towardEnd: towardEnd)
                    let next = settled(app, arguments)
                    XCTAssertFalse(Swift.Set(next).isDisjoint(with: rows), "\(arguments) skipped from \(rows) to \(next)")
                    rows = next
                }
                XCTAssertTrue(rows.contains(target), "\(arguments) did not reach \(target)")
            }
        }
    }

    // A fast flick toward the start of the list runs into the first loaded
    // row and bounces while the rows before it load. Then it flicks toward the
    // end. After each flick the list must stop on rows in order.
    @MainActor
    func testListStopsInOrderAfterAFlick() {
        continueAfterFailure = false
        for arguments in [["-observed"], ["-manual"]] {
            let app = launch(arguments)
            _ = settled(app, arguments)
            let list = app.scrollViews.firstMatch
            list.swipeDown(velocity: .fast)
            list.swipeDown(velocity: .fast)
            XCTAssertLessThan(settled(app, arguments).first ?? .max, 100_500, "\(arguments)")
            for _ in 0..<4 {
                list.swipeUp(velocity: .fast)
                _ = settled(app, arguments)
            }
        }
    }

    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = arguments
        app.launch()
        XCTAssertTrue(row(100_500, app).waitForExistence(timeout: 30), "\(arguments)")
        sleep(2)
        return app
    }

    // Half the screen toward the start or the end of the list, held still
    // before the finger lifts. After a drag, XCTest waits until the app that
    // the coordinates belong to is idle. For the Catalog that takes about two
    // seconds, and settled waits for the rows anyway, so use the coordinates
    // of the home screen, which cover the same screen.
    @MainActor
    private func drag(towardEnd: Swift.Bool) {
        let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let low = screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8))
        let high = screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
        (towardEnd ? low : high).press(forDuration: 0.1, thenDragTo: towardEnd ? high : low,
                                       withVelocity: 800, thenHoldForDuration: 0.5)
    }

    // The rows on screen once they stop moving, from the top. They must be
    // the next ones each time.
    @MainActor
    private func settled(_ app: XCUIApplication, _ arguments: [String]) -> [Int] {
        var rows = visible(app)
        var still = false
        for _ in 0..<12 {
            Thread.sleep(forTimeInterval: 0.5)
            let next = visible(app)
            still = next == rows
            rows = next
            if still { break }
        }
        XCTAssertTrue(still, "\(arguments) kept moving: \(rows)")
        XCTAssertFalse(rows.isEmpty, "\(arguments) shows no rows")
        XCTAssertEqual(rows, rows.first.map { Array($0..<($0 + rows.count)) }, "\(arguments) shows rows out of order")
        return rows
    }

    @MainActor
    private func visible(_ app: XCUIApplication) -> [Int] {
        guard let list = try? app.scrollViews.firstMatch.snapshot() else { return [] }
        var rows: [(y: CGFloat, id: Int)] = []
        var queue = [list]
        while let element = queue.popLast() {
            queue += element.children
            if element.elementType == .button, element.frame.intersects(list.frame),
               let match = element.label.firstMatch(of: /Product (\d+)/), let id = Int(match.1) {
                rows.append((element.frame.minY, id))
            }
        }
        return rows.sorted { $0.y < $1.y }.map(\.id)
    }

    @MainActor
    private func row(_ id: Int, _ app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'Product \(id)'")).firstMatch
    }
}
