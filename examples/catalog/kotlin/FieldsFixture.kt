package dev.whit.catalog

import uniffi.whit_canvas.*

// Fixed preview in pixels at 320 dpi. checkFields compares the full frame to Rust.
val fieldsPreviewFrame = CanvasFrame(
    scope = 0, revision = 1,
    layers = listOf(
        CanvasLayer.Draw(listOf(
            CanvasPaint(CanvasRect(0.0, 0.0, 720.0, 480.0), 0xff102638u),
            CanvasPaint(CanvasRect(101.0, 230.0, 619.0, 250.0), 0xff59cbc8u),
        )),
        CanvasLayer.Slot("a", CanvasRect(58.0, 19.0, 662.0, 154.0)),
        CanvasLayer.Slot("divider", CanvasRect(302.0, 182.0, 418.0, 298.0)),
        CanvasLayer.Slot("b", CanvasRect(58.0, 326.0, 662.0, 461.0)),
    ),
    readingOrder = listOf("a", "divider", "b"),
)
