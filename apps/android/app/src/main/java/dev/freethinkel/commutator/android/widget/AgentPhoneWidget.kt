package dev.freethinkel.commutator.android.widget

import android.appwidget.AppWidgetManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.GlanceTheme
import androidx.glance.LocalSize
import androidx.glance.action.ActionParameters
import androidx.glance.action.actionParametersOf
import androidx.glance.action.clickable
import androidx.glance.appwidget.action.ActionCallback
import androidx.glance.appwidget.action.actionRunCallback
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.LinearProgressIndicator
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.action.actionStartActivity
import androidx.glance.appwidget.cornerRadius
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.updateAll
import androidx.glance.background
import androidx.glance.color.ColorProvider
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.width
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextDecoration
import androidx.glance.text.TextStyle
import androidx.glance.unit.ColorProvider as GlanceColor
import dev.freethinkel.commutator.android.MainActivity
import dev.freethinkel.commutator.android.core.Push
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import androidx.compose.material3.Text as M3Text
import androidx.glance.layout.Column as GlanceColumn
import androidx.glance.layout.fillMaxSize as glanceFillMaxSize

/** The Home Screen widget agents make (Labs → `set_phone_widget`). */
class AgentPhoneWidget : GlanceAppWidget() {
    override val sizeMode = SizeMode.Exact

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val appWidgetId = GlanceAppWidgetManager(context).getAppWidgetId(id)
        provideContent {
            // Read in the composition, again on every save (see PhoneWidgets.revision).
            val revision by PhoneWidgets.revision.collectAsState()
            val pick = remember(revision) { PhoneWidgets.pick(context, appWidgetId) }
            val widget = remember(revision) {
                val widgets = PhoneWidgets.load(context)
                if (pick != null) widgets.firstOrNull { it.id == pick } else widgets.firstOrNull()
            }
            val edits = remember(revision, widget?.id) { widget?.let { PhoneWidgets.edits(context, it.id) } }
            val open = Intent(context, MainActivity::class.java)
                .apply { widget?.chatId?.let { putExtra(Push.EXTRA_CHAT, it) } }
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
            GlanceTheme {
                Box(
                    GlanceModifier.glanceFillMaxSize().background(GlanceTheme.colors.widgetBackground)
                        .cornerRadius(20.dp).padding(14.dp).clickable(actionStartActivity(open)),
                    contentAlignment = if (widget == null) Alignment.Center else Alignment.TopStart,
                ) {
                    when {
                        widget != null -> Content(widget, edits, small = LocalSize.current.width < 200.dp)
                        pick != null -> Muted("This widget was deleted.")
                        else -> Muted("Ask an agent in Commutator to make a widget.")
                    }
                }
            }
        }
    }
}

class AgentPhoneWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget: GlanceAppWidget = AgentPhoneWidget()
}

/** The launcher placed a widget pinned from a chat's card: show that agent widget there. */
class PhoneWidgetPinnedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val appWidgetId = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        val widgetId = intent.getStringExtra(EXTRA_WIDGET) ?: return
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) return
        PhoneWidgets.setPick(context, appWidgetId, widgetId)
        val done = goAsync()
        MainScope().launch {
            try {
                AgentPhoneWidget().updateAll(context)
            } finally {
                done.finish()
            }
        }
    }

    companion object {
        const val EXTRA_WIDGET = "phoneWidgetId"
    }
}

/**
 * A check or counter tapped on the Home Screen: saved at once and redrawn; the app sends it when it
 * next syncs. Runs in Glance's own receiver, which isn't exported.
 */
class PhoneWidgetEditAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val widget = parameters[WIDGET] ?: return
        val element = parameters[ELEMENT] ?: return
        val text = parameters[TEXT]
        val label = parameters[LABEL]
        when {
            text != null -> PhoneWidgets.toggle(context, widget, element, parameters[ITEM] ?: return, text, parameters[DONE] ?: true)
            label != null -> PhoneWidgets.step(context, widget, element, label, parameters[BASE] ?: return, parameters[DELTA] ?: return)
        }
        AgentPhoneWidget().update(context, glanceId)
    }

    companion object {
        val WIDGET = ActionParameters.Key<String>("widget")
        val ELEMENT = ActionParameters.Key<Int>("element")
        val ITEM = ActionParameters.Key<Int>("item")
        val TEXT = ActionParameters.Key<String>("text")
        val DONE = ActionParameters.Key<Boolean>("done")
        val LABEL = ActionParameters.Key<String>("label")
        val BASE = ActionParameters.Key<Long>("base")
        val DELTA = ActionParameters.Key<Long>("delta")
    }
}

