import XCTest

/// Run through check-japanese.sh, which gives the simulator a Japanese keyboard.
final class NoteFieldUITests: XCTestCase {
    @MainActor
    func testChangeWhileConverting() throws { try convert(in: "bound") }

    @MainActor
    func testChangeWhileConvertingInAFieldThatPassesItsText() throws { try convert(in: "based") }

    @MainActor
    private func convert(in field: String) throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-note", field, "とうきょう", "-whit-logbox-off"]
        app.launch()
        let title = app.textFields["note-title"]
        XCTAssertTrue(title.waitForExistence(timeout: 60))
        if !app.keyboards.firstMatch.waitForExistence(timeout: 20) { title.tap() }
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 20), app.debugDescription)
        for key in "toukyou" { app.keys[String(key)].tap() }
        let log = app.staticTexts["note-log"]
        let changed = NSPredicate(format: "label CONTAINS 'changed'")
        wait(for: [expectation(for: changed, evaluatedWith: log)], timeout: 30)
        sleep(3)
        show("while converting", app, title, log)
        let done = app.keyboards.buttons.matching(NSPredicate(format: "label IN {'確定', 'return', 'Return', 'confirm', '改行'}")).firstMatch
        XCTAssertTrue(done.exists, app.keyboards.firstMatch.debugDescription)
        done.tap()
        sleep(1)
        show("after confirming", app, title, log)
    }

    @MainActor
    private func show(_ step: String, _ app: XCUIApplication, _ title: XCUIElement, _ log: XCUIElement) {
        print("STEP \(step): field=\(title.value ?? "")")
        print("LOG \(log.label)")
        print("KEYS \(app.keyboards.buttons.allElementsBoundByIndex.map(\.label))")
        let picture = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picture.name = step
        picture.lifetime = .keepAlways
        add(picture)
    }
}
