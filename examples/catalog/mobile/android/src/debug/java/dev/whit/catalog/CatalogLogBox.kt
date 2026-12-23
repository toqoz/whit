package dev.whit.catalog

import android.content.Intent
import android.util.Log
import androidx.compose.runtime.Composable
import uniffi.whit_catalog.WhitLogSink
import uniffi.whit_catalog.demoCatalogPanic
import uniffi.whit_catalog.installCatalogPanicReports
import whit.tracing.Overlay
import whit.tracing.WhitLogBox

// The hook lives for the process. Don't retain an Activity or a view in its sink.
private val box = WhitLogBox()
private var installed: Boolean? = null

private fun installReports(show: Boolean) =
    installCatalogPanicReports(object : WhitLogSink {
        override fun writeLine(line: String) {
            Log.e("Whit", line)
            if (show) box.report(line)
        }
    })

internal fun installDiagnostics(launch: Intent?, fresh: Boolean) {
    val show = launch?.getBooleanExtra("logboxOff", false) != true
    val active = installed ?: installReports(show).also { installed = it }
    if (!active && show) {
        box.warning("Could not start the Catalog panic reporter")
    } else if (active && fresh && launch?.getBooleanExtra("logbox", false) == true) {
        demoCatalogPanic()
    }
}

@Composable
internal fun CatalogLogBox() = box.Overlay()
