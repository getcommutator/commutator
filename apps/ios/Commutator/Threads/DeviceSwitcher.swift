import UIKit

/// The device switcher beside the Sessions title: a pull-down of the devices
/// holding a project or running a chat, each checked on or off (the menu
/// stays open for several). One on filters Chats and Projects to it; more
/// group them by device. The last one on can't be switched off.
enum DeviceSwitcher {
    /// The bar button, or nil when there's nothing to switch (fewer than two devices).
    static func item(app: AppModel, current: UIBarButtonItem?) -> UIBarButtonItem? {
        let hosts = app.switcherHosts
        guard hosts.count >= 2 else { return nil }
        let on = app.shownDevices
        let title = on.count == 1 ? on[0].name : on.count == hosts.count ? "All devices" : "\(on.count) devices"
        // The choice as words: a bar item with an image shows only the image.
        let item = current ?? UIBarButtonItem()
        item.title = title
        item.accessibilityIdentifier = "sessions-devices"
        item.accessibilityLabel = "Devices: \(title)"
        item.menu = UIMenu(title: "Devices", children: [
            UIDeferredMenuElement.uncached { [weak app] done in
                guard let app else { return done([]) }
                let on = Set(app.shownDevices.map(\.id))
                done(app.switcherHosts.map { host in
                    let action = UIAction(
                        title: host.name,
                        subtitle: host.online ? nil : "Offline",
                        image: UIImage(systemName: symbol(host.platform)),
                        attributes: .keepsMenuPresented,
                        state: on.contains(host.id) ? .on : .off,
                    ) { _ in app.toggleDevice(host.id) }
                    return action
                })
            },
        ])
        return item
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
