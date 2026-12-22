package stories

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import dev.whit.example.design.Badge
import dev.whit.example.design.Rating
import dev.whit.stories.Story

val stories = listOf(
    Story("rating", "Rating") {
        var value by remember { mutableIntStateOf(3) }
        Centered { Rating(value, { value = it }) }
    },
    Story("badge", "Badge") { Centered { Badge(12) } },
)

@Composable
private fun Centered(content: @Composable () -> Unit) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { content() }
}
