package dev.freethinkel.commutator.android.ui

import android.content.Context
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.foundation.layout.RowScope
import androidx.annotation.DrawableRes
import uniffi.commutator_core.PullRequestLabel
import uniffi.commutator_core.PullRequestMergeable
import uniffi.commutator_core.PullRequestReviewerState
import androidx.compose.ui.unit.em
import uniffi.commutator_core.markdownTypeScale
import uniffi.commutator_core.ColorRole
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.border
import uniffi.commutator_core.MarkdownRun
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.TextUnit
import uniffi.commutator_core.MarkdownBlockKind
import uniffi.commutator_core.markdownBlocks
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.material3.Checkbox
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.LruCache
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.design.IoskeleyMono
import dev.freethinkel.commutator.android.design.LocalDarkTheme
import dev.freethinkel.commutator.android.design.TranscriptPalette
import dev.freethinkel.commutator.android.design.rememberTranscriptPalette
import dev.freethinkel.commutator.android.design.ZIcon
import dev.freethinkel.commutator.android.design.ZIcons
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.commutator_core.CoreClient
import uniffi.commutator_core.CoreException
import uniffi.commutator_core.PullRequestAction
import uniffi.commutator_core.PullRequestCheck
import uniffi.commutator_core.PullRequestCheckState
import uniffi.commutator_core.PullRequestDetail
import uniffi.commutator_core.ChatChanges
import uniffi.commutator_core.ChatChangesScope
import uniffi.commutator_core.PullRequestDiffFile
import uniffi.commutator_core.PullRequestDiffLine
import uniffi.commutator_core.PullRequestDiffLineKind
import uniffi.commutator_core.PullRequestEvent
import uniffi.commutator_core.PullRequestEventKind
import uniffi.commutator_core.PullRequestFileStatus
import uniffi.commutator_core.PullRequestMergeMethod
import uniffi.commutator_core.PullRequestPerson
import uniffi.commutator_core.PullRequestState
import uniffi.commutator_core.relativeTimeLabel
import java.net.URL
import kotlin.math.roundToInt

/** The desktop page's tabs, named as there. */
private enum class PrTab(val label: String) { OVERVIEW("Overview"), TIMELINE("Timeline"), CODE("Code"), CHECKS("Checks") }

