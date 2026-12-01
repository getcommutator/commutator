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

    /// The devices as an avatar stack (up to three): each glyph in a round
    /// tile, the first in front, each one behind it shifted over and fainter,
    /// a gap cut around the one in front. One template image for the pill's
    /// leading slot.
    private static func glyphs(_ platforms: [String]) -> UIImage? {
        let config = UIImage.SymbolConfiguration(pointSize: 10, weight: .semibold)
        let symbols = platforms.prefix(3).compactMap { UIImage(systemName: symbol($0), withConfiguration: config) }
        guard !symbols.isEmpty else { return nil }
        let side: CGFloat = 20, step: CGFloat = 12, ring: CGFloat = 1.5
        let fades: [CGFloat] = [1, 0.6, 0.35]
        let size = CGSize(width: side + step * CGFloat(symbols.count - 1), height: side)
        return UIGraphicsImageRenderer(size: size).image { ctx in
            let cg = ctx.cgContext
            // Back to front: each later tile further right, under the ones before it.
            for (i, glyph) in symbols.enumerated().reversed() {
                let tile = CGRect(x: step * CGFloat(i), y: 0, width: side, height: side)
                // The gap around it: clear what's behind before drawing.
                cg.setBlendMode(.clear)
                cg.fillEllipse(in: tile.insetBy(dx: -ring, dy: -ring))
                cg.setBlendMode(.normal)
                UIColor.black.withAlphaComponent(0.22 * fades[i]).setFill()
                cg.fillEllipse(in: tile)
                let g = CGRect(x: tile.midX - glyph.size.width / 2, y: tile.midY - glyph.size.height / 2, width: glyph.size.width, height: glyph.size.height)
                glyph.draw(in: g, blendMode: .normal, alpha: fades[i])
            }
        }.withRenderingMode(.alwaysTemplate)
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
