import UIKit

/// The keys a phone keyboard lacks, on glass above it: Esc, Tab, a sticky
/// modifier (Ctrl until another is picked; touch and hold for Alt or Shift. Tap for the
/// next key, tap again to lock), paste, putting the keyboard away, and a
/// round joystick for the arrows pinned at the trailing edge.
final class TerminalKeyBar: UIInputView {
    enum Action {
        case key(TerminalKey)
        case paste
        case dismiss
    }

    var onAction: ((Action) -> Void)?

    enum Latch { case off, once, locked }

    enum Modifier: String, CaseIterable {
        case ctrl, alt, shift
        var title: String { rawValue }
        var label: String {
            switch self {
            case .ctrl: "Control"
            case .alt: "Option"
            case .shift: "Shift"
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

    /// A key went out: a one-shot modifier lets go.
    func consume() {
        if latch == .once { latch = .off }
    }

    /// Holds the fade: a scroll view's own layer moves with its content, so a
    /// mask on it scrolls away and blanks the keys it leaves behind.
    private let edge = UIView()
    private let scroller = UIScrollView()
    private let stack = UIStackView()
    private let modifierButton = UIButton(configuration: .glass())
    private let joystick = TerminalJoystick()
    private let fade = CAGradientLayer()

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
        addSubview(dismiss)

        joystick.translatesAutoresizingMaskIntoConstraints = false
        joystick.onArrow = { [weak self] k in self?.onAction?(.key(k)) }
        addSubview(joystick)

        // Tap: arm the modifier. Touch and hold: the menu of the others.
        modifierButton.addAction(UIAction { [weak self] _ in self?.toggle() }, for: .primaryActionTriggered)
        modifierButton.translatesAutoresizingMaskIntoConstraints = false
        modifierButton.heightAnchor.constraint(equalToConstant: 38).isActive = true
        styleModifier()

        let keys: [UIView] = [
            key(title: "esc", label: "Escape") { [weak self] in self?.send(.key(.escape)) },
            modifierButton,
            key(title: "tab", label: "Tab") { [weak self] in self?.send(.key(.tab)) },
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
            dismiss.trailingAnchor.constraint(equalTo: joystick.leadingAnchor, constant: -8),
            dismiss.centerYAnchor.constraint(equalTo: centerYAnchor),
            joystick.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -8),
            joystick.centerYAnchor.constraint(equalTo: centerYAnchor),
            joystick.widthAnchor.constraint(equalToConstant: 48),
            joystick.heightAnchor.constraint(equalToConstant: 48),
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
        c.image = UIImage(systemName: "chevron.down", withConfiguration: UIImage.SymbolConfiguration(pointSize: 9, weight: .bold))
        c.imagePlacement = .trailing
        c.imagePadding = 5
        c.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 12, bottom: 0, trailing: 10)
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
}

extension TerminalKeyBar: UIInputViewAudioFeedback {
    var enableInputClicksWhenVisible: Bool { true }
}

/// A round d-pad on glass: four segments around a hub. Touch a segment for
/// its arrow and hold to repeat; slide onto another to turn, and out past the
/// rim to repeat faster.
final class TerminalJoystick: UIView {
    var onArrow: ((TerminalKey) -> Void)?

    private let face = Face()
    private var reach: CGFloat = 0
    private var timer: Timer?

    init() {
        super.init(frame: .zero)
        let glass = Glass.surface()
        glass.isUserInteractionEnabled = false
        face.isUserInteractionEnabled = false
        for v in [glass, face] {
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

    @objc private func held(_ g: UILongPressGestureRecognizer) {
        let dx = g.location(in: self).x - bounds.midX
        let dy = g.location(in: self).y - bounds.midY
        reach = hypot(dx, dy)
        switch g.state {
        case .began, .changed:
            // The hub is a dead zone: resting there sends nothing.
            let next: TerminalKey? = reach < bounds.width * 0.17 ? nil
                : abs(dx) > abs(dy) ? (dx > 0 ? .right : .left)
                : (dy > 0 ? .down : .up)
            guard next != face.direction else { return }
            face.direction = next
            timer?.invalidate()
            guard let next else { return }
            UIDevice.current.playInputClick()
            UISelectionFeedbackGenerator().selectionChanged()
            onArrow?(next)
            repeatArrow(after: 0.35)
        default:
            face.direction = nil
            timer?.invalidate()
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
            let outer = min(bounds.width, bounds.height) / 2 - 3
            let inner = outer * 0.38
            let gap = CGFloat.pi / 28
            let segments: [(TerminalKey, CGFloat, String)] = [
                (.right, 0, "chevron.right"),
                (.down, .pi / 2, "chevron.down"),
                (.left, .pi, "chevron.left"),
                (.up, -.pi / 2, "chevron.up"),
            ]
            for (key, angle, symbol) in segments {
                let on = key == direction
                let a0 = angle - .pi / 4 + gap, a1 = angle + .pi / 4 - gap
                let wedge = UIBezierPath(arcCenter: c, radius: outer, startAngle: a0, endAngle: a1, clockwise: true)
                wedge.addArc(withCenter: c, radius: inner, startAngle: a1, endAngle: a0, clockwise: false)
                wedge.close()
                (on ? Palette.accent : Palette.text.withAlphaComponent(0.07)).setFill()
                wedge.fill()
                let mid = (outer + inner) / 2
                guard let glyph = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 7, weight: .heavy))?
                    .withTintColor(on ? Palette.onAccent : Palette.secondary, renderingMode: .alwaysOriginal) else { continue }
                glyph.draw(at: CGPoint(x: c.x + cos(angle) * mid - glyph.size.width / 2,
                                       y: c.y + sin(angle) * mid - glyph.size.height / 2))
            }
            Palette.text.withAlphaComponent(0.12).setFill()
            UIBezierPath(arcCenter: c, radius: inner * 0.4, startAngle: 0, endAngle: 2 * .pi, clockwise: true).fill()
        }
    }
}
