package dev.whit.example.design

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * A count on the brand color. It is internal to the module, which the stories
 * reach as tests do.
 */
@Composable
internal fun Badge(count: Int, modifier: Modifier = Modifier) {
    BasicText(
        "$count",
        modifier.background(colorResource(R.color.brand), CircleShape).padding(horizontal = 14.dp, vertical = 6.dp),
        TextStyle(color = Color.White, fontSize = 20.sp, fontWeight = FontWeight.SemiBold),
    )
}
