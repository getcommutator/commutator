import AppIntents
import SwiftUI
import WidgetKit

/// A Home Screen widget an agent made (Labs → `set_phone_widget`), as the
/// engine sends it. The app keeps the host's list in the App Group for the
/// widget extension; both draw it with `PhoneWidgetContent`.
struct PhoneWidget: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let elements: [Element]
    let chatId: String?
    /// The engine that keeps it: taps go there.
    let deviceId: String?

    enum Action: Hashable {
        /// Only https: anything else isn't drawn as a link.
        case url(URL)
        /// Sent to the engine, which reads what it does off its own copy.
        case prompt
        case runTask
    }

    struct ListItem: Decodable, Hashable {
        let text: String
        let detail: String?
        let done: Bool?
    }

    enum Element: Decodable, Hashable {
        case text(String, style: String?, tone: String?)
        case gauge(label: String, value: Double, valueText: String?, tone: String?)
        case list([ListItem], toggleable: Bool)
        case row([Element])
        /// `action` nil: one this app doesn't know, or a link that isn't https.
        case button(label: String, action: Action?, tone: String?)
        case counter(label: String, value: Int64, step: Int64, tone: String?)
        /// A type newer than this app: skipped.
        case unknown

        private enum Key: String, CodingKey { case type, text, style, tone, label, value, valueText, items, toggleable, action, step, url }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: Key.self)
            switch try c.decode(String.self, forKey: .type) {
            case "text":
                self = .text(try c.decode(String.self, forKey: .text),
                             style: try c.decodeIfPresent(String.self, forKey: .style),
                             tone: try c.decodeIfPresent(String.self, forKey: .tone))
            case "gauge":
                self = .gauge(label: try c.decode(String.self, forKey: .label),
                              value: try c.decode(Double.self, forKey: .value),
                              valueText: try c.decodeIfPresent(String.self, forKey: .valueText),
                              tone: try c.decodeIfPresent(String.self, forKey: .tone))
            case "list":
                self = .list(try c.decode([ListItem].self, forKey: .items),
                             toggleable: try c.decodeIfPresent(Bool.self, forKey: .toggleable) ?? false)
            case "row": self = .row(try c.decode([Element].self, forKey: .items))
            case "button":
                let a = try c.nestedContainer(keyedBy: Key.self, forKey: .action)
                let link = try a.decodeIfPresent(String.self, forKey: .url) ?? ""
                let action: Action? = switch try a.decode(String.self, forKey: .type) {
                case "url": link.hasPrefix("https://") ? URL(string: link).map(Action.url) : nil
                case "prompt": .prompt
                case "runTask": .runTask
                default: nil
                }
                self = .button(label: try c.decode(String.self, forKey: .label), action: action,
                               tone: try c.decodeIfPresent(String.self, forKey: .tone))
            case "counter":
                self = .counter(label: try c.decode(String.self, forKey: .label),
                                value: try c.decode(Int64.self, forKey: .value),
                                step: try c.decodeIfPresent(Int64.self, forKey: .step) ?? 1,
                                tone: try c.decodeIfPresent(String.self, forKey: .tone))
            default: self = .unknown
            }
        }
    }
}

enum PhoneWidgetStore {
    static let appGroup = "group.dev.freethinkel.commutator"
    /// The extension's widget kind.
    static let kind = "PhoneWidget"

    static var file: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)?
            .appendingPathComponent("phone-widgets.json")
    }

    /// `nil` when `data` isn't a widget list.
    static func decode(_ data: Data) -> [PhoneWidget]? {
        try? JSONDecoder().decode([PhoneWidget].self, from: data)
    }

    /// What the app last saved; none before that.
    static func load() -> [PhoneWidget] {
        guard let file, let data = try? Data(contentsOf: file) else { return [] }
        return decode(data) ?? []
    }
}

// MARK: - While the app is closed

/// The lists the widget fetches itself when a WidgetKit push nudges it
/// (`GET /widgets?key=`): the app saves the server and a random key here,
/// the extension its push token for the app to register.
enum PhoneWidgetRemote {
    private static var defaults: UserDefaults? { UserDefaults(suiteName: PhoneWidgetStore.appGroup) }

