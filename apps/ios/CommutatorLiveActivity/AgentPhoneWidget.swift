import AppIntents
import SwiftUI
import WidgetKit

/// The Home Screen widget agents make (Labs → `set_phone_widget`): the
/// person picks one by title; the app saves the list and reloads it.

struct PhoneWidgetEntity: AppEntity {
    let id: String
    let title: String

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Widget"
    static let defaultQuery = PhoneWidgetQuery()

    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)") }
}

struct PhoneWidgetQuery: EntityQuery {
    func entities(for identifiers: [String]) async throws -> [PhoneWidgetEntity] {
        let widgets = PhoneWidgetStore.load()
        return identifiers.compactMap { id in
            widgets.first { $0.id == id }.map { PhoneWidgetEntity(id: $0.id, title: $0.title) }
        }
    }

    func suggestedEntities() async throws -> [PhoneWidgetEntity] {
        PhoneWidgetStore.load().map { PhoneWidgetEntity(id: $0.id, title: $0.title) }
    }
}

struct PhoneWidgetIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Agent Widget"
    static let description = IntentDescription("Choose a widget an agent made in Commutator.")

    @Parameter(title: "Widget")
    var widget: PhoneWidgetEntity?
}

struct PhoneWidgetEntry: TimelineEntry {
    enum Content {
        /// With the taps the app hasn't sent yet.
        case widget(PhoneWidget, PhoneWidgetEdits?)
        /// The picked one is gone from the host's list.
        case deleted
        /// Nothing made yet.
        case empty
    }

    let date: Date
    let content: Content
}

struct PhoneWidgetProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> PhoneWidgetEntry {
        PhoneWidgetEntry(date: .now, content: .empty)
    }

    func snapshot(for configuration: PhoneWidgetIntent, in context: Context) async -> PhoneWidgetEntry {
        entry(for: configuration)
    }

    func timeline(for configuration: PhoneWidgetIntent, in context: Context) async -> Timeline<PhoneWidgetEntry> {
        // The app reloads this kind when the list changes; with the app
        // closed, a WidgetKit push does, and the lists come from the server.
        await PhoneWidgetRemote.refresh()
        return Timeline(entries: [entry(for: configuration)], policy: .never)
    }

    private func entry(for configuration: PhoneWidgetIntent) -> PhoneWidgetEntry {
        let widgets = PhoneWidgetStore.load()
        let content: PhoneWidgetEntry.Content
        if let picked = configuration.widget {
            content = widgets.first { $0.id == picked.id }.map { .widget($0, PhoneWidgetPending.edits($0.id)) } ?? .deleted
        } else {
            content = widgets.first.map { .widget($0, PhoneWidgetPending.edits($0.id)) } ?? .empty
        }
        return PhoneWidgetEntry(date: .now, content: content)
    }
}

struct AgentPhoneWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: PhoneWidgetStore.kind, intent: PhoneWidgetIntent.self, provider: PhoneWidgetProvider()) { entry in
            PhoneWidgetEntryView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Agent Widget")
        .description("A widget an agent made for you in Commutator.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
        .pushHandler(PhoneWidgetPushHandler.self)
    }
}

/// WidgetKit's push token, for the app to register with the server.
struct PhoneWidgetPushHandler: WidgetPushHandler {
    func pushTokenDidChange(_ pushInfo: WidgetPushInfo, widgets: [WidgetInfo]) {
        PhoneWidgetRemote.pushToken = pushInfo.token.map { String(format: "%02x", $0) }.joined()
    }
}

private struct PhoneWidgetEntryView: View {
    let entry: PhoneWidgetEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch entry.content {
        case let .widget(widget, edits):
            PhoneWidgetContent(widget: widget, small: family == .systemSmall, interactive: true, edits: edits)
                .widgetURL(widget.chatId.flatMap { URL(string: "commutator://chat/\($0)") })
        case .deleted:
            message("This widget was deleted.")
        case .empty:
            message("Ask an agent in Commutator to make a widget.")
        }
    }

    private func message(_ text: String) -> some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
