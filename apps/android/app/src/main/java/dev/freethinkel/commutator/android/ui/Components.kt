package dev.freethinkel.commutator.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.toShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.freethinkel.commutator.android.design.LocalDarkTheme
import dev.freethinkel.commutator.android.design.ProjectColors
import uniffi.commutator_core.ChatIndicator
import uniffi.commutator_core.SessionRow
import uniffi.commutator_core.projectColorIndex
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import kotlinx.coroutines.delay

/**
 * Grouped-list corners (Android 16 settings style): the group's outer
 * corners are large, the seams between items small.
 */
fun segmentShape(index: Int, count: Int, outer: Dp = 24.dp, inner: Dp = 6.dp): Shape {
    val top = if (index == 0) outer else inner
    val bottom = if (index == count - 1) outer else inner
    return RoundedCornerShape(topStart = top, topEnd = top, bottomStart = bottom, bottomEnd = bottom)
}

/** A section title above a group. */
@Composable
fun SectionHeader(text: String, modifier: Modifier = Modifier, trailing: @Composable (() -> Unit)? = null) {
    Box(modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 20.dp, bottom = 8.dp)) {
        Text(
            text,
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier.align(Alignment.CenterStart),
        )
        trailing?.let { Box(Modifier.align(Alignment.CenterEnd)) { it() } }
    }
}

/**
 * A group of items with segmented corners and 2dp seams.
 */
@Composable
fun SegmentedGroup(
    count: Int,
    modifier: Modifier = Modifier,
    item: @Composable (index: Int, shape: Shape) -> Unit,
) {
    Column(modifier.padding(horizontal = 12.dp)) {
        for (i in 0 until count) {
            item(i, segmentShape(i, count))
            if (i < count - 1) Spacer(Modifier.height(2.dp))
        }
    }
}

/** Project monogram tile, toned by the core's stable project color. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ProjectTile(name: String?, colorIndex: Int, size: Dp = 40.dp, modifier: Modifier = Modifier) {
    val tone = ProjectColors.color(colorIndex, LocalDarkTheme.current)
    // Expressive shapes: projects are "cookies", projectless sessions a circle.
    val shape = when {
        name == null -> CircleShape
        size < 28.dp -> RoundedCornerShape(size * 0.28f)
        else -> MaterialShapes.Cookie9Sided.toShape()
    }
    Box(
        modifier.size(size).clip(shape).background(tone.copy(alpha = 0.16f)),
        contentAlignment = Alignment.Center,
    ) {
        if (name != null) {
            val fontSize = (size.value * if (size < 28.dp) 0.62f else 0.42f).sp
            Text(
                name.trim().take(1).uppercase(),
                color = tone,
                fontWeight = FontWeight.SemiBold,
                fontSize = fontSize,
                style = androidx.compose.ui.text.TextStyle(
                    lineHeight = fontSize,
                    lineHeightStyle = androidx.compose.ui.text.style.LineHeightStyle(
                        androidx.compose.ui.text.style.LineHeightStyle.Alignment.Center,
                        androidx.compose.ui.text.style.LineHeightStyle.Trim.Both,
                    ),
                ),
            )
        } else {
            dev.freethinkel.commutator.android.design.ZIcon(dev.freethinkel.commutator.android.design.ZIcons.NoProject, null, Modifier.size(size * 0.5f), tint = tone)
        }
    }
}

fun SessionRow.colorIndex(): Int = (project?.colorIndex ?: projectColorIndex("home")).toInt()

@Composable
fun successColor(): Color = if (LocalDarkTheme.current) Color(0xFF34D399) else Color(0xFF15803D)

@Composable
fun warningColor(): Color = if (LocalDarkTheme.current) Color(0xFFFACC15) else Color(0xFFA16207)

/** A working row's turn time, as on desktop: seconds for the first minute,
 *  then whole minutes, then hours. Wakes only when the text changes. */
