import UIKit

/// t3code's list card under a pull request's header: reviewers, assignees, labels,
/// whether it merges cleanly, auto-merge; then the action it's ready for, with the others (and
/// the merge method) behind its chevron.
final class PullRequestSummaryCard: UIView {
    struct Handlers {
        var act: (PullRequestAction, _ verb: String, _ done: String) -> Void
    }

    private static let methodKey = "pullRequestMergeMethod"
    private let column = UIStackView()

    init(_ d: PullRequestDetail, acting: Bool, handlers: Handlers) {
        super.init(frame: .zero)
        backgroundColor = Palette.chip
        layer.cornerRadius = 22
        layer.cornerCurve = .continuous
        column.axis = .vertical
        column.translatesAutoresizingMaskIntoConstraints = false
        addSubview(column)
        NSLayoutConstraint.activate([
            column.leadingAnchor.constraint(equalTo: leadingAnchor),
            column.trailingAnchor.constraint(equalTo: trailingAnchor),
            column.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            column.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
        ])

        // Reviewers: the verdict that matters most, then who.
        let people = d.reviewPeople
        let title = people.contains { $0.state == .changesRequested } ? "Changes requested"
            : people.contains(where: { $0.state == .approved }) && !people.contains(where: { $0.state == .requested }) ? "Approved"
            : people.contains { $0.state == .requested } ? "Awaiting review"
            : "No reviewers"
        let reviewers = row("person.2", Palette.secondary, title, detail: people.isEmpty ? "None" : nil)
        if !people.isEmpty { Self.fill(reviewers, people.map { ($0.person, Optional($0.state)) }) }
        add(reviewers)

        let assignees = row("person.crop.circle", Palette.secondary, "Assignee", detail: d.assignees.isEmpty ? "None" : nil)
        if !d.assignees.isEmpty { Self.fill(assignees, d.assignees.map { ($0, nil) }) }
        add(assignees)

        let labels = row("tag", Palette.secondary, "Labels", detail: d.labels.isEmpty ? "None" : nil)
        if !d.labels.isEmpty, let trail = labels.viewWithTag(Self.trailTag) as? UIStackView {
            d.labels.prefix(3).map(PullRequestCell.chip).forEach(trail.addArrangedSubview)
            if d.labels.count > 3 { trail.addArrangedSubview(Self.small("+\(d.labels.count - 3)")) }
        }
        add(labels)

        switch d.mergeable {
        case .mergeable: add(row("checkmark.circle", Palette.success, "No conflicts with \(d.baseBranch)", detail: nil))
        case .conflicting: add(row("exclamationmark.triangle", Palette.danger, "Conflicts with \(d.baseBranch)", detail: nil))
        case .unknown: break
        }
        if d.autoMerge { add(row("clock.arrow.circlepath", Palette.accent, "Auto-merge enabled", detail: nil)) }

        if let action = Self.split(d, acting: acting, act: handlers.act) {
            let holder = UIView()
            action.translatesAutoresizingMaskIntoConstraints = false
            holder.addSubview(action)
            NSLayoutConstraint.activate([
                action.leadingAnchor.constraint(equalTo: holder.leadingAnchor, constant: 12),
                action.trailingAnchor.constraint(equalTo: holder.trailingAnchor, constant: -12),
                action.topAnchor.constraint(equalTo: holder.topAnchor, constant: 8),
                action.bottomAnchor.constraint(equalTo: holder.bottomAnchor, constant: -8),
            ])
            column.addArrangedSubview(holder)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func add(_ row: UIView) { column.addArrangedSubview(row) }

    private static let trailTag = 7301

    private static func small(_ text: String) -> UILabel {
        let label = UILabel()
        label.text = text
        label.font = Fonts.ui(.sans, TypeScale.size(14))
        label.textColor = Palette.secondary
        return label
    }

    /// People as avatars, a reviewer's verdict as a badge on theirs (a check for an approval, a
    /// cross for changes asked); one person by name too.
    private static func fill(_ row: UIView, _ people: [(PullRequestPerson, PullRequestReviewerState?)]) {
        guard let trail = row.viewWithTag(trailTag) as? UIStackView else { return }
        trail.spacing = -6
        for (person, state) in people.prefix(4) {
            let avatar = AvatarView(side: 26)
            avatar.load(person.avatarUrl, name: person.login)
            avatar.layer.borderWidth = 2
            avatar.layer.borderColor = Palette.chip.cgColor
            let box = UIView()
            box.translatesAutoresizingMaskIntoConstraints = false
            box.addSubview(avatar)
            var constraints = [
                avatar.leadingAnchor.constraint(equalTo: box.leadingAnchor),
                avatar.trailingAnchor.constraint(equalTo: box.trailingAnchor),
                avatar.topAnchor.constraint(equalTo: box.topAnchor),
                avatar.bottomAnchor.constraint(equalTo: box.bottomAnchor),
            ]
            let badge: (String, UIColor)? = switch state {
            case .approved: ("checkmark.circle.fill", Palette.success)
            case .changesRequested: ("xmark.circle.fill", Palette.danger)
            default: nil
            }
            if let (symbol, tint) = badge {
                let mark = UIImageView(image: UIImage(systemName: symbol))
                mark.tintColor = tint
                mark.preferredSymbolConfiguration = .init(pointSize: 12, weight: .bold)
                mark.backgroundColor = Palette.chip
                mark.layer.cornerRadius = 7
                mark.translatesAutoresizingMaskIntoConstraints = false
                box.addSubview(mark)
                constraints += [
                    mark.widthAnchor.constraint(equalToConstant: 14),
                    mark.heightAnchor.constraint(equalToConstant: 14),
                    mark.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: 3),
                    mark.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: 3),
                ]
            }
            NSLayoutConstraint.activate(constraints)
            trail.addArrangedSubview(box)
        }
        if people.count == 1 {
            trail.setCustomSpacing(8, after: trail.arrangedSubviews.last!)
            trail.addArrangedSubview(small(people[0].0.login))
        } else if people.count > 4 {
            trail.setCustomSpacing(8, after: trail.arrangedSubviews.last!)
            trail.addArrangedSubview(small("+\(people.count - 4)"))
        }
    }

