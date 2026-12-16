package dev.freethinkel.commutator.android.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.design.ZIcon
import dev.freethinkel.commutator.android.design.ZIcons
import kotlinx.coroutines.launch
import uniffi.commutator_core.CoreException
import uniffi.commutator_core.GuestRequest
import uniffi.commutator_core.GuestShare
import uniffi.commutator_core.SessionHandle
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

/**
 * The chat's guest link (Labs), docked above the composer like the queue:
 * who has it and until when, Auto-send, Stop, and what the guest wrote, each
 * waiting for Send or Dismiss (the desktop's `guest_requests.rs`).
 */
@Composable
fun GuestPanel(share: GuestShare, handle: SessionHandle, model: AppModel) {
    val scope = rememberCoroutineScope()
    // Rows already sent or dismissed, until the host's next state drops them.
    var resolving by remember { mutableStateOf(emptySet<String>()) }
    LaunchedEffect(share.requests) { resolving = resolving.intersect(share.requests.map { it.id }.toSet()) }
    // The switch moves at the tap; the host's answer settles it.
    var autoSend by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(share.autoSend) { autoSend = null }

    fun call(failure: String, work: suspend () -> Unit, undo: () -> Unit = {}) = scope.launch {
        try {
            work()
        } catch (e: Exception) {
            undo()
            model.toast("$failure: ${guestError(e)}")
        }
    }

    val until = untilLabel(share.expiresAtMs, System.currentTimeMillis())
    val (who, whenText) = share.guestName?.let { it to "until $until" } ?: ("Guest link" to "not opened yet · until $until")
    val requests = share.requests.filter { it.id !in resolving }
    val count = 1 + requests.size

    Column(Modifier.fillMaxWidth().padding(bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        GuestRow(0, count) {
            Row(Modifier.padding(start = 14.dp, end = 4.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                ZIcon(ZIcons.Person, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(who, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(whenText, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                val on = autoSend ?: share.autoSend
                Row(
                    Modifier.toggleable(on, role = Role.Switch) { next ->
                        autoSend = next
                        call("Couldn't change Auto-send", { handle.setGuestAutoSend(next) }, undo = { autoSend = null })
                    }.padding(start = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Auto-send", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Spacer(Modifier.width(8.dp))
                    Switch(on, onCheckedChange = null)
                }
                // A red stop: it ends the link for good.
                IconButton(onClick = { call("Couldn't stop sharing", { handle.stopGuestShare() }) }) {
                    ZIcon(ZIcons.Stop, "Stop sharing", Modifier.size(16.dp), tint = MaterialTheme.colorScheme.error)
                }
            }
        }
        requests.forEachIndexed { i, request ->
            fun resolve(send: Boolean) {
                resolving = resolving + request.id
                call(
                    if (send) "Couldn't send it" else "Couldn't dismiss it",
                    { handle.resolveGuestRequest(request.id, send) },
                    undo = { resolving = resolving - request.id },
                )
            }
            GuestRow(i + 1, count) {
                Row(Modifier.padding(start = 44.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        requestLine(request),
                        style = MaterialTheme.typography.bodyMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(onClick = { resolve(true) }) { Text("Send") }
                    IconButton(onClick = { resolve(false) }) {
                        ZIcon(ZIcons.Close, "Dismiss", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}

/** One segment of the tray, drawn as a queued message's. */
@Composable
private fun GuestRow(index: Int, count: Int, content: @Composable () -> Unit) {
    Surface(
        shape = segmentShape(index, count, outer = 20.dp, inner = 6.dp),
        color = composerContainer(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
        content = content,
    )
}

/** A guest's message on one line; its files (they ride along with Send) after the text. */
internal fun requestLine(request: GuestRequest): String {
    val text = request.text.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
    if (request.files.isEmpty()) return text
    val files = request.files.joinToString(", ")
    return if (text.isEmpty()) files else "$text · $files"
}

/** When a link ends: `18:01` today, `tomorrow 18:01`, else the date too. */
internal fun untilLabel(atMs: Long, nowMs: Long, zone: ZoneId = ZoneId.systemDefault()): String {
    val at = Instant.ofEpochMilli(atMs).atZone(zone)
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return when (ChronoUnit.DAYS.between(Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate(), at.toLocalDate())) {
        0L -> time
        1L -> "tomorrow $time"
        else -> "${at.format(DateTimeFormatter.ofPattern("MMM d", Locale.ENGLISH))} $time"
    }
}

/** The host's reason, as it gave it ("Turn on Guest links in Settings → Labs…"). */
internal fun guestError(e: Throwable): String = when (e) {
    is CoreException -> e.reason()
    else -> e.message ?: e.javaClass.simpleName
}
