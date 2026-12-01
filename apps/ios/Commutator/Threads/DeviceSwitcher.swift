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
        button.accessibilityIdentifier = "sessions-devices"
        addSubview(button)
        NSLayoutConstraint.activate([
            button.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            button.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
            button.leadingAnchor.constraint(equalTo: leadingAnchor),
            button.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor),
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
        // The Pull requests filter pill: a capsule, filled in the accent
        // while it filters (some devices off); the devices on as glyphs.
        let active = on.count < hosts.count
        var c = active ? UIButton.Configuration.filled() : UIButton.Configuration.gray()
        c.cornerStyle = .capsule
        c.baseBackgroundColor = active ? Palette.accent : Palette.chip
        c.baseForegroundColor = active ? Palette.onAccent : Palette.text
        let title = on.count == 1 ? on[0].name : active ? "\(on.count) devices" : "All devices"
        // The title, then the pill's chevron.
        let font = Fonts.ui(.sans, TypeScale.size(15))
        let chevron = NSTextAttachment(image: UIImage(systemName: "chevron.down", withConfiguration: UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold))!.withRenderingMode(.alwaysTemplate))
        let text = NSMutableAttributedString(string: title + " ", attributes: [.font: font])
        text.append(NSAttributedString(attachment: chevron))
        c.attributedTitle = AttributedString(text)
        c.image = Self.glyphs(on.map(\.platform))
        c.imagePadding = 6
        c.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 14)
        button.configuration = c
        button.menu = UIMenu(title: "Devices", children: actions())
        button.accessibilityLabel = "Devices: \(title)"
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
            ) { [weak self] _ in
                guard let self else { return }
                self.app.toggleDevice(host.id)
                // Right away, in the open menu too: its checks redrawn.
                self.reload()
                let menu = self.button.menu
                self.button.contextMenuInteraction?.updateVisibleMenu { old in menu ?? old }
            }
        }
    }

    /// The devices' glyphs side by side (up to three): one template image
    /// for the pill's leading slot.
    private static func glyphs(_ platforms: [String]) -> UIImage? {
        let config = UIImage.SymbolConfiguration(pointSize: 13, weight: .semibold)
        let symbols = platforms.prefix(3).compactMap { UIImage(systemName: symbol($0), withConfiguration: config) }
        let gap: CGFloat = 3
        let height = max(symbols.map(\.size.height).max() ?? 0, 14)
        let width = symbols.map(\.size.width).reduce(0, +) + gap * CGFloat(max(0, symbols.count - 1))
        let image = UIGraphicsImageRenderer(size: CGSize(width: width, height: height)).image { _ in
            var x: CGFloat = 0
            for s in symbols {
                s.draw(at: CGPoint(x: x, y: (height - s.size.height) / 2))
                x += s.size.width + gap
            }
        }.withRenderingMode(.alwaysTemplate)
        return image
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