    /// WidgetKit's push token (hex), from the extension.
    static var pushToken: String? {
        get { defaults?.string(forKey: "widgetPushToken") }
        set { defaults?.set(newValue, forKey: "widgetPushToken") }
    }

    /// The account's server; nil signed out (nothing is fetched).
    static var server: String? {
        get { defaults?.string(forKey: "widgetServer") }
        set { defaults?.set(newValue, forKey: "widgetServer") }
    }

    /// This phone's secret for `GET /widgets`: it opens nothing else.
    static var key: String {
        if let key = defaults?.string(forKey: "widgetKey") { return key }
        var bytes = [UInt8](repeating: 0, count: 32)
        _ = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        let key = bytes.map { String(format: "%02x", $0) }.joined()
        defaults?.set(key, forKey: "widgetKey")
        return key
    }

    static func forget() {
        defaults?.removeObject(forKey: "widgetServer")
        defaults?.removeObject(forKey: "widgetKey")
    }

    /// Fetch the server's lists into the App Group file, each machine's
    /// replacing what the file had of it (a machine the server hasn't heard
    /// from since it restarted keeps its widgets).
    /// ponytail: skipped while the app wrote the file in the last 90 s: it
    /// streams the host's list live, and the server's may be up to a minute
    /// older (the engine sends at most once a minute).
    static func refresh() async {
        guard let server, let file = PhoneWidgetStore.file,
              let base = URL(string: server.trimmingCharacters(in: CharacterSet(charactersIn: "/")) + "/widgets")
        else { return }
        if let written = (try? file.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate,
           written.timeIntervalSinceNow > -90 { return }
        var url = URLComponents(url: base, resolvingAgainstBaseURL: false)
        url?.queryItems = [URLQueryItem(name: "key", value: key)]
        guard let url = url?.url else { return }
        var request = URLRequest(url: url, timeoutInterval: 8)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        guard let (data, response) = try? await URLSession.shared.data(for: request),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let lists = try? JSONSerialization.jsonObject(with: data) as? [String: [Any]]
        else { return }
        if let merged = merge(local: try? Data(contentsOf: file), lists: lists) {
            try? merged.write(to: file, options: .atomic)
        }
    }

    /// The file's widgets of machines `lists` doesn't name, then `lists`'.
    static func merge(local: Data?, lists: [String: [Any]]) -> Data? {
        let kept = (local.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [[String: Any]] } ?? [])
            .filter { ($0["deviceId"] as? String).map { lists[$0] == nil } ?? true }
        let all: [Any] = kept + lists.keys.sorted().flatMap { lists[$0] ?? [] }
        return try? JSONSerialization.data(withJSONObject: all)
    }
}

// MARK: - Taps the engine hasn't seen

/// One widget's checks and counts since the app last sent them: absolute
/// values, each with the item text or counter label it was made on, so it
/// applies (here and on the engine) only while that still matches.
struct PhoneWidgetEdits: Codable, Hashable {
    struct Item: Codable, Hashable { var text: String; var done: Bool }
    struct Counter: Codable, Hashable { var label: String; var value: Int64 }

    /// Bumped on every tap, so the app keeps one tapped again while it sent.
    var rev = 0
    /// Keyed `element.item`.
    var items: [String: Item] = [:]
    /// Keyed by element.
    var counters: [String: Counter] = [:]

    func done(element: Int, item: Int, text: String) -> Bool? {
        items["\(element).\(item)"].flatMap { $0.text == text ? $0.done : nil }
    }

    func value(element: Int, label: String) -> Int64? {
        counters[String(element)].flatMap { $0.label == label ? $0.value : nil }
    }

    /// `ApplyPhoneWidgetEdits`' params for widget `id`.
    func request(id: String) -> String {
        let items = items.compactMap { key, item -> [String: Any]? in
            let at = key.split(separator: ".").compactMap { Int($0) }
            guard at.count == 2 else { return nil }
            return ["element": at[0], "item": at[1], "text": item.text, "done": item.done]
        }
        let counters = counters.compactMap { key, counter -> [String: Any]? in
            Int(key).map { ["element": $0, "label": counter.label, "value": counter.value] }
        }
        let data = try? JSONSerialization.data(withJSONObject: ["id": id, "items": items, "counters": counters])
        return data.map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }
}

