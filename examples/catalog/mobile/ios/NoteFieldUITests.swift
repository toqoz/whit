import XCTest

/// Run through check-japanese.sh, which gives the simulator a Japanese keyboard.
final class NoteFieldUITests: XCTestCase {
    /// SwiftUI draws the change while the conversion is open. That ends the
    /// conversion, so confirming it later cannot replace the change.
    @MainActor
    func testAChangeEndsAnOpenConversion() throws {
        let (app, log) = try convert("edited", "field", "late")
        app.keyboards.buttons.matching(NSPredicate(format: "label IN {'確定', '改行', 'return'}")).firstMatch.tap()
        sleep(1)
        show("late", app, log)
        XCTAssertEqual(saved(app), "Model: Outside")
        XCTAssertTrue(log.label.contains("field Outside open=false"), log.label)
    }

    /// Confirming before that drawing: a plain binding loses the change.
    @MainActor
    func testConfirmingBeforeTheRedraw() throws {
        for (binding, kind, text) in [("bound", "field", "東京"), ("edited", "field", "Outside"),
                                      ("bound", "editor", "東京"), ("edited", "editor", "Outside")] {
            let (app, log) = try convert(binding, kind, "early")
            show("early \(binding) \(kind)", app, log)
            XCTAssertEqual(saved(app), "Model: \(text)")
            XCTAssertTrue(log.label.contains("field \(text) open=false"), log.label)
        }
    }

    /// The model refuses the confirmation but its text stays the same. The
    /// field must take the next input, whichever text SwiftUI left in it.
    @MainActor
    func testInputAfterARefusal() throws {
        for kind in ["field", "editor"] {
            let (app, log) = try convert("edited", kind, "busy")
            show("busy \(kind)", app, log)
            let text = saved(app).replacingOccurrences(of: "Model: ", with: "")
            XCTAssertTrue(text.hasSuffix("都"), log.label)
            XCTAssertTrue(log.label.contains("field \(text) open=false"), log.label)
        }
    }

    /// Type とうきょう on the Japanese keyboard, leave it unconfirmed and wait
    /// until the demo has run its step.
    @MainActor
    private func convert(_ binding: String, _ kind: String, _ step: String) throws -> (XCUIApplication, XCUIElement) {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-note", binding, kind, step, "とうきょう", "-whit-logbox-off"]
        app.launch()
        let title = app.descendants(matching: .any)["note-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 60))
        if !app.keyboards.firstMatch.waitForExistence(timeout: 20) { title.tap() }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 20), app.debugDescription)
        for key in "toukyou" { app.keys[String(key)].tap() }
        let log = app.staticTexts["note-log"]
        let done = NSPredicate(format: "label CONTAINS 'done'")
        let ended = XCTWaiter.wait(for: [expectation(for: done, evaluatedWith: log)], timeout: 30)
        XCTAssertEqual(ended, .completed, log.label)
        XCTAssertTrue(log.label.contains("field とうきょう open=true"), log.label)
        return (app, log)
    }

    @MainActor
    private func saved(_ app: XCUIApplication) -> String { app.staticTexts["note-saved"].label }

    @MainActor
    private func show(_ step: String, _ app: XCUIApplication, _ log: XCUIElement) {
        print("STEP \(step): \(saved(app))\nLOG \(log.label)")
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = step
        picture.lifetime = .keepAlways
        add(picture)
    }
}
