package dev.whit.catalog

import android.content.Intent
import androidx.compose.runtime.Composable

// The LogBox history, UI and hook installation are exclusive to src/debug.
@Suppress("UNUSED_PARAMETER")
internal fun installLogBox(launch: Intent?, fresh: Boolean) = Unit

@Composable
internal fun CatalogLogBox() = Unit