/**
 * One pull (GitHub) or merge (GitLab) request, read by the computer that
 * listed it: Overview, Timeline, Code and Checks, with the desktop page's
 * actions. Line comments on the changes aren't offered yet.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun PullRequestScreen(model: AppModel, deviceId: String, url: String, onBack: () -> Unit) {
    val client by model.client.collectAsState()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var detail by remember { mutableStateOf<PullRequestDetail?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var refreshing by remember { mutableStateOf(false) }
    var tab by rememberSaveable { mutableStateOf(PrTab.OVERVIEW) }
    // The Code tab's patch, for `diffFor` (the head revision it was read at).
    var diff by remember { mutableStateOf<List<PullRequestDiffFile>?>(null) }
    var diffFor by remember { mutableStateOf<String?>(null) }
    var diffError by remember { mutableStateOf<String?>(null) }
    // An action under way ("Merging…"), and the host's refusal of the last one.
    var acting by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var comment by rememberSaveable { mutableStateOf("") }
    // A review comment on one line of the patch, in a sheet (t3code's).
    var lineComment by remember { mutableStateOf<Pair<PullRequestDiffFile, PullRequestDiffLine>?>(null) }
    var lineText by remember(lineComment) { mutableStateOf("") }

    suspend fun load(refresh: Boolean) {
        val c = client ?: return
        try {
            detail = c.pullRequest(deviceId, url, refresh)
            error = null
        } catch (e: CoreException) {
            error = e.reason()
        }
    }

    suspend fun loadDiff(d: PullRequestDetail, refresh: Boolean) {
        val c = client ?: return
        if (diffFor != d.headRefOid) diff = null
        diffFor = d.headRefOid
        diffError = null
        try {
            diff = c.pullRequestDiff(deviceId, url, d.baseRefOid, d.headRefOid, refresh)
        } catch (e: CoreException) {
            diffError = e.reason()
        }
    }

    fun act(label: String, run: suspend (CoreClient) -> Unit) {
        val c = client ?: return
        scope.launch {
            acting = label
            actionError = null
            try {
                run(c)
                load(true)
            } catch (e: CoreException) {
                actionError = e.reason()
            } finally {
                acting = null
            }
        }
    }

    LaunchedEffect(client, deviceId, url) { load(false) }
    // The patch is read the first time Code opens (and again after a push).
    LaunchedEffect(tab, detail?.headRefOid) {
        val d = detail ?: return@LaunchedEffect
        if (tab == PrTab.CODE && diffFor != d.headRefOid) loadDiff(d, false)
    }

    lineComment?.let { (file, line) ->
        val d = detail
        ModalBottomSheet(onDismissRequest = { lineComment = null }) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
                Text("Review comment", style = MaterialTheme.typography.titleLarge)
                Text("Line ${line.newLine ?: line.oldLine}", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(12.dp))
                Surface(shape = RoundedCornerShape(16.dp), color = cardColor(), modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(12.dp)) {
                        Text(file.path, style = MaterialTheme.typography.labelMedium.copy(fontFamily = IoskeleyMono), color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(line.text, style = TextStyle(fontFamily = IoskeleyMono, fontSize = 14.sp), maxLines = 3, overflow = TextOverflow.Ellipsis)
                    }
                }
                CommentComposer(lineText, { lineText = it }, enabled = acting == null && d != null) {
                    val body = lineText.trim()
                    val head = d?.headRefOid ?: return@CommentComposer
                    lineComment = null
                    act("Commenting…") { it.commentOnPullRequestLine(deviceId, url, head, file.path, line, body) }
                }
            }
        }
    }

    var confirmClose by remember { mutableStateOf(false) }
    if (confirmClose) {
        val noun = if (detail?.provider == "gitlab") "merge request" else "pull request"
        ConfirmDialog("Close this $noun?", "It can be reopened later.", "Close", { confirmClose = false }) {
            act("Closing…") { it.actOnPullRequest(deviceId, url, PullRequestAction.Close) }
        }
    }

    // Code lines scroll sideways together, past the fixed line numbers.
    val codeStyle = TextStyle(fontFamily = IoskeleyMono, fontSize = 14.sp, lineHeight = 20.sp)
    val measurer = rememberTextMeasurer()
    val charWidth = remember(measurer) { measurer.measure("0000000000", codeStyle).size.width / 10f }
    val layout = remember(diff) { diff?.let { DiffLayout(it) } }
    val sideways = rememberSideways(layout, charWidth)

    // Files marked Viewed, per pull request until its head moves; a viewed file opens folded.
    // ponytail: a new head clears every file, not just the ones it changed.
    val viewedPrefs = remember { context.getSharedPreferences("pull_request_viewed", Context.MODE_PRIVATE) }
    var viewed by remember(url, diffFor) {
        mutableStateOf(viewedPrefs.getString(url, null)?.split("\n")?.takeIf { it.first() == diffFor }?.drop(1)?.toSet() ?: emptySet())
    }
    LaunchedEffect(diff) { diff?.forEach { if (it.path in viewed) collapsedFiles[it.path] = true } }
    fun toggleViewed(path: String) {
        viewed = if (path in viewed) viewed - path else viewed + path
        collapsedFiles[path] = path in viewed
        viewedPrefs.edit().putString(url, (listOf(diffFor.orEmpty()) + viewed).joinToString("\n")).apply()
    }

    val state = rememberLazyListState()
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = {
            scope.launch {
                refreshing = true
                load(true)
                val d = detail
                if (d != null && tab == PrTab.CODE) {
                    loadDiff(d, true)
                } else {
                    diffFor = null
                }
                refreshing = false
            }
        },
        modifier = Modifier.fillMaxSize(),
    ) {
        LazyColumn(
            state = state,
            contentPadding = PaddingValues(bottom = 32.dp),
            modifier = Modifier
                .fillMaxSize()
                // Below the status bar, so a file's sticky header pins under it.
                .statusBarsPadding()
                .sideways(sideways, enabled = tab == PrTab.CODE)

        ) {
            item("bar") {
                Row(
                    Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TonalCircleButton(ZIcons.Back, "Back", onClick = onBack)
                    Spacer(Modifier.weight(1f))
                    TonalCircleButton(ZIcons.Link, "Open in browser", onClick = { openUrl(context, url) })
                    detail?.takeIf { it.actions.enableAutoMerge || it.actions.disableAutoMerge || it.actions.draft || it.actions.close }?.let { d ->
                        var menu by remember { mutableStateOf(false) }
                        Box {
                            TonalCircleButton(ZIcons.More, "More actions", onClick = { menu = true })
                            ActionMenu(
                                menu,
                                { menu = false },
                                listOfNotNull(
                                    MenuAction("Enable auto-merge", ZIcons.Queue, enabled = acting == null) {
                                        act("Enabling auto-merge…") { it.actOnPullRequest(deviceId, url, PullRequestAction.EnableAutoMerge) }
                                    }.takeIf { d.actions.enableAutoMerge },
                                    MenuAction("Disable auto-merge", ZIcons.Close, enabled = acting == null) {
                                        act("Disabling auto-merge…") { it.actOnPullRequest(deviceId, url, PullRequestAction.DisableAutoMerge) }
                                    }.takeIf { d.actions.disableAutoMerge },
                                    MenuAction("Convert to draft", ZIcons.Rename, enabled = acting == null) {
                                        act("Converting to draft…") { it.actOnPullRequest(deviceId, url, PullRequestAction.Draft) }
                                    }.takeIf { d.actions.draft },
                                    MenuAction("Close", ZIcons.Close, destructive = true, enabled = acting == null) { confirmClose = true }
                                        .takeIf { d.actions.close },
                                ),
                            )
                        }
                    }
                }
            }
            val d = detail
            if (d == null) {
                item("state") {
                    Column(Modifier.fillMaxWidth().padding(48.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        val failure = error
                        if (failure == null) {
                            LoadingIndicator()
                        } else {
                            ZIcon(ZIcons.PullRequest, null, Modifier.size(40.dp), tint = MaterialTheme.colorScheme.outline)
                            Spacer(Modifier.height(12.dp))
                            Text("Couldn’t load it", style = MaterialTheme.typography.titleLarge)
                            Spacer(Modifier.height(4.dp))
                            Text(failure, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
                            Spacer(Modifier.height(12.dp))
                            FilledTonalButton(onClick = { error = null; scope.launch { load(true) } }) { Text("Try again") }
                        }
                    }
                }
                return@LazyColumn
            }
            item("header") { Header(d) }
            item("actions") {
                SummaryCard(
                    d,
                    acting,
                    actionError,
                    onAct = { label, action -> act(label) { it.actOnPullRequest(deviceId, url, action) } },
                )
            }
            error?.let { failure ->
                item("refresh-error") { Notice(failure, MaterialTheme.colorScheme.error) }
            }
            item("tabs") {
                Row(
                    Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (t in PrTab.entries) {
                        val count = when (t) {
                            PrTab.OVERVIEW -> null
                            PrTab.TIMELINE -> d.timeline.size
                            PrTab.CODE -> d.files.size
                            PrTab.CHECKS -> d.checks.size
                        }
                        Pill(t.label, tab == t, onClick = { tab = t }, count = count)
                    }
                }
            }
            when (tab) {
                PrTab.OVERVIEW -> overview(d)
                PrTab.TIMELINE -> {
                    timeline(d)
                    if (d.actions.comment) item("comment") {
                        CommentComposer(comment, { comment = it }, enabled = acting == null) {
                            val body = comment.trim()
                            act("Commenting…") {
                                it.commentOnPullRequest(deviceId, url, body)
                                comment = ""
                            }
                        }
                    }
                }
                PrTab.CODE -> code(
                    diff, layout, diffError, codeStyle, charWidth, sideways.shift, viewed, ::toggleViewed,
                    onRetry = { scope.launch { loadDiff(d, true) } },
                    onOpenWeb = { openUrl(context, d.url) },
                    // GitHub takes comments on a diff's lines; GitLab's aren't wired.
                    onLine = if (d.actions.comment && d.provider != "gitlab") ({ file, line -> lineComment = file to line }) else null,
                    // A deleted image as it was, any other as it is now.
                    imageOf = { f ->
                        val c = client
                        val rev = if (f.status == PullRequestFileStatus.DELETED) d.baseRefOid else d.headRefOid
                        c?.let { DiffImageSource("$url|${f.path}|$rev") { it.pullRequestFile(deviceId, url, f.path, rev) } }
                    },
                )
                PrTab.CHECKS -> checks(d.checks, onOpen = { openUrl(context, it) })
            }
        }
        StatusBarScrim(state)
    }
}

/** The text of a core error: GitHub's reason for a refused action. */
// UniFFI renames the Rust `message` fields to `reason`, and `message` reads "reason=…".
internal fun CoreException.reason(): String = message?.removePrefix("reason=")?.takeIf { it.isNotBlank() } ?: javaClass.simpleName

private fun openUrl(context: Context, url: String) {
    CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(url))
}

private fun PullRequestPerson.display(): String = login.ifEmpty { name.ifEmpty { "Someone" } }