/**
 * A prompt or task button tapped on the Home Screen: not exported, so only this app's widget opens
 * it. It keeps the tap for the app, which sends it to the widget's engine (that reads what the button
 * does off the widget it keeps) and opens the chat a prompt went to.
 */
class PhoneWidgetActionActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val widget = intent.getStringExtra(EXTRA_WIDGET)
        val device = intent.getStringExtra(EXTRA_DEVICE)
        val label = intent.getStringExtra(EXTRA_LABEL)
        if (widget != null && device != null && label != null) {
            val tap = JSONObject().put("id", widget).put("deviceId", device).put("label", label)
                .put("element", intent.getIntExtra(EXTRA_ELEMENT, 0)).put("at", System.currentTimeMillis())
            intent.getIntExtra(EXTRA_ITEM, -1).takeIf { it >= 0 }?.let { tap.put("item", it) }
            PhoneWidgets.addTap(this, tap)
        }
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP))
        finish()
    }

    companion object {
        const val EXTRA_WIDGET = "widget"
        const val EXTRA_DEVICE = "deviceId"
        const val EXTRA_ELEMENT = "element"
        const val EXTRA_ITEM = "item"
        const val EXTRA_LABEL = "label"
    }
}

/** A placed widget's settings: which agent widget it shows. */
class PhoneWidgetConfigureActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val appWidgetId = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        // Backing out leaves it unplaced (or as it was).
        setResult(RESULT_CANCELED)
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) return finish()
        val widgets = PhoneWidgets.load(this)
        setContent {
            MaterialTheme {
                Surface(Modifier.fillMaxSize()) {
                    LazyColumn(Modifier.fillMaxSize().padding(vertical = 24.dp)) {
                        item {
                            M3Text(
                                if (widgets.isEmpty()) "Ask an agent in Commutator to make a widget first." else "Choose a widget",
                                Modifier.padding(horizontal = 24.dp, vertical = 12.dp),
                                style = MaterialTheme.typography.titleMedium,
                            )
                        }
                        items(widgets, key = { it.id }) { widget ->
                            M3Text(
                                widget.title,
                                Modifier.fillMaxWidth().clickable { choose(appWidgetId, widget.id) }
                                    .padding(horizontal = 24.dp, vertical = 16.dp),
                                fontSize = 17.sp,
                            )
                        }
                    }
                }
            }
        }
    }

    private fun choose(appWidgetId: Int, widgetId: String) {
        PhoneWidgets.setPick(this, appWidgetId, widgetId)
        MainScope().launch {
            AgentPhoneWidget().updateAll(this@PhoneWidgetConfigureActivity)
            setResult(RESULT_OK, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId))
            finish()
        }
    }
}

@Composable
private fun Muted(text: String) {
    Text(text, style = TextStyle(color = GlanceTheme.colors.onSurfaceVariant, fontSize = 13.sp))
}

@Composable
private fun Content(widget: PhoneWidget, edits: PhoneWidgetEdits?, small: Boolean) {
    GlanceColumn(GlanceModifier.glanceFillMaxSize()) {
        Text(
            widget.title, maxLines = 1,
            style = TextStyle(color = GlanceTheme.colors.onSurfaceVariant, fontSize = 12.sp, fontWeight = FontWeight.Medium),
        )
        widget.elements.forEachIndexed { index, element ->
            Spacer(GlanceModifier.height(if (small) 4.dp else 6.dp))
            Element(Place(widget, edits, index, null), element, small)
        }
    }
}

/** Where an element sits: its widget, the taps not yet sent, its index and (in a row) its place there. */
private data class Place(val widget: PhoneWidget, val edits: PhoneWidgetEdits?, val index: Int, val rowItem: Int?)

