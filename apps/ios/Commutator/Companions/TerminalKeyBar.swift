import UIKit

/// The keys a phone keyboard lacks, on a bar under the terminal that stays
/// whether or not the keyboard is up: Esc, Tab, a sticky modifier (Ctrl
/// until another is picked; touch and hold for Alt, Shift or Cmd. Tap for the
/// next key, tap again to lock) and paste scroll; the keyboard toggle and a
/// joystick for the arrows stay pinned at the trailing edge.
final class TerminalKeyBar: UIView {
    enum Action {
        case key(TerminalKey)
        case paste
        case keyboard
    }

    var onAction: ((Action) -> Void)?

    /// Whether the keyboard is up: the toggle shows what a tap will do.
    var keyboardShown = false {
        didSet {
            keyboardButton.configuration?.image = Self.symbol(keyboardShown ? "keyboard.chevron.compact.down" : "keyboard")
            keyboardButton.accessibilityLabel = keyboardShown ? "Hide keyboard" : "Show keyboard"
        }
    }

    enum Latch { case off, once, locked }

    enum Modifier: String, CaseIterable {
        case ctrl, alt, shift, cmd
        var title: String { rawValue }
        var label: String {
            switch self {
            case .ctrl: "Control"
            case .alt: "Option"
            case .shift: "Shift"
            case .cmd: "Command"
            }
        }
    }

    private static let modifierDefault = "terminal.keyBar.modifier"
    /// The one picked last, across terminals and launches.
    private(set) var modifier = UserDefaults.standard.string(forKey: modifierDefault).flatMap(Modifier.init) ?? .ctrl {
        didSet {
            UserDefaults.standard.set(modifier.rawValue, forKey: Self.modifierDefault)
            styleModifier()
        }
    }
    private(set) var latch: Latch = .off { didSet { styleModifier() } }

    var modifiers: KeyModifiers {
        let on = latch != .off
        return KeyModifiers(ctrl: on && modifier == .ctrl, alt: on && modifier == .alt, shift: on && modifier == .shift)
    }

    /// Cmd never reaches the shell: the next key is a shortcut, as on a Mac.
    var command: Bool { latch != .off && modifier == .cmd }

    /// A key went out: a one-shot modifier lets go.
    func consume() {
        if latch == .once { latch = .off }
    }

    static let height: CGFloat = 56
    /// Every key but the modifier is a circle this wide.
    private static let keySize: CGFloat = 44

    /// Holds the fade: a scroll view's own layer moves with its content, so a
    /// mask on it scrolls away and blanks the keys it leaves behind.
    private let edge = UIView()
    private let scroller = UIScrollView()
    private let stack = UIStackView()
    private let modifierButton = UIButton(configuration: .glass())
    private var keyboardButton: UIButton!
    private let joystick = TerminalJoystick()
    private let fade = CAGradientLayer()

