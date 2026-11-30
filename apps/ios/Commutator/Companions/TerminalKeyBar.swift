import UIKit

/// The keys a phone keyboard lacks, on glass above it: Esc, Tab, sticky Ctrl
/// and Alt (tap for the next key, double-tap to lock), a joystick for the
/// arrows, the shell's usual punctuation, paste, and putting the
/// keyboard away.
final class TerminalKeyBar: UIInputView {
    enum Action {
        case key(TerminalKey)
        case text(String)
        case paste
        case dismiss
    }

    var onAction: ((Action) -> Void)?

    enum Latch { case off, once, locked }
    private(set) var ctrl: Latch = .off { didSet { style(ctrlButton, ctrl) } }
    private(set) var alt: Latch = .off { didSet { style(altButton, alt) } }

    var modifiers: KeyModifiers { KeyModifiers(ctrl: ctrl != .off, alt: alt != .off, shift: false) }

    /// A key went out: one-shot modifiers let go.
    func consume() {
        if ctrl == .once { ctrl = .off }
        if alt == .once { alt = .off }
    }

    /// Holds the fade: a scroll view's own layer moves with its content, so a
    /// mask on it scrolls away and blanks the keys it leaves behind.
    private let edge = UIView()
    private let scroller = UIScrollView()
    private let stack = UIStackView()
    private var ctrlButton: UIButton!
    private var altButton: UIButton!
    private let fade = CAGradientLayer()
    private var repeatTimer: Timer?

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: 52), inputViewStyle: .keyboard)
        allowsSelfSizing = true
        translatesAutoresizingMaskIntoConstraints = false
        backgroundColor = .clear

        scroller.showsHorizontalScrollIndicator = false
        scroller.showsVerticalScrollIndicator = false
        scroller.alwaysBounceHorizontal = true
        scroller.translatesAutoresizingMaskIntoConstraints = false
        edge.translatesAutoresizingMaskIntoConstraints = false
        addSubview(edge)
        edge.addSubview(scroller)
        stack.axis = .horizontal
        stack.spacing = 6
        stack.alignment = .center
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroller.addSubview(stack)

        let dismiss = key(symbol: "keyboard.chevron.compact.down", label: "Hide keyboard") { [weak self] in self?.onAction?(.dismiss) }
        dismiss.translatesAutoresizingMaskIntoConstraints = false
        addSubview(dismiss)

        ctrlButton = key(title: "ctrl", label: "Control") { [weak self] in self?.toggle(\.ctrl) }
        altButton = key(title: "alt", label: "Option") { [weak self] in self?.toggle(\.alt) }
        let keys: [UIView] = [
            key(title: "esc", label: "Escape") { [weak self] in self?.send(.key(.escape)) },
            ctrlButton,
            key(title: "tab", label: "Tab") { [weak self] in self?.send(.key(.tab)) },
            joystick(),
            altButton,
            divider(),
            text("~"), text("/"), text("-"), text("|"), text("*"), text("$"), text("`"),
            divider(),
            key(symbol: "doc.on.clipboard", label: "Paste") { [weak self] in self?.onAction?(.paste) },
        ]
        keys.forEach(stack.addArrangedSubview)

        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 52),
            edge.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor),
            edge.topAnchor.constraint(equalTo: topAnchor),
            edge.bottomAnchor.constraint(equalTo: bottomAnchor),
            edge.trailingAnchor.constraint(equalTo: dismiss.leadingAnchor, constant: -4),
            scroller.leadingAnchor.constraint(equalTo: edge.leadingAnchor),
            scroller.trailingAnchor.constraint(equalTo: edge.trailingAnchor),
            scroller.topAnchor.constraint(equalTo: edge.topAnchor),
            scroller.bottomAnchor.constraint(equalTo: edge.bottomAnchor),
            dismiss.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -8),
            dismiss.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: scroller.contentLayoutGuide.leadingAnchor, constant: 8),
            stack.trailingAnchor.constraint(equalTo: scroller.contentLayoutGuide.trailingAnchor, constant: -8),
            stack.centerYAnchor.constraint(equalTo: scroller.frameLayoutGuide.centerYAnchor),
            stack.heightAnchor.constraint(equalToConstant: 38),
            // Horizontal only: no content height means no drift up or down.
            scroller.contentLayoutGuide.heightAnchor.constraint(equalTo: scroller.frameLayoutGuide.heightAnchor),
        ])
        // Keys slide under a soft edge instead of being cut.
        fade.startPoint = CGPoint(x: 0, y: 0.5)
        fade.endPoint = CGPoint(x: 1, y: 0.5)
        fade.colors = [UIColor.clear.cgColor, UIColor.black.cgColor, UIColor.black.cgColor, UIColor.clear.cgColor]
        fade.locations = [0, 0.03, 0.95, 1]
        edge.layer.mask = fade
        accessibilityIdentifier = "terminal-key-bar"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        fade.frame = edge.bounds
    }

    private func send(_ action: Action) {
        UIDevice.current.playInputClick()
        onAction?(action)
    }

    /// Tap: for the next key. Tap again while armed: locked. Again: off.
    private func toggle(_ latch: ReferenceWritableKeyPath<TerminalKeyBar, Latch>) {
        UISelectionFeedbackGenerator().selectionChanged()
        self[keyPath: latch] = switch self[keyPath: latch] {
        case .off: .once
        case .once: .locked
        case .locked: .off
        }
    }

    private func style(_ button: UIButton, _ latch: Latch) {
        var c = button.configuration ?? .glass()
        switch latch {
        case .off:
            c = UIButton.Configuration.glass()
            c.baseForegroundColor = Palette.text
        case .once:
            c = UIButton.Configuration.prominentGlass()
            c.baseBackgroundColor = Palette.accent.withAlphaComponent(0.75)
            c.baseForegroundColor = Palette.onAccent
        case .locked:
            c = UIButton.Configuration.prominentGlass()
            c.baseBackgroundColor = Palette.accent
            c.baseForegroundColor = Palette.onAccent
        }
        c.title = button.configuration?.title
        c.titleTextAttributesTransformer = Self.titleFont
        c.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 12, bottom: 0, trailing: 12)
        button.configuration = c
        button.accessibilityValue = latch == .off ? nil : latch == .locked ? "Locked" : "On"
    }

    private static let titleFont = UIConfigurationTextAttributesTransformer { a in
        var a = a
        a.font = Fonts.ui(.monoMedium, 14)
        return a
    }

    private func key(title: String? = nil, symbol: String? = nil, label: String, action: @escaping () -> Void) -> UIButton {
        var c = UIButton.Configuration.glass()
        c.baseForegroundColor = Palette.text
        c.cornerStyle = .capsule
        c.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 12, bottom: 0, trailing: 12)
        if let title {
            c.title = title
            c.titleTextAttributesTransformer = Self.titleFont
        }
        if let symbol {
            c.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 14, weight: .semibold))
        }
        let b = UIButton(configuration: c, primaryAction: UIAction { _ in action() })
        b.accessibilityLabel = label
        b.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            b.heightAnchor.constraint(equalToConstant: 38),
            b.widthAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
        return b
    }

    private func text(_ t: String) -> UIButton {
        key(title: t, label: t) { [weak self] in self?.send(.text(t)) }
    }

    private var stickOrigin: CGPoint = .zero
    private var stickReach: CGFloat = 0
    private var stickDirection: TerminalKey?

    /// All four arrows on one key: hold it and drag toward one. One step on
    /// entering a direction, then it repeats, faster the farther the thumb goes.
    /// Holding begins at once, so the drag steers instead of scrolling the bar.
    private func joystick() -> UIButton {
        let b = key(symbol: "dpad", label: "Arrows") {}
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(steer(_:)))
        hold.minimumPressDuration = 0
        b.addGestureRecognizer(hold)
        b.accessibilityCustomActions = [("Up", TerminalKey.up), ("Down", .down), ("Left", .left), ("Right", .right)].map { name, k in
            UIAccessibilityCustomAction(name: name) { [weak self] _ in self?.send(.key(k)); return true }
        }
        return b
    }

    @objc private func steer(_ g: UILongPressGestureRecognizer) {
        guard let b = g.view as? UIButton else { return }
        let p = g.location(in: b)
        switch g.state {
        case .began:
            stickOrigin = p
        case .changed:
            let dx = p.x - stickOrigin.x, dy = p.y - stickOrigin.y
            stickReach = max(abs(dx), abs(dy))
            let direction: TerminalKey? = stickReach < 10 ? nil
                : abs(dx) > abs(dy) ? (dx > 0 ? .right : .left)
                : (dy > 0 ? .down : .up)
            guard direction != stickDirection else { return }
            stickDirection = direction
            repeatTimer?.invalidate()
            showStick(b, direction)
            if let direction {
                UISelectionFeedbackGenerator().selectionChanged()
                send(.key(direction))
                repeatStick(after: 0.35)
            }
        default:
            stickDirection = nil
            repeatTimer?.invalidate()
            showStick(b, nil)
        }
    }

    private func repeatStick(after delay: TimeInterval) {
        repeatTimer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
            guard let self, let direction = self.stickDirection else { return }
            self.onAction?(.key(direction))
            // 10pt out ≈ 8 a second, 40pt and beyond ≈ 30.
            self.repeatStick(after: max(0.033, 0.12 - Double(self.stickReach - 10) * 0.003))
        }
    }

    private func showStick(_ b: UIButton, _ direction: TerminalKey?) {
        let symbol = switch direction {
        case .up: "dpad.up.filled"
        case .down: "dpad.down.filled"
        case .left: "dpad.left.filled"
        case .right: "dpad.right.filled"
        default: "dpad"
        }
        b.configuration?.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 14, weight: .semibold))
    }

    private func divider() -> UIView {
        let v = UIView()
        v.backgroundColor = Palette.hairline
        v.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            v.widthAnchor.constraint(equalToConstant: 1),
            v.heightAnchor.constraint(equalToConstant: 22),
        ])
        return v
    }
}

extension TerminalKeyBar: UIInputViewAudioFeedback {
    var enableInputClicksWhenVisible: Bool { true }
}
