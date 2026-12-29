package dev.freethinkel.commutator.android.ui

import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.animation.animateColorAsState
import dev.freethinkel.commutator.android.design.ZIcon
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import dev.freethinkel.commutator.android.design.ZIcons
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.height
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.graphics.ImageBitmap
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.background
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.design.SystemSans
import dev.freethinkel.commutator.android.design.IoskeleyMono
import dev.freethinkel.commutator.android.transcript.Transcript
import dev.freethinkel.commutator.android.transcript.TranscriptActions
import dev.freethinkel.commutator.android.transcript.TranscriptState
import uniffi.commutator_core.ComposerState
import uniffi.commutator_core.Connectivity
import uniffi.commutator_core.ConnectivityState
import uniffi.commutator_core.SendState
import uniffi.commutator_core.SessionHandle
import uniffi.commutator_core.SyncPhase
import uniffi.commutator_core.TranscriptLoad

private data class TextSheet(val title: String, val text: String, val mono: Boolean)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun SessionScreen(
    model: AppModel,
    chatId: String,
    onBack: () -> Unit,
    onOpenSideChat: (String) -> Unit = {},
    /** An agent message's sender caption: the chat that sent it. */
    onOpenChat: (String) -> Unit = {},
    onOpenTerminal: (chatId: String, terminalId: String?) -> Unit = { _, _ -> },
    /** The chat's changes (the desktop's Changes panel). */
    onOpenChanges: (chatId: String) -> Unit = {},
    /** The chat's files: a folder (`""` the root, or ending in `/`) or one file, at a line. */
    onOpenFile: (chatId: String, path: String, line: Int?) -> Unit = { _, _, _ -> },
    onOpenSubagent: (parentId: String, docId: String, title: String, running: Boolean) -> Unit = { _, _, _, _ -> },
    /** Debug launch extra: open a companion once the session is up (`companions`, `terminal`, `side-chat:<id>`, `subagent:<tool id>`). */
    openCompanion: String? = null,
    /** Debug launch extra: send this once the session is open. */
    sendOnOpen: String? = null,
    /** Companions open beside the session (the large-screen inspector) instead of over it. */
    onShowCompanions: ((CompanionSection?) -> Unit)? = null,
) {
    val client by model.client.collectAsState()
    val core = client ?: return
    val handle: SessionHandle = remember(chatId) { runCatching { core.openSession(chatId) }.getOrNull() } ?: run {
        // Never a stand-in transcript: back to Sessions with a note.
        LaunchedEffect(chatId) {
            model.toast("Couldn't open session. Try again.")
            onBack()
        }
        return
    }
    val transcript = remember(chatId) { TranscriptState().also { it.setMath(model.math.state.value) } }
    // Settings → Chat's math, live: the engine re-lays formulas when it changes.
    LaunchedEffect(transcript) { model.math.state.collect { transcript.setMath(it) } }
    val density = LocalDensity.current.density
    DisposableEffect(chatId) {
        transcript.engine.attach(core, chatId)
        // Agent visuals run their scripts from the chat's host.
        model.row(chatId)?.deviceId?.let { transcript.setVisualSource(core, it, maxOf(2f, density)) }
        handle.setViewAttached(true)
        model.markSeen(chatId)
        model.openChats.add(chatId)
        onDispose {
            model.openChats.remove(chatId)
            handle.setViewAttached(false)
            transcript.close()
            // What arrived while it was open has been seen too.
            model.markSeen(chatId)
            // A side chat started here and left without a word: gone.
            val unused = runCatching { handle.transcriptStatus().let { it.entryCount == 0u && it.pendingCount == 0u } && handle.composer().queue.isEmpty() }.getOrDefault(false)
            if (model.isFreshSideChat(chatId) && unused && model.drafts.load(chatId).isEmpty() && model.row(chatId)?.preview == null) {
                model.forgetFreshSideChat(chatId)
                model.delete(chatId)
            }
        }
    }

    // Composer-facing state: re-pulled on this chat's events.
    var composer by remember(chatId) { mutableStateOf(handle.composer()) }
    val workspace by model.workspace.collectAsState()
    val connectivity by model.connectivity.collectAsState()
    LaunchedEffect(chatId) {
        // Attaching changed it, possibly before this was listening.
        composer = handle.composer()
        model.sessionEvents.collect { if (it == chatId) composer = handle.composer() }
    }
    LaunchedEffect(chatId) {
        val text = sendOnOpen ?: return@LaunchedEffect
        runCatching { handle.send(uniffi.commutator_core.SendRequest(text, emptyList(), null, uniffi.commutator_core.BusyPolicy.QUEUE)) }
        model.noteDeliveryActivity()
    }
    // Upload rings on pending thumbnails follow the escort.
    LaunchedEffect(composer.transferProgress) { transcript.uploadProgress = composer.transferProgress }
    val row = remember(workspace, chatId) { model.row(chatId) }

    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var sheet by remember { mutableStateOf<TextSheet?>(null) }
    var viewing by remember { mutableStateOf<ImageBitmap?>(null) }
    val actions = remember(chatId) {
        suspend fun load(ref: String): ImageBitmap? {
            val device = handle.composer().host.deviceId
            return runCatching {
                val bytes = core.readAttachment(device, ref)
                withContext(Dispatchers.Default) { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() }
            }.getOrNull()
        }
        val open: (String) -> Unit = { ref -> scope.launch { load(ref)?.let { viewing = it } } }
        TranscriptActions(
            openUrl = { url ->
                val uri = Uri.parse(url)
                when (uri.scheme) {
                    "http", "https" -> CustomTabsIntent.Builder().build().launchUrl(context, uri)
                    // A file chip or an agent's link to a file in the chat's folder.
                    "commutator-file" -> uri.schemeSpecificPart?.takeIf { it.isNotEmpty() }?.let { path ->
                        onOpenFile(chatId, path, uri.fragment?.removePrefix("L")?.toIntOrNull())
                    }
                    // An image chip opens its upload full size, as its thumbnail did.
                    "commutator-preview" -> uri.getQueryParameter("ref")?.let(open)
                    // A sender caption or chat chip (`commutator-chat://open?id=<id>`), or an
                    // agent's `[title](commutator-chat:<id>)` (opaque: no query to read), opens that chat.
                    "commutator-chat" -> (if (uri.isHierarchical) uri.getQueryParameter("id") else uri.schemeSpecificPart)
                        ?.takeIf { it.isNotEmpty() && it != chatId }?.let(onOpenChat)
                    else -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, uri)) }
                }
            },
            loadImage = ::load,
            showText = { title, text, mono -> sheet = TextSheet(title, text, mono) },
            openImage = open,
            openSubagent = { doc, title, running -> onOpenSubagent(chatId, doc, title, running) },
            // An error card's "Retry" (a usage limit) sends its prompt again;
            // its "Log in": that agent's sign-in.
            // ponytail: the phone's agent-account screens (tangled with Cloud) were
            // cut; sign the agent in on the machine until they come back.
            act = { action ->
                if (action == "sign-in") model.toast("Sign the agent in on ${model.host?.name ?: "the computer"}")
                val now = handle.composer()
                // A second tap while the first is on its way would send it twice.
                if (action.startsWith("retry:") && !now.live.turnRunning && now.sendState == null) {
                    runCatching {
                        handle.send(uniffi.commutator_core.SendRequest(action.removePrefix("retry:"), emptyList(), null, uniffi.commutator_core.BusyPolicy.QUEUE))
                        model.noteDeliveryActivity()
                        transcript.beginOwnTurn()
                    }.onFailure { model.toast("Couldn't send: ${it.message}") }
                }
            },
        )
    }
    // The composer's draft outlives the panel that replaces it while the agent asks.
    val draft = remember(chatId) { ComposerModel(model.drafts.load(chatId)) }
    // Text handed to this chat (a terminal's output) lands after what's typed.
    DisposableEffect(chatId) {
        model.composerSinks[chatId] = { text ->
            val current = draft.text
            draft.setText(if (current.isEmpty()) text else current + (if (current.endsWith("\n")) "" else "\n") + text)
            model.drafts.save(chatId, draft.text)
        }
        onDispose { model.composerSinks.remove(chatId) }
    }

    // Companions: subagents, side chats (a side chat's siblings live with its parent), terminals.
    val parentId = row?.parentChatId
    // `companion model-picker` (screenshots): the model picker opens once the session is up.
    val openPicker = remember(chatId) { openCompanion == "model-picker" }
    val companions = rememberCompanions(model, chatId, includeSideChats = parentId == null)
    var companionsSheet by remember { mutableStateOf<CompanionSection?>(null) }
    var showCompanions by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    val view = androidx.compose.ui.platform.LocalView.current
    fun newSideChat() {
        val id = model.createSideChat(parentId ?: chatId) ?: return model.toast("Couldn't start a side chat")
        onOpenSideChat(id)
    }
    fun fork() {
        model.toast("Forking…")
        scope.launch {
            try {
                val id = model.forkSideChat(chatId)
                view.performHapticFeedback(android.view.HapticFeedbackConstants.CONFIRM)
                onOpenSideChat(id)
            } catch (e: Exception) {
                model.toast(forkError(e))
            }
        }
    }
    val clipboard = LocalClipboardManager.current
    // A new guest link (on the chat's host; one more person when shared already), copied and offered to the share sheet.
    fun shareWithGuest() {
        scope.launch {
            try {
                val link = handle.shareWithGuest()
                clipboard.setText(AnnotatedString(link.url))
                model.toast("Guest link copied: one browser, 24 hours")
                val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link.url)
                context.startActivity(Intent.createChooser(send, null))
            } catch (e: Exception) {
                model.toast(guestError(e))
            }
        }
    }
    fun openTerminal() = onOpenTerminal(chatId, model.terminals.tabs(chatId).firstOrNull { it.isLive }?.ref?.id)
    LaunchedEffect(chatId) {
        val which = openCompanion ?: return@LaunchedEffect
        delay(800)
        when {
            which == "companions" -> onShowCompanions?.invoke(null) ?: run { showCompanions = true }
            which == "terminal" -> onOpenTerminal(chatId, null)
            which.startsWith("side-chat:") -> onOpenSideChat(which.removePrefix("side-chat:"))
            which.startsWith("subagent:") -> {
                val tool = which.removePrefix("subagent:")
                model.sessionSubagents(chatId).firstOrNull { it.id == tool || it.docId?.endsWith(tool) == true }?.let { a ->
                    a.docId?.let { onOpenSubagent(chatId, it, a.title, a.state == uniffi.commutator_core.SubagentState.RUNNING) }
                }
            }
        }
    }

    val project = row?.project?.name ?: "No project"
    val parentTitle = remember(workspace, parentId) { parentId?.let { model.row(it)?.title } }
    // A side chat heads itself as one, under its parent's title.
    val headerTitle = if (parentId != null) "Side chat" else composer.title
    val subtitle = parentTitle ?: composer.host.name?.let { "$project · $it" } ?: project
    var overflow by remember { mutableStateOf(false) }

    // Flat Material chrome: the header sits on the page and takes the
    // container tone once the transcript scrolls under it; the transcript
    // ends where the composer begins (nothing streams behind it).
    val scrolled by remember { derivedStateOf { transcript.offset > 1f } }
    val headerColor by animateColorAsState(
        if (scrolled) MaterialTheme.colorScheme.surfaceContainerHigh else MaterialTheme.colorScheme.background,
        MaterialTheme.motionScheme.defaultEffectsSpec(),
        label = "header",
    )
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        Surface(color = headerColor) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .statusBarsPadding()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TonalCircleButton(ZIcons.Back, "Back", onClick = onBack, container = MaterialTheme.colorScheme.surfaceContainerHighest)
                Column(Modifier.weight(1f).padding(horizontal = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(headerTitle, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMediumEmphasized)
                    Text(subtitle, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                // Agents, side chats and terminals; a badge while agents work.
                androidx.compose.material3.BadgedBox(
                    badge = {
                        if (companions.runningAgents > 0) {
                            androidx.compose.material3.Badge(containerColor = MaterialTheme.colorScheme.primary) { Text("${companions.runningAgents}") }
                        }
                    },
                ) {
                    TonalCircleButton(ZIcons.Companions, "Agents, side chats and terminals", onClick = { onShowCompanions?.invoke(null) ?: run { showCompanions = true } }, container = MaterialTheme.colorScheme.surfaceContainerHighest)
                }
                androidx.compose.foundation.layout.Spacer(Modifier.size(8.dp))
                Box {
                    TonalCircleButton(ZIcons.More, "More", onClick = { overflow = true }, container = MaterialTheme.colorScheme.surfaceContainerHighest)
                    GroupedActionMenu(
                        overflow,
                        { overflow = false },
                        listOf(
                            listOf(
                                MenuAction("New side chat", ZIcons.SideChats) { newSideChat() },
                                MenuAction("Fork into side chat", ZIcons.Fork) { fork() },
                                MenuAction("Terminal", ZIcons.Terminal) { openTerminal() },
                                MenuAction("Files", ZIcons.Folder) { onOpenFile(chatId, "", null) },
                            ),
                            listOfNotNull(
                                row?.let { r -> MenuAction(if (r.pinned) "Unpin" else "Pin", ZIcons.Pin) { model.setPinned(chatId, !r.pinned) } },
                                MenuAction("Copy transcript", ZIcons.Copy) { transcript.frame?.let { clipboard.setText(AnnotatedString(it.plainText())) } },
                                MenuAction(if (composer.guestShare != null) "Invite another guest" else "Share with guest", ZIcons.Person) { shareWithGuest() },
                                if (composer.guestShare != null) {
                                    MenuAction("Stop sharing with guests", ZIcons.Stop) {
                                        scope.launch { runCatching { handle.stopGuestShare() }.onFailure { model.toast("Couldn't stop sharing: ${guestError(it)}") } }
                                    }
                                } else {
                                    null
                                },
                                row?.let {
                                    MenuAction("Archive", ZIcons.Archive) {
                                        model.archive(chatId)
                                        onBack()
                                    }
                                },
                            ),
                            listOfNotNull(row?.let { MenuAction("Delete", ZIcons.Delete, destructive = true) { confirmDelete = true } }),
                        ),
                    )
                }
            }
        }
        // The transcript runs on under the chips and composer and fades out
        // behind them (iOS's edge fade), instead of stopping at a hard line.
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val density = LocalDensity.current
            var stack by remember { mutableStateOf(0.dp) }
            LaunchedEffect(stack) { transcript.bottomInset = stack.value + 12f }
            Transcript(transcript, actions, Modifier.fillMaxSize())
            // Why a transcript with nothing in it has nothing in it.
            androidx.compose.animation.Crossfade(
                EmptyNotice.of(composer.transcriptLoad),
                Modifier.align(Alignment.Center).padding(bottom = stack),
                MaterialTheme.motionScheme.defaultEffectsSpec(),
                label = "empty notice",
            ) { notice -> notice?.let { EmptyTranscriptNotice(it) } }
            val page = MaterialTheme.colorScheme.background
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .height(stack + FADE)
                    .background(Brush.verticalGradient(0f to page.copy(alpha = 0f), FADE / (stack + FADE) to page.copy(alpha = 0.94f), 1f to page)),
            )
            val showJump by remember { derivedStateOf { !transcript.following && transcript.distanceFromBottom > 400f } }
            androidx.compose.animation.AnimatedVisibility(
                showJump,
                enter = fadeIn() + scaleIn(),
                exit = fadeOut() + scaleOut(),
                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = stack + 12.dp),
            ) {
                SmallFloatingActionButton(
                    onClick = { transcript.scrollToBottom() },
                    shape = CircleShape,
                    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                ) { ZIcon(ZIcons.ArrowDown, "Jump to latest", Modifier.size(22.dp)) }
            }
            Column(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    // Measured with the keyboard and navigation bar: the last row scrolls clear of all of it.
                    .onSizeChanged { stack = with(density) { it.height.toDp() } }
                    .imePadding()
                    .navigationBarsPadding(),
            ) {
                Row(Modifier.fillMaxWidth().padding(end = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.weight(1f)) { Banner(composer, connectivity, onRetry = { runCatching { handle.retryDelivery() } }) }
                    CompanionStrip(companions, onTap = { section -> onShowCompanions?.invoke(section) ?: run { companionsSheet = section; showCompanions = true } }, modifier = if (companions.isEmpty) Modifier else Modifier.padding(vertical = 6.dp))
                }
                val input = composer.openInput
                val secret = composer.openSecret
                // The panel replaces the composer while the agent asks.
                if (input != null) {
                    QuestionPanel(input) { answers -> runCatching { handle.respondInput(input.requestId, answers) } }
                } else if (secret != null) {
                    SecretPanel(secret) { values -> runCatching { handle.answerSecret(secret.requestId, values) }.isSuccess }
                } else {
                    Composer(model, core, handle, composer, row, transcript, draft, openModelPicker = openPicker)
                }
            }
        }
    }

    viewing?.let { ImageViewer(it) { viewing = null } }

    if (showCompanions) {
        CompanionsSheet(
            model,
            chatId,
            title = if (parentId != null) "Side chat" else composer.title,
            initialSection = companionsSheet,
            onDismiss = {
                showCompanions = false
                companionsSheet = null
            },
            onOpenSubagent = { a -> a.docId?.let { onOpenSubagent(chatId, it, a.title, a.state == uniffi.commutator_core.SubagentState.RUNNING) } },
            onOpenSideChat = onOpenSideChat,
            onOpenTerminal = { tab -> onOpenTerminal(chatId, tab?.ref?.id) },
            onOpenChanges = { onOpenChanges(chatId) },
        )
    }

    if (confirmDelete) {
        // Permanent, like the desktop's dialog.
        val name = row?.takeIf { it.hasTitle }?.title ?: "New session"
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { confirmDelete = false },
            icon = { ZIcon(ZIcons.Delete, null) },
            title = { Text("Delete session?") },
            text = {
                Text("\u201C$name\u201D will be permanently deleted. This can\u2019t be undone.")
            },
            confirmButton = {
                androidx.compose.material3.TextButton(onClick = {
                    confirmDelete = false
                    model.delete(chatId)
                    onBack()
                }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { confirmDelete = false }) { Text("Cancel") } },
        )
    }

    sheet?.let { s ->
        ModalBottomSheet(onDismissRequest = { sheet = null }) {
            Text(s.title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(horizontal = 24.dp))
            SelectionContainer {
                Text(
                    s.text,
                    fontFamily = if (s.mono) IoskeleyMono else SystemSans,
                    style = if (s.mono) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyLarge,
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(24.dp),
                )
            }
        }
    }
}

