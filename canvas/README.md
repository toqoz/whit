# Whit Canvas

Arrange native controls between drawing commands on iOS and Android. The
Rust crate is experimental. Its core has no default dependencies. The two
small source adapters run in the app alongside its generated bindings.

## One scene

The list goes from back to front. Only adjacent draws share a native canvas.
A slot is a stable ID and a rectangle. The host decides which view to put in
it. The same control can appear multiple times under different IDs.

```rust
use whit_canvas::{CanvasLayer as Layer, Scene, Viewport};

let v = Viewport::new(360., 240., 2.).unwrap();
let panel = v.rect(0.125, 0.1, 0.875, 0.9).unwrap();
let stripe = v.rect(0., 0.3, 1., 0.4).unwrap();
let scene = Scene::new([
    Layer::paint(v.rect(0., 0., 1., 1.).unwrap(), 0xff102638),
    Layer::slot("panel", panel),
    Layer::paint(stripe, 0xffffcf65),
], ["panel"]).unwrap();
let frame = scene.frame(0, 1);
assert_eq!(frame.layers.len(), 3);
```

Use a nonempty ID once per scene. Reading order lists every slot exactly once.
Slot identity is the pair of scope and ID. Moving a slot keeps its state.
Removing it from the adopted tree ends its lifetime. Changing scope replaces
all slots. A revision only identifies the layout used for input.

Viewport rectangles take fractional edges relative to the stage. Edges snap
to physical pixels before widths are calculated. SwiftUI uses points and the
display scale. Compose measures in pixels and passes 1. Draws are decorative.
A meaningful diagram needs a native accessibility representation. Native
controls own text, focus and accessibility actions.

## Interactive delivery

Use one [Presenter](src/presenter.rs) per mounted screen. Keep application
data, animation policy and gesture interpretation in the application.

1. Configure a scope and viewport. Choose a small, comparable key that changes
   with every visible or interactive change. Call `offer` with that key and
   a scene builder. No scene is built when the key matches the displayed
   state or the host already has a pending frame.
2. Apply a returned frame as a unit. Acknowledge its revision with `adopt`
   once the UI accepts it. If the candidate will never be displayed, use
   `discard`. After either accepted decision, offer the **current** model
   again. This covers a reversal while another update was pending. Ignore
   stale acknowledgements. If the host loses track of its frame, `reconnect`
   invalidates both revisions and the active gesture before a fresh offer.
3. Begin a gesture with the revision the host actually used and a point in
   stage coordinates. Only the frontmost slot at that point can capture it.
   Keep one pointer. Use its operation ID, initial point, rect and captured
   key through the drag. Recompute the final value on release. Cancel on
   scroll, focus loss or a change to the action's meaning. A new viewport,
   scope or removal of the captured slot also invalidates the capture.
4. Use the same ordered renderer for application frames and fixed previews.
   No application-specific content is stored in `CanvasFrame`.

The presenter retains the two keys and their slot regions, without retaining
draw lists. Hosts acknowledge UI adoption independently of display scanout.
Separate renderers can present at different times.

## Use from a mobile app

Depend on this crate with `features = ["uniffi"]` in the app's Rust library.
Call `whit_canvas::uniffi_reexport_scaffolding!()` after the app's own
`uniffi::setup_scaffolding!()`. Whit Build generates both components from
one library. Compile the [SwiftUI renderer](swift/WhitCanvas.swift) with both
generated Swift files and both FFI module maps. Include the [Compose renderer](kotlin/WhitCanvas.kt)
and both Kotlin packages. See the [Xcode project](../examples/catalog/mobile/ios/project.yml)
and [Gradle configuration](../examples/catalog/mobile/android/build.gradle.kts).

[Prism](../examples/catalog/src/canvas/screen.rs) projects a rotating gem into
a native slot. [Fields](../examples/catalog/src/canvas/fields.rs) moves two
editors and a divider. Both use the same core and renderer. See the
[mobile checks](../examples/catalog/mobile#try-ordered-canvas-layers).
