package dev.freethinkel.commutator.android.ui

import android.widget.Toast
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.design.IoskeleyMono
import dev.freethinkel.commutator.android.design.ZIcons
import dev.freethinkel.commutator.android.transcript.IconAssets
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.commutator_core.CoreException
import uniffi.commutator_core.FilesScope
import uniffi.commutator_core.WorkspaceFile
import uniffi.commutator_core.WorkspaceItem
import uniffi.commutator_core.fileIconName

/**
 * The desktop's Files panel on a phone, read-only: one folder of the chat's checkout a screen,
 * folders first; a folder opens the next, a file its viewer. The search field finds files
 * anywhere in the checkout.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ProjectFilesScreen(
    model: AppModel,
    chatId: String,
    directory: String,
    onBack: () -> Unit,
    onOpen: (WorkspaceItem) -> Unit,
) {
    val client by model.client.collectAsState()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val files = remember(chatId) { FilesScope.Chat(chatId) }
    var entries by remember { mutableStateOf<List<WorkspaceItem>?>(null) }
    var note by remember { mutableStateOf<String?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var refreshing by remember { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var found by remember { mutableStateOf<List<WorkspaceItem>?>(null) }

    suspend fun load() {
        val c = client ?: return
        try {
            val folder = c.workspaceFolder(files, directory)
            entries = folder.entries
            note = if (folder.truncated) "The host listed only part of this folder." else null
            failure = null
        } catch (e: CoreException) {
            failure = e.reason()
        }
    }
    LaunchedEffect(client, directory) { load() }
    LaunchedEffect(client, query) {
        val q = query.trim()
        if (q.isEmpty()) {
            found = null
            return@LaunchedEffect
        }
        delay(200)
        found = client?.let { c -> runCatching { c.workspaceSearch(files, q) }.getOrNull() } ?: emptyList()
    }

    val shown = found ?: entries
    val state = rememberLazyListState()
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = { scope.launch { refreshing = true; load(); refreshing = false } },
        modifier = Modifier.fillMaxSize(),
    ) {
        LazyColumn(state = state, contentPadding = PaddingValues(bottom = 32.dp), modifier = Modifier.fillMaxSize().statusBarsPadding()) {
            item("bar") {
                ScreenBar(
                    title = directory.substringAfterLast('/').ifEmpty { "Files" },
                    subtitle = directory.substringBeforeLast('/', "").ifEmpty { null },
                    onBack = onBack,
                )
            }
            item("search") {
                OutlinedTextField(
                    query,
                    { query = it },
                    placeholder = { Text("Search files") },
                    singleLine = true,
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
            when {
                shown == null && failure != null -> item("error") {
                    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(failure ?: "", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                        TextButton(onClick = { scope.launch { load() } }) { Text("Try again") }
                    }
                }
                shown == null -> item("loading") {
                    Box(Modifier.fillMaxWidth().padding(48.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
                }
                shown.isEmpty() -> item("empty") { EmptyTab(if (found != null) "No files match." else "This folder is empty.") }
                else -> items(shown, key = { it.path }) { item ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clickable { onOpen(item) }
                            .padding(horizontal = 20.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        val icon = remember(item.path, item.isDir) { IconAssets.load(context, fileIconName(item.path, item.isDir)) }
                        if (icon != null) Image(icon, null, Modifier.size(20.dp)) else Spacer(Modifier.size(20.dp))
                        Spacer(Modifier.size(14.dp))
                        Column(Modifier.weight(1f)) {
                            Text(
                                item.name,
                                style = MaterialTheme.typography.bodyLarge,
                                color = if (item.ignored) MaterialTheme.colorScheme.outline else MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            // Search hits anywhere: the folder they're in under the name.
                            if (found != null) item.path.substringBeforeLast('/', "").takeIf { it.isNotEmpty() }?.let {
                                Text(it, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.StartEllipsis)
                            }
                        }
                        if (item.isDir) dev.freethinkel.commutator.android.design.ZIcon(ZIcons.ChevronRight, null, Modifier.size(18.dp))
                    }
                }
            }
            if (found == null) note?.let { item("note") { EmptyTab(it) } }
        }
        StatusBarScrim(state)
    }
}

/** One file of the checkout as it is on disk: numbered, syntax-coloured lines, or its picture. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun FileScreen(model: AppModel, chatId: String, path: String, line: Int?, onBack: () -> Unit) {
    val client by model.client.collectAsState()
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    val files = remember(chatId) { FilesScope.Chat(chatId) }
    var file by remember { mutableStateOf<WorkspaceFile?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var refreshing by remember { mutableStateOf(false) }

    suspend fun load() {
        val c = client ?: return
        try {
            file = c.workspaceFile(files, path)
            failure = null
        } catch (e: CoreException) {
            failure = e.reason()
        }
    }
    LaunchedEffect(client, path) { load() }

    val lines = file?.file?.lines.orEmpty()
    val codeStyle = TextStyle(fontFamily = IoskeleyMono, fontSize = 14.sp, lineHeight = 20.sp)
    val measurer = rememberTextMeasurer()
    val charWidth = remember(measurer) { measurer.measure("0000000000", codeStyle).size.width / 10f }
    val layout = remember(file) { file?.let { DiffLayout(listOf(it.file)) } }
    val sideways = rememberSideways(layout, charWidth)
    val state = rememberLazyListState()
    // A link's `#L<n>`: scrolled to once, when the lines arrive (the bar and the card's top come first).
    var scrolled by remember { mutableStateOf(false) }
    LaunchedEffect(lines.size) {
        if (!scrolled && line != null && line in 1..lines.size) {
            scrolled = true
            state.scrollToItem(line + 1, -400)
        }
    }

    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = { scope.launch { refreshing = true; load(); refreshing = false } },
        modifier = Modifier.fillMaxSize(),
    ) {
        LazyColumn(state = state, contentPadding = PaddingValues(bottom = 32.dp), modifier = Modifier.fillMaxSize().statusBarsPadding().sideways(sideways, enabled = true)) {
            item("bar") {
                ScreenBar(
                    title = path.substringAfterLast('/'),
                    subtitle = path.substringBeforeLast('/', "").ifEmpty { null },
                    onBack = onBack,
                    action = Triple(ZIcons.Copy, "Copy path") {
                        clipboard.setText(AnnotatedString(path))
                        Toast.makeText(context, "Path copied", Toast.LENGTH_SHORT).show()
                    },
                )
            }
            val f = file
            when {
                f == null && failure != null -> item("error") {
                    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(failure ?: "", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                        TextButton(onClick = { scope.launch { load() } }) { Text("Try again") }
                    }
                }
                f == null || layout == null -> item("loading") {
                    Box(Modifier.fillMaxWidth().padding(48.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
                }
                else -> {
                    item("top") { Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp).fillMaxWidth().height(8.dp).clip(RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp)).background(cardColor())) }
                    items(lines.size, key = { it }) { i -> DiffLineRow(lines[i], layout, codeStyle, charWidth, sideways.shift, null) }
                    item("end") {
                        Column(
                            Modifier.padding(horizontal = 16.dp).fillMaxWidth().clip(RoundedCornerShape(bottomStart = 16.dp, bottomEnd = 16.dp)).background(cardColor()).padding(horizontal = 12.dp, vertical = 6.dp),
                        ) {
                            val muted = MaterialTheme.colorScheme.onSurfaceVariant
                            val c = client
                            if (f.file.image && c != null) DiffImage(DiffImageSource("files|${f.checkoutId}|$path|${f.size}") { c.workspaceImage(files, f.checkoutId, path) })
                            else if (f.file.binary) Text("Binary file not shown.", style = MaterialTheme.typography.bodyMedium, color = muted)
                            else if (lines.isEmpty()) Text("This file is empty.", style = MaterialTheme.typography.bodyMedium, color = muted)
                            if (f.file.truncated) Text("The rest of this file is too long for here.", style = MaterialTheme.typography.bodyMedium, color = muted)
                        }
                    }
                }
            }
        }
        StatusBarScrim(state)
    }
}

/** Back, a title over its folder, and one optional action: the Files screens' bar. */
@Composable
private fun ScreenBar(title: String, subtitle: String?, onBack: () -> Unit, action: Triple<Int, String, () -> Unit>? = null) {
    Row(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        TonalCircleButton(ZIcons.Back, "Back", onClick = onBack)
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            subtitle?.let { Text(it, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.StartEllipsis) }
        }
        action?.let { (icon, label, run) -> TonalCircleButton(icon, label, onClick = run) }
    }
}
