import SwiftUI

/// A Home Screen widget an agent made (Labs → `set_phone_widget`), as the
/// engine sends it. The app keeps the host's list in the App Group for the
/// widget extension; both draw it with `PhoneWidgetContent`.
struct PhoneWidget: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let elements: [Element]
    let chatId: String?

    struct ListItem: Decodable, Hashable {
        let text: String
        let detail: String?
        let done: Bool?
    }

    enum Element: Decodable, Hashable {
        case text(String, style: String?, tone: String?)
        case gauge(label: String, value: Double, valueText: String?, tone: String?)
        case list([ListItem])
        case row([Element])
        /// A type newer than this app: skipped.
        case unknown

        private enum Key: String, CodingKey { case type, text, style, tone, label, value, valueText, items }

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
            case "list": self = .list(try c.decode([ListItem].self, forKey: .items))
            case "row": self = .row(try c.decode([Element].self, forKey: .items))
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

/// A widget's content, top to bottom. `small` is the systemSmall family.
struct PhoneWidgetContent: View {
    let widget: PhoneWidget
    var small = false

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
                    ForEach(Array(widget.elements.enumerated()), id: \.offset) { _, element in
                        view(element)
                    }
                }
            }
            .clipped()
    }

    @ViewBuilder
    private func viewBody(_ element: PhoneWidget.Element) -> some View {
        switch element {
        case let .text(text, style, tone):
            Text(text)
                .font(font(style))
                .foregroundStyle(color(tone, fallback: style == "caption" ? .secondary : .primary))
                .lineLimit(style == "body" || style == nil ? 3 : 1)
                .minimumScaleFactor(style == "metric" ? 0.6 : 1)
        case let .gauge(label, value, valueText, tone):
            gauge(label, value, valueText, tone)
        case let .list(items):
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let done = item.done {
                            Image(systemName: done ? "checkmark.circle.fill" : "circle")
                                .font(.caption)
                                .foregroundStyle(done ? Color.accentColor : .secondary)
                        }
                        Text(item.text)
                            .font(.subheadline)
                            .strikethrough(item.done == true)
                            .foregroundStyle(item.done == true ? .secondary : .primary)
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
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    view(item).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        case .unknown:
            EmptyView()
        }
    }

    // A recursive @ViewBuilder needs a concrete type for the row's items.
    private func view(_ element: PhoneWidget.Element) -> AnyView {
        AnyView(viewBody(element))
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