@Composable
private fun mergedColor(): Color = if (LocalDarkTheme.current) Color(0xFFC4B5FD) else Color(0xFF7C3AED)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Header(d: PullRequestDetail) {
    val (stateLabel, tone) = when {
        d.state == PullRequestState.MERGED -> "Merged" to mergedColor()
        d.state == PullRequestState.CLOSED -> "Closed" to MaterialTheme.colorScheme.error
        d.isDraft -> "Draft" to MaterialTheme.colorScheme.outline
        else -> "Open" to successColor()
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 12.dp)) {
        Text(
            "${d.repository} ${if (d.provider == "gitlab") "!" else "#"}${d.number}",
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(4.dp))
        Text(d.title, style = MaterialTheme.typography.headlineSmall, color = MaterialTheme.colorScheme.onSurface)
        Spacer(Modifier.height(12.dp))
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            Surface(shape = RoundedCornerShape(50), color = tone.copy(alpha = 0.14f), contentColor = tone) {
                Row(Modifier.padding(horizontal = 10.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    ZIcon(ZIcons.PullRequest, null, Modifier.size(14.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stateLabel, style = MaterialTheme.typography.labelLarge)
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Avatar(d.author.avatarUrl, 22.dp)
                Spacer(Modifier.width(6.dp))
                Text(d.author.display(), style = MaterialTheme.typography.labelLarge)
            }
            SizePill(d.additions, d.deletions, d.files.size.toULong())
        }
        Spacer(Modifier.height(8.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            ZIcon(ZIcons.Branch, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.width(6.dp))
            Text(
                "${d.headBranch} → ${d.baseBranch}",
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = IoskeleyMono),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * t3code's list card under the header: reviewers, assignees, labels, whether it merges
 * cleanly, auto-merge; then the action it's ready for, with the others (and the merge method)
 * behind its chevron.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class, ExperimentalLayoutApi::class)
@Composable
private fun SummaryCard(d: PullRequestDetail, acting: String?, failure: String?, onAct: (String, PullRequestAction) -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Surface(shape = RoundedCornerShape(24.dp), color = cardColor(), modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
        Column(Modifier.padding(vertical = 4.dp)) {
            val people = d.reviewPeople
            val verdict = when {
                people.any { it.state == PullRequestReviewerState.CHANGES_REQUESTED } -> "Changes requested"
                people.any { it.state == PullRequestReviewerState.APPROVED } && people.none { it.state == PullRequestReviewerState.REQUESTED } -> "Approved"
                people.any { it.state == PullRequestReviewerState.REQUESTED } -> "Awaiting review"
                else -> "No reviewers"
            }
            CardRow(ZIcons.Chat, muted, verdict) {
                if (people.isEmpty()) Text("None", style = MaterialTheme.typography.bodyMedium, color = muted)
                else People(people.map { it.person to it.state })
            }
            CardRow(ZIcons.Pin, muted, "Assignee") {
                if (d.assignees.isEmpty()) Text("None", style = MaterialTheme.typography.bodyMedium, color = muted)
                else People(d.assignees.map { it to null })
            }
            CardRow(ZIcons.Text, muted, "Labels") {
                if (d.labels.isEmpty()) Text("None", style = MaterialTheme.typography.bodyMedium, color = muted)
                d.labels.take(2).forEach { LabelChip(it) }
                if (d.labels.size > 2) Text("+${d.labels.size - 2}", style = MaterialTheme.typography.bodyMedium, color = muted)
            }
            when (d.mergeable) {
                PullRequestMergeable.MERGEABLE -> CardRow(ZIcons.Check, successColor(), "No conflicts with ${d.baseBranch}") {}
                PullRequestMergeable.CONFLICTING -> CardRow(ZIcons.Warning, MaterialTheme.colorScheme.error, "Conflicts with ${d.baseBranch}") {}
                PullRequestMergeable.UNKNOWN -> {}
            }
            if (d.autoMerge) CardRow(ZIcons.Queue, MaterialTheme.colorScheme.primary, "Auto-merge enabled") {}
            SplitAction(d, idle = acting == null, onAct = onAct)
            if (acting != null) {
                Row(Modifier.padding(horizontal = 16.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    LoadingIndicator(Modifier.size(24.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(acting, style = MaterialTheme.typography.bodyMedium, color = muted)
                }
            }
            failure?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) }
        }
    }
}

/**
 * People as overlapping avatars, a reviewer's verdict as a badge on theirs (a check for an
 * approval, a cross for changes asked); one person by name too.
 */
@Composable
private fun People(people: List<Pair<PullRequestPerson, PullRequestReviewerState?>>) {
    val ring = cardColor()
    Row(horizontalArrangement = Arrangement.spacedBy((-6).dp), verticalAlignment = Alignment.CenterVertically) {
        for ((person, state) in people.take(4)) {
            Box {
                Box(Modifier.size(28.dp).clip(CircleShape).background(ring).padding(2.dp)) { Avatar(person.avatarUrl, 24.dp) }
                val badge = when (state) {
                    PullRequestReviewerState.APPROVED -> ZIcons.Check to successColor()
                    PullRequestReviewerState.CHANGES_REQUESTED -> ZIcons.Close to MaterialTheme.colorScheme.error
                    else -> null
                }
                badge?.let { (icon, tint) ->
                    Box(
                        Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(15.dp).clip(CircleShape).background(ring).padding(1.5.dp).clip(CircleShape).background(tint),
                        contentAlignment = Alignment.Center,
                    ) { ZIcon(icon, null, Modifier.size(9.dp), tint = Color.White) }
                }
            }
        }
    }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    when {
        people.size == 1 -> Text(people[0].first.login, style = MaterialTheme.typography.bodyMedium, color = muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        people.size > 4 -> Text("+${people.size - 4}", style = MaterialTheme.typography.bodyMedium, color = muted)
    }
}

private const val CODE_CHIP = "code-chip"

/**
 * Text whose inline code (tagged [CODE_CHIP]) sits on the chat's rounded chip: 2dp above the
 * code's ascent and below its descent (not the line's height), a little wider than its glyphs.
 */
@Composable
private fun ChipText(text: AnnotatedString, style: TextStyle, color: Color, chip: Color, chipSize: TextUnit, modifier: Modifier) {
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val chips = remember(text) { text.getStringAnnotations(CODE_CHIP, 0, text.length) }
    // The code face's own ascent and descent at its size, as the chat's chip measures them.
    val measurer = rememberTextMeasurer()
    val code = remember(measurer, chipSize) {
        val m = measurer.measure("x", TextStyle(fontFamily = IoskeleyMono, fontSize = chipSize))
        m.firstBaseline to (m.size.height - m.firstBaseline)
    }
    Text(
        text,
        style = style,
        color = color,
        onTextLayout = { layout = it },
        modifier = modifier.drawBehind {
            val l = layout ?: return@drawBehind
            val (ascent, descent) = code
            val (pad, radius) = 2.dp.toPx() to 5.dp.toPx()
            for (c in chips) {
                for (line in l.getLineForOffset(c.start)..l.getLineForOffset(maxOf(c.end - 1, c.start))) {
                    val from = maxOf(c.start, l.getLineStart(line))
                    val to = minOf(c.end, l.getLineEnd(line, visibleEnd = true))
                    if (from >= to) continue
                    val x0 = l.getHorizontalPosition(from, usePrimaryDirection = true)
                    val x1 = l.getHorizontalPosition(to, usePrimaryDirection = true)
                    val baseline = l.getLineBaseline(line)
                    drawRoundRect(
                        chip,
                        topLeft = Offset(minOf(x0, x1), baseline - ascent - pad),
                        size = Size(kotlin.math.abs(x1 - x0), ascent + descent + 2 * pad),
                        cornerRadius = CornerRadius(radius),
                    )
                }
            }
        },
    )
}

/** One card row: glyph, title, what's on the right. */
@Composable
private fun CardRow(@DrawableRes icon: Int, tint: Color, title: String, onClick: (() -> Unit)? = null, trailing: @Composable RowScope.() -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ZIcon(icon, null, Modifier.size(20.dp), tint = tint)
        Text(title, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
        Spacer(Modifier.weight(1f))
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically, content = trailing)
    }
}

@Composable
private fun LabelChip(label: PullRequestLabel) {
    val color = runCatching { Color(("FF" + label.color.removePrefix("#")).toLong(16)) }.getOrNull()
    Surface(shape = RoundedCornerShape(50), color = chipContainer()) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 3.dp), verticalAlignment = Alignment.CenterVertically) {
            if (color != null) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(color))
                Spacer(Modifier.width(5.dp))
            }
            Text(label.name, style = MaterialTheme.typography.labelMedium, maxLines = 1)
        }
    }
}

