import MetalKit
import SwiftUI

// The panel owns its drawable. Rust sends the same projected, front-facing
// facets to both platforms in panel coordinates normalized to the unit square.
struct PrismPanel: View {
    let faces: [CanvasTriangle]
    let mounted: (String) -> Void

    var body: some View {
        if let gpu = PrismGPU.shared {
            MetalPanel(gpu: gpu, faces: faces, mounted: mounted)
        } else {
            // Allow simulator interaction tests even when Metal is unavailable.
            Canvas { context, size in
                for face in faces {
                    var path = Path()
                    path.move(to: CGPoint(x: CGFloat(face.ax) * size.width, y: CGFloat(face.ay) * size.height))
                    path.addLine(to: CGPoint(x: CGFloat(face.bx) * size.width, y: CGFloat(face.by) * size.height))
                    path.addLine(to: CGPoint(x: CGFloat(face.cx) * size.width, y: CGFloat(face.cy) * size.height))
                    path.closeSubpath()
                    context.fill(path, with: .color(Color(argb: face.argb)))
                }
            }
            .background(Color(argb: 0xff123047))
            .onAppear { mounted("Canvas") }
        }
    }
}

#if os(macOS)
private typealias PanelRepresentable = NSViewRepresentable
#else
private typealias PanelRepresentable = UIViewRepresentable
#endif

private struct MetalPanel: PanelRepresentable {
    let gpu: PrismGPU
    let faces: [CanvasTriangle]
    let mounted: (String) -> Void

    #if os(macOS)
    func makeNSView(context: Context) -> PanelView {
        let view = makePanel()
        view.layerContentsRedrawPolicy = .duringViewResize
        return view
    }

    func updateNSView(_ view: PanelView, context: Context) {
        if view.show(faces) { view.needsDisplay = true }
    }
    #else
    func makeUIView(context: Context) -> PanelView {
        let view = makePanel()
        view.isUserInteractionEnabled = false
        view.contentMode = .redraw
        view.isOpaque = true
        return view
    }

    func updateUIView(_ view: PanelView, context: Context) {
        if view.show(faces) { view.setNeedsDisplay() }
    }
    #endif

    private func makePanel() -> PanelView {
        let view = PanelView(frame: .zero, device: gpu.device)
        view.isPaused = true
        view.enableSetNeedsDisplay = true
        view.colorPixelFormat = .bgra8Unorm
        view.clearColor = MTLClearColorMake(18 / 255, 48 / 255, 71 / 255, 1)
        // Report the identity of the actual MTKView, not a SwiftUI state key.
        Task { @MainActor [weak view] in
            guard let view else { return }
            mounted("Metal \(view.token)")
        }
        return view
    }
}

private final class PanelView: MTKView {
    let token = UUID().uuidString.prefix(6)
    private var faces: [CanvasTriangle] = []

    /// Whether the panel must be drawn again.
    func show(_ next: [CanvasTriangle]) -> Bool {
        guard faces != next else { return false }
        faces = next
        return true
    }

    #if os(macOS)
    // SwiftUI handles the pointer on the slot, as on iOS.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    #endif

    override func draw(_ rect: CGRect) {
        guard drawableSize.width > 0, drawableSize.height > 0,
              let gpu = PrismGPU.shared, let pass = currentRenderPassDescriptor, let drawable = currentDrawable,
              let buffer = gpu.queue.makeCommandBuffer(),
              let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        // Each vertex is one uint4. Only the low 24 bits of the color are used.
        let vertices = faces.flatMap { face in
            [SIMD4(face.ax.bitPattern, face.ay.bitPattern, face.argb, 0),
             SIMD4(face.bx.bitPattern, face.by.bitPattern, face.argb, 0),
             SIMD4(face.cx.bitPattern, face.cy.bitPattern, face.argb, 0)]
        }
        encoder.setRenderPipelineState(gpu.pipeline)
        vertices.withUnsafeBytes { bytes in
            guard !bytes.isEmpty, let base = bytes.baseAddress else { return }
            encoder.setVertexBytes(base, length: bytes.count, index: 0)
            encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: vertices.count)
        }
        encoder.endEncoding()
        buffer.present(drawable)
        buffer.commit()
    }
}

@MainActor
private struct PrismGPU {
    static let shared = PrismGPU()
    let device: MTLDevice
    let queue: MTLCommandQueue
    let pipeline: MTLRenderPipelineState

    private init?() {
        let source = """
        #include <metal_stdlib>
        using namespace metal;
        struct Out { float4 position [[position]]; float3 color; };
        vertex Out project(uint i [[vertex_id]], constant uint4 *vertices [[buffer(0)]]) {
            uint4 v = vertices[i];
            float2 p = as_type<float2>(v.xy) * float2(2, -2) + float2(-1, 1);
            uint3 rgb = uint3(v.z >> 16, v.z >> 8, v.z) & 255u;
            return {float4(p, 0, 1), float3(rgb) / 255.0f};
        }
        fragment float4 shade(Out v [[stage_in]]) { return float4(v.color, 1); }
        """
        guard let device = MTLCreateSystemDefaultDevice(),
              let queue = device.makeCommandQueue(),
              let library = try? device.makeLibrary(source: source, options: nil) else { return nil }
        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.vertexFunction = library.makeFunction(name: "project")
        descriptor.fragmentFunction = library.makeFunction(name: "shade")
        descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
        guard let pipeline = try? device.makeRenderPipelineState(descriptor: descriptor) else { return nil }
        self.device = device
        self.queue = queue
        self.pipeline = pipeline
    }
}