    /// One row: glyph, title, what's on the right (text, or a stack tagged `trailTag` to fill).
    private func row(_ symbol: String, _ tint: UIColor, _ title: String, detail: String? = nil) -> UIView {
        let icon = UIImageView(image: UIImage(systemName: symbol))
        icon.tintColor = tint
        icon.preferredSymbolConfiguration = .init(pointSize: 16, weight: .regular)
        icon.contentMode = .center
        let name = UILabel()
        name.text = title
        name.font = Fonts.ui(.sans, TypeScale.size(16))
        name.textColor = Palette.text
        name.setContentCompressionResistancePriority(.required, for: .horizontal)
        name.setContentHuggingPriority(.required, for: .horizontal)
        let trail = UIStackView()
        trail.tag = Self.trailTag
        trail.spacing = 4
        trail.alignment = .center
        if let detail {
            let label = UILabel()
            label.font = Fonts.ui(.sans, TypeScale.size(14))
            label.textColor = Palette.secondary
            label.text = detail
            label.textAlignment = .right
            label.lineBreakMode = .byTruncatingTail
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            trail.addArrangedSubview(label)
        }
        let stack = UIStackView(arrangedSubviews: [icon, name, UIView(), trail])
        stack.spacing = 12
        stack.alignment = .center
        let control = UIView()
        stack.translatesAutoresizingMaskIntoConstraints = false
        control.addSubview(stack)
        NSLayoutConstraint.activate([
            icon.widthAnchor.constraint(equalToConstant: 22),
            stack.leadingAnchor.constraint(equalTo: control.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: control.trailingAnchor, constant: -16),
            stack.topAnchor.constraint(equalTo: control.topAnchor, constant: 12),
            stack.bottomAnchor.constraint(equalTo: control.bottomAnchor, constant: -12),
        ])
        return control
    }

