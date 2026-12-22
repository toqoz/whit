package dev.whit.stories

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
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
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

/**
 * A component the viewer can show by name. Give the counterpart on iOS the
 * same ID to see the two side by side.
 */
internal class Story(val id: String, val title: String, val content: @Composable () -> Unit)

internal val stories = listOf(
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
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        control()
        Text(
            text,
            Modifier.align(Alignment.TopCenter).padding(top = 24.dp),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

/** [capture] observes everything drawn here, including the background. */
@Composable
internal fun StoryStage(capture: Modifier, story: Story) {
    MaterialTheme {
        Box(capture.size(320.dp, 192.dp).background(MaterialTheme.colorScheme.surface)) {
            story.content()
        }
    }
}

internal const val PAD = "position-pad"

internal fun manifest(): String {
    fun entry(id: String, title: String) =
        JSONObject().put("id", id).put("title", title).put("framework", "Jetpack Compose")
    val list = JSONArray().put(entry(PAD, "Position pad"))
    for (story in stories) list.put(entry(story.id, story.title))
    return list.toString()
}