/// A prompt or task button tapped, for the app to send.
struct PhoneWidgetTap: Codable, Hashable {
    var id: String
    var deviceId: String
    var element: Int
    var item: Int?
    var label: String
    var at: Date

    /// `TapPhoneWidget`'s params.
    var request: String {
        var params: [String: Any] = ["id": id, "element": element, "label": label]
        params["item"] = item
        let data = try? JSONSerialization.data(withJSONObject: params)
        return data.map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }
}

/// Taps waiting for the app, in the App Group: the extension writes them,
/// the app sends them when it syncs. ponytail: read-modify-write without a
/// lock across processes; a tap landing mid-send is kept by `rev`, a race
/// on the very same write loses one tap.
enum PhoneWidgetPending {
    private static let editsKey = "phoneWidgetEdits"
    private static let tapsKey = "phoneWidgetTaps"
    private static var defaults: UserDefaults? { UserDefaults(suiteName: PhoneWidgetStore.appGroup) }

    static func allEdits() -> [String: PhoneWidgetEdits] {
        guard let data = defaults?.data(forKey: editsKey) else { return [:] }
        return (try? JSONDecoder().decode([String: PhoneWidgetEdits].self, from: data)) ?? [:]
    }

    static func edits(_ id: String) -> PhoneWidgetEdits? { allEdits()[id] }

    static func update(_ id: String, _ change: (inout PhoneWidgetEdits) -> Void) {
        var all = allEdits()
        var edits = all[id] ?? PhoneWidgetEdits()
        edits.rev += 1
        change(&edits)
        all[id] = edits
        save(all)
    }

    /// Sent (or its widget gone): dropped unless tapped again since `rev`.
    static func remove(_ id: String, ifRev rev: Int?) {
        var all = allEdits()
        guard let edits = all[id], rev == nil || edits.rev == rev else { return }
        all[id] = nil
        save(all)
    }

    private static func save(_ all: [String: PhoneWidgetEdits]) {
        defaults?.set(try? JSONEncoder().encode(all), forKey: editsKey)
    }

    static func addTap(_ tap: PhoneWidgetTap) {
        let taps = takeTaps() + [tap]
        defaults?.set(try? JSONEncoder().encode(taps), forKey: tapsKey)
    }

    static func takeTaps() -> [PhoneWidgetTap] {
        guard let data = defaults?.data(forKey: tapsKey) else { return [] }
        defaults?.removeObject(forKey: tapsKey)
        return (try? JSONDecoder().decode([PhoneWidgetTap].self, from: data)) ?? []
    }
}

// MARK: - Intents

/// Runs in the widget extension: checks an item on or off at once; the app
/// sends it when it next syncs.
struct TogglePhoneWidgetItemIntent: AppIntent {
    static let title: LocalizedStringResource = "Check Off Widget Item"
    static let isDiscoverable = false

    @Parameter(title: "Widget") var widget: String
    @Parameter(title: "Element") var element: Int
    @Parameter(title: "Item") var item: Int
    @Parameter(title: "Text") var text: String
    @Parameter(title: "Done") var done: Bool

    init() {}

    init(widget: String, element: Int, item: Int, text: String, done: Bool) {
        self.widget = widget
        self.element = element
        self.item = item
        self.text = text
        self.done = done
    }

    func perform() async throws -> some IntentResult {
        PhoneWidgetPending.update(widget) {
            // A second tap before the widget redraws carries the same value: flip the pending one.
            let pending = $0.done(element: element, item: item, text: text)
            $0.items["\(element).\(item)"] = .init(text: text, done: pending.map { !$0 } ?? done)
        }
        WidgetCenter.shared.reloadTimelines(ofKind: PhoneWidgetStore.kind)
        return .result()
    }
}

/// Runs in the widget extension: steps a counter from its latest value, so
/// quick taps add up.
struct StepPhoneWidgetCounterIntent: AppIntent {
    static let title: LocalizedStringResource = "Step Widget Counter"
    static let isDiscoverable = false

    @Parameter(title: "Widget") var widget: String
    @Parameter(title: "Element") var element: Int
    @Parameter(title: "Label") var label: String
    @Parameter(title: "Value") var base: Int
    @Parameter(title: "Change") var delta: Int

