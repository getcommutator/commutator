package dev.freethinkel.commutator.android.ui

import android.content.Context
import android.net.Uri
import androidx.annotation.DrawableRes
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import org.json.JSONArray
import org.json.JSONObject
import uniffi.commutator_core.PullRequestReview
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
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.freethinkel.commutator.android.core.AppModel
import dev.freethinkel.commutator.android.core.ProjectTree
import dev.freethinkel.commutator.android.design.ZIcon
import dev.freethinkel.commutator.android.design.ZIcons
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.commutator_core.PullRequestCi
import uniffi.commutator_core.PullRequestFilter
import uniffi.commutator_core.PullRequestItem
import uniffi.commutator_core.PullRequestList
import uniffi.commutator_core.PullRequestSection
import uniffi.commutator_core.PullRequestStateFilter
import uniffi.commutator_core.PullRequestTone
import uniffi.commutator_core.relativeTimeLabel

private val SECTIONS = listOf(
    PullRequestSection.ATTENTION to "Needs attention",
    PullRequestSection.REVIEW to "Awaiting review",
    PullRequestSection.APPROVED to "Approved",
    PullRequestSection.DRAFTS to "Drafts",
)

/** A pick's value and label. */
private typealias Choice = Pair<String, String>

private val SORTS = listOf("updated" to "Recently updated", "stale" to "Least recently updated", "newest" to "Newest", "largest" to "Largest", "smallest" to "Smallest")
private val STATES = listOf("open" to "Open", "merged" to "Merged", "closed" to "Closed", "all" to "All")
private val INVOLVEMENTS = listOf("all" to "All PRs", "authored" to "Authored", "reviewing" to "Reviewing")
private val REVIEWS = listOf("all" to "All", "approved" to "Approved", "changes-requested" to "Changes requested", "review-required" to "Review required", "none" to "No reviews")
private val CHECKS = listOf("all" to "All", "passing" to "Passing", "failing" to "Failing", "pending" to "Pending")
private val DRAFTS = listOf("all" to "All", "only" to "Drafts only", "hide" to "Hide drafts")

/** The picks, kept on this phone across opens (iOS's `Filters`). */
private data class PrFilters(
    val sort: String = "updated",
    val state: String = "open",
    val repository: String = "",
    val involvement: String = "all",
    val author: String = "",
    val labels: List<String> = emptyList(),
    val review: String = "all",
    val checks: String = "all",
    val draft: String = "all",
) {
    /** How many differ from the defaults (the first pill fills when any do). */
    val active
        get() = listOf(
            state != "open", repository.isNotEmpty(), involvement != "all", author.isNotEmpty(),
            labels.isNotEmpty(), review != "all", checks != "all", draft != "all",
        ).count { it }

    fun json(): String = JSONObject()
        .put("sort", sort).put("state", state).put("repository", repository).put("involvement", involvement)
        .put("author", author).put("labels", JSONArray(labels)).put("review", review).put("checks", checks).put("draft", draft)
        .toString()

    fun matches(pr: PullRequestItem): Boolean = when {
        involvement == "authored" && !pr.authored -> false
        involvement == "reviewing" && !pr.reviewRequested -> false
        author.isNotEmpty() && pr.author != author -> false
        repository.isNotEmpty() && pr.repository != repository -> false
        labels.isNotEmpty() && pr.labels.none { it.name in labels } -> false
        draft == "only" && !pr.isDraft -> false
        draft == "hide" && pr.isDraft -> false
        review != "all" && reviewKey(pr.review) != review -> false
        checks != "all" && checksKey(pr.ci) != checks -> false
        else -> true
    }

    fun sorted(items: List<PullRequestItem>): List<PullRequestItem> = when (sort) {
        "stale" -> items.sortedBy { it.updatedAtMs }
        "newest" -> items.sortedByDescending { it.createdAtMs }
        "largest" -> items.sortedByDescending { it.additions + it.deletions }
        "smallest" -> items.sortedBy { it.additions + it.deletions }
        else -> items.sortedByDescending { it.updatedAtMs }
    }

    val stateFilter
        get() = when (state) {
            "merged" -> PullRequestStateFilter.MERGED
            "closed" -> PullRequestStateFilter.CLOSED
            "all" -> PullRequestStateFilter.ALL
            else -> PullRequestStateFilter.OPEN
        }

    companion object {
        fun parse(json: String?): PrFilters = runCatching {
            val o = JSONObject(json!!)
            val d = PrFilters()
            val labels = o.optJSONArray("labels")
            PrFilters(
                o.optString("sort", d.sort), o.optString("state", d.state), o.optString("repository"),
                o.optString("involvement", d.involvement), o.optString("author"),
                List(labels?.length() ?: 0) { labels!!.getString(it) },
                o.optString("review", d.review), o.optString("checks", d.checks), o.optString("draft", d.draft),
            )
        }.getOrDefault(PrFilters())
    }
}

