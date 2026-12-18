import SwiftUI
import UIKit
import WidgetKit

/// Agent-made Home Screen widgets (Labs): the host's list, saved to the App
/// Group for the widget extension and kept here for the chat's cards.
/// Main thread only, as `AppModel`.
final class PhoneWidgets {
    static let shared = PhoneWidgets()
    static let didChange = Notification.Name("PhoneWidgets.didChange")

    /// The saved list until the host answers, so cards show offline.
    private(set) var byId: [String: PhoneWidget] = Dictionary(
        PhoneWidgetStore.load().map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
    private var saved: Data?

    /// The core's `phoneWidgetsJson()`: save it and redraw what shows it.
    /// ponytail: replaced whole, so a machine's widgets leave the Home Screen
    /// when the host forgets it (its engine restarted while that one was
    /// offline). Keep the last list per device if that bites.
    func update(json: String) {
        let data = Data(json.utf8)
        guard data != saved, let widgets = PhoneWidgetStore.decode(data) else { return }
        saved = data
        if let file = PhoneWidgetStore.file { try? data.write(to: file, options: .atomic) }
        byId = Dictionary(widgets.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        WidgetCenter.shared.reloadTimelines(ofKind: PhoneWidgetStore.kind)
        NotificationCenter.default.post(name: Self.didChange, object: nil)
    }

    private var flushing = false
    private var flushAgain = false

    /// Sends the widget's taps to their engines: checks and counts (absolute
    /// values, so a resend is harmless) and button taps, then opens the chat
    /// a prompt went to. What fails stays for the next sync.
    func flush(client: CoreClient, openChat: @escaping @MainActor (String) -> Void) {
        guard !flushing else { flushAgain = true; return }
        flushing = true
        let widgets = byId
        Task { @MainActor in
            defer {
                flushing = false
                if flushAgain { flushAgain = false; flush(client: client, openChat: openChat) }
            }
            var sent = false
            for (id, edits) in PhoneWidgetPending.allEdits() {
                guard let widget = widgets[id], let device = widget.deviceId else {
                    // Deleted on the host (its list has loaded): nothing to send to.
                    if !widgets.isEmpty { PhoneWidgetPending.remove(id, ifRev: nil); sent = true }
                    continue
                }
                guard (try? await client.applyPhoneWidgetEdits(deviceId: device, editsJson: edits.request(id: id))) != nil else { continue }
                PhoneWidgetPending.remove(id, ifRev: edits.rev)
                sent = true
            }
            // The host's new list comes on the watch; until then the widget
            // draws from it without the sent taps.
            if sent { WidgetCenter.shared.reloadTimelines(ofKind: PhoneWidgetStore.kind) }
            var failed: [PhoneWidgetTap] = []
            for tap in PhoneWidgetPending.takeTaps() {
                // ponytail: a tap the app couldn't send for an hour is dropped,
                // so a prompt doesn't land long after the person moved on.
                guard tap.at.timeIntervalSinceNow > -3600 else { continue }
                do {
                    if let chat = try await client.tapPhoneWidget(deviceId: tap.deviceId, tapJson: tap.request) {
                        openChat(chat)
                    }
                } catch let error as CoreError where Self.retryable(error) {
                    failed.append(tap)
                } catch {
                    // The button changed or its widget went: nothing to retry.
                }
            }
            failed.forEach(PhoneWidgetPending.addTap)
        }
    }

    /// The engine wasn't reached: the tap may still go through later.
    private static func retryable(_ error: CoreError) -> Bool {
        switch error {
        case .HostUnavailable, .Network, .Closed: true
        default: false
        }
    }

    /// iOS lets no app place a widget: say how.
    @MainActor
    static func explainAdding(_ title: String, from vc: UIViewController) {
        let alert = UIAlertController(
            title: "Add to Home Screen",
            message: "Touch and hold an empty spot on your Home Screen, tap Edit, then Add Widget. Find Commutator and add Agent Widget. Then touch and hold it, tap Edit Widget, and choose “\(title)”.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .cancel))
        vc.present(alert, animated: true)
    }
}

/// A phone widget's card in the chat: its preview, as a medium widget, and
/// Add to Home Screen.
final class PhoneWidgetCardView: UIView {
    private let widgetId: String
    private let title: String
    private let host: UIHostingController<Card>
    private var observer: NSObjectProtocol?

    init(widgetId: String, title: String) {
        self.widgetId = widgetId
        self.title = title
        host = UIHostingController(rootView: Card(widget: nil, title: title, add: {}))
        super.init(frame: .zero)
        host.view.backgroundColor = .clear
        addSubview(host.view)
        accessibilityIdentifier = "phone-widget-card"
        refresh()
        observer = NotificationCenter.default.addObserver(forName: PhoneWidgets.didChange, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }  // queue: .main
        }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    deinit { observer.map(NotificationCenter.default.removeObserver) }

    override func layoutSubviews() {
        super.layoutSubviews()
        host.view.frame = bounds
    }

    private func refresh() {
        let title = title
        host.rootView = Card(widget: PhoneWidgets.shared.byId[widgetId], title: title) { [weak self] in
            guard let vc = self?.findViewController() else { return }
            PhoneWidgets.explainAdding(PhoneWidgets.shared.byId[self?.widgetId ?? ""]?.title ?? title, from: vc)
        }
    }

    struct Card: View {
        let widget: PhoneWidget?
        let title: String
        let add: () -> Void

        var body: some View {
            VStack(alignment: .leading, spacing: 10) {
                Group {
                    if let widget {
                        PhoneWidgetContent(widget: widget)
                    } else {
                        Text("“\(title)” isn’t on your host’s list anymore.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
                .padding(16)
                .frame(maxWidth: 360, minHeight: 170, maxHeight: 170)
                .background(RoundedRectangle(cornerRadius: 22, style: .continuous).fill(Color(.secondarySystemBackground)))
                Button(action: add) {
                    Label("Add to Home Screen", systemImage: "plus.square.on.square")
                        .font(.subheadline.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .disabled(widget == nil)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}