@Composable
private fun WorkingElapsed(sinceMs: Long) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(sinceMs) {
        while (true) {
            now = System.currentTimeMillis()
            delay(WorkingTime.nextChangeMs(sinceMs, now) - now)
        }
    }
    Text(
        WorkingTime.label((now - sinceMs) / 1000),
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

object WorkingTime {
    fun label(secs: Long): String = secs.coerceAtLeast(0).let {
        when {
            it < 60 -> "${it}s"
            it < 3600 -> "${it / 60}m"
            else -> "${it / 3600}h"
        }
    }

    /** When [label] next changes for a turn that began at [sinceMs]. */
    fun nextChangeMs(sinceMs: Long, nowMs: Long): Long {
        val secs = ((nowMs - sinceMs) / 1000).coerceAtLeast(0)
        val step = when {
            secs < 60 -> 1L
            secs < 3600 -> 60L
            else -> 3600L
        }
        return sinceMs + (secs / step + 1) * step * 1000
    }
}

/** Live status at the trailing edge of a session row (desktop wording). */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun StatusLabel(row: SessionRow) {
    @Composable
    fun label(text: String, color: Color, dot: Boolean, icon: Int = dev.freethinkel.commutator.android.design.ZIcons.Check) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (dot) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(color))
            } else {
                dev.freethinkel.commutator.android.design.ZIcon(icon, null, Modifier.size(15.dp), tint = color)
            }
            Spacer(Modifier.width(5.dp))
            Text(text, style = MaterialTheme.typography.labelLarge, color = color)
        }
    }
    // A send that never reached the host outranks the live state; a finished
    // run reads Done only until it's been seen.
    if (row.sendState == uniffi.commutator_core.SendState.FAILED) return label("Failed", MaterialTheme.colorScheme.error, dot = true)
    when (row.indicator) {
        ChatIndicator.WORKING -> Row(verticalAlignment = Alignment.CenterVertically) {
            LoadingIndicator(Modifier.size(26.dp))
            row.workingSinceMs?.let { WorkingElapsed(it) }
        }
        // Waiting on background work that will wake it: the desktop's muted dot.
        ChatIndicator.WAITING -> label("Waiting", MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.55f), dot = true)
        ChatIndicator.AWAITING_INPUT -> label("Input", MaterialTheme.colorScheme.error, dot = false, icon = dev.freethinkel.commutator.android.design.ZIcons.Question)
        ChatIndicator.ERRORED -> label("Failed", MaterialTheme.colorScheme.error, dot = true)
        ChatIndicator.COMPLETED, ChatIndicator.IDLE -> if (row.wokeAtMs != null) label("Woke", MaterialTheme.colorScheme.onSurfaceVariant, dot = false, icon = dev.freethinkel.commutator.android.design.ZIcons.Alarm) else if (row.indicator == ChatIndicator.COMPLETED && row.unseen) label("Done", successColor(), dot = false) else Row(verticalAlignment = Alignment.CenterVertically) {
            if (row.unseen) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primary))
                Spacer(Modifier.width(5.dp))
            }
            Text(row.timeLabel, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.outline)
        }
    }
}

/** The composer's surface: bright in light (like a sheet of paper), raised in dark. */
@Composable
fun composerContainer(): Color =
    if (LocalDarkTheme.current) MaterialTheme.colorScheme.surfaceContainerHigh else MaterialTheme.colorScheme.surfaceContainerLowest

@Composable
fun chipContainer(): Color =
    if (LocalDarkTheme.current) MaterialTheme.colorScheme.surfaceContainerHighest else MaterialTheme.colorScheme.surfaceContainer

/** Segmented list shapes, with a lone item rounded like a whole group. */
@Composable
fun segmentedShapes(index: Int, count: Int): androidx.compose.material3.ListItemShapes =
    if (count == 1) {
        androidx.compose.material3.ListItemDefaults.shapes(shape = RoundedCornerShape(24.dp))
    } else {
        androidx.compose.material3.ListItemDefaults.segmentedShapes(index, count)
    }

/** Inside a full-screen dialog: status and navigation bar icons that read on the page (dark on light). */
@Composable
fun DialogSystemBars(lightIcons: Boolean = LocalDarkTheme.current) {
    val view = androidx.compose.ui.platform.LocalView.current
    androidx.compose.runtime.SideEffect {
        val window = (view.parent as? androidx.compose.ui.window.DialogWindowProvider)?.window ?: return@SideEffect
        androidx.core.view.WindowCompat.getInsetsController(window, view).apply {
            isAppearanceLightStatusBars = !lightIcons
            isAppearanceLightNavigationBars = !lightIcons
        }
    }
}
