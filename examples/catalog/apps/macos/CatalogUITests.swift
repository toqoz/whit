import AppKit
import XCTest

/// The screens of the Catalog in a Mac window, with a pointer and a keyboard.
/// CanvasUITests in ../ios covers the same screens in more detail on an iPhone.
final class CatalogUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    @MainActor
    private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        // Start from the initial screen, not from a window of the last run.
        // A pair must come first: AppKit opens a value left over as a file.
        app.launchArguments = ["-ApplePersistenceIgnoreState", "YES"] + arguments
        app.launch()
        return app
    }

    // Both drivers feed the same list. It must stay at its anchor while the
    // rows around it load, and load more of them as it scrolls.
    @MainActor
    func testListKeepsItsPlaceWhileRowsLoad() {
        for driver in ["-observed", "-manual"] {
            let app = launch(driver, "-listRest")
            // A window loaded around the wrong row has replaced the first one by then.
            var rest = waitForRest(after: -1, app, driver)
            let anchor = row(100_500, app)
            XCTAssertTrue(anchor.exists && anchor.isHittable, "\(driver) moved away from its anchor")

            // One window has 250 rows of 48 points, 125 of them below the
            // anchor, and the list builds about 40. A list that loses its place
            // when the window moves skips some of these on the way.
            let list = app.scrollViews.firstMatch
            for (id, delta) in [(100_560, -960.0), (100_620, -960), (100_680, -960), (100_740, -960),
                                (100_620, 960), (100_500, 960), (100_380, 960)] {
                let next = row(id, app)
                for _ in 0..<10 where !next.exists {
                    list.scroll(byDeltaX: 0, deltaY: delta)
                    rest = waitForRest(after: rest, app, driver)
                }
                XCTAssertTrue(next.exists, "\(driver) skipped \(id)")
            }
            app.terminate()
        }
    }

    @MainActor
    func testRenameInASheet() {
        let app = launch()
        let first = row(100_501, app)
        XCTAssertTrue(first.waitForExistence(timeout: 15))
        first.click()
        let sheet = app.sheets.firstMatch
        XCTAssertTrue(sheet.waitForExistence(timeout: 10))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 10))

        first.click()
        let name = sheet.textFields.firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 10))
        name.click()
        app.typeKey("a", modifierFlags: .command)
        app.typeText("Coffee")
        sheet.buttons["Save"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 10))
        let renamed = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Coffee'")).firstMatch
        XCTAssertTrue(renamed.waitForExistence(timeout: 10))
    }

    @MainActor
    func testPrismTurnsUnderTheStripeAndTheEditorStays() {
        let app = launch("-canvas")
        let panel = app.descendants(matching: .any)["prism-panel"].firstMatch
        XCTAssertTrue(panel.waitForExistence(timeout: 15))
        // Through the stripe, which takes no input.
        panel.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.3125)).click()
        XCTAssertTrue(text("Panel taps: 1", app).waitForExistence(timeout: 10))

        let answer = app.textFields["prism-answer"].firstMatch
        // By position: the accessibility hit test finds the panel behind it.
        answer.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
        app.typeText("763")
        app.buttons["prism-order"].click()
        XCTAssertEqual(app.buttons["prism-order"].label, "Bring stripe forward")
        XCTAssertEqual(answer.value as? String, "763")

        app.buttons["Reset"].click()
        XCTAssertTrue(text("Panel taps: 0", app).waitForExistence(timeout: 10))
        XCTAssertNotEqual(answer.value as? String, "763")
    }

    @MainActor
    func testEditorsKeepDraftAndFocusWhenSlotsMove() {
        let app = launch("-fields")
        let a = app.textFields["field-a"], b = app.textFields["field-b"]
        XCTAssertTrue(a.waitForExistence(timeout: 15))
        let divider = app.descendants(matching: .any)["field-divider"].firstMatch
        let x = divider.frame.midX
        let start = divider.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.click(forDuration: 0.15, thenDragTo: start.withOffset(CGVector(dx: 60, dy: 0)))
        XCTAssertGreaterThan(divider.frame.midX, x)

        a.click()
        a.typeText("12")
        XCTAssertLessThan(a.frame.midY, b.frame.midY)
        app.buttons["Swap"].click()
        XCTAssertGreaterThan(a.frame.midY, b.frame.midY)
        // To the first responder, without a click on either editor.
        app.typeText("5")
        XCTAssertEqual(a.value as? String, "125")
    }

    @MainActor
    func testLogBoxCopiesACaughtPanic() throws {
        let app = launch("-whit-logbox-demo")
        let banner = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Whit LogBox'")).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 15))
        banner.click()
        let sheet = app.sheets.firstMatch
        let copy = sheet.buttons["Copy report"]
        XCTAssertTrue(copy.waitForExistence(timeout: 10))
        // Put the developer's text back afterwards.
        let before = NSPasteboard.general.string(forType: .string)
        defer {
            NSPasteboard.general.clearContents()
            if let before { NSPasteboard.general.setString(before, forType: .string) }
        }
        copy.click()
        XCTAssertTrue(sheet.buttons["Copied"].waitForExistence(timeout: 10))
        let report = try XCTUnwrap(NSPasteboard.general.string(forType: .string))
        XCTAssertTrue(report.contains("Catalog LogBox demo") && report.contains("[whit:v2 component macho "), report)
        sheet.buttons["Done"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 10))
    }

    // Until the list is at rest again after what the test just did. The
    // Catalog says so itself, in ListRest. Returns the number of that rest.
    @MainActor
    private func waitForRest(after seen: Int, _ app: XCUIApplication, _ driver: String) -> Int {
        let label = app.staticTexts["list-rest"].firstMatch
        let deadline = Date().addingTimeInterval(30)
        var last = ""
        repeat {
            last = (try? label.snapshot())?.label ?? ""
            if let match = last.firstMatch(of: /resting (\d+)/), let rest = Int(match.1), rest > seen { return rest }
            Thread.sleep(forTimeInterval: 0.05)
        } while Date() < deadline
        XCTFail("\(driver) did not come to rest: \(last)")
        return seen
    }

    @MainActor
    private func row(_ id: Int, _ app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'Product \(id)'")).firstMatch
    }

    @MainActor
    private func text(_ value: String, _ app: XCUIApplication) -> XCUIElement {
        app.staticTexts.matching(NSPredicate(format: "value == %@ OR label == %@", value, value)).firstMatch
    }
}
