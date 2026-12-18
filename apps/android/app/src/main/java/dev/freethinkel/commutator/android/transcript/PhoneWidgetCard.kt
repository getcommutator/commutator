package dev.freethinkel.commutator.android.transcript

import android.app.AlertDialog
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.freethinkel.commutator.android.design.TranscriptPalette
import dev.freethinkel.commutator.android.widget.PhoneWidget
import dev.freethinkel.commutator.android.widget.PhoneWidgets
import uniffi.commutator_core.ColorRole

/** An agent's phone widget in the chat: its preview and Add to Home Screen. */
@Composable
fun PhoneWidgetCard(widgetId: String, title: String, palette: TranscriptPalette) {
    val widget by PhoneWidgets.all.collectAsState()
    val shown = widget.firstOrNull { it.id == widgetId }
    val context = LocalContext.current
    val text = Color(palette[ColorRole.TEXT])
    val muted = Color(palette[ColorRole.TEXT_TERTIARY])
    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(
            Modifier.widthIn(max = 360.dp).fillMaxWidth().height(170.dp)
                .background(Color(palette[ColorRole.CHIP_BACKGROUND]), RoundedCornerShape(22.dp))
                .padding(16.dp),
        ) {
            if (shown == null) {
                Text("“$title” isn’t on your host’s list anymore.", color = muted, fontSize = 13.sp)
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(shown.title, color = muted, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
                    shown.elements.forEach { Preview(it, text, muted) }
                }
            }
        }
        FilledTonalButton(enabled = shown != null, onClick = {
            if (shown != null && !PhoneWidgets.requestPin(context, shown.id)) {
                AlertDialog.Builder(context)
                    .setTitle("Add to Home Screen")
                    .setMessage("Touch and hold an empty spot on your Home Screen, tap Widgets, and add Agent Widget from Commutator. Then choose “${shown.title}”.")
                    .setPositiveButton("OK", null)
                    .show()
            }
        }) { Text("Add to Home Screen") }
    }
}

@Composable
private fun Preview(element: PhoneWidget.Element, text: Color, muted: Color) {
    when (element) {
        is PhoneWidget.Element.Text -> Text(
            element.text,
            color = if (element.style == "caption") muted else text,
            fontSize = when (element.style) {
                "title" -> 16.sp
                "caption" -> 12.sp
                "metric" -> 30.sp
                else -> 14.sp
            },
            fontWeight = if (element.style == "title" || element.style == "metric") FontWeight.Bold else null,
            maxLines = if (element.style == "body" || element.style == null) 3 else 1,
            overflow = TextOverflow.Ellipsis,
        )
        is PhoneWidget.Element.Gauge -> Column(Modifier.fillMaxWidth()) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(element.label, color = muted, fontSize = 12.sp, maxLines = 1)
                Text(element.valueText ?: "${Math.round(element.value * 100)}%", color = text, fontSize = 12.sp, maxLines = 1)
            }
            LinearProgressIndicator(progress = { element.value }, modifier = Modifier.fillMaxWidth().padding(top = 3.dp))
        }
        is PhoneWidget.Element.Items -> Column {
            element.items.forEach { item ->
                Text(
                    listOfNotNull(item.done?.let { if (it) "✓" else "○" }, item.text).joinToString(" "),
                    color = if (item.done == true) muted else text,
                    fontSize = 14.sp,
                    textDecoration = if (item.done == true) TextDecoration.LineThrough else null,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        is PhoneWidget.Element.Row -> Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            element.items.forEach { Box(Modifier.weight(1f)) { Preview(it, text, muted) } }
        }
        // A preview: taps work on the Home Screen.
        is PhoneWidget.Element.Button -> Text(element.label, color = text, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1)
        is PhoneWidget.Element.Counter -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(element.label, color = muted, fontSize = 14.sp, maxLines = 1)
            Text("−  ${element.value}  +", color = text, fontSize = 14.sp, fontWeight = FontWeight.Bold, maxLines = 1)
        }
    }
}
