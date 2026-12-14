import UIKit

/// The pickers under the Sessions title, as Pull requests' filter pills:
/// the devices (a pull-down of those holding a project or running a chat,
/// each checked on or off, the menu staying open for several; Chats keeps
/// the chats of the devices on, Projects gives each a card when several
/// are; the last one on can't be switched off) and, in Chats, the project.
final class DeviceSwitcher: UIView {
    private let app: AppModel
    private let button = UIButton(configuration: .plain())
    private let project = UIButton(configuration: .plain())
    /// The project menu's New Project… (the owner presents the sheet).
    var onNewProject: (() -> Void)?

    init(app: AppModel) {
        self.app = app
        super.init(frame: .zero)
        button.accessibilityIdentifier = "sessions-devices"
        project.accessibilityIdentifier = "sessions-project"
        let row = UIStackView(arrangedSubviews: [button, project])
        row.axis = .horizontal
        row.spacing = 8
        row.translatesAutoresizingMaskIntoConstraints = false
        for b in [button, project] { b.showsMenuAsPrimaryAction = true }
        addSubview(row)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            row.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
            row.leadingAnchor.constraint(equalTo: leadingAnchor),
            row.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Redraw both pickers; false when neither has anything to pick (fewer
    /// than two devices, and Projects or no projects).
    @discardableResult
    func reload() -> Bool {
        let devices = reloadDevices()
        let projects = reloadProject()
        button.isHidden = !devices
        project.isHidden = !projects
        return devices || projects
    }

    private func reloadDevices() -> Bool {
        let hosts = app.switcherHosts
        guard hosts.count >= 2 else { return false }
        let on = app.shownDevices
        // Filled in the accent while it filters (some devices off); the
        // devices on as glyphs.
        let active = on.count < hosts.count
        let title = on.count == 1 ? on[0].name : active ? "\(on.count) devices" : "All devices"
        button.configuration = Self.pill(title, image: Self.glyphs(on.map(\.platform)), active: active)
        button.menu = UIMenu(title: "Devices", children: actions())
        button.accessibilityLabel = "Devices: \(title)"
        return true
    }

    /// Chats' project filter: the repository's artwork and name, every
    /// project's chats when none is picked.
    private func reloadProject() -> Bool {
        let projects = app.frontPage.projects
        guard app.sessionsView == .chats, !projects.isEmpty else { return false }
        let current = app.activityProject.flatMap { id in projects.first { $0.id == id } }
        let side: CGFloat = 20
        let image = current.map { p in
            p.projectIds[p.main.id].flatMap { ProjectArt.tile(spaceId: $0, side: side) }
                ?? ProjectTile.image(name: p.name, colorIndex: p.colorIndex, side: side)
        }
        let none = app.activityProject == AppModel.noProjectFilter
        let name = current?.name ?? (none ? "No project" : "All projects")
        var c = Self.pill(name, image: image?.withRenderingMode(.alwaysOriginal) ?? (none ? NoProjectIcon.sized(16) : UIImage(systemName: "square.stack")), active: current != nil || none)
        c.imageColorTransformer = nil
        project.configuration = c
        let picks: [UIMenuElement] = [
            UIAction(title: "All Projects", image: UIImage(systemName: "square.stack"), state: current == nil && !none ? .on : .off) { [weak self] _ in
                self?.app.activityProject = nil
            },
            // As New chat's picker: chats outside any project.
            UIAction(title: "No Project", image: NoProjectIcon.sized(20), state: none ? .on : .off) { [weak self] _ in
                self?.app.activityProject = AppModel.noProjectFilter
            },
        ] + projects.map { p in
            let art = p.projectIds[p.main.id].flatMap { ProjectArt.tile(spaceId: $0, side: 20) }
            return UIAction(title: p.name, image: art ?? ProjectTile.image(name: p.name, colorIndex: p.colorIndex, side: 20), state: current?.id == p.id ? .on : .off) { [weak self] _ in
                self?.app.activityProject = p.id
            }
        }
        // As New chat's project menu.
        let create = UIMenu(options: .displayInline, children: [
            UIAction(title: "New Project…", image: UIImage(systemName: "folder.badge.plus")) { [weak self] _ in
                self?.onNewProject?()
            },
        ])
        project.menu = UIMenu(title: "Project", children: picks + [create])
        project.accessibilityLabel = "Project: \(name)"
        return true
    }

    /// The Pull requests filter pill: a capsule, filled in the accent while
    /// it filters, the title then a chevron.
    private static func pill(_ title: String, image: UIImage?, active: Bool) -> UIButton.Configuration {
        var c = active ? UIButton.Configuration.filled() : UIButton.Configuration.gray()
        c.cornerStyle = .capsule
        c.baseBackgroundColor = active ? Palette.accent : Palette.chip
        c.baseForegroundColor = active ? Palette.onAccent : Palette.text
        let font = Fonts.ui(.sans, TypeScale.size(15))
        let chevron = NSTextAttachment(image: UIImage(systemName: "chevron.down", withConfiguration: UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold))!.withRenderingMode(.alwaysTemplate))
        let text = NSMutableAttributedString(string: title + " ", attributes: [.font: font])
        text.append(NSAttributedString(attachment: chevron))
        c.attributedTitle = AttributedString(text)
        c.titleLineBreakMode = .byTruncatingTail
        c.image = image
        c.imagePadding = 6
        c.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 12, bottom: 8, trailing: 14)
        return c
    }

    private func actions() -> [UIMenuElement] {
        let on = Set(app.shownDevices.map(\.id))
        // The machine this phone connects through, swapped for another: for
        // when that one is down and so can't reach the rest.
        // ponytail: the devices holding projects or chats, not the server's
        // whole list; Settings › Devices has the rest.
        let others = app.switcherHosts.filter { $0.id != app.host?.id }
        let via: [UIMenuElement] = others.isEmpty ? [] : [UIMenu(
            title: "Connect Through",
            subtitle: app.host?.name,
            image: UIImage(systemName: "arrow.triangle.swap"),
            children: others.map { host in
                UIAction(title: host.name, subtitle: host.online ? nil : "Offline", image: UIImage(systemName: Self.symbol(host.platform))) { [weak self] _ in
                    self?.app.switchMachine(id: host.id, name: host.name)
                }
            },
        )]
        return toggles(on) + [UIMenu(options: .displayInline, children: via)]
    }

    private func toggles(_ on: Set<String>) -> [UIMenuElement] {
        app.switcherHosts.map { host in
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
