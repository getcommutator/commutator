import UIKit

/// Plan usage of the connected machine's agent logins: the model picker's
/// provider switcher on top, then that provider's accounts as cards, one row
/// per usage window (a ring around the brand mark, when it resets, % used).
final class UsageViewController: UIViewController, UICollectionViewDelegate {
    private let app: AppModel
    private var accounts: [DeviceAccountInfo]
    private var harnesses: [String] = []
    private var selected = 0
    private var switcher: ProviderSwitcher?
    private var collectionView: UICollectionView!
    private var dataSource: UICollectionViewDiffableDataSource<String, Item>!

    private struct Item: Hashable {
        let id: String
        let harness: String
        let title: String
        let subtitle: String?
        /// nil: a note (why usage couldn't be read), not a meter.
        let fraction: Float?
        /// Where use would be at an even pace: a tick on the ring.
        let pace: Float?
    }

    init(app: AppModel, accounts: [DeviceAccountInfo]) {
        self.app = app
        self.accounts = accounts
        super.init(nibName: nil, bundle: nil)
        title = "Usage"
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Logins that report usage (or say why they can't), the signed-out ones too.
    static func load(_ app: AppModel, force: Bool) async -> [DeviceAccountInfo]? {
        guard let client = app.client, let host = app.host?.id else { return nil }
        guard let all = try? await client.deviceAgentAccounts(deviceId: host, forceUsage: force) else { return nil }
        return all.filter { !$0.usage.isEmpty || $0.usageError != nil }
    }

    static func color(_ fraction: Float) -> UIColor {
        // Same thresholds as the desktop's Accounts meters.
        fraction >= 0.95 ? Palette.danger : fraction >= 0.80 ? Palette.warning : Palette.accent
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never

        var config = UICollectionLayoutListConfiguration(appearance: .insetGrouped)
        config.backgroundColor = .clear
        config.headerMode = .supplementary
        collectionView = UICollectionView(frame: .zero, collectionViewLayout: UICollectionViewCompositionalLayout.list(using: config))
        collectionView.backgroundColor = .clear
        collectionView.delegate = self
        collectionView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(collectionView)

        let cell = UICollectionView.CellRegistration<UICollectionViewListCell, Item> { [weak self] cell, _, item in
            var c = UIListContentConfiguration.subtitleCell()
            c.text = item.title
            c.textProperties.font = Fonts.ui(.sansMedium, 16)
            c.textProperties.color = Palette.text
            c.secondaryText = item.subtitle
            c.secondaryTextProperties.font = Fonts.ui(.sans, 13)
            c.secondaryTextProperties.color = Palette.secondary
            c.textProperties.numberOfLines = 1
            c.secondaryTextProperties.numberOfLines = 1
            c.textToSecondaryTextVerticalPadding = 3
            if let fraction = item.fraction {
                c.image = self.map { Self.gauge(harness: item.harness, fraction: fraction, pace: item.pace, traits: $0.traitCollection) }
                let pct = UILabel()
                pct.text = "\(Int((fraction * 100).rounded()))% used"
                pct.font = Fonts.ui(.sansMedium, 15)
                pct.textColor = fraction >= 0.80 ? Self.color(fraction) : Palette.text
                cell.accessories = [.customView(configuration: .init(customView: pct, placement: .trailing(), reservedLayoutWidth: .actual))]
            } else {
                c.image = UIImage(systemName: "exclamationmark.circle")
                c.imageProperties.tintColor = Palette.warning
                cell.accessories = []
            }
            c.imageProperties.reservedLayoutSize = CGSize(width: Self.side, height: Self.side)
            cell.contentConfiguration = c
            var bg = UIBackgroundConfiguration.listGroupedCell()
            bg.backgroundColor = Palette.elevated
            cell.backgroundConfiguration = bg
        }
        // Section ids are "account id\tname\tplan\tactive": the name left (the
        // active login's behind a check), the plan right.
        let header = UICollectionView.SupplementaryRegistration<UICollectionViewListCell>(elementKind: UICollectionView.elementKindSectionHeader) { [weak self] view, _, path in
            let parts = (self?.dataSource.snapshot().sectionIdentifiers[path.section] ?? "").components(separatedBy: "\t")
            var c = UIListContentConfiguration.groupedHeader()
            c.text = parts.count > 1 ? parts[1] : nil
            c.textProperties.numberOfLines = 1
            if parts.count > 3, parts[3] == "active" {
                c.image = UIImage(systemName: "checkmark.circle.fill")
                c.imageProperties.tintColor = Palette.accent
                c.imageProperties.preferredSymbolConfiguration = .init(pointSize: 13, weight: .semibold)
                c.imageToTextPadding = 6
                view.accessibilityValue = "Active"
            } else {
                view.accessibilityValue = nil
            }
            view.contentConfiguration = c
            let plan = UILabel()
            plan.text = parts.count > 2 ? parts[2] : nil
            plan.font = c.textProperties.font
            plan.textColor = Palette.secondary
            view.accessories = plan.text?.isEmpty == false ? [.customView(configuration: .init(customView: plan, placement: .trailing(), reservedLayoutWidth: .actual))] : []
        }
        dataSource = UICollectionViewDiffableDataSource(collectionView: collectionView) { cv, path, item in
            cv.dequeueConfiguredReusableCell(using: cell, for: path, item: item)
        }
        dataSource.supplementaryViewProvider = { cv, _, path in
            cv.dequeueConfiguredReusableSupplementary(using: header, for: path)
        }
        registerForTraitChanges(Palette.colorTraits) { (self: UsageViewController, _) in self.reload(reconfigure: true) }
        rebuild()
        Task { @MainActor in
            guard let fresh = await Self.load(app, force: true) else { return }
            accounts = fresh
            rebuild()
        }
    }

    /// Providers (in the engine's order) and their switcher, then the list.
    private func rebuild() {
        let current = harnesses.indices.contains(selected) ? harnesses[selected] : nil
        var seen = Set<String>()
        let next = accounts.map(\.harness).filter { seen.insert($0).inserted }
        if next != harnesses {
            harnesses = next
            selected = current.flatMap { next.firstIndex(of: $0) } ?? 0
            buildSwitcher()
        }
        reload(reconfigure: false)
    }

    private func buildSwitcher() {
        switcher?.removeFromSuperview()
        switcher = nil
        var top = view.safeAreaLayoutGuide.topAnchor
        if harnesses.count > 1 {
            let s = ProviderSwitcher(items: harnesses.map { ($0, HarnessNames.label($0)) })
            s.onSelect = { [weak self] ix in self?.select(ix) }
            s.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(s)
            NSLayoutConstraint.activate([
                s.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
                s.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 20),
                s.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -20),
                s.heightAnchor.constraint(equalToConstant: ProviderSwitcher.height),
            ])
            view.layoutIfNeeded()
            s.setPosition(CGFloat(selected))
            switcher = s
            top = s.bottomAnchor
        }
        for c in view.constraints where c.firstItem === collectionView { c.isActive = false }
        NSLayoutConstraint.activate([
            collectionView.topAnchor.constraint(equalTo: top),
            collectionView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            collectionView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            collectionView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
    }

    // ponytail: taps only; the picker's swipe-between-pages paging would need a pager of lists here
    private func select(_ ix: Int) {
        guard ix != selected, harnesses.indices.contains(ix) else { return }
        selected = ix
        UISelectionFeedbackGenerator().selectionChanged()
        let move: () -> Void = { self.switcher?.setPosition(CGFloat(ix)) }
        if UIAccessibility.isReduceMotionEnabled { move() } else {
            UIView.animate(withDuration: 0.45, delay: 0, usingSpringWithDamping: 0.86, initialSpringVelocity: 0, options: [.allowUserInteraction, .beginFromCurrentState], animations: move)
        }
        reload(reconfigure: false)
    }

    private func reload(reconfigure: Bool) {
        guard dataSource != nil else { return }
        let harness = harnesses.indices.contains(selected) ? harnesses[selected] : nil
        var s = NSDiffableDataSourceSnapshot<String, Item>()
        let mine = accounts.filter { $0.harness == harness }
        // The active login first; with several, its header says so.
        for a in mine.filter(\.active) + mine.filter({ !$0.active }) {
            let name = a.email ?? a.displayName ?? (a.apiKey ? "API key" : HarnessNames.label(a.harness))
            s.appendSections(["\(a.id)\t\(name)\t\(a.planLabel ?? "")\t\(mine.count > 1 && a.active ? "active" : "")"])
            if let error = a.usageError, a.usage.isEmpty {
                s.appendItems([Item(id: "\(a.id):error", harness: a.harness, title: error, subtitle: nil, fraction: nil, pace: nil)])
                continue
            }
            s.appendItems(a.usage.enumerated().map { ix, w in
                let pace = w.resetsAtMs.flatMap { Self.pace(used: w.usedFraction, label: w.label, resetsAtMs: $0) }
                let subtitle = [w.resetsAtMs.map(Self.resets), pace?.text].compactMap { $0 }.joined(separator: " · ")
                return Item(id: "\(a.id):\(ix)", harness: a.harness, title: w.label, subtitle: subtitle.isEmpty ? nil : subtitle, fraction: w.usedFraction, pace: pace?.expected)
            })
        }
        if reconfigure { s.reconfigureItems(s.itemIdentifiers) }
        dataSource.apply(s, animatingDifferences: false)
    }

    func collectionView(_ collectionView: UICollectionView, shouldHighlightItemAt indexPath: IndexPath) -> Bool { false }

    // MARK: Drawing

    private static let side: CGFloat = 36

    private static func duration(_ seconds: Double) -> String {
        let f = DateComponentsFormatter()
        f.unitsStyle = .abbreviated
        f.maximumUnitCount = 2
        f.allowedUnits = [.day, .hour, .minute]
        return f.string(from: max(60, (seconds / 60).rounded() * 60)) ?? ""
    }

    /// "resets in 1h 56m"
    private static func resets(_ atMs: Int64) -> String {
        "resets in " + duration(Double(atMs) / 1000 - Date().timeIntervalSince1970)
    }

    /// A window's length, read off its label.
    // ponytail: guessed from the label ("Session", "Week", …); an engine-sent window length would cover every provider's windows
    static func windowLength(_ label: String) -> Double? {
        let l = label.lowercased()
        if l.contains("5-hour") || l.contains("5h") || l.contains("session") { return 5 * 3600 }
        if l.contains("week") { return 7 * 86400 }
        if l.contains("month") { return 30 * 86400 }
        if l.contains("day") { return 86400 }
        return nil
    }

    /// Use against time: `expected` is the share of the window gone by;
    /// the text says how far ahead or behind of it the usage runs.
    static func pace(used: Float, label: String, resetsAtMs: Int64, now: Date = Date()) -> (expected: Float, text: String)? {
        guard let length = windowLength(label), used < 1 else { return nil }
        let left = Double(resetsAtMs) / 1000 - now.timeIntervalSince1970
        let elapsed = length - left
        guard left > 0, elapsed > 0 else { return nil }
        let expected = Float(elapsed / length)
        let delta = used - expected
        let text: String
        if abs(delta) < 0.03 {
            text = "on pace"
        } else if delta < 0 {
            text = "\(Int((-delta * 100).rounded()))% in reserve"
        } else {
            // Ahead of pace, the same rate always runs out before the reset.
            text = "runs out in " + duration(Double(1 - used) / (Double(used) / elapsed))
        }
        return (expected, text)
    }

    /// The provider's mark inside a ring filled clockwise from the top.
    private static func gauge(harness: String, fraction: Float, pace: Float?, traits: UITraitCollection) -> UIImage {
        let size = CGSize(width: side, height: side)
        let image = UIGraphicsImageRenderer(size: size).image { _ in
            traits.performAsCurrent {
                let line: CGFloat = 3
                let center = CGPoint(x: side / 2, y: side / 2)
                let radius = (side - line) / 2
                let track = UIBezierPath(arcCenter: center, radius: radius, startAngle: 0, endAngle: .pi * 2, clockwise: true)
                track.lineWidth = line
                Palette.controlFill.setStroke()
                track.stroke()
                let f = CGFloat(min(max(fraction, 0), 1))
                if f > 0 {
                    // A floor keeps a tiny non-zero share visible.
                    let end = -CGFloat.pi / 2 + .pi * 2 * max(f, 0.03)
                    let arc = UIBezierPath(arcCenter: center, radius: radius, startAngle: -.pi / 2, endAngle: end, clockwise: true)
                    arc.lineWidth = line
                    arc.lineCapStyle = .round
                    color(fraction).setStroke()
                    arc.stroke()
                }
                if let pace {
                    // The even-pace tick, across the ring and a little past it.
                    let angle = -CGFloat.pi / 2 + .pi * 2 * CGFloat(min(max(pace, 0), 1))
                    let tick = UIBezierPath()
                    tick.move(to: CGPoint(x: center.x + cos(angle) * (radius - 3), y: center.y + sin(angle) * (radius - 3)))
                    tick.addLine(to: CGPoint(x: center.x + cos(angle) * (radius + 1.5), y: center.y + sin(angle) * (radius + 1.5)))
                    tick.lineWidth = 1.5
                    tick.lineCapStyle = .round
                    Palette.text.setStroke()
                    tick.stroke()
                }
                let markSide: CGFloat = 16
                if var mark = BrandMarks.image(for: harness, side: markSide) {
                    if mark.renderingMode == .alwaysTemplate { mark = mark.withTintColor(Palette.text) }
                    mark.draw(in: CGRect(x: (side - markSide) / 2, y: (side - markSide) / 2, width: markSide, height: markSide))
                }
            }
        }
        return image.withRenderingMode(.alwaysOriginal)
    }
}
