import UIKit

/// The chat's open guest link, topping the trays above the composer (the
/// desktop's guest tray): who opened it and until when, Auto-send, a stop,
/// then the guest's messages waiting for Send or Dismiss.
final class GuestPanel: UIView {
    var onAutoSend: ((Bool) -> Void)?
    var onStop: (() -> Void)?
    var onResolve: ((_ id: String, _ send: Bool) -> Void)?
    var onHeightChange: (() -> Void)?

    private let card = Glass.surface(radius: 20)
    private let stack = UIStackView()
    private let who = UILabel()
    private let when = FadingLabel()
    private let autoSend = UISwitch()
    private let requestRows = UIStackView()
    private(set) var tray: SessionChrome.GuestTray?

    override init(frame: CGRect) {
        super.init(frame: frame)
        card.translatesAutoresizingMaskIntoConstraints = false
        addSubview(card)
        stack.axis = .vertical
        stack.spacing = 0
        stack.translatesAutoresizingMaskIntoConstraints = false
        card.contentView.addSubview(stack)
        requestRows.axis = .vertical
        requestRows.spacing = 0
        stack.addArrangedSubview(header())
        stack.addArrangedSubview(requestRows)
        NSLayoutConstraint.activate([
            card.topAnchor.constraint(equalTo: topAnchor),
            card.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
            card.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            card.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.topAnchor.constraint(equalTo: card.contentView.topAnchor, constant: 4),
            stack.leadingAnchor.constraint(equalTo: card.contentView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: card.contentView.trailingAnchor),
            stack.bottomAnchor.constraint(equalTo: card.contentView.bottomAnchor, constant: -4),
        ])
        accessibilityIdentifier = "guest-panel"
    }

    required init?(coder: NSCoder) { fatalError() }

    func setGlassVisible(_ visible: Bool, animated: Bool) {
        Glass.setVisible(card, visible, animated: animated)
    }

    func configure(_ tray: SessionChrome.GuestTray) {
        guard tray != self.tray else { return }
        let old = self.tray
        self.tray = tray
        let until = Self.untilLabel(tray.expiresAt, now: Date())
        if let name = tray.guestName {
            who.text = name
            when.text = "until \(until)"
        } else {
            who.text = "Guest link"
            when.text = "not opened yet · until \(until)"
        }
        if autoSend.isOn != tray.autoSend { autoSend.setOn(tray.autoSend, animated: old != nil) }
        if old?.requests != tray.requests {
            requestRows.arrangedSubviews.forEach { $0.removeFromSuperview() }
            for request in tray.requests.prefix(3) {
                requestRows.addArrangedSubview(row(request))
            }
            if tray.requests.count > 3 {
                let more = UILabel()
                more.text = "+\(tray.requests.count - 3) more waiting"
                more.font = Fonts.ui(.sansMedium, 12.5)
                more.textColor = Palette.tertiary
                more.textAlignment = .center
                more.heightAnchor.constraint(equalToConstant: 24).isActive = true
                requestRows.addArrangedSubview(more)
            }
            onHeightChange?()
        }
    }

    /// Back to what the host says (a refused toggle).
    func resync(_ tray: SessionChrome.GuestTray) {
        if autoSend.isOn != tray.autoSend { autoSend.setOn(tray.autoSend, animated: true) }
    }

