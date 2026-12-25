import SwiftUI

#if DEBUG
import WhitLogBox
#endif

@main @MainActor
struct CatalogApp: App {
    init() { CatalogLog.install() }

    var body: some Scene {
        WindowGroup {
            Group {
                if let note = NoteFieldDemo.requested {
                    NoteFieldDemo(setup: note)
                } else {
                    CatalogScreen()
                }
            }
            #if DEBUG
            .whitLogBox(CatalogLog.box)
            #endif
        }
    }
}
