import SwiftUI

#if DEBUG
import WhitLogBox
#endif

@main @MainActor
struct CatalogApp: App {
    init() { CatalogLog.install() }

    var body: some Scene {
        WindowGroup {
            CatalogScreen()
            #if DEBUG
            .whitLogBox(CatalogLog.box)
            #endif
        }
        .defaultSize(width: 480, height: 720)
    }
}
