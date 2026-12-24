import XCTest

/// Run through check-japanese.sh, which gives the simulator a Japanese keyboard.
final class NoteFieldUITests: XCTestCase {
    /// SwiftUI redraws the field while the conversion is open. That ends the
    /// conversion, so confirming it later cannot replace the other change.
    @MainActor
    func testAChangeEndsAnOpenConversion() throws {
        for field in ["bound", "based"] {
            let (app, log) = try convert(in: field)
            let title = app.textFields["note-title"]
            let shown = NSPredicate(format: "value == 'Outside'")
            wait(for: [expectation(for: shown, evaluatedWith: title)], timeout: 10)
            sleep(2)
            XCTAssertTrue(log.label.contains("field Outside open=false"), log.label)
            app.keyboards.buttons.matching(NSPredicate(format: "label IN {'確定', '改行', 'return'}")).firstMatch.tap()
            sleep(1)
            show("\(field), confirmed after the redraw", app, log)
            XCTAssertEqual(title.value as? String, "Outside")
            XCTAssertEqual(app.staticTexts["note-saved"].label, "Rust: Outside")
        }
    }

    /// Before that redraw, a bound field replaces the change. This is the gap
    /// query/README.md describes. A field that passes its own text keeps it.
    @MainActor
    func testConfirmingBeforeTheRedraw() throws {
        for (field, saved) in [("bound", "Rust: 東京"), ("based", "Rust: Outside")] {
            let (app, log) = try convert(in: field, "-note-confirm-early")
            sleep(3)
            show("\(field), confirmed before the redraw", app, log)
            XCTAssertEqual(app.staticTexts["note-saved"].label, saved)
        }
    }

    /// Type とうきょう on the Japanese keyboard, leave it unconfirmed and wait
    /// for the change from another screen.
    @MainActor
    private func convert(in field: String, _ more: String...) throws -> (XCUIApplication, XCUIElement) {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-note", field, "とうきょう", "-whit-logbox-off"] + more
        app.launch()
        let title = app.textFields["note-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 60))
        if !app.keyboards.firstMatch.waitForExistence(timeout: 20) { title.tap() }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 20), app.debugDescription)
        for key in "toukyou" { app.keys[String(key)].tap() }
        let log = app.staticTexts["note-log"]
        let changed = NSPredicate(format: "label CONTAINS 'changed'")
        wait(for: [expectation(for: changed, evaluatedWith: log)], timeout: 30)
        XCTAssertTrue(log.label.contains("field とうきょう open=true"), log.label)
        return (app, log)
    }

    @MainActor
    private func show(_ step: String, _ app: XCUIApplication, _ log: XCUIElement) {
        print("STEP \(step): field=\(app.textFields["note-title"].value ?? "")\nLOG \(log.label)")
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = step
        picture.lifetime = .keepAlways
        add(picture)
    }
}