/** The action it's ready for, filled; the chevron holds the rest and the merge method (remembered). */
@Composable
private fun SplitAction(d: PullRequestDetail, idle: Boolean, onAct: (String, PullRequestAction) -> Unit) {
    val a = d.actions
    val context = LocalContext.current
    val prefs = remember { context.getSharedPreferences("pull_request", Context.MODE_PRIVATE) }
    var method by remember { mutableStateOf(runCatching { PullRequestMergeMethod.valueOf(prefs.getString("merge_method", null) ?: "") }.getOrDefault(PullRequestMergeMethod.SQUASH)) }
    val methods = listOf(
        PullRequestMergeMethod.SQUASH to "Squash and merge",
        PullRequestMergeMethod.MERGE to "Create a merge commit",
        PullRequestMergeMethod.REBASE to "Rebase and merge",
    )
    data class Choice(val label: String, val progress: String, val action: PullRequestAction)
    val choices = buildList {
        if (a.merge) add(Choice(methods.first { it.first == method }.second, "Merging…", PullRequestAction.Merge(method)))
        if (a.ready) add(Choice("Mark as ready", "Marking as ready…", PullRequestAction.Ready))
        if (a.approve) add(Choice("Approve", "Approving…", PullRequestAction.Approve))
        if (a.enableAutoMerge) add(Choice("Enable auto-merge", "Enabling auto-merge…", PullRequestAction.EnableAutoMerge))
        if (a.disableAutoMerge) add(Choice("Disable auto-merge", "Disabling auto-merge…", PullRequestAction.DisableAutoMerge))
        if (a.reopen) add(Choice("Reopen", "Reopening…", PullRequestAction.Reopen))
    }
    // Auto-merge toggles never lead: they're for the chevron.
    val primary = choices.firstOrNull { it.action !is PullRequestAction.EnableAutoMerge && it.action !is PullRequestAction.DisableAutoMerge } ?: return
    val rest = choices - primary
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).height(IntrinsicSize.Min).clip(RoundedCornerShape(14.dp))) {
        val ink = MaterialTheme.colorScheme.onSurface
        val paper = MaterialTheme.colorScheme.surface
        Box(
            Modifier.weight(1f).background(ink).clickable(enabled = idle) { onAct(primary.progress, primary.action) }.padding(vertical = 14.dp),
            contentAlignment = Alignment.Center,
        ) { Text(primary.label, style = MaterialTheme.typography.titleMedium, color = paper) }
        if (rest.isNotEmpty() || a.merge) {
            Spacer(Modifier.width(1.dp).fillMaxHeight().background(paper.copy(alpha = 0.25f)))
            Box(Modifier.fillMaxHeight().background(ink).clickable(enabled = idle) { menu = true }.padding(horizontal = 18.dp), contentAlignment = Alignment.Center) {
                ZIcon(ZIcons.ChevronDown, "More actions", Modifier.size(20.dp), tint = paper)
                GroupedActionMenu(
                    menu,
                    { menu = false },
                    listOf(
                        if (a.merge) methods.map { (m, label) ->
                            MenuAction(label, ZIcons.PullRequest, checked = m == method) {
                                method = m
                                prefs.edit().putString("merge_method", m.name).apply()
                                onAct("Merging…", PullRequestAction.Merge(m))
                            }
                        } else emptyList(),
                        rest.filter { it.action !is PullRequestAction.Merge }.map { c -> MenuAction(c.label, ZIcons.Check) { onAct(c.progress, c.action) } },
                    ),
                )
            }
        }
    }
}

@Composable
private fun Notice(text: String, color: Color) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = color, modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp))
}

@Composable
internal fun EmptyTab(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(32.dp),
    )
}

