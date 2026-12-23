package dev.whit.example.design

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

enum class Tone { Info, Danger }

/** A message that the user can close. */
@Composable
fun Notice(text: String, onClose: () -> Unit, modifier: Modifier = Modifier, tone: Tone = Tone.Info) {
    val color = if (tone == Tone.Danger) Color(0xFFD32F2F) else colorResource(R.color.brand)
    val style = TextStyle(color = Color.White, fontSize = 16.sp)
    Row(
        modifier.fillMaxWidth().background(color, RoundedCornerShape(12.dp)).padding(16.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicText(text, Modifier.weight(1f), style)
        BasicText("✕", Modifier.clickable(onClick = onClose), style)
    }
}