    init() {}

    init(widget: String, element: Int, label: String, base: Int64, delta: Int64) {
        self.widget = widget
        self.element = element
        self.label = label
        self.base = Int(base)
        self.delta = Int(delta)
    }

    func perform() async throws -> some IntentResult {
        let limit: Int64 = 1_000_000_000_000_000  // the engine's bound
        PhoneWidgetPending.update(widget) {
            let current = $0.value(element: element, label: label) ?? Int64(base)
            $0.counters[String(element)] = .init(label: label, value: max(-limit, min(limit, current + Int64(delta))))
        }
        WidgetCenter.shared.reloadTimelines(ofKind: PhoneWidgetStore.kind)
        return .result()
    }
}

/// A prompt or task button: opens the app, which sends the tap to the
/// widget's engine (never a `commutator://` link, which any page can open).
/// The engine reads what the button does off the widget it keeps.
struct PhoneWidgetButtonIntent: AppIntent {
    static let title: LocalizedStringResource = "Tap Widget Button"
    static let isDiscoverable = false
    static let openAppWhenRun = true

    /// Posted in the app's process when a tap is waiting.
    static let tapped = Notification.Name("PhoneWidgetButtonIntent.tapped")

    @Parameter(title: "Widget") var widget: String
    @Parameter(title: "Device") var deviceId: String
    @Parameter(title: "Element") var element: Int
    @Parameter(title: "Item") var item: Int?
    @Parameter(title: "Label") var label: String

    init() {}

    init(widget: String, deviceId: String, element: Int, item: Int?, label: String) {
        self.widget = widget
        self.deviceId = deviceId
        self.element = element
        self.item = item
        self.label = label
    }

    func perform() async throws -> some IntentResult {
        PhoneWidgetPending.addTap(PhoneWidgetTap(id: widget, deviceId: deviceId, element: element, item: item, label: label, at: .now))
        await MainActor.run { NotificationCenter.default.post(name: Self.tapped, object: nil) }
        return .result()
    }
}

// MARK: - Drawing

/// A widget's content, top to bottom. `small` is the systemSmall family.
/// `interactive` (the Home Screen widget) makes its buttons, checks and
/// counters tappable; `edits` are taps not yet on the engine.
struct PhoneWidgetContent: View {
    let widget: PhoneWidget
    var small = false
    var interactive = false
    var edits: PhoneWidgetEdits?

    // Taller than the widget: the title stays, the bottom is cut off (a
    // plain frame would grow and centre it, cutting the title).
    // ponytail: cuts mid-element; drop whole elements if that reads badly.
    var body: some View {
        Color.clear
            .overlay(alignment: .topLeading) {
                VStack(alignment: .leading, spacing: small ? 4 : 6) {
                    Text(widget.title)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    ForEach(Array(widget.elements.enumerated()), id: \.offset) { index, element in
                        view(element, at: index, item: nil)
                    }
                }
            }
            .clipped()
    }