    /// The action it's ready for, filled; its chevron holds the rest and the merge method.
    private static func split(_ d: PullRequestDetail, acting: Bool, act: @escaping (PullRequestAction, String, String) -> Void) -> UIView? {
        let a = d.actions
        let methods: [(PullRequestMergeMethod, String, String, String)] = [
            (.squash, "squash", "Squash and merge", "arrow.down.to.line.compact"),
            (.merge, "merge", "Create a merge commit", "arrow.triangle.merge"),
            (.rebase, "rebase", "Rebase and merge", "arrow.triangle.branch"),
        ]
        let saved = UserDefaults.standard.string(forKey: methodKey)
        let method = methods.first { $0.1 == saved } ?? methods[0]

        typealias Choice = (title: String, symbol: String, run: () -> Void)
        var primary: Choice?
        var others: [UIMenuElement] = []
        if a.merge {
            primary = (method.2, "arrow.triangle.merge", { act(.merge(method: method.0), "merge", "Merged") })
            others.append(UIMenu(title: "Merge method", options: .displayInline, children: methods.map { m in
                UIAction(title: m.2, image: UIImage(systemName: m.3), state: m.1 == method.1 ? .on : .off) { _ in
                    UserDefaults.standard.set(m.1, forKey: methodKey)
                    act(.merge(method: m.0), "merge", "Merged")
                }
            }))
        }
        var rest: [UIAction] = []
        if a.ready {
            let run = { act(.ready, "mark as ready", "Ready for review") }
            if primary == nil { primary = ("Mark as ready", "eye", run) } else { rest.append(UIAction(title: "Mark as ready", image: UIImage(systemName: "eye")) { _ in run() }) }
        }
        if a.approve {
            let run = { act(.approve, "approve", "Approved") }
            if primary == nil { primary = ("Approve", "checkmark", run) } else { rest.append(UIAction(title: "Approve", image: UIImage(systemName: "checkmark")) { _ in run() }) }
        }
        if a.enableAutoMerge {
            rest.append(UIAction(title: "Enable auto-merge", subtitle: "Squash once the checks pass", image: UIImage(systemName: "clock.arrow.circlepath")) { _ in
                act(.enableAutoMerge, "enable auto-merge", "Auto-merge enabled")
            })
        }
        if a.disableAutoMerge {
            rest.append(UIAction(title: "Disable auto-merge", image: UIImage(systemName: "clock.badge.xmark")) { _ in
                act(.disableAutoMerge, "disable auto-merge", "Auto-merge disabled")
            })
        }
        if a.reopen {
            let run = { act(.reopen, "reopen", "Reopened") }
            if primary == nil { primary = ("Reopen", "arrow.uturn.left", run) } else { rest.append(UIAction(title: "Reopen", image: UIImage(systemName: "arrow.uturn.left")) { _ in run() }) }
        }
        guard let primary else { return nil }
        if !rest.isEmpty { others.append(UIMenu(options: .displayInline, children: rest)) }

        let font = Fonts.ui(.sansMedium, TypeScale.size(16))
        var c = UIButton.Configuration.plain()
        c.title = primary.title
        c.image = UIImage(systemName: primary.symbol)
        c.preferredSymbolConfigurationForImage = .init(pointSize: 14, weight: .semibold)
        c.imagePadding = 8
        c.baseForegroundColor = Palette.background
        c.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { var t = $0; t.font = font; return t }
        c.contentInsets = NSDirectionalEdgeInsets(top: 14, leading: 16, bottom: 14, trailing: 16)
        let main = UIButton(configuration: c, primaryAction: UIAction { _ in primary.run() })
        main.isEnabled = !acting
        let box = UIStackView(arrangedSubviews: [main])
        box.spacing = 1
        box.backgroundColor = Palette.background.withAlphaComponent(0.25)
        box.layer.cornerRadius = 14
        box.layer.cornerCurve = .continuous
        box.clipsToBounds = true
        main.backgroundColor = Palette.text
        if !others.isEmpty {
            var m = UIButton.Configuration.plain()
            m.image = UIImage(systemName: "chevron.down")
            m.preferredSymbolConfigurationForImage = .init(pointSize: 14, weight: .semibold)
            m.baseForegroundColor = Palette.background
            m.contentInsets = NSDirectionalEdgeInsets(top: 14, leading: 18, bottom: 14, trailing: 18)
            let more = UIButton(configuration: m)
            more.menu = UIMenu(children: others)
            more.showsMenuAsPrimaryAction = true
            more.backgroundColor = Palette.text
            more.isEnabled = !acting
            more.setContentHuggingPriority(.required, for: .horizontal)
            box.addArrangedSubview(more)
        }
        return box
    }
}