/** How far above the chips and composer the transcript starts to fade. */
private val FADE = 44.dp

/** The status pill above the composer (iOS SessionChrome banner). */
@Composable
private fun Banner(c: ComposerState, connectivity: Connectivity?, onRetry: () -> Unit) {
    // Reconnect countdowns tick each second.
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    val retryAt = c.room.retryAtMs
    if (!c.room.connected && retryAt != null) {
        LaunchedEffect(retryAt) {
            while (true) {
                now = System.currentTimeMillis()
                delay(1_000)
            }
        }
    }
    val text = bannerText(c.sendState, c.host.name, connectivity?.state, c.room.connected, retryAt, now, connectivity?.sync) ?: return
    StatusBanner(text, if (c.sendState == SendState.FAILED) "Retry" to onRetry else null)
}

/** The status pill's words. Send state outranks the connection: it's about something the user did. */
internal fun bannerText(
    send: SendState?,
    hostName: String?,
    connectivity: ConnectivityState?,
    roomConnected: Boolean,
    retryAtMs: Long?,
    nowMs: Long,
    sync: SyncPhase? = null,
): String? = when {
    send == SendState.FAILED -> "Not delivered"
    connectivity == ConnectivityState.OFFLINE -> "Offline — sends are saved"
    // While this phone's own connection is down it can't know whether the host is there.
    connectivity == ConnectivityState.RECONNECTING && send == SendState.QUEUED ->
        "Connecting to ${hostName ?: "host"}… Will send once connected"
    send == SendState.QUEUED -> "${hostName ?: "Host"} is offline — will send when it's back"
    send == SendState.SENDING -> "Sending to host…"
    !roomConnected && retryAtMs != null -> "Reconnecting in ${maxOf(1L, (retryAtMs - nowMs) / 1000)}s"
    else -> syncText(sync)
}

