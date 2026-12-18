package dev.freethinkel.commutator.android.widget

import android.appwidget.AppWidgetManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import androidx.glance.appwidget.updateAll
import org.json.JSONArray
import org.json.JSONObject
import uniffi.commutator_core.CoreClient
import uniffi.commutator_core.CoreException

/** A Home Screen widget an agent made (Labs → `set_phone_widget`), as the engine sends it. */
data class PhoneWidget(
    val id: String,
    val title: String,
    val elements: List<Element>,
    val chatId: String?,
    /** The engine that keeps it: taps go there. */
    val deviceId: String?,
) {
    sealed interface Element {
        data class Text(val text: String, val style: String?, val tone: String?) : Element
        data class Gauge(val label: String, val value: Float, val valueText: String?, val tone: String?) : Element
        data class Items(val items: List<Item>, val toggleable: Boolean) : Element
        data class Row(val items: List<Element>) : Element
        /** [action] null: one this app doesn't know, or a link that isn't https. */
        data class Button(val label: String, val action: Action?, val tone: String?) : Element
        data class Counter(val label: String, val value: Long, val step: Long, val tone: String?) : Element
    }

    data class Item(val text: String, val detail: String?, val done: Boolean?)

    sealed interface Action {
        data class Url(val url: String) : Action
        /** Sent to the engine, which reads what it does off its own copy. */
        data object Prompt : Action
        data object RunTask : Action
    }
}

/**
 * One widget's checks and counts since the app last sent them: absolute values, each with the item
 * text or counter label it was made on, so it applies (here and on the engine) only while that matches.
 */
data class PhoneWidgetEdits(
    /** Bumped on every tap, so the app keeps one tapped again while it sent. */
    val rev: Int = 0,
    /** Keyed `element.item`: (text, done). */
    val items: Map<String, Pair<String, Boolean>> = emptyMap(),
    /** Keyed by element: (label, value). */
    val counters: Map<String, Pair<String, Long>> = emptyMap(),
) {
    fun done(element: Int, item: Int, text: String): Boolean? =
        items["$element.$item"]?.takeIf { it.first == text }?.second

    fun value(element: Int, label: String): Long? = counters["$element"]?.takeIf { it.first == label }?.second

    fun toJson(): JSONObject = JSONObject()
        .put("rev", rev)
        .put("items", JSONObject().apply { items.forEach { (k, v) -> put(k, JSONObject().put("text", v.first).put("done", v.second)) } })
        .put("counters", JSONObject().apply { counters.forEach { (k, v) -> put(k, JSONObject().put("label", v.first).put("value", v.second)) } })

    /** `ApplyPhoneWidgetEdits`' params for widget [id]. */
    fun request(id: String): String = JSONObject()
        .put("id", id)
        .put("items", JSONArray().apply {
            items.forEach { (k, v) ->
                val at = k.split('.').mapNotNull { it.toIntOrNull() }
                if (at.size == 2) put(JSONObject().put("element", at[0]).put("item", at[1]).put("text", v.first).put("done", v.second))
            }
        })
        .put("counters", JSONArray().apply {
            counters.forEach { (k, v) -> k.toIntOrNull()?.let { put(JSONObject().put("element", it).put("label", v.first).put("value", v.second)) } }
        })
        .toString()

    companion object {
        fun from(o: JSONObject): PhoneWidgetEdits {
            val items = o.optJSONObject("items")
            val counters = o.optJSONObject("counters")
            return PhoneWidgetEdits(
                o.optInt("rev"),
                items?.keys()?.asSequence()?.associateWith { k -> items.getJSONObject(k).let { it.getString("text") to it.getBoolean("done") } }.orEmpty(),
                counters?.keys()?.asSequence()?.associateWith { k -> counters.getJSONObject(k).let { it.getString("label") to it.getLong("value") } }.orEmpty(),
            )
        }
    }
}

/**
 * The host's agent widgets: saved for the Home Screen widget, which reads
 * them when it draws, and kept here for the chat's cards. Each placed widget
 * shows the one picked for it (pinned from a card, or chosen in its
 * settings), else the newest.
 */
object PhoneWidgets {
    private const val PREFS = "phone-widgets"
    private const val JSON = "json"

