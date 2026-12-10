package dev.freethinkel.commutator.android.ui

import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import uniffi.commutator_core.SecretRequest

/**
 * Replaces the composer while the agent asks for a credential. The values
 * are sealed to the chat's host in the core; this only collects them.
 * [onAnswer] gets the values by field name (null declines) and returns
 * whether the core took the answer.
 */
@Composable
fun SecretPanel(request: SecretRequest, onAnswer: (Map<String, String>?) -> Boolean) {
    val values = remember(request.requestId) { mutableStateMapOf<String, String>() }
    var failed by remember(request.requestId) { mutableStateOf(false) }
    // One answer per request: once the core took one, the buttons stay off
    // until the request settles and the panel goes (as on iOS).
    var answered by remember(request.requestId) { mutableStateOf(false) }
    // Sent, but the host may never apply it (offline, the command lost): a
    // panel still up unlatches for a retry. The host refuses a second answer
    // to a settled request.
    LaunchedEffect(answered) {
        if (answered) {
            kotlinx.coroutines.delay(15_000)
            answered = false
            failed = true
        }
    }
    val uriHandler = LocalUriHandler.current
    // Only https links open; the button shows the parsed host.
    val link = request.url?.let { runCatching { Uri.parse(it) }.getOrNull() }
        ?.takeIf { it.scheme == "https" && !it.host.isNullOrEmpty() }

    val ready = request.fields.all { values[it.name].orEmpty().isNotEmpty() }

    fun answer(v: Map<String, String>?) {
        if (answered) return
        val ok = onAnswer(v)
        // Values never stay in the panel, sent or not.
        values.clear()
        answered = ok
        failed = !ok
    }

    Surface(
        shape = RoundedCornerShape(28.dp),
        color = composerContainer(),
        border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 8.dp).testTag("secret-panel"),
    ) {
        Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 10.dp)) {
            Column(Modifier.heightIn(max = 400.dp).verticalScroll(rememberScrollState())) {
                Text(request.label, style = MaterialTheme.typography.titleMedium)
                if (request.reason.isNotEmpty()) {
                    Spacer(Modifier.height(4.dp))
                    Text(request.reason, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (link != null) {
                    TextButton(onClick = { uriHandler.openUri(link.toString()) }) { Text("Open ${link.host}") }
                }
                Spacer(Modifier.height(10.dp))
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    request.fields.forEach { f ->
                        OutlinedTextField(
                            value = values[f.name].orEmpty(),
                            onValueChange = { values[f.name] = it },
                            label = { Text(f.label) },
                            singleLine = true,
                            shape = RoundedCornerShape(16.dp),
                            visualTransformation = if (f.secret) PasswordVisualTransformation() else VisualTransformation.None,
                            keyboardOptions = if (f.secret) {
                                KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false)
                            } else {
                                KeyboardOptions.Default
                            },
                            modifier = Modifier.fillMaxWidth().testTag("secret-field-${f.name}"),
                        )
                    }
                }
            }
            if (failed) {
                Spacer(Modifier.height(8.dp))
                Text("Not sent. Try again.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            }
            Spacer(Modifier.height(10.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = { answer(null) }, enabled = !answered, modifier = Modifier.testTag("secret-decline")) { Text("Decline") }
                Spacer(Modifier.weight(1f))
                Button(onClick = { answer(values.toMap()) }, enabled = ready && !answered, modifier = Modifier.testTag("secret-save")) {
                    Text("Save securely")
                }
            }
            Spacer(Modifier.height(6.dp))
            Text(
                "Sent encrypted to the device this chat runs on, where commands can read it from a private file for 24 hours. The agent never sees it.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
