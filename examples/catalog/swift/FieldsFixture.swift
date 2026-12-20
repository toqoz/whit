// Fixed preview in points at 2x. checkFields compares the full frame to Rust.
enum FieldsPreview {
    static let frame = CanvasFrame(
        scope: 0, revision: 1,
        layers: [
            .draw(commands: [
                CanvasPaint(rect: CanvasRect(left: 0, top: 0, width: 360, height: 240), argb: 0xff102638),
                CanvasPaint(rect: CanvasRect(left: 50.5, top: 115, width: 259, height: 10), argb: 0xff59cbc8),
            ]),
            .slot(id: "a", rect: CanvasRect(left: 29, top: 9.5, width: 302, height: 67.5)),
            .slot(id: "divider", rect: CanvasRect(left: 151, top: 91, width: 58, height: 58)),
            .slot(id: "b", rect: CanvasRect(left: 29, top: 163, width: 302, height: 67.5)),
        ],
        readingOrder: ["a", "divider", "b"]
    )
}
