import UIKit
import UserNotifications

/// Settings & utilities: account, devices, appearance, chat, notifications, activity.
final class MoreViewController: SettingsListController {
    private let app: AppModel

    init(app: AppModel) {
        self.app = app
        super.init(nibName: nil, bundle: nil)
        title = "Settings"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        themeObserver = NotificationCenter.default.addObserver(forName: ThemeStore.didChange, object: nil, queue: .main) { [weak self] _ in self?.reload() }
        mathObserver = NotificationCenter.default.addObserver(forName: MathSettings.didChange, object: nil, queue: .main) { [weak self] _ in self?.reload() }
        appToken = app.observe { [weak self] in self?.reload() }
        // Back from iOS Settings (notifications may have been allowed there).
        foregroundObserver = NotificationCenter.default.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
            self?.refreshNotificationStatus()
        }
    }

    private var foregroundObserver: NSObjectProtocol?

    /// The account's machines (devices running an engine), online first.
    private var devices: [ServerDevice] = []

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        refreshNotificationStatus()
        // ponytail: fetched on each appearance, not live; a device going on/offline shows on the next visit
        guard !app.isDemo else { return }
        Task { @MainActor in
            guard let all = try? await app.machines() else { return }
            devices = all.filter(\.isMachine).sorted { ($0.online ? 0 : 1, $0.name) < ($1.online ? 0 : 1, $1.name) }
            reload()
        }
        loadUsage()
    }

    // MARK: Usage

    /// The connected machine's active agent logins that report plan usage.
    private var usage: [DeviceAccountInfo] = []

    /// Last known usage first (no network), then a fresh probe.
    private func loadUsage() {
        Task { @MainActor in
            for force in [false, true] {
                guard let all = await UsageViewController.load(app, force: force) else { return }
                usage = all
                reload()
            }
        }
    }

    /// One row opening the Usage page: each provider's fullest window of its
    /// active login, in the page's switcher order, on one line.
    private var usageRow: Row {
        var worst: [(harness: String, fraction: Float)] = []
        for a in usage where a.active {
            guard let f = a.usage.map(\.usedFraction).max() else { continue }
            if let ix = worst.firstIndex(where: { $0.harness == a.harness }) {
                worst[ix].fraction = max(worst[ix].fraction, f)
            } else {
                worst.append((a.harness, f))
            }
        }
        let summary = worst.map { w in
            let name = HarnessNames.label(w.harness)
            return "\(name == "Claude Code" ? "Claude" : name) \(Int((w.fraction * 100).rounded()))%"
        }
        let top = worst.map(\.fraction).max()
        return Row(id: "usage", title: "Usage", subtitle: summary.isEmpty ? nil : summary.joined(separator: " · "), symbol: "gauge.with.dots.needle.50percent", tint: top.map(UsageViewController.color) ?? Palette.secondary, singleLine: true)
    }

    // MARK: Notifications

    private var notificationStatus: UNAuthorizationStatus = .notDetermined

    private func refreshNotificationStatus() {
        Task { @MainActor in
            let status = await PushNotifications.shared.authorizationStatus()
            guard status != self.notificationStatus else { return }
            self.notificationStatus = status
            self.reload()
        }
    }

    /// On when this phone wants them and iOS allows them.
    private var notificationsOn: Bool {
        PushNotifications.shared.enabled && (notificationStatus == .authorized || notificationStatus == .provisional || notificationStatus == .ephemeral)
    }

    /// The Notifications row's summary.
    private var notificationSummary: String {
        if notificationStatus == .denied { return "Off in iOS Settings" }
        return notificationsOn ? "On" : "Off"
    }

    private var themeObserver: NSObjectProtocol?
    private var mathObserver: NSObjectProtocol?
    private var appToken: AnyObject?

    override func sections() -> [(title: String, rows: [Row])] {
        var out: [(title: String, rows: [Row])] = [
            ("Account", [Row(id: "account", title: app.accountName, subtitle: app.accountDetail, symbol: "person.crop.circle", accessory: .none)]),
        ]
        // The account's machines, on a page of their own.
        if !devices.isEmpty {
            let online = devices.filter(\.online).count
            out[0].rows.append(Row(id: "devices", title: "Devices", subtitle: "\(devices.count) · \(online) online", symbol: "desktopcomputer"))
        }
        if !usage.isEmpty { out.append(("Agents", [usageRow])) }
        var display = [
            Row(id: "appearance", title: "Appearance", subtitle: AppearanceViewController.summary(traits: traitCollection), symbol: "paintpalette"),
            Row(id: "chat", title: "Chat", subtitle: ChatSettingsViewController.summary, symbol: "text.bubble"),
        ]
        if !app.isDemo { display.append(Row(id: "notifications", title: "Notifications", subtitle: notificationSummary, symbol: "bell")) }
        out.append(("Display", display))
        out.append(("Activity", AppModel.SessionsView.allCases.map { view in
            Row(id: "view:" + view.rawValue, title: view.title, symbol: view.symbol, accessory: .check(app.sessionsView == view))
        }))
        var leave = [Row(id: "signout", title: "Sign Out", symbol: "rectangle.portrait.and.arrow.right", accessory: .none, destructive: true)]
        if !app.isDemo && app.account != nil {
            leave.append(Row(id: "delete-account", title: "Delete Account…", symbol: "person.crop.circle.badge.xmark", accessory: .none, destructive: true))
        }
        out.append((" ", leave))
        return out
    }

    override func didSelect(_ row: Row, at path: IndexPath) {
        switch row.id {
        case "devices":
            navigationController?.pushViewController(DevicesViewController(app: app, devices: devices), animated: true)
        case "usage":
            navigationController?.pushViewController(UsageViewController(app: app, accounts: usage), animated: true)
        case "appearance":
            navigationController?.pushViewController(AppearanceViewController(), animated: true)
        case "chat":
            navigationController?.pushViewController(ChatSettingsViewController(), animated: true)
        case "notifications":
            navigationController?.pushViewController(NotificationsViewController(app: app), animated: true)
        case let id where id.hasPrefix("view:"):
            AppModel.SessionsView(rawValue: String(id.dropFirst(5))).map { app.sessionsView = $0 }
        case "signout":
            let alert = UIAlertController(title: "Sign out?", message: "Local drafts stay on this device.", preferredStyle: .actionSheet)
            alert.addAction(UIAlertAction(title: "Sign Out", style: .destructive) { [weak self] _ in self?.app.signOut() })
            alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
            alert.popoverPresentationController?.sourceView = collectionView.cellForItem(at: path)
            present(alert, animated: true)
        case "delete-account":
            let alert = UIAlertController(
                title: "Delete your account?",
                message: "This permanently deletes your Commutator account and signs out every device, phones and machines alike. It can't be undone.\n\nThe agents' chats and code on your machines aren't touched.",
                preferredStyle: .alert
            )
            alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
            alert.addAction(UIAlertAction(title: "Delete Account", style: .destructive) { [weak self] _ in self?.deleteAccount() })
            present(alert, animated: true)
        default:
            break
        }
    }

    /// Signed out on success (the scene shows the sign-in page); still signed
    /// in, with the server's reason, on failure.
    private func deleteAccount() {
        view.isUserInteractionEnabled = false
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                try await self.app.deleteAccount()
            } catch {
                self.view.isUserInteractionEnabled = true
                let alert = UIAlertController(title: "Couldn't delete your account", message: PullRequestViewController.message(error), preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                self.present(alert, animated: true)
            }
        }
    }
}