/** What a list or chat says while it may be behind, as in Telegram. */
internal fun syncText(sync: SyncPhase?): String? = when (sync) {
    SyncPhase.CONNECTING -> "Connecting…"
    SyncPhase.UPDATING -> "Updating…"
    SyncPhase.CURRENT, null -> null
}

/** A chat this device has nothing of. Anything it has stored always shows. */
internal enum class EmptyNotice(val text: String, val working: Boolean) {
    Syncing("Syncing…", true),
    Reconnecting("Reconnecting…", true),
    Offline("Offline — this chat loads when you're back online", false),
    HostAway("This chat lives on another device — it loads when that device is back online", false);

    companion object {
        fun of(load: TranscriptLoad): EmptyNotice? = when (load) {
            TranscriptLoad.READY -> null
            TranscriptLoad.SYNCING -> Syncing
            TranscriptLoad.RECONNECTING -> Reconnecting
            TranscriptLoad.OFFLINE -> Offline
            TranscriptLoad.HOST_AWAY -> HostAway
        }
    }
}

/**
 * Centered where a transcript would start. A spinner only while this app is doing something:
 * otherwise it would promise progress that isn't happening, so it gets the amber dot.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun EmptyTranscriptNotice(notice: EmptyNotice) {
    Row(
        Modifier.padding(horizontal = 32.dp).semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(8.dp),
    ) {
        if (notice.working) {
            LoadingIndicator(Modifier.size(24.dp))
        } else {
            Box(Modifier.size(7.dp).background(warningColor(), CircleShape))
        }
        Text(
            notice.text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}
