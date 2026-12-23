package dev.whit.example.design

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** One to five stars. Tap a star to choose it. */
@Composable
fun Rating(value: Int, onValueChange: (Int) -> Unit, modifier: Modifier = Modifier) {
    val style = TextStyle(color = colorResource(R.color.brand), fontSize = 32.sp)
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        for (star in 1..5) {
            Box(Modifier.size(44.dp).clickable { onValueChange(star) }, contentAlignment = Alignment.Center) {
                BasicText(if (star <= value) "★" else "☆", style = style)
            }
        }
    }
}