    private val _all = MutableStateFlow<List<PhoneWidget>>(emptyList())
    val all: StateFlow<List<PhoneWidget>> = _all.asStateFlow()

    private val _revision = MutableStateFlow(0)
    /**
     * Bumped on every save: a placed widget's composition reads the store again. Its session outlives
     * an `update()`, which only recomposes, so data read before `provideContent` would stay stale.
     */
    val revision: StateFlow<Int> = _revision.asStateFlow()

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun load(context: Context): List<PhoneWidget> = parse(prefs(context).getString(JSON, null)) ?: emptyList()

    /** At launch: the saved list, so cards show before the host answers. */
    fun init(context: Context) {
        _all.value = load(context)
    }

    /**
     * The core's `phoneWidgetsJson()`: save it and redraw what shows it.
     * ponytail: replaced whole, so a machine's widgets go when the host forgets it
     * (its engine restarted while that one was offline). Keep them per device if that bites.
     */
    suspend fun update(context: Context, json: String, fromServer: Boolean = false) {
        if (json == prefs(context).getString(JSON, null)) return
        val widgets = parse(json) ?: return
        val edit = prefs(context).edit().putString(JSON, json)
        if (!fromServer) edit.putLong(SAVED_AT, System.currentTimeMillis())
        edit.apply()
        _revision.value++
        _all.value = widgets
        AgentPhoneWidget().updateAll(context)
    }

    // ── While the app is closed ──────────────────────────────────────────────

    private const val SAVED_AT = "savedAt"
    private const val SERVER = "widgetServer"
    private const val KEY = "widgetKey"

    /** The account's server, where the widgets fetch their lists; null signed out. */
    fun setServer(context: Context, url: String?) {
        val edit = prefs(context).edit()
        if (url == null) edit.remove(SERVER).remove(KEY) else edit.putString(SERVER, url)
        edit.apply()
    }

    /** This phone's secret for `GET /widgets`: it opens nothing else. */
    fun key(context: Context): String = synchronized(lock) {
        prefs(context).getString(KEY, null) ?: java.security.SecureRandom().let { random ->
            ByteArray(32).also(random::nextBytes).joinToString("") { "%02x".format(it) }
        }.also { prefs(context).edit().putString(KEY, it).apply() }
    }

    /**
     * The server's `{type: widgets}` push: fetch every machine's list (`GET /widgets?key=`), each
     * replacing what was saved of that machine; one the server hasn't heard from keeps its widgets.
     * ponytail: skipped while the app saved the list in the last 90 s: it streams the host's list
     * live, and the server's may be a minute older (engines send at most once a minute).
     */
    suspend fun refresh(context: Context) {
        val prefs = prefs(context)
        val server = prefs.getString(SERVER, null) ?: return
        if (System.currentTimeMillis() - prefs.getLong(SAVED_AT, 0) < 90_000) return
        val key = key(context)
        val body = withContext(Dispatchers.IO) {
            runCatching {
                val url = java.net.URL("${server.trimEnd('/')}/widgets?key=$key")
                (url.openConnection() as java.net.HttpURLConnection).run {
                    connectTimeout = 8_000
                    readTimeout = 8_000
                    try {
                        if (responseCode == 200) inputStream.bufferedReader().readText() else null
                    } finally {
                        disconnect()
                    }
                }
            }.getOrNull()
        } ?: return
        val lists = runCatching { JSONObject(body) }.getOrNull() ?: return
        update(context, merge(prefs.getString(JSON, null), lists), fromServer = true)
    }

    /** The saved widgets of machines `lists` doesn't name, then `lists`'. */
    fun merge(local: String?, lists: JSONObject): String {
        val out = JSONArray()
        val saved = local?.let { runCatching { JSONArray(it) }.getOrNull() } ?: JSONArray()
        for (i in 0 until saved.length()) {
            val widget = saved.optJSONObject(i) ?: continue
            if (!lists.has(widget.optString("deviceId"))) out.put(widget)
        }
        lists.keys().asSequence().sorted().forEach { machine ->
            val list = lists.optJSONArray(machine) ?: return@forEach
            for (i in 0 until list.length()) out.put(list.get(i))
        }
        return out.toString()
    }

    // ── Taps the engine hasn't seen ──────────────────────────────────────────

