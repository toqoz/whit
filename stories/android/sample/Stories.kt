package stories

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.whit.stories.Story
import kotlin.math.roundToInt

// Shown if there is no stories.toml.
val stories = listOf(
    Story("button", "Button") { ButtonStory() },
    Story("toggle", "Toggle") { ToggleStory() },
    Story("slider", "Slider") { SliderStory() },
)

@Composable
private fun ButtonStory() {
    var saves by rememberSaveable { mutableIntStateOf(0) }
    Captioned("Saved $saves×") {
        Button(onClick = { saves++ }) { Text("Save changes") }
    }
}

@Composable
private fun ToggleStory() {
    var isOn by rememberSaveable { mutableStateOf(false) }
    Captioned(if (isOn) "Notifications on" else "Notifications off") {
        Switch(checked = isOn, onCheckedChange = { isOn = it })
    }
}

@Composable
private fun SliderStory() {
    var volume by rememberSaveable { mutableFloatStateOf(.5f) }
    Captioned("Volume ${(volume * 100).roundToInt()}%") {
        Slider(value = volume, onValueChange = { volume = it }, modifier = Modifier.width(240.dp))
    }
}

/** Keep the control at the center of the stage and its state above it. */
@Composable
private fun Captioned(text: String, control: @Composable BoxScope.() -> Unit) {
    MaterialTheme {
        Surface(Modifier.fillMaxSize()) {
            Box(contentAlignment = Alignment.Center) {
                control()
                Text(
                    text,
                    Modifier.align(Alignment.TopCenter).padding(top = 24.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }
}
