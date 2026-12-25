# Whit Canvas

Arrange native controls between drawing commands on iOS, macOS and Android. The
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

Viewport rectangles take fractional edges relative to the stage. The frame keeps
the four pixel-aligned edges. Left and top are inclusive, right and bottom
exclusive. Derive width and height only for layout. SwiftUI uses points and the
display scale. Compose measures in pixels and passes 1. Draws are decorative.
A meaningful diagram needs a native accessibility representation. Native
controls own text, focus and accessibility actions.

## Interactive delivery

One [Presenter](src/presenter.rs) owns a model and the layout state for one
screen. Implement `Model` with a small `Copy + Eq` key that identifies every
change to appearance or input. The key must equal itself so that adoption
can settle. For a floating-point pose, reject non-finite samples and use
the bits of the accepted value as in [Prism](../examples/catalog/src/canvas/screen.rs).
Build the scene from that key and a viewport.
Return a plain canvas or a record with application-specific slot content.

```rust
use whit_canvas::{CanvasFrame, CanvasLayer, Model, Presenter, Scene, Viewport};

struct Editor { shifted: bool }

impl Model for Editor {
    type Key = bool;
    type Frame = CanvasFrame;

    fn key(&self) -> bool { self.shifted }
    fn scene(shifted: bool, v: Viewport) -> Option<Scene> {
        let top = if shifted { 0.5 } else { 0.1 };
        let rect = v.rect(0.1, top, 0.9, top + 0.3)?;
        Some(Scene::new([CanvasLayer::slot("editor", rect)], ["editor"]).unwrap())
    }
    fn frame(_: bool, canvas: CanvasFrame) -> CanvasFrame { canvas }
}

let mut screen = Presenter::new(Editor { shifted: false });
let a = screen.configure(1, Viewport::new(360., 240., 2.)).unwrap();
screen.model.shifted = true;
assert!(screen.offer().is_none()); // A is still in flight.
let b = screen.adopt(a.revision).unwrap(); // The latest model is offered automatically.
assert!(screen.adopt(b.revision).is_none());
```

1. Call `offer()` after changing application state. An unchanged key or
   an outstanding candidate skips scene construction. Apply only complete
   frames. A missing reply leaves the mounted tree intact. Within one
   presenter each frame has a higher revision than the one before.
2. Acknowledge an applied frame with `adopt`, or use `discard` if it will
   never be applied. Both return any required correction immediately.
   After a discard that includes the same content under a new revision.
   The [delivery state machine](src/delivery.rs) ignores late replies.
   Reconnect if the host lost a candidate. Use a new scope for a new visit.
   A new scope, viewport or connection drops the layout of every earlier
   frame, including a candidate the host still holds. `configure` and
   `reconnect` return the frame that is due at once, unless the host still
   holds a candidate. Its decision then returns that frame.
3. Capture one pointer with `begin` using the displayed revision and stage
   coordinates. A candidate that is mounted but not yet acknowledged counts
   as displayed, so a pointer can go down on it. The first `drag` latches the visual key of the revision
   mounted at recognition. The touch-down point and rectangle stay fixed.
   Later moves keep that basis even when a preview moves the slot. On
   release get the basis from `drag` even if no move arrived, apply the
   final position and consume the operation with `end`. Cancel on an action change.
4. Implement `Model::cancel` to drop provisional state and `Model::stop` to
   also end transient animation. A change of scope or viewport stops input,
   and so does reconnecting. Adopting a scene without the captured slot
   cancels its operation. So does discarding the frame it began on or
   was first dragged on. `cancel` and `stop` on the presenter do the same at
   the application's request and return the frame that is due.

The presenter retains hit regions and keys for at most two revisions.
The host acknowledges UI adoption independently of display scanout.
Separate renderers can present at different times.

## Use from a mobile app

Depend on this crate with `features = ["uniffi"]` in the app's Rust library.
Call `whit_canvas::uniffi_reexport_scaffolding!()` after the app's own
`uniffi::setup_scaffolding!()`. Whit Build generates both components from
one library. The optional `export_lifecycle!(Screen, Frame, presenter)` macro
adds the six shared UniFFI methods to an app's screen. The named accessor
provides mutable access to the presenter, as in [Fields](../examples/catalog/src/canvas/fields.rs).

- **SwiftUI** — Compile the [Swift sources](swift) with both generated Swift
  files and FFI module maps. Make the generated screen conform to
  `CanvasScreen` or `CanvasHorizontalScreen`. Keep `CanvasHost` in SwiftUI
  state. `CanvasStage` owns measurement and adoption. Apply replies with
  `host.apply`. See the [Fields screen](../examples/catalog/mobile/apple/FieldsDemo.swift)
  and [build settings](../examples/catalog/mobile/apple/catalog.yml).
- **Compose** — Include the [Kotlin sources](kotlin) and both generated
  packages. Call `rememberCanvasHost` with the generated method references.
  Put `Modifier.canvasViewport(host)` on one stage and pass the host's frame
  to `WhitCanvas`. Call `host.update` for actions. See the
  [Fields screen](../examples/catalog/mobile/android/src/main/java/dev/whit/catalog/FieldsDemo.kt)
  and [Gradle configuration](../examples/catalog/mobile/android/build.gradle.kts).

Both hosts handle reattachment and optional horizontal gestures. Use
`WhitCanvas` directly for fixed previews. Application code chooses the stage
size, native controls, accessibility actions and motion policy.

[Prism](../examples/catalog/src/canvas/screen.rs) projects a rotating gem.
Fields moves two text editors and a divider. See the
[mobile checks](../examples/catalog/mobile#try-ordered-canvas-layers).
