import UIKit

/// A change's size as a pill, the desktop's `◔ +4.1k −72 ~70`: a ring split into the share
/// of lines added (green) and removed (red), the two counts with thousands as k, and the
/// files changed. Hidden for a size of nothing.
final class SizePill: UIView {
    private let ring = SizeRing()
    private let label = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        layer.borderWidth = 1
        layer.cornerCurve = .continuous
        label.font = Fonts.ui(.mono, TypeScale.size(12))
        let row = UIStackView(arrangedSubviews: [ring, label])
        row.spacing = 5
        row.alignment = .center
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([
            ring.widthAnchor.constraint(equalToConstant: 14),
            ring.heightAnchor.constraint(equalToConstant: 14),
            row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
            row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            row.topAnchor.constraint(equalTo: topAnchor, constant: 3),
            row.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -3),
        ])
        for v in [self, label] as [UIView] {
            v.setContentCompressionResistancePriority(.required, for: .horizontal)
            v.setContentHuggingPriority(.required, for: .horizontal)
        }
        restyle()
        registerForTraitChanges(Palette.colorTraits) { (self: SizePill, _) in self.restyle() }
    }

    required init?(coder: NSCoder) { fatalError() }

    func set(additions: UInt64, deletions: UInt64, files: UInt64 = 0) {
        isHidden = additions + deletions == 0
        ring.added = Self.addedShare(additions, deletions)
        let text = NSMutableAttributedString(string: "+\(Self.short(additions))", attributes: [.foregroundColor: Palette.success])
        text.append(NSAttributedString(string: " −\(Self.short(deletions))", attributes: [.foregroundColor: Palette.danger]))
        if files > 0 { text.append(NSAttributedString(string: " ~\(Self.short(files))", attributes: [.foregroundColor: Palette.warning])) }
        label.attributedText = text
        accessibilityLabel = "\(additions) added, \(deletions) removed" + (files > 0 ? ", \(files) file\(files == 1 ? "" : "s")" : "")
        isAccessibilityElement = true
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        layer.cornerRadius = bounds.height / 2
    }

    private func restyle() {
        layer.borderColor = Palette.hairline.resolvedColor(with: traitCollection).cgColor
    }

    /// "980", "4.1k", "12k": the desktop's short count.
    static func short(_ n: UInt64) -> String {
        if n >= 10_000 { return "\(n / 1_000)k" }
        if n >= 1_000 { return String(format: "%.1fk", Double(n) / 1_000) }
        return "\(n)"
    }

    /// The added lines' share of the ring. A side that changed always shows: at least a
    /// tenth of it, so 72 removed beside 4,100 added is still a visible red arc.
    static func addedShare(_ additions: UInt64, _ deletions: UInt64) -> CGFloat {
        if deletions == 0 { return 1 }
        if additions == 0 { return 0 }
        return min(max(CGFloat(additions) / CGFloat(additions + deletions), 0.1), 0.9)
    }
}

/// The pill's ring: green then red clockwise from 12 o'clock, a hairline gap between
/// them, a grey dot in the middle.
private final class SizeRing: UIView {
    var added: CGFloat = 1 { didSet { setNeedsDisplay() } }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isOpaque = false
        contentMode = .redraw
        registerForTraitChanges(Palette.colorTraits) { (self: SizeRing, _) in self.setNeedsDisplay() }
    }

    required init?(coder: NSCoder) { fatalError() }

    override func draw(_ rect: CGRect) {
        let stroke = max(bounds.width * 0.14, 1.5)
        let center = CGPoint(x: bounds.midX, y: bounds.midY)
        let radius = bounds.width / 2 - stroke / 2
        let gap: CGFloat = added > 0 && added < 1 ? 0.04 : 0
        var from: CGFloat = 0
        for (share, color) in [(added, Palette.success), (1 - added, Palette.danger)] {
            defer { from += share }
            let sweep = share - gap
            guard sweep > 0 else { continue }
            let start = -.pi / 2 + 2 * .pi * (from + gap / 2)
            let arc = UIBezierPath(arcCenter: center, radius: radius, startAngle: start, endAngle: start + 2 * .pi * sweep, clockwise: true)
            arc.lineWidth = stroke
            color.resolvedColor(with: traitCollection).setStroke()
            arc.stroke()
        }
        let dot = bounds.width * 0.36
        Palette.tertiary.resolvedColor(with: traitCollection).setFill()
        UIBezierPath(ovalIn: CGRect(x: center.x - dot / 2, y: center.y - dot / 2, width: dot, height: dot)).fill()
    }
}
