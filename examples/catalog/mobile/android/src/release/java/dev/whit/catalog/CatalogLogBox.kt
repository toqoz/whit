package dev.whit.catalog

import android.content.Intent
import android.util.Log
import androidx.compose.runtime.Composable
import uniffi.whit_catalog.WhitLogSink
import uniffi.whit_catalog.installCatalogPanicReports

// The process hook outlives Activity recreation. Release Rust omits the payload.
private val installed by lazy {
    installCatalogPanicReports(object : WhitLogSink {
        override fun writeLine(line: String) {
            Log.e("Whit", line)
        }
    })
}

@Suppress("UNUSED_PARAMETER")
internal fun installDiagnostics(launch: Intent?, fresh: Boolean) {
    if (!installed) Log.w("Whit", "Could not start the Catalog panic reporter")
}

@Composable
internal fun CatalogLogBox() = Unit
