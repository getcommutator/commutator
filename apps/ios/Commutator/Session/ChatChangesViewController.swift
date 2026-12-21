import UIKit

/// A chat's changes, the desktop's Changes panel on a phone: Uncommitted, Branch changes
/// (against the default branch), Latest turn, a picked turn or commit, a section per file under its sticky header with the Viewed box, the lines
/// unwrapped in syntax colours and scrolling sideways together past their numbers.
// ponytail: the pull request screen's Code tab runs the same table; a shared pane once a
// third diff screen turns up.
final class ChatChangesViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private let app: AppModel
    private let chatId: String
    private let table = DiffTableView(frame: .zero, style: .plain)
    private lazy var sideways = SidewaysScroll(table: table)
    private static let scopes: [(ChatChangesScope, String)] = [(.uncommitted, "Uncommitted"), (.branch, "Branch changes"), (.latestTurn, "Latest turn")]
    private var picked = ChatChangesScope.uncommitted
    /// The bar button's title: the scope's, a turn's message or a commit's short sha.
    private var pickedName = "Uncommitted"
    private let placeholder = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)

    private var changes: ChatChanges?
    private var failure: String?
    private var task: Task<Void, Never>?
    private var collapsed: Set<Int> = []
    /// Each file's rows, a section each; rebuilt by `reload`.
    private var sections: [[Row]] = []
    /// Paths marked Viewed, per chat and scope.
    // ponytail: kept until unchecked; a later edit to the file doesn't clear it.
    private var viewed: Set<String> = []

    init(app: AppModel, chatId: String) {
        self.app = app
        self.chatId = chatId
        super.init(nibName: nil, bundle: nil)
        hidesBottomBarWhenPushed = true
    }

    required init?(coder: NSCoder) { fatalError() }

    private var files: [PullRequestDiffFile] { changes?.files ?? [] }
    private var viewedKey: String { "chatViewed:\(chatId):\(picked)" }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never
        title = "Changes"
        updateScopeButton()

        table.backgroundColor = .clear
        table.separatorStyle = .none
        table.dataSource = self
        table.delegate = self
        table.sectionHeaderTopPadding = 0
        table.estimatedRowHeight = PullRequestDiffLineCell.height
        table.refreshControl = UIRefreshControl(frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })
        table.register(PullRequestDiffLineCell.self, forCellReuseIdentifier: "line")
        table.register(DiffImageCell.self, forCellReuseIdentifier: "image")
        table.register(UITableViewCell.self, forCellReuseIdentifier: "note")
        table.register(PullRequestFileHeaderView.self, forHeaderFooterViewReuseIdentifier: "file")
        table.frame = view.bounds
        table.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(table)
        sideways.install(in: view)

        placeholder.font = Fonts.ui(.sans, 15)
        placeholder.textColor = Palette.secondary
        placeholder.numberOfLines = 0
        placeholder.textAlignment = .center
        for v in [placeholder, spinner] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(v)
        }
        NSLayoutConstraint.activate([
            placeholder.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor),
            placeholder.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor, constant: 16),
            placeholder.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor, constant: -16),
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor),
        ])
        load()
    }

    /// The scope, a pull-down in the bar (the desktop's scope menu): three segments don't fit.
    /// Turns and Commits are submenus read from the host each time they open.
    private func updateScopeButton() {
        let id = chatId, current = picked
        let fixed = Self.scopes.map { scope, label in
            UIAction(title: label, state: scope == picked ? .on : .off) { [weak self] _ in self?.pick(scope, label) }
        }
        let turns = UIMenu(title: "Turns", image: UIImage(systemName: "text.bubble"), children: [deferred(empty: "No turns with changes") { client in
            try await client.chatTurns(chatId: id).map { t in
                let scope = ChatChangesScope.turn(from: t.from, to: t.to)
                return UIAction(title: t.label, subtitle: "Turn \(t.turn) · \(PullRequestViewController.ago(t.endedMs))", state: scope == current ? .on : .off) { [weak self] _ in
                    self?.pick(scope, t.label)
                }
            }
        }])
        let commits = UIMenu(title: "Commits", image: UIImage(systemName: "point.3.connected.trianglepath.dotted"), children: [deferred(empty: "No commits") { client in
            try await client.chatCommits(chatId: id).map { c in
                let scope = ChatChangesScope.commit(sha: c.sha)
                let when = c.authoredMs > 0 ? " · \(PullRequestViewController.ago(c.authoredMs))" : ""
                return UIAction(title: c.subject, subtitle: "\(c.sha.prefix(7))\(when)", state: scope == current ? .on : .off) { [weak self] _ in
                    self?.pick(scope, String(c.sha.prefix(7)))
                }
            }
        }])
        let menu = UIMenu(children: fixed + [UIMenu(options: .displayInline, children: [turns, commits])])
        let title = pickedName.count > 24 ? String(pickedName.prefix(23)) + "…" : pickedName
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: title, image: UIImage(systemName: "chevron.down"), menu: menu)
    }

    private func pick(_ scope: ChatChangesScope, _ name: String) {
        guard picked != scope else { return }
        picked = scope
        pickedName = name
        changes = nil
        updateScopeButton()
        load()
    }

    /// A submenu's rows, fetched as it opens; a failed or empty fetch shows `empty`.
    private func deferred(empty: String, _ rows: @escaping @MainActor (CoreClient) async throws -> [UIMenuElement]) -> UIMenuElement {
        UIDeferredMenuElement.uncached { [weak self] done in
            guard let client = self?.app.client else { return done([UIAction(title: empty, attributes: .disabled) { _ in }]) }
            Task { @MainActor in
                let items = (try? await rows(client)) ?? []
                done(items.isEmpty ? [UIAction(title: empty, attributes: .disabled) { _ in }] : items)
            }
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        sideways.yield(to: navigationController)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        sideways.fit(enabled: true)
    }

    // MARK: Loading

    private func load() {
        guard let client = app.client else {
            failure = "Not connected to your server."
            return reload()
        }
        task?.cancel()
        if changes == nil {
            spinner.startAnimating()
            placeholder.isHidden = true
            reload()
        }
        let id = chatId, picked = picked
        task = Task { @MainActor [weak self] in
            do {
                let c = try await client.chatChanges(chatId: id, scope: picked)
                guard !Task.isCancelled, let self else { return }
                self.show(c)
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.spinner.stopAnimating()
                self.table.refreshControl?.endRefreshing()
                self.failure = PullRequestViewController.message(error)
                self.reload()
            }
        }
    }

    private func show(_ c: ChatChanges) {
        spinner.stopAnimating()
        table.refreshControl?.endRefreshing()
        let first = changes == nil
        changes = c
        sideways.measure(c.files)
        failure = nil
        navigationItem.subtitle = c.base.map { "vs \($0)" }
        viewed = Set(UserDefaults.standard.stringArray(forKey: viewedKey) ?? [])
        // A long diff opens folded, a file at a time; a short one open; viewed files folded.
        if first {
            collapsed = c.files.count > 15
                ? Set(c.files.indices)
                : Set(c.files.indices.filter { c.files[$0].lines.count > 400 || viewed.contains(c.files[$0].path) })
        }
        reload()
    }

    private func reload() {
        if let failure, changes == nil {
            placeholder.text = "\(failure)\nPull to try again."
            placeholder.isHidden = false
        } else if let changes, changes.files.isEmpty {
            placeholder.text = switch picked {
            case .uncommitted: "No uncommitted changes."
            case .branch: "No changes vs \(changes.base ?? "the default branch")."
            case .latestTurn, .turn: "No changes this turn."
            case .commit: "Empty commit."
            }
            placeholder.isHidden = false
        } else {
            placeholder.isHidden = true
        }
        sections = files.indices.map(rows)
        sideways.fit(enabled: true)
        table.reloadData()
    }

    // MARK: Files

    private enum Row {
        case line(Int)
        case note(String)
        case image
    }

    private func rows(_ i: Int) -> [Row] {
        guard !collapsed.contains(i) else { return [] }
        let file = files[i]
        var out: [Row] = []
        // An image as it is now; a deleted one is gone from the checkout.
        if file.image, file.status != .deleted { out.append(.image) } else if file.binary { out.append(.note("Binary file not shown.")) }
        out += file.lines.indices.map(Row.line)
        if file.truncated { out.append(.note("The rest of this file is too long for here.")) }
        if i == files.count - 1, changes?.truncated == true { out.append(.note("The host cut this diff at its size limit.")) }
        return out
    }

    private func toggle(_ i: Int) {
        if collapsed.contains(i) { collapsed.remove(i) } else { collapsed.insert(i) }
        reload()
        keepHeader(i)
    }

    private func markViewed(_ i: Int) {
        let path = files[i].path
        if viewed.contains(path) {
            viewed.remove(path)
            collapsed.remove(i)
        } else {
            viewed.insert(path)
            collapsed.insert(i)
        }
        UserDefaults.standard.set(Array(viewed), forKey: viewedKey)
        reload()
        keepHeader(i)
    }

    private func keepHeader(_ i: Int) {
        let top = table.rect(forSection: i).minY - table.adjustedContentInset.top
        if table.contentOffset.y > top { table.setContentOffset(CGPoint(x: 0, y: top), animated: false) }
    }

    // MARK: Table

    func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].count }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: "file") as! PullRequestFileHeaderView
        let file = files[section]
        header.configure(file, open: !collapsed.contains(section), viewed: viewed.contains(file.path),
                         toggle: { [weak self] in self?.toggle(section) },
                         markViewed: { [weak self] in self?.markViewed(section) })
        return header
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat { UITableView.automaticDimension }

    func tableView(_ tableView: UITableView, estimatedHeightForHeaderInSection section: Int) -> CGFloat { 46 }

    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        if case .line = sections[indexPath.section][indexPath.row] { return PullRequestDiffLineCell.height }
        return UITableView.automaticDimension
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        switch sections[indexPath.section][indexPath.row] {
        case let .line(l):
            let cell = tableView.dequeueReusableCell(withIdentifier: "line", for: indexPath) as! PullRequestDiffLineCell
            cell.configure(files[indexPath.section].lines[l])
            cell.shift = sideways.offset
            return cell
        case .image:
            let cell = tableView.dequeueReusableCell(withIdentifier: "image", for: indexPath) as! DiffImageCell
            guard let client = app.client, let checkout = changes?.checkoutId else { return cell }
            let id = chatId, path = files[indexPath.section].path
            // Keyed by the diff's numbers too, so an edited image reads again.
            let stamp = "\(files[indexPath.section].additions)-\(files[indexPath.section].deletions)"
            cell.configure(key: "\(id)|\(checkout)|\(path)|\(stamp)", in: tableView) {
                try await client.chatChangesImage(chatId: id, checkoutId: checkout, path: path)
            }
            return cell
        case let .note(text):
            let cell = tableView.dequeueReusableCell(withIdentifier: "note", for: indexPath)
            cell.backgroundColor = .clear
            cell.selectionStyle = .none
            var c = UIListContentConfiguration.cell()
            c.text = text
            c.textProperties.font = Fonts.ui(.sans, TypeScale.size(14))
            c.textProperties.color = Palette.secondary
            cell.contentConfiguration = c
            return cell
        }
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool { false }
}
