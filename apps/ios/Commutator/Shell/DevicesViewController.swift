import UIKit

/// Settings › Devices: the account's machines, online first, and whether
/// each is online. Which ones the lists show is the Sessions page's device
/// picker; this only lists them. The machine this phone connects through is
/// marked, and another is a long press away (when that one goes offline).
final class DevicesViewController: SettingsListController {
    private let app: AppModel
    private var devices: [ServerDevice]

    init(app: AppModel, devices: [ServerDevice]) {
        self.app = app
        self.devices = devices
        super.init(nibName: nil, bundle: nil)
        title = "Devices"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        Task { @MainActor in
            guard let all = try? await app.machines() else { return }
            devices = all.filter(\.isMachine).sorted { ($0.online ? 0 : 1, $0.name) < ($1.online ? 0 : 1, $1.name) }
            reload()
        }
    }

    override func sections() -> [(title: String, rows: [Row])] {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        return [("", devices.map { d in
            let seen = relativeTimeLabel(atMs: d.lastSeen * 1000, nowMs: now)
            let via = d.id == app.host?.id ? " · this phone connects through it" : ""
            return Row(
                id: "device:\(d.id)",
                title: d.name,
                subtitle: (d.online ? "Online" : "Offline · last seen \(seen)") + via,
                symbol: "desktopcomputer",
                accessory: .dot(d.online)
            )
        })]
    }

    override func contextMenu(_ row: Row) -> UIMenu? {
        guard let d = devices.first(where: { "device:\($0.id)" == row.id }), d.id != app.host?.id else { return nil }
        return UIMenu(children: [
            UIAction(title: "Connect Through \(d.name)", image: UIImage(systemName: "arrow.triangle.swap")) { [weak self] _ in
                self?.app.switchMachine(to: d)
            },
        ])
    }
}
