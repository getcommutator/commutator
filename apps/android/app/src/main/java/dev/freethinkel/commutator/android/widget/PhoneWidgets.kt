package dev.freethinkel.commutator.android.widget

import android.appwidget.AppWidgetManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import androidx.glance.appwidget.updateAll
import org.json.JSONArray
import org.json.JSONObject

/** A Home Screen widget an agent made (Labs → `set_phone_widget`), as the engine sends it. */
data class PhoneWidget(val id: String, val title: String, val elements: List<Element>, val chatId: String?) {
    sealed interface Element {
        data class Text(val text: String, val style: String?, val tone: String?) : Element
        data class Gauge(val label: String, val value: Float, val valueText: String?, val tone: String?) : Element
        data class Items(val items: List<Item>) : Element
        data class Row(val items: List<Element>) : Element
    }

    data class Item(val text: String, val detail: String?, val done: Boolean?)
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
    suspend fun update(context: Context, json: String) {
        if (json == prefs(context).getString(JSON, null)) return
        val widgets = parse(json) ?: return
        prefs(context).edit().putString(JSON, json).apply()
        _all.value = widgets
        AgentPhoneWidget().updateAll(context)
    }

    fun pick(context: Context, appWidgetId: Int): String? = prefs(context).getString("pick.$appWidgetId", null)

    fun setPick(context: Context, appWidgetId: Int, widgetId: String) {
        prefs(context).edit().putString("pick.$appWidgetId", widgetId).apply()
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
            })
        }
        "row" -> PhoneWidget.Element.Row(elements(o.getJSONArray("items")))
        else -> null
    }

    private fun JSONObject.optStringOrNull(key: String): String? = if (has(key) && !isNull(key)) getString(key) else null
}