// ── Overview ────────────────────────────────────────────────────────────────

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3ExpressiveApi::class)
private fun LazyListScope.overview(d: PullRequestDetail) {
    item("body") {
        Surface(
            shape = RoundedCornerShape(24.dp),
            color = cardColor(),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
        ) {
            Column(Modifier.padding(16.dp)) {
                val now = System.currentTimeMillis()
                Text(
                    listOfNotNull(
                        "${d.commitCount} commit${if (d.commitCount == 1uL) "" else "s"}",
                        "opened ${relativeTimeLabel(d.createdAtMs, now)}",
                        d.mergedAtMs?.let { "merged ${relativeTimeLabel(it, now)}" },
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.height(10.dp))
                if (d.body.isEmpty()) {
                    Text("No description provided.", style = MaterialTheme.typography.bodyLarge.copy(fontStyle = FontStyle.Italic), color = MaterialTheme.colorScheme.outline)
                } else {
                    BodyText(d.body)
                }
            }
        }
    }
    // Labels, reviewers and assignees are on the card under the header.
}

@Composable
private fun Stat(additions: ULong, deletions: ULong) {
    Text(
        buildAnnotatedString {
            withStyle(SpanStyle(color = successColor())) { append("+$additions") }
            withStyle(SpanStyle(color = MaterialTheme.colorScheme.error)) { append(" −$deletions") }
        },
        style = MaterialTheme.typography.labelMedium,
    )
}

/**
 * A description or comment as the core flattens its markdown (`markdownBlocks`): headings, lists
 * with their markers, quotes, inline bold, italic, code, links and strikethrough; code blocks in
 * their syntax colours and tables as grids, both scrolling sideways; images loaded to the width.
 */
@Composable
private fun BodyText(markdown: String) {
    val blocks = remember(markdown) { markdownBlocks(markdown) }
    // The chat's markdown rhythm (sp follows the font scale, as the transcript's text does).
    val t = remember { markdownTypeScale() }
    // The chat's line box: the text centred in it, nothing trimmed.
    val style = MaterialTheme.typography.bodyLarge.copy(
        fontSize = t.body.sp,
        lineHeight = t.bodyLine.sp,
        lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
    )
    val palette = rememberTranscriptPalette()
    val linkStyle = TextLinkStyles(SpanStyle(color = Color(palette[ColorRole.LINK])))
    val codeBg = MaterialTheme.colorScheme.surfaceContainerHighest
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    // `chips`: inline code tagged CODE_CHIP for ChipText's rounded chips, else a plain background.
    fun runs(runs: List<MarkdownRun>, bold: Boolean = false, chips: Boolean = false) = buildAnnotatedString {
        for (run in runs) {
            // The chat's weights: bold is semibold, a link medium (and underlined, in the link colour).
            val span = SpanStyle(
                fontWeight = if (run.bold || bold) FontWeight.SemiBold else if (run.link != null && !run.code) FontWeight.Medium else null,
                fontStyle = if (run.italic) FontStyle.Italic else null,
                fontFamily = if (run.code) IoskeleyMono else null,
                // Inline code at the chat's size relative to the text around it.
                fontSize = if (run.code) (t.inlineCode / t.body).em else TextUnit.Unspecified,
                // Inline code as the chat paints it: the theme's inline-code ink on its tint.
                color = if (run.code) Color(palette[ColorRole.INLINE_CODE_TEXT]) else Color.Unspecified,
                background = if (run.code && !chips) Color(palette[ColorRole.INLINE_CODE_BACKGROUND]) else Color.Unspecified,
                textDecoration = if (run.strike) TextDecoration.LineThrough else if (run.link != null && !run.code) TextDecoration.Underline else null,
            )
            val link = run.link
            val start = length
            // The chat's pad either side of a chip, as a thin space inside it.
            val shown = if (run.code && chips) "\u2009${run.text}\u2009" else run.text
            if (link != null) withLink(LinkAnnotation.Url(link, linkStyle)) { withStyle(span) { append(shown) } }
            else withStyle(span) { append(shown) }
            if (run.code && chips) addStringAnnotation(CODE_CHIP, "", start, length)
        }
    }
    Column {
        blocks.forEachIndexed { i, block ->
            // The chat's gaps: between a list's items, and between paragraphs.
            if (i > 0) Spacer(Modifier.height((if (block.depth > 0u && blocks[i - 1].depth > 0u) t.itemGap else t.paraGap).dp))
            val kind = block.kind
            val lead = (maxOf(block.depth.toInt() - 1, 0) * 22 + block.quote.toInt() * t.quoteIndent).dp
            val blockStyle = when (kind) {
                is MarkdownBlockKind.Heading -> {
                    val l = (kind.level.toInt().coerceIn(1, t.headings.size)) - 1
                    style.copy(fontWeight = FontWeight.SemiBold, fontSize = t.headings[l].sp, lineHeight = t.headingLines[l].sp)
                }
                MarkdownBlockKind.Code -> style.copy(fontFamily = IoskeleyMono, fontSize = t.code.sp, lineHeight = t.codeLine.sp)
                else -> style
            }
            val color = if (block.quote > 0u) muted else MaterialTheme.colorScheme.onSurface
            Row(Modifier.padding(start = lead)) {
                // The chat's list column: the marker right-aligned 8dp short of the text, so
                // "9." and "10." line up; a task's box instead.
                val task = block.task
                if (task != null) {
                    Box(Modifier.width(22.dp).padding(top = 3.dp)) {
                        Box(
                            Modifier
                                .size(16.dp)
                                .clip(RoundedCornerShape(4.dp))
                                .then(if (task) Modifier.background(MaterialTheme.colorScheme.primary) else Modifier.border(1.5.dp, MaterialTheme.colorScheme.outline, RoundedCornerShape(4.dp))),
                            contentAlignment = Alignment.Center,
                        ) { if (task) ZIcon(ZIcons.Check, "Done", Modifier.size(12.dp), tint = MaterialTheme.colorScheme.onPrimary) }
                    }
                } else if (block.marker != null) {
                    Text(block.marker!!, style = style, color = muted, textAlign = TextAlign.End, modifier = Modifier.width(22.dp).padding(end = 8.dp))
                }
                when (kind) {
                    MarkdownBlockKind.Rule -> Box(Modifier.weight(1f).padding(vertical = 8.dp).height(1.dp).background(MaterialTheme.colorScheme.outlineVariant))
                    MarkdownBlockKind.Code -> Box(Modifier.weight(1f).clip(RoundedCornerShape(t.codeRadius.dp)).background(codeBg).horizontalScroll(rememberScrollState())) {
                        Text(
                            remember(block, palette) {
                                val code = block.runs.joinToString("") { it.text }
                                buildAnnotatedString {
                                    append(code)
                                    for (sp in block.spans) {
                                        val (a, b) = sp.start.toInt() to sp.end.toInt()
                                        if (a < b && b <= code.length) addStyle(SpanStyle(color = Color(palette[sp.color])), a, b)
                                    }
                                }
                            },
                            style = blockStyle,
                            color = color,
                            softWrap = false,
                            modifier = Modifier.padding(horizontal = t.codePadX.dp, vertical = 12.dp),
                        )
                    }
                    MarkdownBlockKind.Table -> Box(
                        Modifier.weight(1f).clip(RoundedCornerShape(t.codeRadius.dp)).border(0.5.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(t.codeRadius.dp)).horizontalScroll(rememberScrollState()),
                    ) {
                        // Columns by their widest cell, in characters (to a cap past which cells wrap).
                        // ponytail: a character-count estimate, not measured text.
                        val columns = block.rows.maxOfOrNull { it.size } ?: 0
                        val widths = (0 until columns).map { c ->
                            ((block.rows.maxOfOrNull { row -> row.getOrNull(c)?.sumOf { it.text.length } ?: 0 } ?: 0).coerceIn(4, 32) * 9 + 2 * t.cellPadX.toInt()).dp
                        }
                        Column {
                            block.rows.forEachIndexed { r, row ->
                                if (r > 0) Box(Modifier.width(widths.fold(0.dp) { a, w -> a + w }).height(0.5.dp).background(MaterialTheme.colorScheme.outlineVariant))
                                Row(Modifier.height(IntrinsicSize.Min).background(if (r == 0) codeBg else Color.Transparent)) {
                                    for (c in 0 until columns) {
                                        if (c > 0) Box(Modifier.fillMaxHeight().width(0.5.dp).background(MaterialTheme.colorScheme.outlineVariant))
                                        Text(
                                            runs(row.getOrNull(c) ?: emptyList(), bold = r == 0),
                                            style = style,
                                            modifier = Modifier.width(widths[c]).padding(horizontal = t.cellPadX.dp, vertical = t.cellPadY.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                    is MarkdownBlockKind.Image -> RemoteImage(kind.url, kind.alt, Modifier.weight(1f), linkStyle)
                    else -> ChipText(
                        remember(block, linkStyle, palette) { runs(block.runs, chips = true) },
                        style = blockStyle,
                        color = color,
                        chip = Color(palette[ColorRole.INLINE_CODE_BACKGROUND]),
                        chipSize = blockStyle.fontSize * (t.inlineCode / t.body),
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

private val avatars = LruCache<String, ImageBitmap>(64)
private val pictures = LruCache<String, ImageBitmap>(16)

/**
 * A markdown image, loaded once per process to the width (never wider than its pixels); its alt
 * as a link while it loads or when it can't (a private repository's attachment wants a login).
 */
@Composable
private fun RemoteImage(url: String, alt: String, modifier: Modifier, linkStyle: TextLinkStyles) {
    val image by produceState(pictures.get(url), url) {
        if (value != null) return@produceState
        value = withContext(Dispatchers.IO) {
            runCatching { URL(url).openStream().use { BitmapFactory.decodeStream(it) }?.asImageBitmap() }.getOrNull()
        }?.also { pictures.put(url, it) }
    }
    val picture = image
    if (picture == null) {
        Text(
            buildAnnotatedString { withLink(LinkAnnotation.Url(url, linkStyle)) { append("🖼 " + alt.ifEmpty { "Image" }) } },
            style = MaterialTheme.typography.bodyMedium,
            modifier = modifier,
        )
    } else {
        val natural = with(LocalDensity.current) { picture.width.toDp() }
        var viewing by remember { mutableStateOf(false) }
        Box(modifier) {
            Image(
                picture,
                alt,
                Modifier
                    .widthIn(max = natural)
                    .fillMaxWidth()
                    .aspectRatio(picture.width.toFloat() / maxOf(picture.height, 1))
                    .clip(RoundedCornerShape(8.dp))
                    .clickable { viewing = true },
                contentScale = ContentScale.Fit,
            )
        }
        if (viewing) ImageViewer(picture) { viewing = false }
    }
}

/** A person's picture, fetched once per process; a tinted circle until then. */
@Composable
internal fun Avatar(url: String?, size: Dp) {
    val image by produceState(url?.let { avatars.get(it) }, url) {
        if (url == null || value != null) return@produceState
        value = withContext(Dispatchers.IO) {
            runCatching { URL(url).openStream().use { BitmapFactory.decodeStream(it) }?.asImageBitmap() }.getOrNull()
        }?.also { avatars.put(url, it) }
    }
    Box(Modifier.size(size).clip(CircleShape).background(chipContainer())) {
        image?.let { Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
    }
}

// ── Timeline ────────────────────────────────────────────────────────────────

private fun LazyListScope.timeline(d: PullRequestDetail) {
    if (d.timeline.isEmpty()) {
        item("timeline-empty") { EmptyTab("Nothing has happened yet.") }
        return
    }
    itemsIndexed(d.timeline, key = { i, e -> "event-$i-${e.atMs}" }) { _, e -> Event(e) }
}

@Composable
private fun Event(e: PullRequestEvent) {
    val now = System.currentTimeMillis()
    val (icon, tint, verb) = when (e.kind) {
        PullRequestEventKind.COMMENT -> Triple(ZIcons.Chat, MaterialTheme.colorScheme.onSurfaceVariant, "commented")
        PullRequestEventKind.APPROVED -> Triple(ZIcons.Check, successColor(), "approved")
        PullRequestEventKind.CHANGES_REQUESTED -> Triple(ZIcons.Warning, warningColor(), "requested changes")
        PullRequestEventKind.REVIEWED -> Triple(ZIcons.Chat, MaterialTheme.colorScheme.onSurfaceVariant, "reviewed")
        PullRequestEventKind.COMMIT -> Triple(ZIcons.Branch, MaterialTheme.colorScheme.onSurfaceVariant, "committed")
        PullRequestEventKind.THREAD -> Triple(ZIcons.Chat, MaterialTheme.colorScheme.onSurfaceVariant, "commented on")
    }
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = cardColor(),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
    ) {
        Column(Modifier.padding(horizontal = 14.dp, vertical = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                ZIcon(icon, null, Modifier.size(18.dp), tint = tint)
                Spacer(Modifier.width(8.dp))
                Avatar(e.author.avatarUrl, 20.dp)
                Spacer(Modifier.width(6.dp))
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(e.author.display()) }
                        append(" $verb")
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(relativeTimeLabel(e.atMs, now), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.outline)
            }
            when (e.kind) {
                PullRequestEventKind.COMMIT -> Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(e.detail, style = MaterialTheme.typography.labelMedium.copy(fontFamily = IoskeleyMono), color = MaterialTheme.colorScheme.primary)
                    Spacer(Modifier.width(8.dp))
                    Text(e.body, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                else -> {
                    if (e.kind == PullRequestEventKind.THREAD) Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            e.detail,
                            style = MaterialTheme.typography.labelMedium.copy(fontFamily = IoskeleyMono),
                            color = MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (e.resolved) Mark("Resolved", successColor())
                        if (e.outdated) Mark("Outdated", MaterialTheme.colorScheme.outline)
                    }
                    if (e.body.isNotEmpty()) {
                        Spacer(Modifier.height(6.dp))
                        BodyText(e.body)
                    }
                    for (reply in e.replies) {
                        Column(Modifier.padding(start = 12.dp, top = 10.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Avatar(reply.author.avatarUrl, 18.dp)
                                Spacer(Modifier.width(6.dp))
                                Text(reply.author.display(), style = MaterialTheme.typography.labelLarge, modifier = Modifier.weight(1f))
                                Text(relativeTimeLabel(reply.atMs, now), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.outline)
                            }
                            Spacer(Modifier.height(4.dp))
                            BodyText(reply.body)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Mark(text: String, color: Color) {
    Spacer(Modifier.width(8.dp))
    Text(text, style = MaterialTheme.typography.labelSmall, color = color)
}

@Composable
private fun CommentComposer(text: String, onText: (String) -> Unit, enabled: Boolean, onSend: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
        OutlinedTextField(
            value = text,
            onValueChange = onText,
            placeholder = { Text("Leave a comment") },
            minLines = 3,
            enabled = enabled,
            modifier = Modifier.fillMaxWidth(),
        )
        Spacer(Modifier.height(8.dp))
        Button(onClick = onSend, enabled = enabled && text.isNotBlank(), modifier = Modifier.align(Alignment.End)) { Text("Comment") }
    }
}

// ── Code ────────────────────────────────────────────────────────────────────

private val CODE_GUTTER_PADDING = 4.dp
private val CODE_MARKER = 14.dp

/** What the patch's lines need laid out: the widest line and the line numbers' digits. */
internal class DiffLayout(files: List<PullRequestDiffFile>) {
    val widest: Int = files.maxOfOrNull { f -> f.lines.maxOfOrNull { it.text.length } ?: 0 } ?: 0
    val digits: Int = maxOf(3, (files.maxOfOrNull { f -> f.lines.maxOfOrNull { maxOf(it.oldLine ?: 0u, it.newLine ?: 0u) } ?: 0u } ?: 0u).toString().length)
}

/** The code's sideways scroll, shared by every line: its offset and the drag that moves it. */
internal class Sideways(val state: ScrollableState, val shift: () -> Float, val onViewport: (Int) -> Unit)

@Composable
internal fun rememberSideways(layout: DiffLayout?, charWidth: Float): Sideways {
    var viewport by remember { mutableIntStateOf(0) }
    var shift by remember { mutableFloatStateOf(0f) }
    val density = LocalDensity.current
    // How far it can go: the widest line past the room beside the numbers (the cards' 16dp insets).
    val max by rememberUpdatedState(
        with(density) {
            val gutter = (CODE_GUTTER_PADDING + CODE_MARKER).toPx() + (layout?.digits ?: 0) * charWidth
            (layout?.widest ?: 0) * charWidth + 12.dp.toPx() - (viewport - 32.dp.toPx() - gutter)
        }.coerceAtLeast(0f),
    )
    val state = rememberScrollableState { delta ->
        val before = shift
        shift = (shift - delta).coerceIn(0f, max)
        before - shift
    }
    return remember(state) { Sideways(state, { shift }, { viewport = it }) }
}

internal fun Modifier.sideways(s: Sideways, enabled: Boolean): Modifier =
    onSizeChanged { s.onViewport(it.width) }.then(if (enabled) Modifier.scrollable(s.state, Orientation.Horizontal) else Modifier)

/** The line in the core's syntax colours (UTF-16 offsets, as a Kotlin String's). */
private fun PullRequestDiffLine.painted(palette: TranscriptPalette): AnnotatedString = buildAnnotatedString {
    append(text)
    for (s in spans) {
        val (start, end) = s.start.toInt() to s.end.toInt()
        if (start < end && end <= text.length) addStyle(SpanStyle(color = Color(palette[s.color])), start, end)
    }
}

private fun LazyListScope.code(
    diff: List<PullRequestDiffFile>?,
    layout: DiffLayout?,
    failure: String?,
    style: TextStyle,
    charWidth: Float,
    shift: () -> Float,
    viewed: Set<String>,
    onViewed: (String) -> Unit,
    onRetry: () -> Unit,
    onOpenWeb: () -> Unit,
    /** A tapped line, for a review comment; null where lines take none. */
    onLine: ((PullRequestDiffFile, PullRequestDiffLine) -> Unit)? = null,
    /** Where an image file's preview comes from; null for none. */
    imageOf: (PullRequestDiffFile) -> DiffImageSource? = { null },
) {
    when {
        failure != null && diff == null -> item("diff-error") {
            Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(failure, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                TextButton(onClick = onRetry) { Text("Try again") }
            }
        }
        diff == null || layout == null -> item("diff-loading") {
            Box(Modifier.fillMaxWidth().padding(48.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
        }
        diff.isEmpty() -> item("diff-empty") { EmptyTab("No changes.") }
        else -> for (file in diff) diffFile(file, layout, style, charWidth, shift, file.path in viewed, { onViewed(file.path) }, onOpenWeb, onLine, imageOf(file))
    }
}

/** An image file's preview: its cache key and how to read its bytes. */
class DiffImageSource(val key: String, val load: suspend () -> ByteArray)

private val diffImages = LruCache<String, ImageBitmap>(16)

/** An image file's preview, fitted to the width and never wider than its pixels. */
@Composable
internal fun DiffImage(source: DiffImageSource) {
    val image by produceState<Result<ImageBitmap>?>(diffImages.get(source.key)?.let { Result.success(it) }, source.key) {
        if (value != null) return@produceState
        value = runCatching {
            val bytes = source.load()
            withContext(Dispatchers.Default) { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() } ?: error("not an image")
        }.onSuccess { diffImages.put(source.key, it) }
    }
    val result = image
    when {
        result == null -> Box(Modifier.fillMaxWidth().height(120.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
        result.isFailure -> Text(
            "Couldn't load the image. " + ((result.exceptionOrNull() as? CoreException)?.reason() ?: "It isn't an image this phone can draw."),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        else -> {
            val picture = result.getOrThrow()
            val natural = with(LocalDensity.current) { picture.width.toDp() }
            var viewing by remember { mutableStateOf(false) }
            Image(
                picture,
                null,
                Modifier.padding(vertical = 6.dp).widthIn(max = natural).fillMaxWidth().aspectRatio(picture.width.toFloat() / maxOf(picture.height, 1)).clip(RoundedCornerShape(8.dp))
                    .clickable { viewing = true },
                contentScale = ContentScale.Fit,
            )
            if (viewing) ImageViewer(picture) { viewing = false }
        }
    }
}

/** Collapsed files, by path (shared by every pull request: a path collapsed in one stays so). */
// ponytail: process-wide; key it by pull request if that ever surprises anyone.
private val collapsedFiles = mutableStateMapOf<String, Boolean>()

/** A file: its header sticks to the top while its lines scroll, with t3code's Viewed box. */
@OptIn(ExperimentalFoundationApi::class)
private fun LazyListScope.diffFile(
    file: PullRequestDiffFile,
    layout: DiffLayout,
    style: TextStyle,
    charWidth: Float,
    shift: () -> Float,
    viewed: Boolean,
    onViewed: () -> Unit,
    onOpenWeb: () -> Unit,
    onLine: ((PullRequestDiffFile, PullRequestDiffLine) -> Unit)?,
    image: DiffImageSource?,
) {
    val key = file.path
    stickyHeader("diff-h-$key") {
        val collapsed = collapsedFiles[key] == true
        val corner = 16.dp
        // Opaque around the card, so lines slide under it.
        Box(Modifier.background(MaterialTheme.colorScheme.background).padding(start = 16.dp, end = 16.dp, top = 10.dp)) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .clip(if (collapsed) RoundedCornerShape(corner) else RoundedCornerShape(topStart = corner, topEnd = corner))
                    .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                    .clickable { collapsedFiles[key] = !collapsed }
                    .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ZIcon(if (collapsed) ZIcons.ChevronRight else ZIcons.ChevronDown, if (collapsed) "Expand" else "Collapse", Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(file.path, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = IoskeleyMono, fontWeight = FontWeight.Medium), maxLines = 2, overflow = TextOverflow.Ellipsis)
                    val status = when (file.status) {
                        PullRequestFileStatus.ADDED -> "Added"
                        PullRequestFileStatus.DELETED -> "Deleted"
                        PullRequestFileStatus.RENAMED -> if (file.oldPath.isEmpty()) "Renamed" else "Renamed from ${file.oldPath}"
                        PullRequestFileStatus.MODIFIED -> "Modified"
                    }
                    Text(status, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Spacer(Modifier.width(8.dp))
                Stat(file.additions, file.deletions)
                Checkbox(checked = viewed, onCheckedChange = { onViewed() })
            }
        }
    }
    if (collapsedFiles[key] == true) return
    items(file.lines.size, key = { "diff-$key-$it" }) { i -> 
        val line = file.lines[i]
        DiffLineRow(line, layout, style, charWidth, shift, onLine?.takeIf { line.kind != PullRequestDiffLineKind.HUNK }?.let { { it(file, line) } })
    }
    item("diff-f-$key") {
        Column(
            Modifier
                .padding(horizontal = 16.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(bottomStart = 16.dp, bottomEnd = 16.dp))
                .background(cardColor())
                .padding(horizontal = 12.dp, vertical = 6.dp),
        ) {
            val muted = MaterialTheme.colorScheme.onSurfaceVariant
            if (file.image && image != null) DiffImage(image)
            else if (file.binary) Text("Binary file not shown", style = MaterialTheme.typography.bodyMedium, color = muted)
            else if (file.lines.isEmpty()) Text("No changes to show", style = MaterialTheme.typography.bodyMedium, color = muted)
            if (file.truncated) {
                Text("Too long to show here; the rest is on the web.", style = MaterialTheme.typography.bodyMedium, color = muted)
                TextButton(onClick = onOpenWeb) { Text("Open in browser") }
            }
        }
    }
}

@Composable
internal fun DiffLineRow(line: PullRequestDiffLine, layout: DiffLayout, style: TextStyle, charWidth: Float, shift: () -> Float, onClick: (() -> Unit)?) {
    val scheme = MaterialTheme.colorScheme
    val (tint, marker, markerColor) = when (line.kind) {
        PullRequestDiffLineKind.ADDED -> Triple(successColor().copy(alpha = 0.12f), "+", successColor())
        PullRequestDiffLineKind.REMOVED -> Triple(scheme.error.copy(alpha = 0.12f), "−", scheme.error)
        PullRequestDiffLineKind.HUNK -> Triple(scheme.primary.copy(alpha = 0.08f), "", scheme.onSurfaceVariant)
        PullRequestDiffLineKind.CONTEXT -> Triple(Color.Transparent, "", scheme.onSurfaceVariant)
    }
    val density = LocalDensity.current
    val number = with(density) { (layout.digits * charWidth).toDp() } + CODE_GUTTER_PADDING
    val muted = scheme.outline
    val palette = rememberTranscriptPalette()
    Row(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .background(cardColor())
            .background(tint)
            // t3code's gutter mark: the line's git colour, solid, at the edge.
            .drawBehind { if (line.kind == PullRequestDiffLineKind.ADDED || line.kind == PullRequestDiffLineKind.REMOVED) drawRect(markerColor, size = Size(3.dp.toPx(), size.height)) }
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier),
    ) {
        // One column, as the desktop: the new side's number, a removed line's old one.
        Text((line.newLine ?: line.oldLine)?.toString() ?: "", style = style, color = muted, textAlign = TextAlign.End, maxLines = 1, modifier = Modifier.width(number))
        Text(marker, style = style, color = markerColor, textAlign = TextAlign.Center, modifier = Modifier.width(CODE_MARKER))
        Box(Modifier.weight(1f).clipToBounds()) {
            Text(
                remember(line, palette) { line.painted(palette) },
                style = style,
                color = if (line.kind == PullRequestDiffLineKind.HUNK) scheme.onSurfaceVariant else scheme.onSurface,
                softWrap = false,
                maxLines = 1,
                modifier = Modifier
                    .wrapContentWidth(Alignment.Start, unbounded = true)
                    .offset { IntOffset(-shift().roundToInt(), 0) },
            )
        }
    }
}

// ── Checks ──────────────────────────────────────────────────────────────────

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
private fun LazyListScope.checks(checks: List<PullRequestCheck>, onOpen: (String) -> Unit) {
    if (checks.isEmpty()) {
        item("checks-empty") { EmptyTab("No checks.") }
        return
    }
    itemsIndexed(checks, key = { i, c -> "check-$i-${c.name}" }) { i, c ->
        val (icon, tint) = when (c.state) {
            PullRequestCheckState.PASSED -> ZIcons.Check to successColor()
            PullRequestCheckState.FAILED -> ZIcons.Close to MaterialTheme.colorScheme.error
            PullRequestCheckState.PENDING -> ZIcons.Queue to warningColor()
            PullRequestCheckState.SKIPPED -> ZIcons.Minus to MaterialTheme.colorScheme.outline
        }
        Box(Modifier.padding(horizontal = 16.dp).padding(bottom = ListItemDefaults.SegmentedGap)) {
            SegmentedListItem(
                onClick = { if (c.url.isNotEmpty()) onOpen(c.url) },
                shapes = segmentedShapes(i, checks.size),
                colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
                leadingContent = { ZIcon(icon, null, Modifier.size(20.dp), tint = tint) },
                supportingContent = { Text(c.status.lowercase().replace('_', ' ').replaceFirstChar { it.uppercase() }) },
                trailingContent = if (c.url.isNotEmpty()) ({ ZIcon(ZIcons.Link, "Open", Modifier.size(18.dp)) }) else null,
            ) { Text(c.name, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis) }
        }
    }
}

// ── A chat's changes ────────────────────────────────────────────────────────

private fun String.ellipsize() = if (length > 24) take(23) + "…" else this

/** A scope pill whose menu (the desktop's Turns › / Commits ›) is read from the host as it opens. */
@Composable
private fun ScopeMenuPill(label: String, selected: Boolean, title: String, empty: String, load: suspend () -> List<MenuChoice>) {
    var open by remember { mutableStateOf(false) }
    var choices by remember { mutableStateOf<List<MenuChoice>?>(null) }
    LaunchedEffect(open) {
        if (open) choices = runCatching { load() }.getOrDefault(emptyList())
    }
    Box {
        Pill("$label ▾", selected, onClick = { choices = null; open = true })
        val rows = choices
        ChoiceMenu(
            open,
            { open = false },
            listOf(MenuSection(title, when {
                rows == null -> listOf(MenuChoice("Loading…", enabled = false) {})
                rows.isEmpty() -> listOf(MenuChoice(empty, enabled = false) {})
                else -> rows
            })),
        )
    }
}

/**
 * A chat's changes, the desktop's Changes panel on a phone: Uncommitted, Branch changes (against
 * the default branch), Latest turn, or a turn or commit picked from its pills' menus, drawn as the Code tab draws a pull request's patch.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun ChatChangesScreen(model: AppModel, chatId: String, onBack: () -> Unit) {
    val client by model.client.collectAsState()
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // ponytail: not saveable (a turn or commit isn't Parcelable); rotation goes back to Uncommitted.
    var picked by remember { mutableStateOf<ChatChangesScope>(ChatChangesScope.Uncommitted) }
    // A picked turn's message or commit's subject, for its pill.
    var pickedName by remember { mutableStateOf("") }
    var changes by remember { mutableStateOf<ChatChanges?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var refreshing by remember { mutableStateOf(false) }

    suspend fun load() {
        val c = client ?: return
        try {
            changes = c.chatChanges(chatId, picked)
            failure = null
        } catch (e: CoreException) {
            failure = e.reason()
        }
    }
    LaunchedEffect(client, picked) {
        changes = null
        failure = null
        load()
    }

    val files = changes?.files
    val codeStyle = TextStyle(fontFamily = IoskeleyMono, fontSize = 14.sp, lineHeight = 20.sp)
    val measurer = rememberTextMeasurer()
    val charWidth = remember(measurer) { measurer.measure("0000000000", codeStyle).size.width / 10f }
    val layout = remember(files) { files?.let { DiffLayout(it) } }
    val sideways = rememberSideways(layout, charWidth)

    // Viewed paths, per chat and scope, kept until unchecked.
    val prefs = remember { context.getSharedPreferences("chat_viewed", Context.MODE_PRIVATE) }
    val viewedKey = "$chatId:$picked"
    var viewed by remember(viewedKey) { mutableStateOf(prefs.getStringSet(viewedKey, null)?.toSet() ?: emptySet()) }
    LaunchedEffect(files) { files?.forEach { if (it.path in viewed) collapsedFiles[it.path] = true } }
    fun toggleViewed(path: String) {
        viewed = if (path in viewed) viewed - path else viewed + path
        collapsedFiles[path] = path in viewed
        prefs.edit().putStringSet(viewedKey, viewed).apply()
    }

    val state = rememberLazyListState()
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = { scope.launch { refreshing = true; load(); refreshing = false } },
        modifier = Modifier.fillMaxSize(),
    ) {
        LazyColumn(
            state = state,
            contentPadding = PaddingValues(bottom = 32.dp),
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .sideways(sideways, enabled = true)

        ) {
            item("bar") {
                Row(
                    Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    TonalCircleButton(ZIcons.Back, "Back", onClick = onBack)
                    Column(Modifier.weight(1f)) {
                        Text("Changes", style = MaterialTheme.typography.titleLarge)
                        changes?.base?.let { Text("vs $it", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    }
                    changes?.takeIf { it.files.isNotEmpty() }?.let { SizePill(it.additions.toULong(), it.deletions.toULong(), it.files.size.toULong()) }
                }
            }
            item("scope") {
                Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill("Uncommitted", picked == ChatChangesScope.Uncommitted, onClick = { picked = ChatChangesScope.Uncommitted })
                    Pill("Branch changes", picked == ChatChangesScope.Branch, onClick = { picked = ChatChangesScope.Branch })
                    Pill("Latest turn", picked == ChatChangesScope.LatestTurn, onClick = { picked = ChatChangesScope.LatestTurn })
                    val now = System.currentTimeMillis()
                    ScopeMenuPill(
                        label = if (picked is ChatChangesScope.Turn) pickedName.ellipsize() else "Turns",
                        selected = picked is ChatChangesScope.Turn,
                        title = "Turns",
                        empty = "No turns with changes",
                    ) {
                        client?.chatTurns(chatId).orEmpty().map { t ->
                            val s = ChatChangesScope.Turn(t.from, t.to)
                            MenuChoice(t.label, picked == s, "Turn ${t.turn} · ${relativeTimeLabel(t.endedMs, now)}") { picked = s; pickedName = t.label }
                        }
                    }
                    ScopeMenuPill(
                        label = if (picked is ChatChangesScope.Commit) pickedName.ellipsize() else "Commits",
                        selected = picked is ChatChangesScope.Commit,
                        title = "Commits",
                        empty = "No commits",
                    ) {
                        client?.chatCommits(chatId).orEmpty().map { c ->
                            val s = ChatChangesScope.Commit(c.sha)
                            val sha = c.sha.take(7)
                            val sub = if (c.authoredMs > 0) "$sha · ${relativeTimeLabel(c.authoredMs, now)}" else sha
                            MenuChoice(c.subject, picked == s, sub) { picked = s; pickedName = c.subject }
                        }
                    }
                }
            }
            if (files?.isEmpty() == true) {
                item("empty") {
                    EmptyTab(
                        when (picked) {
                            ChatChangesScope.Uncommitted -> "No uncommitted changes."
                            ChatChangesScope.Branch -> "No changes vs ${changes?.base ?: "the default branch"}."
                            ChatChangesScope.LatestTurn, is ChatChangesScope.Turn -> "No changes this turn."
                            is ChatChangesScope.Commit -> "Empty commit."
                        },
                    )
                }
            } else {
                code(
                    files, layout, failure, codeStyle, charWidth, sideways.shift, viewed, ::toggleViewed,
                    onRetry = { scope.launch { load() } },
                    onOpenWeb = {},
                    // An image as it is now; a deleted one is gone from the checkout.
                    imageOf = { f ->
                        val c = client
                        val checkout = changes?.checkoutId
                        if (c == null || checkout == null || f.status == PullRequestFileStatus.DELETED) null
                        else DiffImageSource("$chatId|$checkout|${f.path}|${f.additions}-${f.deletions}") { c.chatChangesImage(chatId, checkout, f.path) }
                    },
                )
            }
            if (changes?.truncated == true) item("cut") { Notice("The host cut this diff at its size limit.", MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        StatusBarScrim(state)
    }
}
