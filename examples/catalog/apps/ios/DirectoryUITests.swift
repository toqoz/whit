import XCTest

final class DirectoryUITests: XCTestCase {
    // The number of the last rest of the list that a test has seen.
    private var seen = -1
    // The revision of the rows that the list showed at that rest.
    private var revision = ""

    // The second launch of each driver starts from the cached rows, which the
    // first window replaces while the list is on screen.
    @MainActor
    func testListStartsAtItsAnchor() {
        continueAfterFailure = false
        for driver in ["-observed", "-observed", "-manual", "-manual"] {
            // A window loaded around the wrong row has replaced the first one by now.
            let app = launch([driver])
            let anchor = row(100_500, app)
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved away from its anchor")
        }
    }

    // Ten new rows above the visible ones must not move them.
    @MainActor
    func testListKeepsItsPlaceAfterASync() {
        continueAfterFailure = false
        for driver in ["-observed", "-manual"] {
            let app = launch([driver])
            let anchor = row(100_500, app)
            let y = anchor.frame.minY
            app.buttons["Sync +10"].tap()
            waitForRest(app, [driver])
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved after the sync")
            XCTAssertEqual(anchor.frame.minY, y, accuracy: 1, driver)
        }
    }

    // The window moves near row 100595 and, on the way back, near 100500.
    // Each drag moves the rows by less than the screen, with the glide after
    // it, so the rows after it must include some of the rows before it.
    @MainActor
    func testListKeepsItsRowsWhenItsWindowMovesDuringADrag() {
        continueAfterFailure = false
        for arguments in [["-observed"], ["-manual"], ["-observed", "-tall"]] {
            let app = launch(arguments)
            var rows = ordered(app, arguments)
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
            _ = ordered(app, arguments)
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

    // The sync starts a read that takes five seconds here. A short drag ends
    // long before it. At the rest after it, the list must show the rows read.
    @MainActor
    func testListIsNotAtRestDuringASlowRead() {
        continueAfterFailure = false
        let arguments = ["-manual", "-slowReads"]
        let app = launch(arguments)
        let before = revision
        app.buttons["Sync +10"].tap()
        drag(from: 0.6, to: 0.4, velocity: 400, hold: 0)
        _ = settled(app, arguments)
        XCTAssertNotEqual(revision, before, "At rest before the rows were read")
    }

    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = arguments + ["-listRest"]
        app.launch()
        seen = -1
        waitForRest(app, arguments)
        XCTAssertTrue(row(100_500, app).exists, "\(arguments)")
        return app
    }

    // Until the list is at rest again after what the test just did. The
    // Catalog says so itself, in ListRest.
    @MainActor
    private func waitForRest(_ app: XCUIApplication, _ arguments: [String]) {
        let label = app.staticTexts["list-rest"].firstMatch
        let deadline = Date().addingTimeInterval(30)
        var last = ""
        repeat {
            let shown = try? label.snapshot()
            last = shown?.label ?? ""
            if let match = last.firstMatch(of: /resting (\d+)/), let rest = Int(match.1), rest > seen {
                seen = rest
                revision = shown?.value as? String ?? ""
                return
            }
            Thread.sleep(forTimeInterval: 0.05)
        } while Date() < deadline
        XCTFail("\(arguments) did not come to rest: \(last)")
    }

    // Half the screen toward the start or the end of the list. The list glides
    // on for a few rows after the finger lifts.
    @MainActor
    private func drag(towardEnd: Swift.Bool) {
        drag(from: towardEnd ? 0.8 : 0.3, to: towardEnd ? 0.3 : 0.8, velocity: 800, hold: 0.5)
    }

    // XCTest would also wait until the app that the coordinates belong to is
    // idle. The coordinates of the home screen cover the same screen and leave
    // the waiting to settled.
    @MainActor
    private func drag(from: CGFloat, to: CGFloat, velocity: CGFloat, hold: TimeInterval) {
        let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: from))
            .press(forDuration: 0.1, thenDragTo: screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: to)),
                   withVelocity: XCUIGestureVelocity(velocity), thenHoldForDuration: hold)
    }

    // The rows on screen once the list is at rest, from the top.
    @MainActor
    private func settled(_ app: XCUIApplication, _ arguments: [String]) -> [Int] {
        waitForRest(app, arguments)
        return ordered(app, arguments)
    }

    // The rows on screen from the top. They must be the next ones each time.
    @MainActor
    private func ordered(_ app: XCUIApplication, _ arguments: [String]) -> [Int] {
        let rows = visible(app)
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