    @ViewBuilder
    private func viewBody(_ element: PhoneWidget.Element, at index: Int, item rowItem: Int?) -> some View {
        switch element {
        case let .text(text, style, tone):
            Text(text)
                .font(font(style))
                .foregroundStyle(color(tone, fallback: style == "caption" ? .secondary : .primary))
                .lineLimit(style == "body" || style == nil ? 3 : 1)
                .minimumScaleFactor(style == "metric" ? 0.6 : 1)
        case let .gauge(label, value, valueText, tone):
            gauge(label, value, valueText, tone)
        case let .list(items, toggleable):
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Array(items.enumerated()), id: \.offset) { i, item in
                    let done = edits?.done(element: index, item: i, text: item.text) ?? item.done
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let done {
                            let mark = Image(systemName: done ? "checkmark.circle.fill" : "circle")
                                .font(.caption)
                                .foregroundStyle(done ? Color.accentColor : .secondary)
                            if interactive, toggleable, rowItem == nil {
                                Button(intent: TogglePhoneWidgetItemIntent(widget: widget.id, element: index, item: i, text: item.text, done: !done)) {
                                    mark
                                }
                                .buttonStyle(.plain)
                            } else {
                                mark
                            }
                        }
                        Text(item.text)
                            .font(.subheadline)
                            .strikethrough(done == true)
                            .foregroundStyle(done == true ? .secondary : .primary)
                            .lineLimit(1)
                        if let detail = item.detail, !small {
                            Spacer(minLength: 4)
                            Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                }
            }
        case let .row(items):
            HStack(alignment: .top, spacing: small ? 8 : 12) {
                ForEach(Array(items.enumerated()), id: \.offset) { i, item in
                    view(item, at: index, item: i).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        case let .button(label, action, tone):
            button(label, action, tone, at: index, item: rowItem)
        case let .counter(label, value, step, tone):
            counter(label, edits?.value(element: index, label: label) ?? value, step, tone, at: index)
        case .unknown:
            EmptyView()
        }
    }

    // A recursive @ViewBuilder needs a concrete type for the row's items.
    private func view(_ element: PhoneWidget.Element, at index: Int, item: Int?) -> AnyView {
        AnyView(viewBody(element, at: index, item: item))
    }

    @ViewBuilder
    private func button(_ label: String, _ action: PhoneWidget.Action?, _ tone: String?, at index: Int, item: Int?) -> some View {
        let face = HStack(spacing: 4) {
            if let symbol = action.map(Self.symbol) { Image(systemName: symbol).imageScale(.small) }
            Text(label).lineLimit(1)
        }
        .font(.subheadline.weight(.semibold))
        .foregroundStyle(color(tone, fallback: .accentColor))
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .frame(maxWidth: .infinity)
        .background(color(tone, fallback: .accentColor).opacity(0.15), in: Capsule())
        switch (interactive, action) {
        case let (true, .url(url)):
            Link(destination: url) { face }
        case (true, .prompt), (true, .runTask):
            if let device = widget.deviceId {
                Button(intent: PhoneWidgetButtonIntent(widget: widget.id, deviceId: device, element: index, item: item, label: label)) { face }
                    .buttonStyle(.plain)
            } else {
                face.opacity(0.5)
            }
        case (true, nil):
            face.opacity(0.5)
        case (false, _):
            face
        }
    }

    private static func symbol(_ action: PhoneWidget.Action) -> String {
        switch action {
        case .url: "arrow.up.right"
        case .prompt: "paperplane"
        case .runTask: "play"
        }
    }

    private func counter(_ label: String, _ value: Int64, _ step: Int64, _ tone: String?, at index: Int) -> some View {
        HStack(spacing: 8) {
            Text(label).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 4)
            stepper("minus", label, value, -step, at: index)
            Text("\(value)")
                .font(.headline.monospacedDigit())
                .foregroundStyle(color(tone, fallback: .primary))
                .lineLimit(1)
                .minimumScaleFactor(0.6)
            stepper("plus", label, value, step, at: index)
        }
    }

    @ViewBuilder
    private func stepper(_ symbol: String, _ label: String, _ value: Int64, _ delta: Int64, at index: Int) -> some View {
        let face = Image(systemName: symbol)
            .font(.caption.weight(.bold))
            .frame(width: 26, height: 26)
            .background(Color.secondary.opacity(0.15), in: Circle())
        if interactive {
            Button(intent: StepPhoneWidgetCounterIntent(widget: widget.id, element: index, label: label, base: value, delta: delta)) { face }
                .buttonStyle(.plain)
        } else {
            face
        }
    }

    private func gauge(_ label: String, _ value: Double, _ valueText: String?, _ tone: String?) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(label).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 4)
                Text(valueText ?? "\(Int((value * 100).rounded()))%")
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .lineLimit(1)
            }
            ProgressView(value: min(max(value, 0), 1))
                .tint(color(tone, fallback: .accentColor))
        }
    }

    private func font(_ style: String?) -> Font {
        switch style {
        case "title": .headline
        case "caption": .caption
        case "metric": .system(size: small ? 28 : 34, weight: .semibold, design: .rounded).monospacedDigit()
        default: .subheadline
        }
    }

    private func color(_ tone: String?, fallback: Color) -> Color {
        switch tone {
        case "primary": .primary
        case "secondary": .secondary
        case "accent": .accentColor
        case "success": .green
        case "warning": .orange
        case "danger": .red
        default: fallback
        }
    }
}