private fun reviewKey(r: PullRequestReview) = when (r) {
    PullRequestReview.APPROVED -> "approved"
    PullRequestReview.CHANGES_REQUESTED -> "changes-requested"
    PullRequestReview.REVIEW_REQUIRED -> "review-required"
    PullRequestReview.NONE -> "none"
}

private fun checksKey(c: PullRequestCi) = when (c) {
    PullRequestCi.PASSED -> "passing"
    PullRequestCi.FAILED -> "failing"
    PullRequestCi.PENDING -> "pending"
    PullRequestCi.NONE -> "none"
}

private fun label(choices: List<Choice>, picked: String) = choices.firstOrNull { it.first == picked }?.second ?: picked

/** The values the loaded rows have, the most frequent first, with their counts. */
private fun counted(values: List<String>): List<Pair<String, Int>> =
    values.groupingBy { it }.eachCount().toList().sortedWith(compareByDescending<Pair<String, Int>> { it.second }.thenBy { it.first })

private const val AUTO_REFRESH_MS = 5 * 60 * 1000L

/**
 * Pull requests of every project repository, grouped like the desktop board,
 * under iOS's row of filter pills. A row opens the pull request's own page
 * ([PullRequestScreen]).
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun PullRequestsScreen(model: AppModel, onBack: () -> Unit, onOpen: (PullRequestItem) -> Unit) {
    val client by model.client.collectAsState()
    val projects by model.projects.collectAsState()
    val context = LocalContext.current
    val prefs = remember { context.getSharedPreferences("pull_requests", Context.MODE_PRIVATE) }
    var filters by remember { mutableStateOf(PrFilters.parse(prefs.getString("filters", null))) }
    fun set(f: PrFilters) {
        filters = f
        prefs.edit().putString("filters", f.json()).apply()
    }
    var list by remember { mutableStateOf<PullRequestList?>(null) }
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    // Every pull request in the picked state; the rest filter here, as on iOS.
    LaunchedEffect(client, filters.state) {
        list = null
        list = client?.listPullRequests(PullRequestFilter.ALL, filters.stateFilter, false)
    }
    // The desktop's: the hosts read again every five minutes while the list shows.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(client, filters.state, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                delay(AUTO_REFRESH_MS)
                if (!refreshing && list != null) {
                    list = client?.listPullRequests(PullRequestFilter.ALL, filters.stateFilter, true) ?: list
                }
            }
        }
    }
    val all = list?.items.orEmpty()
    val shown = filters.sorted(all.filter(filters::matches))
    val state = rememberLazyListState()
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = {
            scope.launch {
                refreshing = true
                list = client?.listPullRequests(PullRequestFilter.ALL, filters.stateFilter, true) ?: list
                refreshing = false
            }
        },
        // Below the status bar, so the pull's indicator shows (Files' own).
        modifier = Modifier.fillMaxSize().statusBarsPadding(),
    ) {
        LazyColumn(state = state, contentPadding = PaddingValues(bottom = 32.dp), modifier = Modifier.fillMaxSize()) {
            item("header") {
                Column {
                    Row(Modifier.padding(start = 12.dp, top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        TonalCircleButton(ZIcons.Back, "Back", onClick = onBack)
                    }
                    ScreenHeader("Pull requests", list?.let { if (filters.state == "open") "${shown.size} open" else "${shown.size}" })
                    FilterPills(filters, all, projects, ::set)
                }
            }
            val current = list
            when {
                current == null -> item("loading") {
                    Box(Modifier.fillMaxWidth().padding(48.dp), contentAlignment = Alignment.Center) { LoadingIndicator() }
                }
                shown.isEmpty() -> item("empty") { Empty(current, filters) }
                else -> {
                    current.failures.firstOrNull()?.let { f ->
                        item("failure") {
                            Text(
                                "${f.repository}: ${f.message}",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.error,
                                modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
                            )
                        }
                    }
                    for ((section, title) in SECTIONS) {
                        val rows = shown.filter { it.section == section }
                        if (rows.isEmpty()) continue
                        item("h-$section") {
                            Text(
                                "$title · ${rows.size}",
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(start = 28.dp, top = 16.dp, bottom = 8.dp),
                            )
                        }
                        itemsIndexed(rows, key = { _, pr -> pr.url }) { i, pr ->
                            Box(Modifier.animateItem().padding(horizontal = 16.dp).padding(bottom = ListItemDefaults.SegmentedGap)) {
                                PullRequestRow(pr, i, rows.size) {
                                    // An older engine doesn't say which computer listed it: the web has it.
                                    if (pr.deviceId.isEmpty()) {
                                        CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(pr.url))
                                    } else {
                                        onOpen(pr)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        StatusBarScrim(state)
    }
}

/**
 * iOS's row of filter pills, scrolling sideways: sort and clear, then state,
 * project, involvement, author, labels, review, checks and draft. A pill fills
 * while it filters.
 */
