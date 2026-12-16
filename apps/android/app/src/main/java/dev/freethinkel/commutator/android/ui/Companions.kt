package dev.freethinkel.commutator.android.ui

import android.view.HapticFeedbackConstants
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.core.TerminalTab
import dev.freethinkel.commutator.android.design.ZIcon
import dev.freethinkel.commutator.android.design.ZIcons
import uniffi.commutator_core.BackgroundOutput
import uniffi.commutator_core.BackgroundTaskRow
import uniffi.commutator_core.ChatChangesScope
import uniffi.commutator_core.CoreException
import uniffi.commutator_core.SessionRow
import uniffi.commutator_core.SharedGuest
import uniffi.commutator_core.SubagentRow
import uniffi.commutator_core.SubagentState
import uniffi.commutator_core.TerminalPhase

/** The companions sheet's sections (each chip opens its own). */
enum class CompanionSection(val title: String) {
    Review("Review"),
    Guests("Guests"),
    Agents("Agents"),
    Background("Running in the background"),
    SideChats("Side chats"),
    Terminals("Terminals"),
}

/** What's working alongside one session: its subagents, background processes, side chats and terminals. */
@Stable
class Companions(
    val agents: List<SubagentRow>,
    val sideChats: List<SessionRow>,
    val terminals: List<TerminalTab>,
    val background: List<BackgroundTaskRow> = emptyList(),
    /** The people the chat is shared with, a guest link each. */
    val guests: List<SharedGuest> = emptyList(),
) {
    val runningAgents: Int get() = agents.count { it.state == SubagentState.RUNNING }
    val liveTerminals: Int get() = terminals.count { it.isLive }
    val isEmpty: Boolean get() = agents.isEmpty() && sideChats.isEmpty() && terminals.isEmpty() && background.isEmpty()
}

/**
 * A session's companions, re-read as it changes. Streaming changes the
 * session every frame; this settles a few times a second (a subagent count
 * doesn't need 120 Hz). A side chat's own siblings live with its parent.
 */
@Composable
fun rememberCompanions(model: AppModel, chatId: String, includeSideChats: Boolean = true): Companions {
    fun load() = Companions(
        model.sessionSubagents(chatId),
        if (includeSideChats) model.sideChats(chatId) else emptyList(),
        model.terminals.tabs(chatId),
        model.sessionBackground(chatId),
        model.sessionGuests(chatId),
    )
    var value by remember(chatId) { mutableStateOf(load()) }
    LaunchedEffect(chatId, includeSideChats) {
        val dirty = Channel<Unit>(Channel.CONFLATED)
        launch { model.sessionEvents.collect { if (it == chatId) dirty.trySend(Unit) } }
        launch { model.workspace.collect { dirty.trySend(Unit) } }
        launch { model.terminals.changes.collect { if (it == chatId) dirty.trySend(Unit) } }
        for (unit in dirty) {
            value = load()
            delay(250)
        }
    }
    return value
}

