// Fixed preview in points at 2x. checkFields compares the full frame to Rust.
enum FieldsPreview {
    static let frame = CanvasFrame(
        scope: 0, revision: 1,
        layers: [
            .draw(commands: [
                CanvasPaint(rect: CanvasRect(left: 0, top: 0, right: 360, bottom: 240), argb: 0xff102638),
                CanvasPaint(rect: CanvasRect(left: 50.5, top: 115, right: 309.5, bottom: 125), argb: 0xff59cbc8),
            ]),
            .slot(id: "a", rect: CanvasRect(left: 29, top: 9.5, right: 331, bottom: 77)),
            .slot(id: "divider", rect: CanvasRect(left: 151, top: 91, right: 209, bottom: 149)),
            .slot(id: "b", rect: CanvasRect(left: 29, top: 163, right: 331, bottom: 230.5)),
        ],
        readingOrder: ["a", "divider", "b"]
    )
}