    init() {
        super.init(frame: .zero)
        backgroundColor = TerminalViewController.background

        let rule = UIView()
        rule.backgroundColor = Palette.hairline
        rule.translatesAutoresizingMaskIntoConstraints = false
        addSubview(rule)

        scroller.showsHorizontalScrollIndicator = false
        scroller.showsVerticalScrollIndicator = false
        scroller.alwaysBounceHorizontal = true
        scroller.translatesAutoresizingMaskIntoConstraints = false
        edge.translatesAutoresizingMaskIntoConstraints = false
        addSubview(edge)
        edge.addSubview(scroller)
        stack.axis = .horizontal
        stack.spacing = 8
        stack.alignment = .center
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroller.addSubview(stack)

        keyboardButton = key(symbol: "keyboard", label: "Show keyboard") { [weak self] in self?.onAction?(.keyboard) }
        keyboardButton.accessibilityIdentifier = "terminal-keyboard"
        addSubview(keyboardButton)

        joystick.translatesAutoresizingMaskIntoConstraints = false
        joystick.onArrow = { [weak self] k in self?.onAction?(.key(k)) }
        addSubview(joystick)

        // Tap: arm the modifier. Touch and hold: the menu of the others.
        modifierButton.addAction(UIAction { [weak self] _ in self?.toggle() }, for: .primaryActionTriggered)
        modifierButton.translatesAutoresizingMaskIntoConstraints = false
        // Never squeezed into two lines: the row scrolls instead.
        modifierButton.setContentCompressionResistancePriority(.required, for: .horizontal)
        modifierButton.heightAnchor.constraint(equalToConstant: Self.keySize).isActive = true
        styleModifier()

        let keys: [UIView] = [
            key(title: "esc", label: "Escape") { [weak self] in self?.onAction?(.key(.escape)) },
            key(title: "tab", label: "Tab") { [weak self] in self?.onAction?(.key(.tab)) },
            modifierButton,
            divider(),
            key(symbol: "doc.on.clipboard.fill", label: "Paste") { [weak self] in self?.onAction?(.paste) },
        ]
        keys.forEach(stack.addArrangedSubview)

        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: Self.height),
            rule.topAnchor.constraint(equalTo: topAnchor),
            rule.leadingAnchor.constraint(equalTo: leadingAnchor),
            rule.trailingAnchor.constraint(equalTo: trailingAnchor),
            rule.heightAnchor.constraint(equalToConstant: 1 / UIScreen.main.scale),
            edge.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor),
            edge.topAnchor.constraint(equalTo: topAnchor),
            edge.bottomAnchor.constraint(equalTo: bottomAnchor),
            edge.trailingAnchor.constraint(equalTo: keyboardButton.leadingAnchor, constant: -6),
            scroller.leadingAnchor.constraint(equalTo: edge.leadingAnchor),
            scroller.trailingAnchor.constraint(equalTo: edge.trailingAnchor),
            scroller.topAnchor.constraint(equalTo: edge.topAnchor),
            scroller.bottomAnchor.constraint(equalTo: edge.bottomAnchor),
            keyboardButton.trailingAnchor.constraint(equalTo: joystick.leadingAnchor, constant: -8),
            keyboardButton.centerYAnchor.constraint(equalTo: centerYAnchor),
            joystick.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -8),
            joystick.centerYAnchor.constraint(equalTo: centerYAnchor),
            joystick.widthAnchor.constraint(equalToConstant: Self.keySize),
            joystick.heightAnchor.constraint(equalToConstant: Self.keySize),
            stack.leadingAnchor.constraint(equalTo: scroller.contentLayoutGuide.leadingAnchor, constant: 8),
            stack.trailingAnchor.constraint(equalTo: scroller.contentLayoutGuide.trailingAnchor, constant: -8),
            stack.centerYAnchor.constraint(equalTo: scroller.frameLayoutGuide.centerYAnchor),
            stack.heightAnchor.constraint(equalToConstant: Self.keySize),
            // Horizontal only: no content height means no drift up or down.
            scroller.contentLayoutGuide.heightAnchor.constraint(equalTo: scroller.frameLayoutGuide.heightAnchor),
        ])
        // Keys slide under a soft edge instead of being cut.
        fade.startPoint = CGPoint(x: 0, y: 0.5)
        fade.endPoint = CGPoint(x: 1, y: 0.5)
        fade.colors = [UIColor.clear.cgColor, UIColor.black.cgColor, UIColor.black.cgColor, UIColor.clear.cgColor]
        fade.locations = [0, 0.03, 0.92, 1]
        edge.layer.mask = fade
        accessibilityIdentifier = "terminal-key-bar"
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        fade.frame = edge.bounds
    }

    /// Tap: for the next key. Tap again while armed: locked. Again: off.
    private func toggle() {
        UISelectionFeedbackGenerator().selectionChanged()
        latch = switch latch {
        case .off: .once
        case .once: .locked
        case .locked: .off
        }
    }

    private func styleModifier() {
        var c: UIButton.Configuration
        switch latch {
        case .off:
            c = .glass()
            c.baseForegroundColor = Palette.text
        case .once:
            c = .prominentGlass()
            c.baseBackgroundColor = Palette.accent.withAlphaComponent(0.75)
            c.baseForegroundColor = Palette.onAccent
        case .locked:
            c = .prominentGlass()
            c.baseBackgroundColor = Palette.accent
            c.baseForegroundColor = Palette.onAccent
        }
        c.cornerStyle = .capsule
        c.title = modifier.title
        c.titleTextAttributesTransformer = Self.titleFont
        c.titleLineBreakMode = .byClipping
        c.image = UIImage(systemName: "chevron.up", withConfiguration: UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold))
        c.imagePlacement = .trailing
        c.imagePadding = 8
        c.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 14)
        modifierButton.configuration = c
        // Picking one arms it: holding for Alt means Alt is wanted now.
        modifierButton.menu = UIMenu(title: "Modifier", children: Modifier.allCases.map { m in
            UIAction(title: m.label, state: m == modifier ? .on : .off) { [weak self] _ in
                self?.modifier = m
                self?.latch = .once
            }
        })
        modifierButton.accessibilityLabel = modifier.label
        modifierButton.accessibilityHint = "Touch and hold to choose another modifier"
        modifierButton.accessibilityValue = latch == .off ? nil : latch == .locked ? "Locked" : "On"
    }

    private static let titleFont = UIConfigurationTextAttributesTransformer { a in
        var a = a
        a.font = .systemFont(ofSize: 17, weight: .regular)
        return a
    }

    private static func symbol(_ name: String) -> UIImage? {
        UIImage(systemName: name, withConfiguration: UIImage.SymbolConfiguration(pointSize: 16, weight: .medium))
    }

    private func key(title: String? = nil, symbol: String? = nil, label: String, action: @escaping () -> Void) -> UIButton {
        var c = UIButton.Configuration.glass()
        c.baseForegroundColor = Palette.text
        c.cornerStyle = .capsule
        c.contentInsets = .zero
        if let title {
            c.title = title
            c.titleTextAttributesTransformer = Self.titleFont
        }
        if let symbol { c.image = Self.symbol(symbol) }
        let b = UIButton(configuration: c, primaryAction: UIAction { _ in action() })
        b.accessibilityLabel = label
        b.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            b.heightAnchor.constraint(equalToConstant: Self.keySize),
            b.widthAnchor.constraint(equalToConstant: Self.keySize),
        ])
        return b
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

