import UIKit

/// The device switcher under the Sessions title: a chip per device holding a
/// project or running a chat. One on filters Chats and Projects to it; more
/// group them by device. The last one on can't be switched off.
final class DeviceSwitcher: UIView {
    private let app: AppModel
    private let scroll = UIScrollView()
    private let stack = UIStackView()
    private var shown: [String] = []

    init(app: AppModel) {
        self.app = app
        super.init(frame: .zero)
        scroll.showsHorizontalScrollIndicator = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        stack.axis = .horizontal
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(scroll)
        scroll.addSubview(stack)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor, constant: 6),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor, constant: -6),
            stack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            stack.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor, constant: -12),
            heightAnchor.constraint(equalToConstant: 44),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize { CGSize(width: UIView.noIntrinsicMetric, height: 44) }

    /// Redraw for the current devices; false when there's nothing to switch
    /// (fewer than two devices).
    @discardableResult
    func reload() -> Bool {
        let hosts = app.switcherHosts
        let on = Set(app.shownDevices.map(\.id))
        let key = hosts.map { "\($0.id)|\($0.name)|\(on.contains($0.id))|\($0.online)" }
        guard key != shown else { return hosts.count >= 2 }
        shown = key
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for host in hosts {
            stack.addArrangedSubview(chip(host, on: on.contains(host.id)))
        }
        return hosts.count >= 2
    }

    private func chip(_ host: DeviceView, on: Bool) -> UIButton {
        var c: UIButton.Configuration = on ? .filled() : .gray()
        c.cornerStyle = .capsule
        c.title = host.name
        c.image = UIImage(systemName: Self.symbol(host.platform))
        c.imagePadding = 6
        c.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 13)
        c.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 12, bottom: 6, trailing: 12)
        let id = host.id
        let button = UIButton(configuration: c, primaryAction: UIAction { [weak self] _ in self?.app.toggleDevice(id) })
        // An offline device reads dimmer.
        button.alpha = host.online ? 1 : 0.6
        button.accessibilityTraits.insert(on ? .selected : [])
        return button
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
