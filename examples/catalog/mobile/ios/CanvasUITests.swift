import Metal
import UIKit
import XCTest

final class CanvasUITests: XCTestCase {
    @MainActor
    func testStripeCrossesPanelWithoutReplacingSlots() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-canvas"]
        app.launch()

        let panel = app.descendants(matching: .any)["prism-panel"].firstMatch
        let renderer = app.staticTexts.matching(
            NSPredicate(format: "identifier == 'prism-renderer' AND label != ''")
        ).firstMatch
        let answer = app.textFields["prism-answer"].firstMatch
        XCTAssertTrue(panel.waitForExistence(timeout: 30))
        XCTAssertTrue(renderer.waitForExistence(timeout: 10))

        // Through the stripe, away from the moving gem and the text field.
        let point = CGVector(dx: 0.9, dy: 0.3125)
        let probe = panel.coordinate(withNormalizedOffset: point)
        try checkPixel(at: probe.screenPoint, in: app.frame, expected: "gold stripe") {
            $0 > 235 && abs($1 - 207) <= 15 && abs($2 - 101) <= 15
        }
        let identity = renderer.label
        print("Canvas panel renderer: \(identity)")
        if MTLCreateSystemDefaultDevice() != nil {
            XCTAssertTrue(identity.hasPrefix("Metal "), "Metal is available but the renderer fell back")
        }
        probe.tap()
        XCTAssertTrue(app.staticTexts["Panel taps: 1"].waitForExistence(timeout: 10))

        let order = app.buttons["prism-order"]
        XCTAssertEqual(order.label, "Move stripe behind")
        order.tap()
        try checkPixel(at: panel.coordinate(withNormalizedOffset: point).screenPoint,
                       in: app.frame, expected: "panel background") {
            abs($0 - 18) <= 15 && abs($1 - 48) <= 15 && abs($2 - 71) <= 15
        }
        XCTAssertEqual(order.label, "Bring stripe forward")
        let gem = panel.coordinate(withNormalizedOffset: CGVector(dx: 0.48, dy: 0.23))
        try checkPixel(at: gem.screenPoint, in: app.frame, expected: "visible blue or mint facet") {
            _, green, blue in green > 55 && blue > 90
        }
        XCTAssertEqual(renderer.label, identity)

        answer.tap()
        answer.typeText("763\n")
        XCTAssertEqual(answer.value as? String, "763")
        order.tap()
        try checkPixel(at: panel.coordinate(withNormalizedOffset: point).screenPoint,
                       in: app.frame, expected: "restored gold stripe") {
            $0 > 235 && abs($1 - 207) <= 15 && abs($2 - 101) <= 15
        }
        XCTAssertEqual(order.label, "Move stripe behind")
        XCTAssertEqual(answer.value as? String, "763")
        XCTAssertEqual(renderer.label, identity)
        XCTAssertTrue(app.staticTexts["Panel taps: 1"].exists)

        app.buttons["Reset"].tap()
        XCTAssertTrue(app.staticTexts["Panel taps: 0"].waitForExistence(timeout: 10))
        XCTAssertTrue(answer.waitForExistence(timeout: 10))
        XCTAssertTrue(["", "Answer"].contains(answer.value as? String ?? ""))
    }

    // Sample the actual composition, including the Metal drawable. Its first
    // presentation can trail the accessibility tree on a cold simulator.
    @MainActor
    private func checkPixel(at point: CGPoint, in screen: CGRect, expected: String,
                            matches: (Int, Int, Int) -> Bool) throws {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
            space: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)),
            bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        let deadline = Date().addingTimeInterval(8)
        var rgb = [Int]()
        repeat {
            let image = try XCTUnwrap(XCUIScreen.main.screenshot().image.cgImage)
            let x = floor((point.x - screen.minX) * CGFloat(image.width) / screen.width)
            let y = floor((point.y - screen.minY) * CGFloat(image.height) / screen.height)
            let pixel = try XCTUnwrap(image.cropping(to: CGRect(x: x, y: y, width: 1, height: 1)))
            context.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            let bytes = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
            rgb = [Int(bytes[0]), Int(bytes[1]), Int(bytes[2])]
            if matches(rgb[0], rgb[1], rgb[2]) { return }
        } while Date() < deadline
        print(XCUIApplication().debugDescription)
        XCTFail("Expected \(expected) near \(point), saw sRGB \(rgb)")
    }
}
