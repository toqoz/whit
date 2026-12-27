package dev.whit.stories

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import stories.stories

/**
 * A component the viewer can show by name. Give the counterpart on iOS the
 * same ID to see the two side by side.
 */
class Story(val id: String, val title: String, val content: @Composable () -> Unit)

/** The stage of every story, in dp. The launcher has the same size in `stage.rs`. */
internal const val STAGE_WIDTH = 320
internal const val STAGE_HEIGHT = 192
/** Pixels per dp, which the profile and the emulator both use. */
internal const val SCALE = 3

/** [capture] observes everything drawn here, including the background. */
@Composable
internal fun StoryStage(capture: Modifier, story: Story) {
    // The stories choose the theme. This is only the window behind them. A
    // component that does not fill it is in the middle, as in SwiftUI.
    Box(
        capture.size(STAGE_WIDTH.dp, STAGE_HEIGHT.dp).background(Color.White),
        contentAlignment = Alignment.Center,
    ) {
        story.content()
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
