import UIKit

/// The device picker under the Sessions title: a pull-down of the devices
/// holding a project or running a chat, each checked on or off (the menu
/// stays open for several). Chats keeps the chats of the devices on;
/// Projects gives each a card when several are. The last one on can't be
/// switched off.
final class DeviceSwitcher: UIView {
    private let app: AppModel
    private let button = UIButton(configuration: .plain())

    init(app: AppModel) {
        self.app = app
        super.init(frame: .zero)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.showsMenuAsPrimaryAction = true
        button.contentHorizontalAlignment = .leading
        button.accessibilityIdentifier = "sessions-devices"
        addSubview(button)
        NSLayoutConstraint.activate([
            button.topAnchor.constraint(equalTo: topAnchor),
            button.bottomAnchor.constraint(equalTo: bottomAnchor),
            button.leadingAnchor.constraint(equalTo: leadingAnchor),
            button.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor),
        ])
        button.menu = UIMenu(title: "Devices", children: [
            UIDeferredMenuElement.uncached { [weak self] done in done(self?.actions() ?? []) },
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Redraw for the current devices; false when there's nothing to pick
    /// (fewer than two devices).
    @discardableResult
    func reload() -> Bool {
        let hosts = app.switcherHosts
        guard hosts.count >= 2 else { return false }
        let on = app.shownDevices
        var c = UIButton.Configuration.plain()
        c.title = on.count == 1 ? on[0].name : on.count == hosts.count ? "All devices" : "\(on.count) devices"
        c.image = UIImage(systemName: "chevron.down", withConfiguration: UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold))
        c.imagePlacement = .trailing
        c.imagePadding = 4
        c.contentInsets = NSDirectionalEdgeInsets(top: 2, leading: 0, bottom: 2, trailing: 0)
        c.baseForegroundColor = Palette.secondary
        button.configuration = c
        return true
    }

    private func actions() -> [UIMenuElement] {
        let on = Set(app.shownDevices.map(\.id))
        return app.switcherHosts.map { host in
            UIAction(
                title: host.name,
                subtitle: host.online ? nil : "Offline",
                image: UIImage(systemName: Self.symbol(host.platform)),
                attributes: .keepsMenuPresented,
                state: on.contains(host.id) ? .on : .off,
            ) { [weak self] action in
                guard let self else { return }
                self.app.toggleDevice(host.id)
                // The open menu redraws this row (the last one on stays checked).
                action.state = self.app.shownDevices.contains { $0.id == host.id } ? .on : .off
                self.reload()
            }
        }
    }

    /// A device's kind, as the desktop draws it.
    static func symbol(_ platform: String) -> String {
        switch platform {
        case "macos", "darwin": "laptopcomputer"
        case "ios", "android": "iphone"
        default: "desktopcomputer"
        }
    }
}