/**
 * Projects with pull requests listed, the most frequent first, each behind its
 * icon (the repository's artwork, else its monogram); then the account's other
 * projects, greyed out: nothing listed there. As iOS has it.
 */
private fun projectsMenu(f: PrFilters, all: List<PullRequestItem>, projects: List<ProjectTree>, set: (PrFilters) -> Unit): List<MenuSection> {
    val keys = all.groupBy { it.repository }.mapValues { (_, prs) -> prs.firstOrNull { it.projectKey.isNotEmpty() }?.projectKey.orEmpty() }
    val listed = keys.values.map { "project:$it" }.toSet()
    val repos = counted(all.map { it.repository }).map { (repo, _) ->
        val tree = projects.firstOrNull { it.id == "project:${keys[repo]}" }
        MenuChoice(repo, repo == f.repository, leading = {
            if (tree != null) ProjectIcon(tree, 20.dp) else ProjectTile(repo.substringAfterLast('/'), 0, 20.dp)
        }) { set(f.copy(repository = repo)) }
    }
    val idle = projects.filter { it.id !in listed }.map { tree ->
        MenuChoice(tree.name, leading = { ProjectIcon(tree, 20.dp) }, enabled = false) {}
    }
    return listOf(
        MenuSection(null, listOf(MenuChoice("All projects", f.repository.isEmpty()) { set(f.copy(repository = "")) })),
        MenuSection(null, repos + idle),
    )
}

@Composable
private fun FilterPills(f: PrFilters, all: List<PullRequestItem>, projects: List<ProjectTree>, set: (PrFilters) -> Unit) {
    fun pick(choices: List<Choice>, picked: String, change: (String) -> PrFilters) =
        listOf(MenuSection(null, choices.map { (value, title) -> MenuChoice(title, value == picked) { set(change(value)) } }))
    fun names(values: List<String>, any: String, picked: String, change: (String) -> PrFilters) =
        listOf(
            MenuSection(null, listOf(MenuChoice(any, picked.isEmpty()) { set(change("")) })),
            MenuSection(null, counted(values).map { (name, n) -> MenuChoice(name, name == picked, "$n") { set(change(name)) } }),
        )
    val labelCounts = counted(all.flatMap { pr -> pr.labels.map { it.name } })
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        FilterPill(
            null, f.active > 0,
            listOf(MenuSection("Sort", SORTS.map { (value, title) -> MenuChoice(title, value == f.sort) { set(f.copy(sort = value)) } })) +
                if (f.active > 0) listOf(MenuSection(null, listOf(MenuChoice("Clear filters") { set(PrFilters(sort = f.sort)) }))) else emptyList(),
            icon = ZIcons.Sort, description = "Sort and filters",
        )
        FilterPill(label(STATES, f.state), f.state != "open", pick(STATES, f.state) { f.copy(state = it) })
        FilterPill(f.repository.takeIf { it.isNotEmpty() }?.substringAfterLast('/') ?: "Project", f.repository.isNotEmpty(), projectsMenu(f, all, projects, set))
        FilterPill(label(INVOLVEMENTS, f.involvement), f.involvement != "all", pick(INVOLVEMENTS, f.involvement) { f.copy(involvement = it) })
        FilterPill(
            f.author.ifEmpty { "Author" }, f.author.isNotEmpty(),
            names(all.map { it.author }, "Anyone", f.author) { f.copy(author = it) },
        )
        // Any of the picked labels; the menu stays open while you tick.
        FilterPill(
            when (f.labels.size) { 0 -> "Labels"; 1 -> f.labels[0]; else -> "${f.labels.size} labels" }, f.labels.isNotEmpty(),
            listOf(
                MenuSection(null, listOf(MenuChoice("Any", f.labels.isEmpty()) { set(f.copy(labels = emptyList())) })),
                MenuSection(null, labelCounts.map { (name, n) ->
                    MenuChoice(name, name in f.labels, "$n") { set(f.copy(labels = if (name in f.labels) f.labels - name else f.labels + name)) }
                }),
            ),
            keepOpen = true,
        )
        FilterPill(if (f.review == "all") "Review" else label(REVIEWS, f.review), f.review != "all", pick(REVIEWS, f.review) { f.copy(review = it) })
        FilterPill(if (f.checks == "all") "Checks" else label(CHECKS, f.checks), f.checks != "all", pick(CHECKS, f.checks) { f.copy(checks = it) })
        FilterPill(if (f.draft == "all") "Draft" else label(DRAFTS, f.draft), f.draft != "all", pick(DRAFTS, f.draft) { f.copy(draft = it) })
    }
}