    private func header() -> UIView {
        let v = UIView()
        v.heightAnchor.constraint(equalToConstant: 40).isActive = true
        let icon = UIImageView(image: UIImage(systemName: "person.2", withConfiguration: UIImage.SymbolConfiguration(pointSize: 12, weight: .medium)))
        icon.tintColor = Palette.secondary
        icon.contentMode = .center
        who.font = Fonts.ui(.sansMedium, 15)
        who.textColor = Palette.text
        when.font = Fonts.ui(.sans, 13)
        when.textColor = Palette.tertiary
        let autoLabel = UILabel()
        autoLabel.text = "Auto-send"
        autoLabel.font = Fonts.ui(.sans, 13)
        autoLabel.textColor = Palette.tertiary
        autoSend.onTintColor = Palette.toggleOn
        // A full-size switch would crowd the 40pt row.
        autoSend.transform = CGAffineTransform(scaleX: 0.78, y: 0.78)
        autoSend.accessibilityLabel = "Auto-send"
        autoSend.accessibilityHint = "Sends the guest's messages to the agent as they arrive"
        autoSend.accessibilityIdentifier = "guest-auto-send"
        autoSend.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            UISelectionFeedbackGenerator().selectionChanged()
            self.onAutoSend?(self.autoSend.isOn)
        }, for: .valueChanged)
        var stopConfig = UIButton.Configuration.plain()
        stopConfig.image = UIImage(systemName: "stop.fill", withConfiguration: UIImage.SymbolConfiguration(pointSize: 12, weight: .semibold))
        stopConfig.baseForegroundColor = Palette.danger
        let stop = UIButton(configuration: stopConfig, primaryAction: UIAction { [weak self] _ in
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            self?.onStop?()
        })
        stop.accessibilityLabel = "Stop sharing"
        stop.accessibilityIdentifier = "guest-stop"
        for s in [icon, who, when, autoLabel, autoSend, stop] as [UIView] {
            s.translatesAutoresizingMaskIntoConstraints = false
            v.addSubview(s)
        }
        // The name keeps its width; "until …" fades before the controls move.
        who.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        who.setContentHuggingPriority(.required, for: .horizontal)
        when.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        when.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for c in [autoLabel, autoSend, stop] as [UIView] {
            c.setContentCompressionResistancePriority(.required, for: .horizontal)
            c.setContentHuggingPriority(.required, for: .horizontal)
        }
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 14),
            icon.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 16),
            who.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 8),
            who.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            when.leadingAnchor.constraint(equalTo: who.trailingAnchor, constant: 6),
            when.firstBaselineAnchor.constraint(equalTo: who.firstBaselineAnchor),
            when.trailingAnchor.constraint(lessThanOrEqualTo: autoLabel.leadingAnchor, constant: -8),
            autoLabel.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            // The scaled switch keeps its layout frame; pull it in by what the scale trimmed.
            autoSend.leadingAnchor.constraint(equalTo: autoLabel.trailingAnchor, constant: -2),
            autoSend.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            stop.leadingAnchor.constraint(equalTo: autoSend.trailingAnchor, constant: -6),
            stop.trailingAnchor.constraint(equalTo: v.trailingAnchor, constant: -4),
            stop.centerYAnchor.constraint(equalTo: v.centerYAnchor),
        ])
        return v
    }

    /// One waiting message on a line, its files named after it.
    private func row(_ request: SessionChrome.GuestTray.Request) -> UIView {
        let v = UIView()
        v.heightAnchor.constraint(equalToConstant: 40).isActive = true
        let label = FadingLabel()
        label.text = request.line
        label.font = Fonts.ui(.sans, 15)
        label.textColor = Palette.text
        var sendConfig = UIButton.Configuration.plain()
        sendConfig.title = "Send"
        sendConfig.baseForegroundColor = Palette.text
        sendConfig.contentInsets = NSDirectionalEdgeInsets(top: 5, leading: 10, bottom: 5, trailing: 10)
        sendConfig.background.backgroundColor = Palette.chip.withAlphaComponent(0.55)
        sendConfig.background.cornerRadius = 14
        sendConfig.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { a in
            var a = a
            a.font = Fonts.ui(.sansMedium, 13)
            return a
        }
        let send = UIButton(configuration: sendConfig, primaryAction: UIAction { [weak self] _ in
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            self?.onResolve?(request.id, true)
        })
        send.accessibilityLabel = "Send to the agent"
        send.accessibilityIdentifier = "guest-send-\(request.id)"
        var dismissConfig = UIButton.Configuration.plain()
        dismissConfig.image = UIImage(systemName: "xmark", withConfiguration: UIImage.SymbolConfiguration(pointSize: 12, weight: .semibold))
        dismissConfig.baseForegroundColor = Palette.secondary
        let dismiss = UIButton(configuration: dismissConfig, primaryAction: UIAction { [weak self] _ in
            self?.onResolve?(request.id, false)
        })
        dismiss.accessibilityLabel = "Dismiss"
        dismiss.accessibilityIdentifier = "guest-dismiss-\(request.id)"
        for s in [label, send, dismiss] as [UIView] {
            s.translatesAutoresizingMaskIntoConstraints = false
            v.addSubview(s)
        }
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for b in [send, dismiss] {
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.setContentHuggingPriority(.required, for: .horizontal)
        }
        NSLayoutConstraint.activate([
            // Under the name, past the header's icon.
            label.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 38),
            label.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            label.trailingAnchor.constraint(lessThanOrEqualTo: send.leadingAnchor, constant: -8),
            send.trailingAnchor.constraint(equalTo: dismiss.leadingAnchor),
            send.centerYAnchor.constraint(equalTo: v.centerYAnchor),
            dismiss.trailingAnchor.constraint(equalTo: v.trailingAnchor, constant: -4),
            dismiss.centerYAnchor.constraint(equalTo: v.centerYAnchor),
        ])
        return v
    }

    /// When a link ends, as the desktop's tray says it: `18:01` today,
    /// `tomorrow 18:01`, else the date too.
    static func untilLabel(_ at: Date, now: Date, calendar: Calendar = .current) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.dateFormat = "HH:mm"
        let time = f.string(from: at)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: at)).day ?? 0
        switch days {
        case 0: return time
        case 1: return "tomorrow \(time)"
        default:
            f.dateFormat = "MMM d"
            return "\(f.string(from: at)) \(time)"
        }
    }
}