/**
 * Chips above the composer for what's working alongside the session — "2
 * working" while subagents run, side chats, live terminals — each a tap from
 * its section of the companions sheet. Nothing shows when there's nothing.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun CompanionStrip(c: Companions, onTap: (CompanionSection) -> Unit, modifier: Modifier = Modifier) {
    val view = LocalView.current
    fun tap(s: CompanionSection) {
        view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        onTap(s)
    }
    Row(modifier.animateContentSize(MaterialTheme.motionScheme.defaultSpatialSpec()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        AnimatedVisibility(c.agents.isNotEmpty(), enter = fadeIn() + expandHorizontally(), exit = fadeOut() + shrinkHorizontally()) {
            val running = c.runningAgents
            CompanionChip(
                icon = if (running > 0) null else ZIcons.Bot,
                text = if (running > 0) "$running working" else "${c.agents.size}",
                label = if (running > 0) "$running subagents working" else "${c.agents.size} subagents",
                spinning = running > 0,
            ) { tap(CompanionSection.Agents) }
        }
        AnimatedVisibility(c.background.isNotEmpty(), enter = fadeIn() + expandHorizontally(), exit = fadeOut() + shrinkHorizontally()) {
            val n = c.background.size
            CompanionChip(ZIcons.Terminal, "$n running", "$n background process${if (n == 1) "" else "es"} running", dot = MaterialTheme.colorScheme.primary) {
                tap(CompanionSection.Background)
            }
        }
        AnimatedVisibility(c.sideChats.isNotEmpty(), enter = fadeIn() + expandHorizontally(), exit = fadeOut() + shrinkHorizontally()) {
            CompanionChip(ZIcons.SideChats, "${c.sideChats.size}", "${c.sideChats.size} side chats") { tap(CompanionSection.SideChats) }
        }
        AnimatedVisibility(c.terminals.isNotEmpty(), enter = fadeIn() + expandHorizontally(), exit = fadeOut() + shrinkHorizontally()) {
            CompanionChip(ZIcons.Terminal, "${c.terminals.size}", "${c.terminals.size} terminals", dot = if (c.liveTerminals > 0) successColor() else null) { tap(CompanionSection.Terminals) }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun CompanionChip(@DrawableRes icon: Int?, text: String, label: String, spinning: Boolean = false, dot: Color? = null, onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(50),
        color = if (spinning) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = if (spinning) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.height(32.dp).semantics { contentDescription = label },
    ) {
        Row(Modifier.padding(start = if (spinning) 6.dp else 11.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            if (spinning) LoadingIndicator(Modifier.size(22.dp), color = MaterialTheme.colorScheme.primary)
            icon?.let { ZIcon(it, null, Modifier.size(16.dp)) }
            Spacer(Modifier.width(if (spinning) 3.dp else 6.dp))
            Text(text, style = MaterialTheme.typography.labelLargeEmphasized)
            dot?.let {
                Spacer(Modifier.width(6.dp))
                Box(Modifier.size(7.dp).clip(CircleShape).background(it))
            }
        }
    }
}

/**
 * Everything working alongside one session (iOS `CompanionsViewController`):
 * its branch and uncommitted size (opens Changes), the subagents its agent spawned (live first), its side chats, and its
 * terminals — each opens in place, and each section can start another.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun CompanionsSheet(
    model: AppModel,
    chatId: String,
    title: String,
    initialSection: CompanionSection?,
    onDismiss: () -> Unit,
    onOpenSubagent: (SubagentRow) -> Unit,
    onOpenSideChat: (String) -> Unit,
    onOpenTerminal: (TerminalTab?) -> Unit,
    onOpenChanges: () -> Unit,
) {
    val sheet = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheet, containerColor = MaterialTheme.colorScheme.surfaceContainerLow) {
        CompanionsContent(
            model, chatId, title, initialSection,
            dismissThen = { run ->
                scope.launch { sheet.hide() }.invokeOnCompletion {
                    onDismiss()
                    run()
                }
            },
            onOpenSubagent = onOpenSubagent,
            onOpenSideChat = onOpenSideChat,
            onOpenTerminal = onOpenTerminal,
            onOpenChanges = onOpenChanges,
        )
    }
}

/**
 * The companions list itself: in the sheet on phones, in the inspector beside
 * the session on large screens. `dismissThen` puts the sheet away (if any)
 * before opening what was picked.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun CompanionsContent(
    model: AppModel,
    chatId: String,
    title: String,
    initialSection: CompanionSection?,
    dismissThen: (() -> Unit) -> Unit,
    onOpenSubagent: (SubagentRow) -> Unit,
    onOpenSideChat: (String) -> Unit,
    onOpenTerminal: (TerminalTab?) -> Unit,
    onOpenChanges: () -> Unit,
    modifier: Modifier = Modifier,
    /** Shown in place of the big title (the inspector's own header). */
    showTitle: Boolean = true,
) {
    val c = rememberCompanions(model, chatId)
    val scope = rememberCoroutineScope()
    val row = remember(c) { model.row(chatId) }
    val client by model.client.collectAsState()
    // The checkout's uncommitted size (added, removed, files); null until loaded.
    // ponytail: loads the whole uncommitted patch for its three counts; a stat-only call if that's slow.
    var stats by remember(chatId) { mutableStateOf<Triple<ULong, ULong, ULong>?>(null) }
    LaunchedEffect(client, chatId) {
        if (row?.project == null) return@LaunchedEffect
        runCatching { client?.chatChanges(chatId, ChatChangesScope.UNCOMMITTED) }.getOrNull()?.let {
            stats = Triple(it.additions.toULong(), it.deletions.toULong(), it.files.size.toULong())
        }
    }
    val view = LocalView.current
    var forking by remember { mutableStateOf(false) }
    // Running agents' elapsed time ticks on screen only.
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(1000)
            now = System.currentTimeMillis()
        }
    }
    // The background process whose output is open, and the stops asked for
    // (a row reads "Stopping…" until the agent reports the process gone).
    var openProcess by remember { mutableStateOf<String?>(null) }
    var stopping by remember { mutableStateOf(setOf<String>()) }
    LaunchedEffect(c.background) { stopping = stopping.intersect(c.background.map { it.id }.toSet()) }
    fun stop(id: String) {
        if (id in stopping) return
        stopping = stopping + id
        view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
        scope.launch {
            try {
                model.stopBackgroundTask(chatId, id)
            } catch (e: Exception) {
                stopping = stopping - id
                model.toast("Couldn't stop that process")
            }
        }
    }
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    // Another person, another link: copied and offered to the share sheet.
    fun inviteGuest() {
        scope.launch {
            try {
                val link = model.shareWithGuest(chatId)
                clipboard.setText(AnnotatedString(link.url))
                model.toast("Guest link copied: one browser, 24 hours")
                val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, link.url)
                context.startActivity(android.content.Intent.createChooser(send, null))
            } catch (e: Exception) {
                model.toast(e.message ?: "Couldn't make a guest link")
            }
        }
    }
    fun removeGuest(id: String) {
        view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
        scope.launch { runCatching { model.removeGuest(chatId, id) }.onFailure { model.toast("Couldn't remove that guest") } }
    }
    fun newSideChat() {
        val id = model.createSideChat(chatId) ?: return model.toast("Couldn't start a side chat")
        dismissThen { onOpenSideChat(id) }
    }
    fun fork() {
        if (forking) return
        forking = true
        scope.launch {
            try {
                val id = model.forkSideChat(chatId)
                view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
                dismissThen { onOpenSideChat(id) }
            } catch (e: Exception) {
                model.toast(forkError(e))
            } finally {
                forking = false
            }
        }
    }

    val agents = remember(c.agents) {
        // Live first, then newest.
        c.agents.withIndex().sortedWith(compareByDescending<IndexedValue<SubagentRow>> { it.value.state == SubagentState.RUNNING }.thenByDescending { it.index }).map { it.value }
    }
    val list = rememberLazyListState()
    LaunchedEffect(initialSection) {
        val section = initialSection ?: return@LaunchedEffect
        // Items: title, [agents header + rows], side chats header + rows (or empty text + 2 actions), terminals…
        val guests = (if (showTitle) 1 else 0) + if (row?.project != null) 2 else 0
        val first = guests + if (c.guests.isNotEmpty()) c.guests.size + 1 else 0
        val processes = first + if (agents.isNotEmpty()) agents.size + 1 else 0
        val sides = processes + if (c.background.isNotEmpty()) c.background.size + 1 else 0
        val index = when (section) {
            CompanionSection.Review -> if (showTitle) 1 else 0
            CompanionSection.Guests -> guests
            CompanionSection.Agents -> first
            CompanionSection.Background -> processes
            CompanionSection.SideChats -> sides
            CompanionSection.Terminals -> sides + 1 + if (c.sideChats.isEmpty()) 3 else c.sideChats.size
        }
        delay(150)
        list.animateScrollToItem(index.coerceAtLeast(0))
    }

    run {
        LazyColumn(state = list, contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp), modifier = modifier.fillMaxWidth()) {
            if (showTitle) item("title") {
                Column(Modifier.padding(start = 8.dp, bottom = 4.dp)) {
                    Text(title, style = MaterialTheme.typography.headlineSmallEmphasized, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    val running = c.runningAgents
                    Text(
                        if (running > 0) "$running agent${if (running == 1) "" else "s"} working" else "Agents, side chats & terminals",
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (running > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (row?.project != null) {
                header(CompanionSection.Review)
                item("review") { ReviewRow(row.branch, stats, Modifier.animateItem()) { dismissThen(onOpenChanges) } }
            }
            if (c.guests.isNotEmpty()) {
                header(CompanionSection.Guests) {
                    TonalCircleButton(ZIcons.Plus, "Invite another guest", onClick = { inviteGuest() }, size = 36.dp)
                }
                itemsIndexed(c.guests, key = { _, g -> "guest/${g.id}" }) { i, guest ->
                    Swipeable(ZIcons.Close, "Remove", Modifier.animateItem(), onSwipe = { removeGuest(guest.id) }, index = i, count = c.guests.size, destructive = true) {
                        GuestRow(guest, i, c.guests.size) { removeGuest(guest.id) }
                    }
                }
            }
            if (agents.isNotEmpty()) {
                header(CompanionSection.Agents)
                itemsIndexed(agents, key = { _, a -> "agent/${a.id}" }) { i, a ->
                    AgentRow(a, i, agents.size, now, Modifier.animateItem()) { onOpen -> if (onOpen) dismissThen { onOpenSubagent(a) } }
                }
            }
            if (c.background.isNotEmpty()) {
                header(CompanionSection.Background)
                itemsIndexed(c.background, key = { _, t -> "bg/${t.id}" }) { i, task ->
                    val isStopping = task.id in stopping
                    Swipeable(ZIcons.Close, "Stop", Modifier.animateItem(), onSwipe = { stop(task.id) }, index = i, count = c.background.size, destructive = true) {
                        BackgroundRow(
                            model, chatId, task, i, c.background.size, now,
                            open = openProcess == task.id,
                            stopping = isStopping,
                            onClick = { openProcess = if (openProcess == task.id) null else task.id },
                            onStop = { stop(task.id) },
                        )
                    }
                }
            }
            header(CompanionSection.SideChats) {
                var menu by remember { mutableStateOf(false) }
                Box {
                    TonalCircleButton(ZIcons.Plus, "Add side chat", onClick = { menu = true }, size = 36.dp)
                    ActionMenu(
                        menu,
                        { menu = false },
                        listOf(
                            MenuAction("New side chat", ZIcons.SideChats) { newSideChat() },
                            MenuAction("Fork this chat", ZIcons.Fork) { fork() },
                        ),
                    )
                }
            }
            if (c.sideChats.isEmpty()) {
                empty("side-empty", "Ask something on the side without derailing the main thread.")
                item("side-new") { ActionRow(ZIcons.SideChats, "New side chat", 0, 2, Modifier.animateItem()) { newSideChat() } }
                item("side-fork") { ActionRow(ZIcons.Fork, if (forking) "Forking…" else "Fork this chat", 1, 2, Modifier.animateItem(), busy = forking) { fork() } }
            } else {
                itemsIndexed(c.sideChats, key = { _, r -> "side/${r.id}" }) { i, row ->
                    Swipeable(ZIcons.Archive, "Archive", Modifier.animateItem(), onSwipe = { model.archive(row.id) }, index = i, count = c.sideChats.size) {
                        SideChatRow(row, i, c.sideChats.size) { dismissThen { onOpenSideChat(row.id) } }
                    }
                }
            }
            header(CompanionSection.Terminals) {
                TonalCircleButton(ZIcons.Plus, "New terminal", onClick = { dismissThen { onOpenTerminal(null) } }, size = 36.dp)
            }
            if (c.terminals.isEmpty()) {
                empty("term-empty", "A shell on this session's computer, in its folder.")
                item("term-new") { ActionRow(ZIcons.Terminal, "New terminal", 0, 1, Modifier.animateItem()) { dismissThen { onOpenTerminal(null) } } }
            } else {
                itemsIndexed(c.terminals, key = { _, t -> "term/${t.ref.id}" }) { i, tab ->
                    Swipeable(ZIcons.Close, "Close", Modifier.animateItem(), onSwipe = { model.terminals.close(tab) }, index = i, count = c.terminals.size, destructive = true) {
                        TerminalRow(tab, model.deviceName(tab.ref.deviceId), i, c.terminals.size) { dismissThen { onOpenTerminal(tab) } }
                    }
                }
            }
        }
    }
}

fun forkError(e: Exception): String = when (e) {
    is CoreException.HostUnavailable -> "Its computer isn't reachable right now"
    is CoreException.Unsupported -> "Its computer needs a newer Commutator to fork"
    else -> "Couldn't fork this chat"
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
private fun LazyListScope.header(section: CompanionSection, action: (@Composable () -> Unit)? = null) {
    item("h-${section.name}") {
        Row(
            Modifier.fillMaxWidth().animateItem().padding(start = 12.dp, top = 20.dp, bottom = 8.dp).heightIn(min = 36.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(section.title, style = MaterialTheme.typography.titleSmallEmphasized, color = MaterialTheme.colorScheme.primary, modifier = Modifier.weight(1f))
            action?.invoke()
        }
    }
}

private fun LazyListScope.empty(key: String, text: String) {
    item(key) {
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.animateItem().padding(start = 12.dp, end = 12.dp, bottom = 10.dp),
        )
    }
}

/** A status tile: the session row's harness tile, toned for what it shows. */
@Composable
private fun Tile(container: Color, content: @Composable () -> Unit) {
    Box(Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(container), contentAlignment = Alignment.Center) { content() }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun AgentRow(a: SubagentRow, index: Int, count: Int, now: Long, modifier: Modifier, onClick: (Boolean) -> Unit) {
    val detail = SubagentFormat.detail(a)
    val scheme = MaterialTheme.colorScheme
    SegmentedListItem(
        onClick = { onClick(a.docId != null) },
        enabled = a.docId != null,
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor(), disabledContainerColor = cardColor()),
        modifier = modifier.padding(bottom = ListItemDefaults.SegmentedGap).semantics {
            contentDescription = "${a.title}, " + when (a.state) {
                SubagentState.RUNNING -> "working"
                SubagentState.FAILED -> "failed"
                SubagentState.DONE -> "done"
            }
        },
        leadingContent = {
            when (a.state) {
                SubagentState.RUNNING -> Tile(scheme.primaryContainer) { LoadingIndicator(Modifier.size(30.dp)) }
                SubagentState.DONE -> Tile(successColor().copy(alpha = 0.14f)) { ZIcon(ZIcons.Check, null, Modifier.size(20.dp), tint = successColor()) }
                SubagentState.FAILED -> Tile(scheme.errorContainer) { ZIcon(ZIcons.Close, null, Modifier.size(20.dp), tint = scheme.onErrorContainer) }
            }
        },
        supportingContent = {
            Text(
                when (a.state) {
                    SubagentState.RUNNING -> a.tail ?: detail.ifEmpty { "Working" }
                    SubagentState.DONE -> detail.ifEmpty { "Finished" }
                    SubagentState.FAILED -> if (detail.isEmpty()) "Didn't finish" else "Failed · $detail"
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        trailingContent = if (a.state == SubagentState.RUNNING) {
            { Text(SubagentFormat.elapsedSince(a.startedAtMs, now), style = MaterialTheme.typography.labelLarge, color = scheme.primary) }
        } else if (a.docId != null) {
            { ZIcon(ZIcons.ChevronRight, null, Modifier.size(18.dp), tint = scheme.outline) }
        } else {
            null
        },
    ) { Text(a.title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

/**
 * One process the agent left running: its command, how long it has run, and
 * Stop. A tap opens the tail of its output beneath it, read once a second
 * while open, following the end.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun BackgroundRow(
    model: AppModel,
    chatId: String,
    task: BackgroundTaskRow,
    index: Int,
    count: Int,
    now: Long,
    open: Boolean,
    stopping: Boolean,
    onClick: () -> Unit,
    onStop: () -> Unit,
) {
    val scheme = MaterialTheme.colorScheme
    val command = task.command.lineSequence().firstOrNull().orEmpty()
    var output by remember(task.id) { mutableStateOf<BackgroundOutput?>(null) }
    if (open) {
        LaunchedEffect(task.id) {
            while (true) {
                runCatching { model.backgroundOutput(chatId, task.id) }.getOrNull()?.let { output = it }
                delay(1000)
            }
        }
    }
    Column(Modifier.padding(bottom = ListItemDefaults.SegmentedGap).alpha(if (stopping) 0.55f else 1f)) {
        SegmentedListItem(
            onClick = onClick,
            shapes = segmentedShapes(index, count),
            colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
            leadingContent = { Tile(scheme.primaryContainer) { ZIcon(ZIcons.Terminal, null, Modifier.size(22.dp), tint = scheme.onPrimaryContainer) } },
            supportingContent = { Text(task.description ?: "Started by the agent", maxLines = 1, overflow = TextOverflow.Ellipsis) },
            trailingContent = {
                if (stopping) {
                    Text("Stopping…", style = MaterialTheme.typography.labelLarge, color = scheme.outline)
                } else {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(SubagentFormat.elapsedSince(task.startedAtMs, now), style = MaterialTheme.typography.labelLarge, color = scheme.primary)
                        Spacer(Modifier.width(8.dp))
                        TonalCircleButton(ZIcons.Close, "Stop $command", onClick = onStop, size = 32.dp)
                    }
                }
            },
            modifier = Modifier.semantics { contentDescription = "$command, ${if (stopping) "stopping" else "running"}" },
        ) { Text(command, style = MaterialTheme.typography.titleMedium.copy(fontFamily = FontFamily.Monospace), maxLines = 1, overflow = TextOverflow.Ellipsis) }
        AnimatedVisibility(open) {
            val scroll = rememberScrollState()
            val text = output?.let { o ->
                val body = o.text.ifEmpty { "No output yet" }
                if (o.truncated) "Earlier output not shown\n\n$body" else body
            } ?: "No output yet"
            // Follow the end as it grows.
            LaunchedEffect(text) { scroll.scrollTo(scroll.maxValue) }
            Text(
                text,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = scheme.onSurfaceVariant,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 4.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(scheme.surfaceContainerHighest)
                    .heightIn(max = 220.dp)
                    .verticalScroll(scroll)
                    .padding(12.dp),
            )
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SideChatRow(row: SessionRow, index: Int, count: Int, onClick: () -> Unit) {
    SegmentedListItem(
        onClick = onClick,
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        supportingContent = { Text(row.preview ?: "No messages yet", maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingContent = { HarnessTrailing(row, top = { StatusLabel(row) }) },
    ) {
        Text(
            if (row.hasTitle) row.title else "Side chat",
            style = if (row.unseen) MaterialTheme.typography.titleMediumEmphasized else MaterialTheme.typography.titleMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** One person's guest link: who opened it (or that nobody has), until when, and Remove. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun GuestRow(guest: SharedGuest, index: Int, count: Int, onRemove: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val until = remember(guest.expiresAtMs) {
        val at = java.time.Instant.ofEpochMilli(guest.expiresAtMs).atZone(java.time.ZoneId.systemDefault())
        val days = java.time.temporal.ChronoUnit.DAYS.between(java.time.LocalDate.now(), at.toLocalDate())
        val time = at.format(java.time.format.DateTimeFormatter.ofPattern("HH:mm"))
        when (days) {
            0L -> time
            1L -> "tomorrow $time"
            else -> at.format(java.time.format.DateTimeFormatter.ofPattern("MMM d HH:mm", java.util.Locale.US))
        }
    }
    val name = guest.name ?: "Link not opened yet"
    SegmentedListItem(
        onClick = {},
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        leadingContent = { Tile(chipContainer()) { ZIcon(if (guest.name == null) ZIcons.Share else ZIcons.Person, null, Modifier.size(22.dp), tint = scheme.onSurfaceVariant) } },
        supportingContent = { Text("Until $until", maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingContent = { TonalCircleButton(ZIcons.Close, "Remove $name", onClick = onRemove, size = 32.dp) },
        modifier = Modifier.semantics { contentDescription = "$name, until $until" },
    ) {
        Text(name, style = MaterialTheme.typography.titleMedium, color = if (guest.name == null) scheme.onSurfaceVariant else Color.Unspecified, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun TerminalRow(tab: TerminalTab, host: String, index: Int, count: Int, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val (status, tone) = when (tab.phase) {
        is TerminalPhase.Live, is TerminalPhase.Connecting -> "Live" to successColor()
        is TerminalPhase.Reconnecting -> "Reconnecting" to scheme.onSurfaceVariant
        is TerminalPhase.Exited, is TerminalPhase.Gone -> "Ended" to scheme.outline
    }
    SegmentedListItem(
        onClick = onClick,
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        leadingContent = { Tile(chipContainer()) { ZIcon(ZIcons.Terminal, null, Modifier.size(22.dp), tint = scheme.onSurfaceVariant) } },
        supportingContent = { Text("${tab.folder} · $host", maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (tab.isLive) {
                    Box(Modifier.size(7.dp).clip(CircleShape).background(tone))
                    Spacer(Modifier.width(5.dp))
                }
                Text(status, style = MaterialTheme.typography.labelLarge, color = tone)
            }
        },
        modifier = Modifier.semantics { contentDescription = "${tab.name}, $status" },
    ) { Text(tab.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

/** The checkout's branch and its uncommitted size, the Pull Requests pill (`◔ +868 −56 ~22`). */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun ReviewRow(branch: String?, stats: Triple<ULong, ULong, ULong>?, modifier: Modifier, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val changed = stats != null && stats.first + stats.second > 0uL
    SegmentedListItem(
        onClick = onClick,
        shapes = segmentedShapes(0, 1),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        leadingContent = { Tile(chipContainer()) { ZIcon(ZIcons.Branch, null, Modifier.size(22.dp), tint = scheme.onSurfaceVariant) } },
        supportingContent = {
            Text(if (stats == null) "Review changes" else if (changed) "Uncommitted changes" else "No uncommitted changes", maxLines = 1, overflow = TextOverflow.Ellipsis)
        },
        trailingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (changed) {
                    SizePill(stats!!.first, stats.second, stats.third)
                    Spacer(Modifier.width(8.dp))
                }
                ZIcon(ZIcons.ChevronRight, null, Modifier.size(18.dp), tint = scheme.outline)
            }
        },
        modifier = modifier.padding(bottom = ListItemDefaults.SegmentedGap),
    ) { Text(branch ?: "Changes", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun ActionRow(@DrawableRes icon: Int, text: String, index: Int, count: Int, modifier: Modifier, busy: Boolean = false, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    SegmentedListItem(
        onClick = onClick,
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        leadingContent = {
            Tile(scheme.primaryContainer) {
                if (busy) LoadingIndicator(Modifier.size(28.dp)) else ZIcon(icon, null, Modifier.size(22.dp), tint = scheme.onPrimaryContainer)
            }
        },
        modifier = modifier.padding(bottom = ListItemDefaults.SegmentedGap),
    ) { Text(text, style = MaterialTheme.typography.titleMediumEmphasized, color = scheme.primary) }
}

/** Swipe left for the row's one action (archive a side chat, close a terminal). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Swipeable(
    @DrawableRes icon: Int,
    label: String,
    modifier: Modifier,
    onSwipe: () -> Unit,
    index: Int,
    count: Int,
    destructive: Boolean = false,
    content: @Composable () -> Unit,
) {
    val state = rememberSwipeToDismissBoxState()
    Box(modifier.padding(bottom = ListItemDefaults.SegmentedGap)) {
        SwipeToDismissBox(
            state = state,
            enableDismissFromStartToEnd = false,
            onDismiss = { if (it == SwipeToDismissBoxValue.EndToStart) onSwipe() },
            backgroundContent = {
                val scheme = MaterialTheme.colorScheme
                Surface(
                    Modifier.fillMaxSize(),
                    shape = segmentedShapes(index, count).shape,
                    color = if (destructive) scheme.errorContainer else scheme.tertiaryContainer,
                    contentColor = if (destructive) scheme.onErrorContainer else scheme.onTertiaryContainer,
                ) {
                    Box(Modifier.padding(horizontal = 28.dp), contentAlignment = Alignment.CenterEnd) { ZIcon(icon, label) }
                }
            },
        ) { content() }
    }
}