/** A filter pill with its menu: a title and chevron, or just an icon; filled while it filters. */
@Composable
private fun FilterPill(
    title: String?,
    active: Boolean,
    sections: List<MenuSection>,
    @DrawableRes icon: Int? = null,
    description: String? = null,
    keepOpen: Boolean = false,
) {
    var open by remember { mutableStateOf(false) }
    Box {
        Surface(
            onClick = { open = true },
            shape = RoundedCornerShape(50),
            color = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh,
            contentColor = if (active) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
        ) {
            Row(
                Modifier.heightIn(min = 40.dp).padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                icon?.let { ZIcon(it, description, Modifier.size(18.dp)) }
                if (title != null) {
                    Text(title, style = MaterialTheme.typography.labelLarge, maxLines = 1)
                    ZIcon(ZIcons.ChevronDown, null, Modifier.size(16.dp))
                }
            }
        }
        ChoiceMenu(open, { open = false }, sections, keepOpen)
    }
}

@Composable
private fun Empty(list: PullRequestList, filters: PrFilters) {
    val (title, detail) = when {
        list.noRepositories -> "No repositories" to "No projects with a GitHub or GitLab repository on an online computer."
        list.items.isEmpty() && list.failures.isNotEmpty() -> list.failures.first().message to list.failures.first().repository
        list.items.isNotEmpty() -> "Nothing matches" to "No pull requests match the filters."
        filters.state == "open" -> "Nothing open" to "No open pull requests."
        else -> "Nothing here" to "No pull requests."
    }
    Column(Modifier.fillMaxWidth().padding(48.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        ZIcon(ZIcons.PullRequest, null, Modifier.size(40.dp), tint = MaterialTheme.colorScheme.outline)
        Spacer(Modifier.height(12.dp))
        Text(title, style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(4.dp))
        Text(detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun PullRequestRow(pr: PullRequestItem, index: Int, count: Int, onClick: () -> Unit) {
    val tone = when (pr.tone) {
        PullRequestTone.OPEN -> successColor()
        PullRequestTone.DRAFT -> MaterialTheme.colorScheme.outline
        PullRequestTone.CONFLICT -> MaterialTheme.colorScheme.error
        PullRequestTone.CHANGES_REQUESTED -> warningColor()
    }
    val now = System.currentTimeMillis()
    SegmentedListItem(
        onClick = onClick,
        shapes = segmentedShapes(index, count),
        colors = ListItemDefaults.segmentedColors(containerColor = cardColor()),
        leadingContent = { ZIcon(ZIcons.PullRequest, null, Modifier.size(20.dp), tint = tone) },
        supportingContent = {
            Column {
                Text(
                    "${pr.repository} ${if (pr.provider == "gitlab") "!" else "#"}${pr.number} · ${pr.author} · ${relativeTimeLabel(pr.updatedAtMs, now)}",
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (pr.status.isNotEmpty()) Text(pr.status, maxLines = 1, overflow = TextOverflow.Ellipsis, color = tone)
            }
        },
        trailingContent = {
            Column(horizontalAlignment = Alignment.End) {
                CiMark(pr.ci)
                SizePill(pr.additions, pr.deletions, pr.changedFiles)
            }
        },
    ) { Text(pr.title, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis) }
}

@Composable
private fun CiMark(ci: PullRequestCi) {
    val (label, color) = when (ci) {
        PullRequestCi.PASSED -> "CI passed" to successColor()
        PullRequestCi.PENDING -> "CI pending" to warningColor()
        PullRequestCi.FAILED -> "CI failing" to MaterialTheme.colorScheme.error
        PullRequestCi.NONE -> return
    }
    Text(label, style = MaterialTheme.typography.labelSmall, color = color, modifier = Modifier.padding(bottom = 2.dp))
}