@Composable
private fun Element(place: Place, element: PhoneWidget.Element, small: Boolean) {
    when (element) {
        is PhoneWidget.Element.Text -> Text(
            element.text,
            maxLines = if (element.style == "body" || element.style == null) 3 else 1,
            style = TextStyle(
                color = tone(element.tone) ?: if (element.style == "caption") GlanceTheme.colors.onSurfaceVariant else GlanceTheme.colors.onSurface,
                fontSize = when (element.style) {
                    "title" -> 16.sp
                    "caption" -> 12.sp
                    "metric" -> if (small) 26.sp else 32.sp
                    else -> 14.sp
                },
                fontWeight = if (element.style == "title" || element.style == "metric") FontWeight.Bold else FontWeight.Normal,
            ),
        )
        is PhoneWidget.Element.Gauge -> GlanceColumn(GlanceModifier.fillMaxWidth()) {
            Row(GlanceModifier.fillMaxWidth()) {
                Text(element.label, GlanceModifier.defaultWeight(), maxLines = 1, style = TextStyle(color = GlanceTheme.colors.onSurfaceVariant, fontSize = 12.sp))
                Text(
                    element.valueText ?: "${Math.round(element.value * 100)}%", maxLines = 1,
                    style = TextStyle(color = GlanceTheme.colors.onSurface, fontSize = 12.sp, fontWeight = FontWeight.Medium),
                )
            }
            Spacer(GlanceModifier.height(3.dp))
            LinearProgressIndicator(
                element.value, GlanceModifier.fillMaxWidth(),
                color = tone(element.tone) ?: GlanceTheme.colors.primary,
                backgroundColor = GlanceTheme.colors.surfaceVariant,
            )
        }
        is PhoneWidget.Element.Items -> GlanceColumn {
            element.items.forEachIndexed { i, listed ->
                val done = place.edits?.done(place.index, i, listed.text) ?: listed.done
                val item = listed.copy(done = done)
                val toggle = if (element.toggleable && done != null && place.rowItem == null) {
                    GlanceModifier.clickable(
                        actionRunCallback<PhoneWidgetEditAction>(
                            actionParametersOf(
                                PhoneWidgetEditAction.WIDGET to place.widget.id, PhoneWidgetEditAction.ELEMENT to place.index,
                                PhoneWidgetEditAction.ITEM to i, PhoneWidgetEditAction.TEXT to listed.text, PhoneWidgetEditAction.DONE to !done,
                            ),
                        ),
                    )
                } else GlanceModifier
                Row(GlanceModifier.fillMaxWidth().padding(vertical = 1.dp).then(toggle), verticalAlignment = Alignment.CenterVertically) {
                    item.done?.let { done ->
                        Text(if (done) "✓" else "○", style = TextStyle(color = if (done) GlanceTheme.colors.primary else GlanceTheme.colors.onSurfaceVariant, fontSize = 13.sp))
                        Spacer(GlanceModifier.width(6.dp))
                    }
                    Text(
                        item.text, GlanceModifier.defaultWeight(), maxLines = 1,
                        style = TextStyle(
                            color = if (item.done == true) GlanceTheme.colors.onSurfaceVariant else GlanceTheme.colors.onSurface,
                            fontSize = 14.sp,
                            textDecoration = if (item.done == true) TextDecoration.LineThrough else null,
                        ),
                    )
                    if (item.detail != null && !small) {
                        Text(item.detail, maxLines = 1, style = TextStyle(color = GlanceTheme.colors.onSurfaceVariant, fontSize = 12.sp))
                    }
                }
            }
        }
        is PhoneWidget.Element.Row -> Row(GlanceModifier.fillMaxWidth()) {
            element.items.forEachIndexed { i, item ->
                if (i > 0) Spacer(GlanceModifier.width(if (small) 8.dp else 12.dp))
                Box(GlanceModifier.defaultWeight()) { Element(place.copy(rowItem = i), item, small) }
            }
        }
        is PhoneWidget.Element.Button -> WidgetButton(place, element)
        is PhoneWidget.Element.Counter -> {
            val value = place.edits?.value(place.index, element.label) ?: element.value
            Row(GlanceModifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(element.label, GlanceModifier.defaultWeight(), maxLines = 1, style = TextStyle(color = GlanceTheme.colors.onSurfaceVariant, fontSize = 14.sp))
                Stepper("−", place, element.label, value, -element.step)
                Text(
                    "$value", GlanceModifier.padding(horizontal = 8.dp), maxLines = 1,
                    style = TextStyle(color = tone(element.tone) ?: GlanceTheme.colors.onSurface, fontSize = 17.sp, fontWeight = FontWeight.Bold),
                )
                Stepper("+", place, element.label, value, element.step)
            }
        }
    }
}

