package dev.freethinkel.commutator.android.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp

/** "980", "4.1k", "12k": the desktop's short count. */
internal fun shortCount(n: ULong): String = when {
    n >= 10_000u -> "${n / 1_000u}k"
    n >= 1_000u -> String.format(java.util.Locale.US, "%.1fk", n.toDouble() / 1_000)
    else -> n.toString()
}

/**
 * The added lines' share of the size ring. A side that changed always shows: at least a
 * tenth of it, so 72 removed beside 4,100 added is still a visible red arc.
 */
internal fun addedShare(additions: ULong, deletions: ULong): Float = when {
    deletions == 0uL -> 1f
    additions == 0uL -> 0f
    else -> (additions.toFloat() / (additions + deletions).toFloat()).coerceIn(0.1f, 0.9f)
}

/**
 * A change's size as a pill, the desktop's `◔ +4.1k −72 ~70`: a ring split into the share of
 * lines added (green) and removed (red), the two counts, and the files changed. Nothing for a
 * size of nothing.
 */
@Composable
fun SizePill(additions: ULong, deletions: ULong, files: ULong = 0uL, modifier: Modifier = Modifier) {
    if (additions + deletions == 0uL) return
    val add = successColor()
    val del = MaterialTheme.colorScheme.error
    val dot = MaterialTheme.colorScheme.outline
    val warn = warningColor()
    val added = addedShare(additions, deletions)
    val said = "$additions added, $deletions removed" + if (files > 0uL) ", $files files" else ""
    Row(
        modifier
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape)
            .padding(start = 4.dp, end = 8.dp, top = 3.dp, bottom = 3.dp)
            .semantics(mergeDescendants = true) { contentDescription = said },
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Canvas(Modifier.size(14.dp)) {
            val stroke = size.width * 0.14f
            val inset = stroke / 2
            val box = Size(size.width - stroke, size.height - stroke)
            val gap = if (added > 0f && added < 1f) 0.04f else 0f
            var from = 0f
            for ((share, color) in listOf(added to add, (1f - added) to del)) {
                val sweep = share - gap
                if (sweep > 0f) drawArc(
                    color, -90f + 360f * (from + gap / 2), 360f * sweep, useCenter = false,
                    topLeft = Offset(inset, inset), size = box, style = Stroke(stroke),
                )
                from += share
            }
            drawCircle(dot, radius = size.width * 0.18f)
        }
        Text(
            buildAnnotatedString {
                withStyle(SpanStyle(color = add)) { append("+${shortCount(additions)}") }
                withStyle(SpanStyle(color = del)) { append(" −${shortCount(deletions)}") }
                if (files > 0uL) withStyle(SpanStyle(color = warn)) { append(" ~${shortCount(files)}") }
            },
            style = MaterialTheme.typography.labelMedium,
            fontFamily = FontFamily.Monospace,
        )
    }
}