    private const val EDITS = "edits"
    private const val TAPS = "taps"
    private val lock = Any()

    private val _tapped = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    /** A prompt or task button was tapped: the app sends it. */
    val tapped: SharedFlow<Unit> = _tapped.asSharedFlow()

    private fun allEdits(context: Context): Map<String, PhoneWidgetEdits> {
        val o = runCatching { JSONObject(prefs(context).getString(EDITS, null) ?: "{}") }.getOrDefault(JSONObject())
        return o.keys().asSequence().associateWith { PhoneWidgetEdits.from(o.getJSONObject(it)) }
    }

    private fun saveEdits(context: Context, all: Map<String, PhoneWidgetEdits>) {
        val o = JSONObject().apply { all.forEach { (k, v) -> put(k, v.toJson()) } }
        prefs(context).edit().putString(EDITS, o.toString()).apply()
        _revision.value++
    }

    fun edits(context: Context, id: String): PhoneWidgetEdits? = synchronized(lock) { allEdits(context)[id] }

    /** A check flipped on the Home Screen: a second tap before it redraws flips the pending one. */
    fun toggle(context: Context, id: String, element: Int, item: Int, text: String, done: Boolean) = synchronized(lock) {
        val all = allEdits(context)
        val edits = all[id] ?: PhoneWidgetEdits()
        val next = edits.done(element, item, text)?.not() ?: done
        saveEdits(context, all + (id to edits.copy(rev = edits.rev + 1, items = edits.items + ("$element.$item" to (text to next)))))
    }

    /** A counter stepped from its latest value, so quick taps add up. */
    fun step(context: Context, id: String, element: Int, label: String, base: Long, delta: Long) = synchronized(lock) {
        val all = allEdits(context)
        val edits = all[id] ?: PhoneWidgetEdits()
        val limit = 1_000_000_000_000_000L // the engine's bound
        val value = ((edits.value(element, label) ?: base) + delta).coerceIn(-limit, limit)
        saveEdits(context, all + (id to edits.copy(rev = edits.rev + 1, counters = edits.counters + ("$element" to (label to value)))))
    }

    private fun removeEdits(context: Context, id: String, rev: Int?) = synchronized(lock) {
        val all = allEdits(context)
        if (all[id]?.let { rev == null || it.rev == rev } == true) saveEdits(context, all - id)
    }

    /** A prompt or task button tapped on the Home Screen, for the app to send. */
    fun addTap(context: Context, tap: JSONObject) {
        synchronized(lock) {
            val taps = runCatching { JSONArray(prefs(context).getString(TAPS, null) ?: "[]") }.getOrDefault(JSONArray())
            prefs(context).edit().putString(TAPS, taps.put(tap).toString()).apply()
        }
        _tapped.tryEmit(Unit)
    }

    private fun takeTaps(context: Context): List<JSONObject> = synchronized(lock) {
        val taps = runCatching { JSONArray(prefs(context).getString(TAPS, null) ?: "[]") }.getOrDefault(JSONArray())
        prefs(context).edit().remove(TAPS).apply()
        List(taps.length()) { taps.getJSONObject(it) }
    }

    private val flushing = Mutex()

    /**
     * Sends the widgets' taps to their engines: checks and counts (absolute values, so a resend is
     * harmless) and button taps; [openChat] gets the chat a prompt went to. What fails stays for the next sync.
     */
    suspend fun flush(context: Context, client: CoreClient, openChat: (String) -> Unit) = flushing.withLock {
        val widgets = _all.value.associateBy { it.id }
        var sent = false
        for ((id, edits) in synchronized(lock) { allEdits(context) }) {
            val widget = widgets[id]
            val device = widget?.deviceId
            if (device == null) {
                // Deleted on the host (its list has loaded): nothing to send to.
                if (widgets.isNotEmpty()) { removeEdits(context, id, null); sent = true }
                continue
            }
            if (runCatching { client.applyPhoneWidgetEdits(device, edits.request(id)) }.isFailure) continue
            removeEdits(context, id, edits.rev)
            sent = true
        }
        // The host's new list comes on the watch; until then the widget draws from it without the sent taps.
        if (sent) AgentPhoneWidget().updateAll(context)
        val failed = mutableListOf<JSONObject>()
        for (tap in takeTaps(context)) {
            // ponytail: a tap the app couldn't send for an hour is dropped, so a prompt doesn't land long after.
            if (System.currentTimeMillis() - tap.optLong("at") > 3_600_000) continue
            val params = JSONObject(tap.toString()).apply { remove("deviceId"); remove("at") }.toString()
            try {
                client.tapPhoneWidget(tap.getString("deviceId"), params)?.let(openChat)
            } catch (e: CoreException) {
                if (e is CoreException.HostUnavailable || e is CoreException.Network || e is CoreException.Closed) failed += tap
                // Otherwise the button changed or its widget went: nothing to retry.
            }
        }
        failed.forEach { addTap(context, it) }
    }