/// The arrows as a thumbstick. At rest a round glass key; touched, it swells
/// above the bar into a ring around a still hole, and the quarter the thumb
/// points into lights up. Pointing sends that arrow and repeats while held,
/// faster the farther past the rim the thumb goes.
final class TerminalJoystick: UIView {
    var onArrow: ((TerminalKey) -> Void)?

    private let glass = Glass.surface()
    private let icon = UIImageView(image: UIImage(systemName: "arrow.up.and.down.and.arrow.left.and.right",
                                                  withConfiguration: UIImage.SymbolConfiguration(pointSize: 16, weight: .medium)))
    private let face = Face()
    private var reach: CGFloat = 0
    private var timer: Timer?

    init() {
        super.init(frame: .zero)
        icon.tintColor = Palette.text
        icon.contentMode = .center
        face.alpha = 0
        for v in [glass, icon, face] {
            v.isUserInteractionEnabled = false
            v.frame = bounds
            v.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            addSubview(v)
        }
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(held(_:)))
        hold.minimumPressDuration = 0
        addGestureRecognizer(hold)

        isAccessibilityElement = true
        accessibilityLabel = "Arrows"
        accessibilityCustomActions = [("Up", TerminalKey.up), ("Down", .down), ("Left", .left), ("Right", .right)].map { name, k in
            UIAccessibilityCustomAction(name: name) { [weak self] _ in self?.onArrow?(k); return true }
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func setActive(_ active: Bool) {
        if active { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
        UIView.animate(withDuration: 0.25, delay: 0, usingSpringWithDamping: 0.7, initialSpringVelocity: 0,
                       options: [.beginFromCurrentState, .allowUserInteraction]) {
            self.transform = active ? CGAffineTransform(scaleX: 1.5, y: 1.5) : .identity
            self.icon.alpha = active ? 0 : 1
            self.face.alpha = active ? 1 : 0
        }
    }

    @objc private func held(_ g: UILongPressGestureRecognizer) {
        // In the untransformed key's points, whatever the swell.
        let p = g.location(in: self)
        let dx = p.x - bounds.midX, dy = p.y - bounds.midY
        reach = hypot(dx, dy)
        switch g.state {
        case .began, .changed:
            if g.state == .began { setActive(true) }
            // The hole is a dead zone: resting there sends nothing.
            let next: TerminalKey? = reach < bounds.width / 2 * 0.34 ? nil
                : abs(dx) > abs(dy) ? (dx > 0 ? .right : .left)
                : (dy > 0 ? .down : .up)
            guard next != face.direction else { return }
            face.direction = next
            timer?.invalidate()
            guard let next else { return }
            UISelectionFeedbackGenerator().selectionChanged()
            onArrow?(next)
            repeatArrow(after: 0.35)
        default:
            face.direction = nil
            timer?.invalidate()
            setActive(false)
        }
    }

    private func repeatArrow(after delay: TimeInterval) {
        timer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
            guard let self, let direction = self.face.direction else { return }
            self.onArrow?(direction)
            // Inside the rim ≈ 12 a second; 40pt beyond it ≈ 30.
            let past = max(0, self.reach - self.bounds.width / 2)
            self.repeatArrow(after: max(0.033, 0.08 - Double(past) * 0.0012))
        }
    }

    private final class Face: UIView {
        var direction: TerminalKey? { didSet { if direction != oldValue { setNeedsDisplay() } } }

        override init(frame: CGRect) {
            super.init(frame: frame)
            isOpaque = false
            backgroundColor = .clear
            contentMode = .redraw
            registerForTraitChanges(Palette.colorTraits) { (v: Face, _) in v.setNeedsDisplay() }
        }

        required init?(coder: NSCoder) { fatalError() }

        override func draw(_ rect: CGRect) {
            let c = CGPoint(x: bounds.midX, y: bounds.midY)
            let rim = min(bounds.width, bounds.height) / 2 - 1
            let hole = rim * 0.34
            if let direction {
                let angle: CGFloat = switch direction {
                case .right: 0
                case .down: .pi / 2
                case .left: .pi
                default: -.pi / 2
                }
                let slice = UIBezierPath(arcCenter: c, radius: rim, startAngle: angle - .pi / 4, endAngle: angle + .pi / 4, clockwise: true)
                slice.addArc(withCenter: c, radius: hole, startAngle: angle + .pi / 4, endAngle: angle - .pi / 4, clockwise: false)
                slice.close()
                Palette.accent.setFill()
                slice.fill()
            }
            // The cut-out: the screen behind shows through the middle.
            TerminalViewController.background.setFill()
            UIBezierPath(arcCenter: c, radius: hole, startAngle: 0, endAngle: 2 * .pi, clockwise: true).fill()
        }
    }
}