@Composable
private fun Stepper(symbol: String, place: Place, label: String, value: Long, delta: Long) {
    Box(
        GlanceModifier.width(30.dp).height(30.dp).cornerRadius(15.dp).background(GlanceTheme.colors.secondaryContainer)
            .clickable(
                actionRunCallback<PhoneWidgetEditAction>(
                    actionParametersOf(
                        PhoneWidgetEditAction.WIDGET to place.widget.id, PhoneWidgetEditAction.ELEMENT to place.index,
                        PhoneWidgetEditAction.LABEL to label, PhoneWidgetEditAction.BASE to value, PhoneWidgetEditAction.DELTA to delta,
                    ),
                ),
            ),
        contentAlignment = Alignment.Center,
    ) {
        Text(symbol, style = TextStyle(color = GlanceTheme.colors.onSecondaryContainer, fontSize = 16.sp, fontWeight = FontWeight.Bold))
    }
}

@Composable
private fun WidgetButton(place: Place, button: PhoneWidget.Element.Button) {
    val context = androidx.glance.LocalContext.current
    val device = place.widget.deviceId
    val action = when (val a = button.action) {
        is PhoneWidget.Action.Url -> actionStartActivity(Intent(Intent.ACTION_VIEW, Uri.parse(a.url)))
        PhoneWidget.Action.Prompt, PhoneWidget.Action.RunTask -> device?.let {
            actionStartActivity(
                Intent(context, PhoneWidgetActionActivity::class.java)
                    // Unique per button, so one's PendingIntent never stands in for another's.
                    .setData(Uri.parse("commutator-widget://tap/${place.widget.id}/${place.index}/${place.rowItem ?: -1}"))
                    .putExtra(PhoneWidgetActionActivity.EXTRA_WIDGET, place.widget.id)
                    .putExtra(PhoneWidgetActionActivity.EXTRA_DEVICE, it)
                    .putExtra(PhoneWidgetActionActivity.EXTRA_ELEMENT, place.index)
                    .putExtra(PhoneWidgetActionActivity.EXTRA_ITEM, place.rowItem ?: -1)
                    .putExtra(PhoneWidgetActionActivity.EXTRA_LABEL, button.label),
            )
        }
        null -> null
    }
    val symbol = when (button.action) {
        is PhoneWidget.Action.Url -> "↗ "
        PhoneWidget.Action.Prompt -> "➤ "
        PhoneWidget.Action.RunTask -> "▶ "
        null -> ""
    }
    Box(
        GlanceModifier.fillMaxWidth().height(34.dp).cornerRadius(17.dp).background(GlanceTheme.colors.secondaryContainer)
            .let { if (action != null) it.clickable(action) else it },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            symbol + button.label, maxLines = 1,
            style = TextStyle(
                color = tone(button.tone) ?: GlanceTheme.colors.onSecondaryContainer, fontSize = 14.sp, fontWeight = FontWeight.Medium,
            ),
        )
    }
}

@Composable
private fun tone(tone: String?): GlanceColor? = when (tone) {
    "primary" -> GlanceTheme.colors.onSurface
    "secondary" -> GlanceTheme.colors.onSurfaceVariant
    "accent" -> GlanceTheme.colors.primary
    "success" -> ColorProvider(Color(0xFF34C759), Color(0xFF30D158))
    "warning" -> ColorProvider(Color(0xFFFF9500), Color(0xFFFF9F0A))
    "danger" -> ColorProvider(Color(0xFFFF3B30), Color(0xFFFF453A))
    else -> null
}