    fun pick(context: Context, appWidgetId: Int): String? = prefs(context).getString("pick.$appWidgetId", null)

    fun setPick(context: Context, appWidgetId: Int, widgetId: String) {
        prefs(context).edit().putString("pick.$appWidgetId", widgetId).apply()
        _revision.value++
    }

    /** Asks the launcher to place one showing `widgetId`; false when it can't. */
    fun requestPin(context: Context, widgetId: String): Boolean {
        val manager = AppWidgetManager.getInstance(context)
        if (!manager.isRequestPinAppWidgetSupported) return false
        // Mutable: the launcher adds the new widget's id.
        val placed = PendingIntent.getBroadcast(
            context, widgetId.hashCode(),
            Intent(context, PhoneWidgetPinnedReceiver::class.java).putExtra(PhoneWidgetPinnedReceiver.EXTRA_WIDGET, widgetId),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
        )
        return manager.requestPinAppWidget(ComponentName(context, AgentPhoneWidgetReceiver::class.java), null, placed)
    }

    /** `null` when `json` isn't a widget list; element types this app doesn't know are skipped. */
    fun parse(json: String?): List<PhoneWidget>? = runCatching {
        val array = JSONArray(json ?: return null)
        List(array.length()) { i ->
            val o = array.getJSONObject(i)
            PhoneWidget(
                id = o.getString("id"),
                title = o.getString("title"),
                elements = elements(o.optJSONArray("elements")),
                chatId = o.optStringOrNull("chatId"),
                deviceId = o.optStringOrNull("deviceId"),
            )
        }
    }.getOrNull()

    private fun elements(array: JSONArray?): List<PhoneWidget.Element> =
        (0 until (array?.length() ?: 0)).mapNotNull { i -> element(array!!.getJSONObject(i)) }

    private fun element(o: JSONObject): PhoneWidget.Element? = when (o.optString("type")) {
        "text" -> PhoneWidget.Element.Text(o.getString("text"), o.optStringOrNull("style"), o.optStringOrNull("tone"))
        "gauge" -> PhoneWidget.Element.Gauge(
            o.getString("label"), o.getDouble("value").toFloat().coerceIn(0f, 1f),
            o.optStringOrNull("valueText"), o.optStringOrNull("tone"),
        )
        "list" -> o.getJSONArray("items").let { items ->
            PhoneWidget.Element.Items(List(items.length()) { j ->
                val item = items.getJSONObject(j)
                PhoneWidget.Item(
                    item.getString("text"),
                    item.optStringOrNull("detail"),
                    if (item.has("done")) item.getBoolean("done") else null,
                )
            }, o.optBoolean("toggleable"))
        }
        "row" -> PhoneWidget.Element.Row(elements(o.getJSONArray("items")))
        "button" -> {
            val a = o.getJSONObject("action")
            val action = when (a.optString("type")) {
                "url" -> a.optString("url").takeIf { it.startsWith("https://") }?.let { PhoneWidget.Action.Url(it) }
                "prompt" -> PhoneWidget.Action.Prompt
                "runTask" -> PhoneWidget.Action.RunTask
                else -> null
            }
            PhoneWidget.Element.Button(o.getString("label"), action, o.optStringOrNull("tone"))
        }
        "counter" -> PhoneWidget.Element.Counter(
            o.getString("label"), o.getLong("value"), o.optLong("step", 1L).takeIf { it != 0L } ?: 1L, o.optStringOrNull("tone"),
        )
        else -> null
    }

    private fun JSONObject.optStringOrNull(key: String): String? = if (has(key) && !isNull(key)) getString(key) else null
}
