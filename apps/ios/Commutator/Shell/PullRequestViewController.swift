import SafariServices
import UIKit

/// One pull (GitHub) or merge (GitLab) request, after the desktop page: a header (repository,
/// title, state, author, branches, size, what blocks it, the actions it offers) over the
/// desktop's tabs, Overview, Timeline, Code and Checks. Read from the device that listed it;
/// the patch loads the first time Code opens: a section per file under its sticky header (with
/// t3code's Viewed box), the lines unwrapped and scrolling sideways together past their numbers.
// ponytail: a line comment posts at once; no pending review to batch them.
final class PullRequestViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private enum Tab: Int, CaseIterable {
        case overview, timeline, code, checks
        var title: String {
            switch self {
            case .overview: "Overview"
            case .timeline: "Timeline"
            case .code: "Code"
            case .checks: "Checks"
            }
        }
    }

    private enum Row {
        case markdown(String)
        case note(String)
        case heading(String)
        case event(PullRequestEvent)
        case compose
        case diffLine(Int, Int)
        /// An image file's preview.
        case diffImage(Int)
        /// Tap to load the patch again.
        case diffRetry(String)
        case check(PullRequestCheck)
    }

    private let app: AppModel
    private let item: PullRequestItem
    private let table = DiffTableView(frame: .zero, style: .plain)
    private lazy var sideways = SidewaysScroll(table: table)
    private let tabs = UISegmentedControl(items: Tab.allCases.map(\.title))
    private lazy var tabBar = makeTabBar()
    private let placeholder = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)

    private var detail: PullRequestDetail?
    private var failure: String?
    private var loadTask: Task<Void, Never>?
    private var shown = Tab.overview
    private var rows: [Row] = []
    /// Code: each file's rows, a section each after the tabs'.
    private var fileRows: [[Row]] = []

    private var diff: [PullRequestDiffFile]?
    private var diffError: String?
    private var diffTask: Task<Void, Never>?
    private var collapsed: Set<Int> = []
    /// Paths marked Viewed, kept per pull request until its head moves.
    // ponytail: a new head clears every file, not just the ones it changed.
    private var viewed: Set<String> = []

    private var acting = false

    init(app: AppModel, item: PullRequestItem) {
        self.app = app
        self.item = item
        super.init(nibName: nil, bundle: nil)
        title = "\(item.provider == "gitlab" ? "!" : "#")\(item.number)"
        // Code wants the room: over the tab bar, as a chat is.
        hidesBottomBarWhenPushed = true
    }

    required init?(coder: NSCoder) { fatalError() }

    private var noun: String { item.provider == "gitlab" ? "merge request" : "pull request" }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never

        table.backgroundColor = .clear
        table.separatorStyle = .none
        table.dataSource = self
        table.delegate = self
        table.estimatedRowHeight = 44
        table.rowHeight = UITableView.automaticDimension
        table.sectionHeaderTopPadding = 0
        table.refreshControl = UIRefreshControl(frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load(refresh: true) })
        table.register(PullRequestHeaderCell.self, forCellReuseIdentifier: "header")
        table.register(PullRequestMarkdownCell.self, forCellReuseIdentifier: "markdown")
        table.register(PullRequestEventCell.self, forCellReuseIdentifier: "event")
        table.register(PullRequestDiffLineCell.self, forCellReuseIdentifier: "line")
        table.register(DiffImageCell.self, forCellReuseIdentifier: "image")
        table.register(PullRequestFileHeaderView.self, forHeaderFooterViewReuseIdentifier: "file")
        table.register(UITableViewCell.self, forCellReuseIdentifier: "plain")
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

        tabs.selectedSegmentIndex = shown.rawValue
        tabs.addAction(UIAction { [weak self] _ in
            guard let self, let picked = Tab(rawValue: self.tabs.selectedSegmentIndex) else { return }
            self.select(picked)
        }, for: .valueChanged)

        updateNavItems()
        reload()
        load(refresh: false)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        sideways.yield(to: navigationController)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        sideways.fit(enabled: shown == .code)
    }

    private var viewedKey: String { "pullRequestViewed:\(item.url)" }

    private func loadViewed(head: String) {
        let saved = UserDefaults.standard.dictionary(forKey: viewedKey)
        viewed = saved?["head"] as? String == head ? Set(saved?["paths"] as? [String] ?? []) : []
    }

    private func saveViewed() {
        UserDefaults.standard.set(["head": detail?.headRefOid ?? "", "paths": Array(viewed)], forKey: viewedKey)
    }

    // MARK: Loading

    private func load(refresh: Bool) {
        guard let client = app.client else {
            failure = "Not connected to your server."
            return reload()
        }
        loadTask?.cancel()
        if detail == nil { spinner.startAnimating(); placeholder.isHidden = true }
        let device = item.deviceId, url = item.url
        loadTask = Task { @MainActor [weak self] in
            do {
                let d = try await client.pullRequest(deviceId: device, url: url, refresh: refresh)
                guard !Task.isCancelled else { return }
                self?.loaded(d, refresh: refresh)
            } catch {
                guard !Task.isCancelled else { return }
                self?.failed(error)
            }
        }
    }

    private func loaded(_ d: PullRequestDetail, refresh: Bool) {
        spinner.stopAnimating()
        table.refreshControl?.endRefreshing()
        let moved = detail.map { $0.baseRefOid != d.baseRefOid || $0.headRefOid != d.headRefOid } ?? false
        detail = d
        failure = nil
        if moved {
            diffTask?.cancel()
            diff = nil
            diffError = nil
            diffTask = nil
        }
        // A pull to refresh reads the patch again too, once it was read.
        if shown == .code, diff == nil || refresh { loadDiff(refresh: refresh) }
        updateNavItems()
        reload()
    }

    private func failed(_ error: Error) {
        spinner.stopAnimating()
        table.refreshControl?.endRefreshing()
        let text = Self.message(error)
        if detail == nil {
            failure = text
            reload()
        } else {
            Toast.show(text, in: view.window)
        }
    }

    private func loadDiff(refresh: Bool) {
        guard let client = app.client, let d = detail, !d.baseRefOid.isEmpty, !d.headRefOid.isEmpty else { return }
        diffTask?.cancel()
        diffError = nil
        let device = item.deviceId, url = item.url
        diffTask = Task { @MainActor [weak self] in
            do {
                let files = try await client.pullRequestDiff(deviceId: device, url: url, baseRefOid: d.baseRefOid, headRefOid: d.headRefOid, refresh: refresh)
                guard !Task.isCancelled, let self else { return }
                // A long patch opens folded, a file at a time; a short one open; viewed files folded.
                if self.diff == nil {
                    self.loadViewed(head: d.headRefOid)
                    self.collapsed = files.count > 15
                        ? Set(files.indices)
                        : Set(files.indices.filter { files[$0].lines.count > 400 || self.viewed.contains(files[$0].path) })
                }
                self.diff = files
                self.sideways.measure(files)
                self.diffTask = nil
                if self.shown == .code { self.reload() }
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.diffError = Self.message(error)
                self.diffTask = nil
                if self.shown == .code { self.reload() }
            }
        }
    }

    /// CoreError's own words (for a refusal, GitHub's reason).
    static func message(_ error: Error) -> String {
        guard let e = error as? CoreError else { return error.localizedDescription }
        switch e {
        case let .NotFound(m), let .InvalidArgument(m), let .HostUnavailable(m), let .Unsupported(m), let .HostError(m),
             let .Network(m), let .Auth(m), let .Storage(m), let .NotImplemented(m), let .Internal(m):
            return m
        case .Closed: return "The connection closed."
        }
    }

    // MARK: Tabs

    private func makeTabBar() -> UIView {
        let bar = UIView()
        bar.backgroundColor = Palette.background
        tabs.translatesAutoresizingMaskIntoConstraints = false
        bar.addSubview(tabs)
        NSLayoutConstraint.activate([
            tabs.leadingAnchor.constraint(equalTo: bar.layoutMarginsGuide.leadingAnchor),
            tabs.trailingAnchor.constraint(equalTo: bar.layoutMarginsGuide.trailingAnchor),
            tabs.topAnchor.constraint(equalTo: bar.topAnchor, constant: 6),
            tabs.bottomAnchor.constraint(equalTo: bar.bottomAnchor, constant: -8),
        ])
        return bar
    }

    private func select(_ picked: Tab) {
        shown = picked
        if picked == .code, diff == nil, diffTask == nil, diffError == nil { loadDiff(refresh: false) }
        reload()
        // Scrolled past the header, the new tab starts at its top, under the pinned tabs.
        guard table.numberOfSections > 1 else { return }
        let pinned = table.rectForHeader(inSection: 1).minY - table.adjustedContentInset.top
        if table.contentOffset.y > pinned { table.setContentOffset(CGPoint(x: 0, y: pinned), animated: false) }
    }

    private func reload() {
        rows = detail.map(content) ?? []
        fileRows = shown == .code ? (diff ?? []).indices.map(rows(file:)) : []
        sideways.fit(enabled: shown == .code)
        if detail == nil, let failure {
            placeholder.text = "\(failure)\nPull to try again."
            placeholder.isHidden = false
        } else {
            placeholder.isHidden = true
        }
        table.reloadData()
    }

    private func content(_ d: PullRequestDetail) -> [Row] {
        switch shown {
        case .overview:
            // Labels, reviewers and assignees are on the card under the header.
            return [d.body.isEmpty ? .note("No description provided.") : .markdown(d.body)]
        case .timeline:
            var out: [Row] = d.timeline.isEmpty ? [.note("Nothing here yet.")] : d.timeline.map(Row.event)
            if d.actions.comment { out.append(.compose) }
            return out
        case .code:
            if d.baseRefOid.isEmpty || d.headRefOid.isEmpty { return [.note("The host didn't say which revisions to compare.")] }
            guard let diff else {
                if let diffError { return [.diffRetry(diffError)] }
                return [.note("Loading changes…")]
            }
            // The files are sections of their own.
            return diff.isEmpty ? [.note("No changes.")] : []
        case .checks:
            if d.checks.isEmpty { return [.note("No checks.")] }
            let order: [PullRequestCheckState] = [.failed, .pending, .passed, .skipped]
            return d.checks.enumerated()
                .sorted { (order.firstIndex(of: $0.element.state)!, $0.offset) < (order.firstIndex(of: $1.element.state)!, $1.offset) }
                .map { Row.check($0.element) }
        }
    }

    private func rows(file i: Int) -> [Row] {
        guard let file = diff?[i], !collapsed.contains(i) else { return [] }
        if file.image { return [.diffImage(i)] }
        var out: [Row] = []
        if file.binary { out.append(.note("Binary file not shown.")) }
        out += file.lines.indices.map { Row.diffLine(i, $0) }
        if file.truncated { out.append(.note("The rest of this file is too long for here. Open it in the browser.")) }
        return out
    }

    private func toggle(file i: Int) {
        if collapsed.contains(i) { collapsed.remove(i) } else { collapsed.insert(i) }
        reload()
        keepHeader(file: i)
    }

    /// Viewed folds the file, as on GitHub; unchecked opens it again.
    private func markViewed(file i: Int) {
        guard let path = diff?[i].path else { return }
        if viewed.contains(path) {
            viewed.remove(path)
            collapsed.remove(i)
        } else {
            viewed.insert(path)
            collapsed.insert(i)
        }
        saveViewed()
        reload()
        keepHeader(file: i)
    }

    /// Folded while stuck at the top, the file's header stays in view.
    private func keepHeader(file i: Int) {
        let top = table.rect(forSection: i + 2).minY - table.adjustedContentInset.top
        if table.contentOffset.y > top { table.setContentOffset(CGPoint(x: 0, y: top), animated: false) }
    }

    private func row(_ indexPath: IndexPath) -> Row {
        indexPath.section == 1 ? rows[indexPath.row] : fileRows[indexPath.section - 2][indexPath.row]
    }

    // MARK: Table

    func numberOfSections(in tableView: UITableView) -> Int { detail == nil ? 0 : 2 + fileRows.count }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        switch section {
        case 0: 1
        case 1: rows.count
        default: fileRows[section - 2].count
        }
    }

    func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
        switch section {
        case 0: return nil
        case 1: return tabBar
        default:
            let i = section - 2
            guard let file = diff?[i] else { return nil }
            let header = tableView.dequeueReusableHeaderFooterView(withIdentifier: "file") as! PullRequestFileHeaderView
            header.configure(file, open: !collapsed.contains(i), viewed: viewed.contains(file.path),
                             toggle: { [weak self] in self?.toggle(file: i) },
                             markViewed: { [weak self] in self?.markViewed(file: i) })
            return header
        }
    }

    func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
        section == 0 ? 0 : UITableView.automaticDimension
    }

    func tableView(_ tableView: UITableView, estimatedHeightForHeaderInSection section: Int) -> CGFloat { section == 0 ? 0 : 46 }

    /// Patch lines never wrap: their exact height, so long files scroll without the
    /// estimate's jumps.
    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        guard indexPath.section > 0, case .diffLine = row(indexPath) else { return UITableView.automaticDimension }
        return PullRequestDiffLineCell.height
    }

    func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
        guard indexPath.section > 1 else { return 44 }
        return PullRequestDiffLineCell.height
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        guard let d = detail else { return UITableViewCell() }
        if indexPath.section == 0 {
            let cell = tableView.dequeueReusableCell(withIdentifier: "header", for: indexPath) as! PullRequestHeaderCell
            cell.configure(d, card: summaryCard(d))
            return cell
        }
        let row = self.row(indexPath)
        switch row {
        case let .markdown(text):
            let cell = tableView.dequeueReusableCell(withIdentifier: "markdown", for: indexPath) as! PullRequestMarkdownCell
            cell.configure(text)
            return cell
        case let .event(event):
            let cell = tableView.dequeueReusableCell(withIdentifier: "event", for: indexPath) as! PullRequestEventCell
            cell.configure(event)
            return cell
        case let .diffLine(f, l):
            let cell = tableView.dequeueReusableCell(withIdentifier: "line", for: indexPath) as! PullRequestDiffLineCell
            if let line = diff?[f].lines[l] { cell.configure(line) }
            cell.shift = sideways.offset
            return cell
        case let .diffImage(f):
            let cell = tableView.dequeueReusableCell(withIdentifier: "image", for: indexPath) as! DiffImageCell
            guard let file = diff?[f], let d = detail, let client = app.client else { return cell }
            // A deleted image as it was, any other as it is now.
            let rev = file.status == .deleted ? d.baseRefOid : d.headRefOid
            let device = item.deviceId, url = item.url, path = file.path
            cell.configure(key: "\(url)|\(path)|\(rev)", in: tableView) {
                try await client.pullRequestFile(deviceId: device, url: url, path: path, rev: rev)
            }
            return cell
        default:
            let cell = tableView.dequeueReusableCell(withIdentifier: "plain", for: indexPath)
            cell.backgroundColor = .clear
            cell.accessoryType = .none
            cell.contentConfiguration = plainContent(row)
            cell.selectionStyle = selectable(row) ? .default : .none
            if case let .check(check) = row, !check.url.isEmpty { cell.accessoryType = .disclosureIndicator }
            return cell
        }
    }

    private func plainContent(_ row: Row) -> UIContentConfiguration {
        var c = UIListContentConfiguration.cell()
        c.textProperties.font = Fonts.ui(.sans, TypeScale.size(15))
        c.textProperties.color = Palette.text
        c.secondaryTextProperties.font = Fonts.ui(.sans, TypeScale.size(13))
        c.secondaryTextProperties.color = Palette.secondary
        switch row {
        case let .note(text):
            c.text = text
            c.textProperties.color = Palette.secondary
        case let .heading(text):
            c.text = text
            c.textProperties.font = Fonts.ui(.sansSemibold, TypeScale.size(15))
            c.directionalLayoutMargins.top = 18
            c.directionalLayoutMargins.bottom = 4
        case .compose:
            c.text = "Comment"
            c.image = UIImage(systemName: "square.and.pencil")
            c.imageProperties.tintColor = Palette.accent
            c.textProperties.color = Palette.accent
            c.directionalLayoutMargins.top = 16
        case let .diffRetry(message):
            c.text = "Couldn't load the changes"
            c.secondaryText = "\(message)\nTap to try again."
            c.secondaryTextProperties.color = Palette.danger
        case let .check(check):
            c.text = check.name
            c.secondaryText = check.status.isEmpty ? nil : check.status.replacingOccurrences(of: "_", with: " ").capitalized
            let (symbol, tint) = Self.glyph(check.state)
            c.image = UIImage(systemName: symbol)
            c.imageProperties.tintColor = tint
            c.imageProperties.preferredSymbolConfiguration = .init(pointSize: 15, weight: .regular)
        default: break
        }
        return c
    }

    private func selectable(_ row: Row) -> Bool {
        switch row {
        case .compose, .diffRetry: true
        case let .diffLine(f, l): lineComments && diff?[f].lines[l].kind != .hunk
        case let .check(check): !check.url.isEmpty
        default: false
        }
    }

    func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
        indexPath.section > 0 && selectable(row(indexPath))
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard indexPath.section > 0 else { return }
        switch row(indexPath) {
        case .compose: compose()
        case let .diffLine(f, l): composeLine(file: f, line: l)
        case .diffRetry:
            diffError = nil
            loadDiff(refresh: true)
            reload()
        case let .check(check):
            guard let url = URL(string: check.url) else { return }
            present(SFSafariViewController(url: url), animated: true)
        default: break
        }
    }

    // MARK: Actions

    private func updateNavItems() {
        if acting {
            let spin = UIActivityIndicatorView(style: .medium)
            spin.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: spin)
        } else {
            navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "ellipsis"), menu: moreMenu())
        }
    }

    /// What the header doesn't carry as a button, then the web.
    private func moreMenu() -> UIMenu {
        var actions: [UIMenuElement] = []
        if let a = detail?.actions {
            if a.enableAutoMerge {
                actions.append(UIAction(title: "Enable Auto-Merge", subtitle: "Squash once the checks pass", image: UIImage(systemName: "clock.arrow.circlepath")) { [weak self] _ in
                    self?.act(.enableAutoMerge, verb: "enable auto-merge", done: "Auto-merge enabled")
                })
            }
            if a.disableAutoMerge {
                actions.append(UIAction(title: "Disable Auto-Merge", image: UIImage(systemName: "clock.badge.xmark")) { [weak self] _ in
                    self?.act(.disableAutoMerge, verb: "disable auto-merge", done: "Auto-merge disabled")
                })
            }
            if a.draft {
                actions.append(UIAction(title: "Convert to Draft", image: UIImage(systemName: "pencil.and.outline")) { [weak self] _ in
                    self?.act(.draft, verb: "convert to draft", done: "Converted to draft")
                })
            }
            if a.comment {
                actions.append(UIAction(title: "Comment", image: UIImage(systemName: "square.and.pencil")) { [weak self] _ in self?.compose() })
            }
            if a.close {
                actions.append(UIAction(title: "Close", image: UIImage(systemName: "xmark.circle"), attributes: .destructive) { [weak self] _ in self?.confirmClose() })
            }
        }
        let url = item.url
        let web = UIMenu(options: .displayInline, children: [
            UIAction(title: "Open in Browser", image: UIImage(systemName: "safari")) { _ in
                if let u = URL(string: url) { UIApplication.shared.open(u) }
            },
            UIAction(title: "Copy Link", image: UIImage(systemName: "link")) { _ in UIPasteboard.general.string = url },
        ])
        return UIMenu(children: [UIMenu(options: .displayInline, children: actions), web])
    }

    /// t3code's list card: reviewers, assignees, labels, conflicts, and the action.
    private func summaryCard(_ d: PullRequestDetail) -> UIView {
        PullRequestSummaryCard(d, acting: acting, handlers: .init(
            act: { [weak self] action, verb, done in self?.act(action, verb: verb, done: done) }
        ))
    }

    private func confirmClose() {
        let alert = UIAlertController(title: "Close this \(noun)?", message: nil, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Close", style: .destructive) { [weak self] _ in
            self?.act(.close, verb: "close", done: "Closed")
        })
        present(alert, animated: true)
    }

    private func act(_ action: PullRequestAction, verb: String, done: String) {
        guard let client = app.client, !acting else { return }
        setActing(true)
        let device = item.deviceId, url = item.url
        Task { @MainActor [weak self] in
            do {
                try await client.actOnPullRequest(deviceId: device, url: url, action: action)
                guard let self else { return }
                self.setActing(false)
                Toast.show(done, in: self.view.window)
                self.load(refresh: true)
            } catch {
                guard let self else { return }
                self.setActing(false)
                self.alert("Couldn't \(verb)", Self.message(error))
            }
        }
    }

    private func setActing(_ on: Bool) {
        acting = on
        updateNavItems()
        if detail != nil, table.numberOfSections > 0 { table.reloadRows(at: [IndexPath(row: 0, section: 0)], with: .none) }
    }

    private func alert(_ title: String, _ message: String) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    /// GitHub takes comments on a diff's lines; GitLab's aren't wired.
    private var lineComments: Bool { detail?.actions.comment == true && item.provider != "gitlab" }

    /// A review comment on one line, as t3code's: the file and the line over the text.
    private func composeLine(file f: Int, line l: Int) {
        guard let client = app.client, let d = detail, let file = diff?[f] else { return }
        let line = file.lines[l]
        guard let number = line.newLine ?? line.oldLine else { return }
        let device = item.deviceId, url = item.url, head = d.headRefOid, path = file.path
        let quote = NSMutableAttributedString(string: path + "\n", attributes: [.font: Fonts.ui(.mono, TypeScale.size(12.5)), .foregroundColor: Palette.secondary])
        quote.append(NSAttributedString(string: line.text, attributes: [.font: Fonts.ui(.mono, TypeScale.size(14)), .foregroundColor: Palette.text]))
        let composer = PullRequestCommentController(title: "Review comment", subtitle: "\(title ?? "") · Line \(number)", quote: quote) { [weak self] body in
            do {
                try await client.commentOnPullRequestLine(deviceId: device, url: url, headRefOid: head, path: path, line: line, body: body)
                self?.load(refresh: true)
                return nil
            } catch {
                return Self.message(error)
            }
        }
        present(sheet(composer), animated: true)
    }

    private func sheet(_ root: UIViewController) -> UINavigationController {
        let nav = UINavigationController(rootViewController: root)
        nav.navigationBar.tintColor = Palette.text
        if let sheet = nav.sheetPresentationController {
            sheet.detents = [.medium(), .large()]
            sheet.prefersGrabberVisible = true
        }
        return nav
    }

    private func compose() {
        guard let client = app.client else { return }
        let device = item.deviceId, url = item.url
        let composer = PullRequestCommentController { [weak self] body in
            do {
                try await client.commentOnPullRequest(deviceId: device, url: url, body: body)
                self?.load(refresh: true)
                return nil
            } catch {
                return Self.message(error)
            }
        }
        present(sheet(composer), animated: true)
    }

    // MARK: Shared bits

    static func stats(_ additions: UInt64, _ deletions: UInt64, size: CGFloat) -> NSAttributedString {
        let n = { (v: UInt64) in v.formatted(.number.locale(Locale(identifier: "en_US"))) }
        let font = Fonts.ui(.mono, size)
        let text = NSMutableAttributedString(string: "+\(n(additions))", attributes: [.font: font, .foregroundColor: Palette.success])
        text.append(NSAttributedString(string: " −\(n(deletions))", attributes: [.font: font, .foregroundColor: Palette.danger]))
        return text
    }

    static func glyph(_ state: PullRequestCheckState) -> (String, UIColor) {
        switch state {
        case .passed: ("checkmark.circle", Palette.success)
        case .failed: ("xmark.circle", Palette.danger)
        case .pending: ("circle.dotted.circle", Palette.warning)
        case .skipped: ("minus.circle", Palette.tertiary)
        }
    }

    static func ago(_ ms: Int64) -> String {
        relativeTimeLabel(atMs: ms, nowMs: Int64(Date().timeIntervalSince1970 * 1000))
    }

    /// Text blocks of the core's markdown (`markdownBlocks`): headings, list items with their
    /// markers, quotes as indented paragraphs, inline bold, italic, code, links and
    /// strikethrough. Code blocks, tables and images are views of their own
    /// (`PullRequestMarkdownView`).
    static func markdown(_ blocks: [MarkdownBlock], size: CGFloat) -> NSAttributedString {
        let out = NSMutableAttributedString()
        let t = ChatType.scale, k = ChatType.k(size)
        // The chat's list column: room for "10.", the marker right-aligned 8pt short of the text.
        let indentStep: CGFloat = 22 * k
        for (i, block) in blocks.enumerated() {
            if i > 0 { out.append(NSAttributedString(string: "\n")) }
            let start = out.length
            let lead = CGFloat(block.depth) * indentStep + CGFloat(block.quote) * CGFloat(t.quoteIndent) * k
            let para = NSMutableParagraphStyle()
            // The chat's gaps: between a list's items, and between paragraphs.
            let next = i + 1 < blocks.count ? blocks[i + 1] : nil
            para.paragraphSpacing = CGFloat(block.depth > 0 && (next?.depth ?? 0) > 0 ? t.itemGap : t.paraGap) * k
            para.firstLineHeadIndent = lead
            para.headIndent = lead
            var color = block.quote > 0 ? Palette.secondary : Palette.text
            var textSize = size
            var line = CGFloat(t.bodyLine) * k
            var face: FaceRole = .sans
            switch block.kind {
            case let .heading(level):
                let l = min(max(Int(level), 1), t.headings.count) - 1
                textSize = CGFloat(t.headings[l]) * k
                line = CGFloat(t.headingLines[l]) * k
                face = .sansSemibold
            case .code:
                face = .mono
                textSize = CGFloat(t.code) * k
                line = CGFloat(t.codeLine) * k
            case .rule:
                color = Palette.hairline
            case .paragraph, .table, .image:
                break
            }
            if block.marker != nil || block.task != nil {
                // The marker hangs in the indent, ordinals right-aligned so "9." and "10."
                // share a column; wrapped lines align with the text.
                para.firstLineHeadIndent = lead - indentStep
                para.tabStops = [NSTextTab(textAlignment: .right, location: lead - 8), NSTextTab(textAlignment: .left, location: lead)]
                let font = Fonts.ui(.sans, textSize)
                out.append(NSAttributedString(string: "\t", attributes: [.font: font]))
                if let checked = block.task {
                    // A task's box, as the chat draws it.
                    let symbol = UIImage(systemName: checked ? "checkmark.square.fill" : "square", withConfiguration: UIImage.SymbolConfiguration(pointSize: textSize, weight: .regular))?
                        .withTintColor(checked ? Palette.accent : Palette.tertiary, renderingMode: .alwaysOriginal)
                    let box = NSTextAttachment(image: symbol ?? UIImage())
                    if let symbol { box.bounds = CGRect(x: 0, y: font.descender + 1, width: symbol.size.width, height: symbol.size.height) }
                    out.append(NSAttributedString(attachment: box))
                } else if let marker = block.marker {
                    out.append(NSAttributedString(string: marker, attributes: [.font: font, .foregroundColor: Palette.secondary]))
                }
                out.append(NSAttributedString(string: "\t", attributes: [.font: font]))
            }
            if case .rule = block.kind {
                out.append(NSAttributedString(string: String(repeating: "─", count: 24), attributes: [.font: Fonts.ui(.sans, size), .foregroundColor: color]))
            }
            out.append(runs(block.runs, face: face, size: textSize, color: color, chips: true))
            // The chat's line box, its baseline where the chat's (`style::baseline`): the base
            // font's ascent and descent centred in it. `ChipLayoutManager` places each line by it.
            para.minimumLineHeight = line
            para.maximumLineHeight = line
            let base = Fonts.ui(face, textSize)
            let range = NSRange(location: start, length: out.length - start)
            out.addAttribute(.paragraphStyle, value: para, range: range)
            out.addAttribute(.chatBaseline, value: (line - (base.ascender - base.descender)) / 2 + base.ascender, range: range)
        }
        return out
    }

    /// Inline markdown runs in `face`, code smaller and on a tint.
    /// `chips`: inline code's tint as `.inlineCodeChip` (a rounded chip, drawn by a
    /// `MarkdownTextView`), else a plain background (a label's).
    static func runs(_ runs: [MarkdownRun], face: FaceRole, size textSize: CGFloat, color: UIColor, chips: Bool = false) -> NSAttributedString {
        let out = NSMutableAttributedString()
        let strong = face == .sansSemibold
        // The chat's 4pt either side of a chip, as advance: kerning on the glyph before it and
        // on its own last glyph.
        let chipPad = 4 * ChatType.k(textSize)
        for run in runs where !run.text.isEmpty {
            // The chat's weights: bold is semibold, a link medium (and underlined).
            let link = run.link.flatMap(URL.init(string:))
            let runFace: FaceRole = run.code ? .mono
                : run.bold || strong ? (run.italic ? .sansSemiboldItalic : .sansSemibold)
                : link != nil ? .sansMedium
                : run.italic ? .sansItalic : face
            // Inline code at the chat's size relative to the text around it.
            let codeSize = textSize * CGFloat(ChatType.scale.inlineCode / ChatType.scale.body)
            var attrs: [NSAttributedString.Key: Any] = [
                .font: Fonts.ui(runFace, run.code && face != .mono ? codeSize : textSize),
                .foregroundColor: color,
            ]
            // Inline code as the chat paints it: the theme's inline-code ink on its tint.
            if run.code {
                attrs[.foregroundColor] = Palette.color(.inlineCodeText)
                attrs[chips ? .inlineCodeChip : .backgroundColor] = Palette.color(.inlineCodeBackground)
                if chips, out.length > 0 { out.addAttribute(.kern, value: chipPad, range: NSRange(location: out.length - 1, length: 1)) }
            }
            if run.strike { attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let link {
                attrs[.link] = link
                if !run.code { attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue }
            }
            let piece = NSMutableAttributedString(string: run.text, attributes: attrs)
            if run.code, chips { piece.addAttribute(.kern, value: chipPad, range: NSRange(location: piece.length - 1, length: 1)) }
            out.append(piece)
        }
        return out
    }
}

// MARK: - Cells

private func plainBackground(_ cell: UITableViewCell) {
    cell.backgroundColor = .clear
    cell.selectionStyle = .none
}

/// Repository and number, the title, state, author, branches and size, what blocks it, the
/// actions it offers.
final class PullRequestHeaderCell: UITableViewCell {
    private let source = UILabel()
    private let title = UILabel()
    private let state = UIButton(configuration: .tinted())
    private let avatar = AvatarView()
    private let author = UILabel()
    private let branches = UILabel()
    private let stats = UILabel()
    private let card = UIView()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        plainBackground(self)
        source.font = Fonts.ui(.sans, TypeScale.size(13.5))
        source.textColor = Palette.secondary
        source.lineBreakMode = .byTruncatingMiddle
        title.font = Fonts.ui(.sansSemibold, TypeScale.size(20))
        title.textColor = Palette.text
        title.numberOfLines = 0
        state.isUserInteractionEnabled = false
        author.font = Fonts.ui(.sansMedium, TypeScale.size(14))
        author.textColor = Palette.text
        author.lineBreakMode = .byTruncatingTail
        branches.font = Fonts.ui(.mono, TypeScale.size(12.5))
        branches.textColor = Palette.secondary
        branches.lineBreakMode = .byTruncatingMiddle
        branches.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        stats.setContentCompressionResistancePriority(.required, for: .horizontal)
        stats.setContentHuggingPriority(.required, for: .horizontal)
        for v in [state, avatar] as [UIView] { v.setContentHuggingPriority(.required, for: .horizontal) }
        state.setContentCompressionResistancePriority(.required, for: .horizontal)

        let who = UIStackView(arrangedSubviews: [state, avatar, author, UIView()])
        who.spacing = 8
        who.alignment = .center
        who.setCustomSpacing(10, after: state)
        who.setCustomSpacing(6, after: avatar)
        let refs = UIStackView(arrangedSubviews: [branches, stats])
        refs.spacing = 10
        refs.alignment = .firstBaseline
        let column = UIStackView(arrangedSubviews: [source, title, who, refs, card])
        column.axis = .vertical
        column.spacing = 8
        column.setCustomSpacing(4, after: source)
        column.setCustomSpacing(16, after: refs)
        column.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(column)
        NSLayoutConstraint.activate([
            column.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            column.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            column.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 8),
            column.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -10),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ d: PullRequestDetail, card summary: UIView) {
        let mark = d.provider == "gitlab" ? "!" : "#"
        source.text = "\(d.repository) \(mark)\(d.number) · opened \(PullRequestViewController.ago(d.createdAtMs))"
        title.text = d.title

        let (word, tone): (String, UIColor) = switch d.state {
        case .merged: ("Merged", Palette.projectDots[2])
        case .closed: ("Closed", Palette.danger)
        case .open: d.isDraft ? ("Draft", Palette.secondary) : ("Open", Palette.success)
        }
        var c = UIButton.Configuration.tinted()
        c.cornerStyle = .capsule
        c.baseForegroundColor = tone
        c.baseBackgroundColor = tone
        c.image = PRIcon.image(side: 14).withRenderingMode(.alwaysTemplate)
        c.imagePadding = 5
        c.title = word
        let font = Fonts.ui(.sansMedium, TypeScale.size(13))
        c.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { var a = $0; a.font = font; return a }
        c.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 9, bottom: 4, trailing: 10)
        state.configuration = c

        avatar.load(d.author.avatarUrl, name: d.author.login)
        author.text = d.author.login

        let refs = NSMutableAttributedString(string: d.headBranch, attributes: [.foregroundColor: Palette.text])
        refs.append(NSAttributedString(string: " → ", attributes: [.foregroundColor: Palette.tertiary]))
        refs.append(NSAttributedString(string: d.baseBranch, attributes: [.foregroundColor: Palette.secondary]))
        branches.attributedText = refs
        stats.attributedText = PullRequestViewController.stats(d.additions, d.deletions, size: TypeScale.size(12.5))

        card.subviews.forEach { $0.removeFromSuperview() }
        summary.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(summary)
        NSLayoutConstraint.activate([
            summary.leadingAnchor.constraint(equalTo: card.leadingAnchor),
            summary.trailingAnchor.constraint(equalTo: card.trailingAnchor),
            summary.topAnchor.constraint(equalTo: card.topAnchor),
            summary.bottomAnchor.constraint(equalTo: card.bottomAnchor),
        ])
    }
}

final class PullRequestMarkdownCell: UITableViewCell {
    private let body = PullRequestMarkdownView()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        plainBackground(self)
        body.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(body)
        NSLayoutConstraint.activate([
            body.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            body.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            body.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 12),
            body.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -8),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ markdown: String) { body.set(markdown) }
}

/// A timeline event: its glyph, who and what and when, the body, a thread's place and
/// marks, and its replies indented under it.
final class PullRequestEventCell: UITableViewCell {
    private let icon = UIImageView()
    private let avatar = AvatarView()
    private let head = UILabel()
    private let detail = UILabel()
    private let body = PullRequestMarkdownView()
    private let replies = UIStackView()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        plainBackground(self)
        icon.preferredSymbolConfiguration = .init(pointSize: 14, weight: .regular)
        icon.contentMode = .center
        head.numberOfLines = 0
        detail.numberOfLines = 0
        replies.axis = .vertical
        replies.spacing = 10
        let who = UIStackView(arrangedSubviews: [avatar, head])
        who.spacing = 6
        who.alignment = .center
        let column = UIStackView(arrangedSubviews: [who, detail, body, replies])
        column.axis = .vertical
        column.spacing = 6
        for v in [icon, column] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(v)
        }
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            icon.centerYAnchor.constraint(equalTo: who.centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 20),
            column.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 8),
            column.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            column.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 10),
            column.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -10),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ e: PullRequestEvent) {
        let (symbol, tint, verb): (String, UIColor, String) = switch e.kind {
        case .comment: ("bubble.left", Palette.secondary, "commented")
        case .approved: ("checkmark.circle.fill", Palette.success, "approved")
        case .changesRequested: ("exclamationmark.circle.fill", Palette.warning, "requested changes")
        case .reviewed: ("eye", Palette.secondary, "reviewed")
        case .commit: ("smallcircle.filled.circle", Palette.tertiary, "committed")
        case .thread: ("text.bubble", Palette.secondary, "commented on a line")
        }
        icon.image = UIImage(systemName: symbol)
        icon.tintColor = tint
        avatar.load(e.author.avatarUrl, name: e.author.login)
        head.attributedText = Self.head(e.author.login, verb, e.atMs)

        let marks = NSMutableAttributedString()
        if !e.detail.isEmpty {
            marks.append(NSAttributedString(string: e.detail, attributes: [.font: Fonts.ui(.mono, TypeScale.size(12.5)), .foregroundColor: Palette.secondary]))
        }
        let tag = { (text: String, color: UIColor) in
            marks.append(NSAttributedString(string: (marks.length > 0 ? "  " : "") + text, attributes: [.font: Fonts.ui(.sansMedium, TypeScale.size(12.5)), .foregroundColor: color]))
        }
        if e.resolved { tag("Resolved", Palette.success) }
        if e.outdated { tag("Outdated", Palette.tertiary) }
        detail.attributedText = marks
        detail.isHidden = marks.length == 0

        body.set(e.body)
        body.isHidden = e.body.isEmpty

        replies.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for reply in e.replies {
            let rule = UIView()
            rule.backgroundColor = Palette.hairline
            let who = UILabel()
            who.numberOfLines = 0
            who.attributedText = Self.head(reply.author.login, "replied", reply.atMs)
            let text = PullRequestMarkdownView()
            text.set(reply.body)
            let column = UIStackView(arrangedSubviews: [who, text])
            column.axis = .vertical
            column.spacing = 4
            let row = UIStackView(arrangedSubviews: [rule, column])
            row.spacing = 10
            rule.widthAnchor.constraint(equalToConstant: 2).isActive = true
            replies.addArrangedSubview(row)
        }
        replies.isHidden = e.replies.isEmpty
    }

    private static func head(_ login: String, _ verb: String, _ atMs: Int64) -> NSAttributedString {
        let size = TypeScale.size(14)
        let text = NSMutableAttributedString(string: login, attributes: [.font: Fonts.ui(.sansSemibold, size), .foregroundColor: Palette.text])
        text.append(NSAttributedString(string: " \(verb)", attributes: [.font: Fonts.ui(.sans, size), .foregroundColor: Palette.secondary]))
        if atMs > 0 {
            text.append(NSAttributedString(string: " · \(PullRequestViewController.ago(atMs))", attributes: [.font: Fonts.ui(.sans, size), .foregroundColor: Palette.tertiary]))
        }
        return text
    }
}

/// The code's sideways scroll, shared by every line: a proxy scroll view under the table whose
/// pan moves onto it (bounce and momentum for free), its offset copied onto the visible lines.
final class SidewaysScroll: NSObject, UIScrollViewDelegate {
    private let table: DiffTableView
    private let proxy = UIScrollView()
    private var widest: CGFloat = 0

    init(table: DiffTableView) {
        self.table = table
        super.init()
        proxy.showsHorizontalScrollIndicator = false
        proxy.showsVerticalScrollIndicator = false
        // Sideways only: no insets or bounce to move it up and down, never the scroll-to-top one.
        proxy.contentInsetAdjustmentBehavior = .never
        proxy.alwaysBounceVertical = false
        proxy.scrollsToTop = false
        proxy.delegate = self
        table.sideways = proxy
    }

    var offset: CGFloat { proxy.contentOffset.x }

    func install(in view: UIView) {
        proxy.frame = view.bounds
        proxy.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.insertSubview(proxy, belowSubview: table)
        table.addGestureRecognizer(proxy.panGestureRecognizer)
    }

    /// The edge swipe back first; the swipe back from anywhere (iOS 26) only once the code
    /// declines the drag (upright, or rightward at its left edge).
    func yield(to nav: UINavigationController?) {
        if let edge = nav?.interactivePopGestureRecognizer { proxy.panGestureRecognizer.require(toFail: edge) }
        nav?.interactiveContentPopGestureRecognizer?.require(toFail: proxy.panGestureRecognizer)
    }

    func measure(_ files: [PullRequestDiffFile]) {
        let longest = files.lazy.flatMap(\.lines).map { $0.text.utf16.count }.max() ?? 0
        widest = CGFloat(longest) * PullRequestDiffLineCell.charWidth + 12
    }

    /// How far the code can go: its widest line past the room beside the numbers.
    func fit(enabled: Bool) {
        let extra = enabled ? max(0, widest - (table.bounds.width - PullRequestDiffLineCell.gutter)) : 0
        let size = CGSize(width: proxy.bounds.width + extra, height: proxy.bounds.height)
        if proxy.contentSize != size { proxy.contentSize = size }
        table.allowsSideways = extra > 0
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        for case let cell as PullRequestDiffLineCell in table.visibleCells { cell.shift = offset }
    }
}

/// An image file's preview in a diff: loaded once (cached by `key`), fitted to the width and
/// never wider than its own pixels; the table relaid when it arrives.
final class DiffImageCell: UITableViewCell {
    private static let cache = NSCache<NSString, UIImage>()
    private let picture = UIImageView()
    private let note = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var ratio: NSLayoutConstraint?
    private var widthCap: NSLayoutConstraint?
    private var key = ""
    private var task: Task<Void, Never>?

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        plainBackground(self)
        picture.contentMode = .scaleAspectFit
        picture.layer.cornerRadius = 8
        picture.clipsToBounds = true
        picture.isUserInteractionEnabled = true
        picture.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(openImage)))
        note.font = Fonts.ui(.sans, TypeScale.size(14))
        note.textColor = Palette.secondary
        note.numberOfLines = 0
        for v in [picture, note, spinner] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(v)
        }
        let fill = picture.widthAnchor.constraint(equalTo: contentView.layoutMarginsGuide.widthAnchor)
        fill.priority = .defaultHigh
        NSLayoutConstraint.activate([
            fill,
            picture.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            picture.trailingAnchor.constraint(lessThanOrEqualTo: contentView.layoutMarginsGuide.trailingAnchor),
            picture.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 10),
            picture.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -10),
            picture.heightAnchor.constraint(lessThanOrEqualToConstant: 420),
            note.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            note.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            note.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            spinner.centerXAnchor.constraint(equalTo: contentView.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
        fit(width: 1, height: 1, fixed: 120)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func prepareForReuse() {
        super.prepareForReuse()
        task?.cancel()
    }

    func configure(key: String, in table: UITableView, load: @escaping () async throws -> Data) {
        self.key = key
        note.isHidden = true
        if let image = Self.cache.object(forKey: key as NSString) {
            spinner.stopAnimating()
            show(image)
            return
        }
        picture.image = nil
        fit(width: 1, height: 1, fixed: 120)
        spinner.startAnimating()
        task = Task { @MainActor [weak self, weak table] in
            var failure = "It isn't an image this phone can draw."
            var image: UIImage?
            do { image = UIImage(data: try await load()) } catch { failure = PullRequestViewController.message(error) }
            guard !Task.isCancelled, let self, self.key == key else { return }
            self.spinner.stopAnimating()
            if let image {
                Self.cache.setObject(image, forKey: key as NSString)
                self.show(image)
            } else {
                self.note.text = "Couldn't load the image. \(failure)"
                self.note.isHidden = false
            }
            UIView.performWithoutAnimation { table?.performBatchUpdates(nil) }
        }
    }

    @objc private func openImage() {
        guard let image = picture.image, let vc = findViewController() else { return }
        vc.present(ImageViewer(image: image, source: picture), animated: true)
    }

    private func show(_ image: UIImage) {
        picture.image = image
        let scale = traitCollection.displayScale > 0 ? traitCollection.displayScale : 3
        fit(width: image.size.width * image.scale / scale, height: image.size.height * image.scale / scale, fixed: nil)
    }

    /// Height from the width by the image's ratio (or `fixed` while it loads); at most its own width.
    private func fit(width: CGFloat, height: CGFloat, fixed: CGFloat?) {
        ratio?.isActive = false
        widthCap?.isActive = false
        ratio = fixed.map { picture.heightAnchor.constraint(equalToConstant: $0) }
            ?? picture.heightAnchor.constraint(equalTo: picture.widthAnchor, multiplier: height / max(width, 1))
        ratio?.priority = .init(999)
        ratio?.isActive = true
        if fixed == nil {
            widthCap = picture.widthAnchor.constraint(lessThanOrEqualToConstant: width)
            widthCap?.isActive = true
        }
    }
}

/// A table whose sideways drags go to `sideways` (the proxy's pan, attached here) and upright
/// ones to itself.
final class DiffTableView: UITableView {
    weak var sideways: UIScrollView?
    var allowsSideways = false

    override func gestureRecognizerShouldBegin(_ g: UIGestureRecognizer) -> Bool {
        guard allowsSideways, let pan = g as? UIPanGestureRecognizer,
              pan === panGestureRecognizer || pan === sideways?.panGestureRecognizer else {
            return super.gestureRecognizerShouldBegin(g)
        }
        let v = pan.velocity(in: self)
        let across = abs(v.x) > abs(v.y)
        if pan === panGestureRecognizer { return !across && super.gestureRecognizerShouldBegin(g) }
        // At the left edge a rightward drag is the swipe back's.
        return across && !(v.x > 0 && (sideways?.contentOffset.x ?? 0) <= 0)
    }
}

/// A file's sticky header: fold chevron, path, its size, and the Viewed box on the right.
final class PullRequestFileHeaderView: UITableViewHeaderFooterView {
    private let chevron = UIImageView()
    private let path = UILabel()
    private let stats = UILabel()
    private let box = UIButton(type: .system)
    private var toggle: (() -> Void)?
    private var markViewed: (() -> Void)?

    override init(reuseIdentifier: String?) {
        super.init(reuseIdentifier: reuseIdentifier)
        // Opaque, so lines slide under it; the chip tone sets it apart from them.
        var bg = UIBackgroundConfiguration.clear()
        bg.backgroundColor = Palette.background
        backgroundConfiguration = bg
        contentView.backgroundColor = Palette.chip
        chevron.preferredSymbolConfiguration = .init(pointSize: 12, weight: .semibold)
        chevron.tintColor = Palette.secondary
        chevron.contentMode = .center
        path.font = Fonts.ui(.monoMedium, TypeScale.size(13.5))
        path.textColor = Palette.text
        path.lineBreakMode = .byTruncatingHead
        path.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        for v in [stats, box] as [UIView] {
            v.setContentHuggingPriority(.required, for: .horizontal)
            v.setContentCompressionResistancePriority(.required, for: .horizontal)
        }
        box.setPreferredSymbolConfiguration(.init(pointSize: 19, weight: .regular), forImageIn: .normal)
        box.accessibilityLabel = "Viewed"
        box.addAction(UIAction { [weak self] _ in self?.markViewed?() }, for: .primaryActionTriggered)
        let rule = UIView()
        rule.backgroundColor = Palette.hairline
        let row = UIStackView(arrangedSubviews: [chevron, path, stats, box])
        row.spacing = 10
        row.alignment = .center
        row.setCustomSpacing(8, after: chevron)
        row.setCustomSpacing(12, after: stats)
        for v in [row, rule] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(v)
        }
        NSLayoutConstraint.activate([
            chevron.widthAnchor.constraint(equalToConstant: 14),
            box.widthAnchor.constraint(equalToConstant: 30),
            box.heightAnchor.constraint(equalToConstant: 30),
            row.leadingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.leadingAnchor),
            row.trailingAnchor.constraint(equalTo: contentView.layoutMarginsGuide.trailingAnchor),
            row.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 8),
            row.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -8),
            rule.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            rule.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            rule.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            rule.heightAnchor.constraint(equalToConstant: 0.5),
        ])
        contentView.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped)))
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func tapped() { toggle?() }

    func configure(_ file: PullRequestDiffFile, open: Bool, viewed: Bool, toggle: @escaping () -> Void, markViewed: @escaping () -> Void) {
        self.toggle = toggle
        self.markViewed = markViewed
        chevron.image = UIImage(systemName: open ? "chevron.down" : "chevron.right")
        path.text = file.oldPath.isEmpty ? file.path : "\(file.oldPath) → \(file.path)"
        stats.attributedText = PullRequestViewController.stats(file.additions, file.deletions, size: TypeScale.size(12.5))
        box.setImage(UIImage(systemName: viewed ? "checkmark.square.fill" : "square"), for: .normal)
        box.tintColor = viewed ? Palette.accent : Palette.secondary
        box.accessibilityTraits = viewed ? [.button, .selected] : .button
    }
}

/// One line of a patch: its number (one column, as the desktop: the new side's, a removed
/// line's old one), then the text unwrapped in the core's syntax colours, shifted by the shared
/// sideways scroll; tinted by what happened to it; a hunk header across.
final class PullRequestDiffLineCell: UITableViewCell {
    /// t3code's gutter mark: the line's git colour, solid, at the edge.
    private let bar = UIView()
    private let number = UILabel()
    private let clip = UIView()
    private let text = UILabel()
    private var numberWidth: NSLayoutConstraint!

    private static let font = Fonts.ui(.mono, TypeScale.size(14))
    private static let numberFont = Fonts.ui(.mono, TypeScale.size(12))
    private static let numberRoom = ceil(("00000" as NSString).size(withAttributes: [.font: numberFont]).width)
    static let height = ceil(font.lineHeight) + 3
    static let charWidth = ("0" as NSString).size(withAttributes: [.font: font]).width
    /// The room left of the code: the margin, the numbers and the gap after them.
    static let gutter = 6 + numberRoom + 10

    var shift: CGFloat = 0 {
        didSet { text.transform = CGAffineTransform(translationX: -shift, y: 0) }
    }

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        plainBackground(self)
        number.font = Self.numberFont
        number.textColor = Palette.tertiary
        number.textAlignment = .right
        clip.clipsToBounds = true
        text.font = Self.font
        text.lineBreakMode = .byClipping
        for v in [bar, number, clip] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(v)
        }
        text.translatesAutoresizingMaskIntoConstraints = false
        clip.addSubview(text)
        numberWidth = number.widthAnchor.constraint(equalToConstant: Self.numberRoom)
        // The row's height is fixed (`height`); the label's own may round past it.
        text.setContentCompressionResistancePriority(.defaultHigh, for: .vertical)
        NSLayoutConstraint.activate([
            numberWidth,
            bar.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            bar.topAnchor.constraint(equalTo: contentView.topAnchor),
            bar.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            bar.widthAnchor.constraint(equalToConstant: 3),
            number.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 6),
            clip.leadingAnchor.constraint(equalTo: number.trailingAnchor, constant: 10),
            clip.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            clip.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 1.5),
            clip.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -1.5),
            text.leadingAnchor.constraint(equalTo: clip.leadingAnchor),
            text.topAnchor.constraint(equalTo: clip.topAnchor),
            text.bottomAnchor.constraint(equalTo: clip.bottomAnchor),
            number.firstBaselineAnchor.constraint(equalTo: text.firstBaselineAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(_ line: PullRequestDiffLine) {
        let hunk = line.kind == .hunk
        numberWidth.constant = hunk ? 0 : Self.numberRoom
        number.text = (line.newLine ?? line.oldLine).map(String.init)
        let body = NSMutableAttributedString(string: line.text.isEmpty ? " " : line.text, attributes: [
            .font: Self.font, .foregroundColor: hunk ? Palette.secondary : Palette.text,
        ])
        let length = body.length
        for span in line.spans where span.end <= length && span.start < span.end {
            body.addAttribute(.foregroundColor, value: Palette.color(span.color), range: NSRange(location: Int(span.start), length: Int(span.end - span.start)))
        }
        text.attributedText = body
        bar.backgroundColor = switch line.kind {
        case .added: Palette.success
        case .removed: Palette.danger
        case .hunk, .context: .clear
        }
        contentView.backgroundColor = switch line.kind {
        case .added: Palette.success.withAlphaComponent(0.13)
        case .removed: Palette.danger.withAlphaComponent(0.13)
        case .hunk: Palette.accentSoft
        case .context: .clear
        }
    }
}

/// A comment for the conversation, sent from a sheet; stays open with the error when it fails.
private final class PullRequestCommentController: UIViewController {
    private let send: (String) async -> String?
    private let input = UITextView()
    private let quote: NSAttributedString?

    init(title: String = "Comment", subtitle: String? = nil, quote: NSAttributedString? = nil, send: @escaping (String) async -> String?) {
        self.send = send
        self.quote = quote
        super.init(nibName: nil, bundle: nil)
        self.title = title
        navigationItem.subtitle = subtitle
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        input.font = Fonts.ui(.sans, TypeScale.size(16))
        input.textColor = Palette.text
        input.backgroundColor = .clear
        input.textContainerInset = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        input.keyboardDismissMode = .interactive
        // What the comment is on: the file and its line, in a box over the text.
        let box = UIView()
        box.backgroundColor = Palette.codeBackground
        box.layer.cornerRadius = 14
        box.isHidden = quote == nil
        let label = UILabel()
        label.attributedText = quote
        label.numberOfLines = 4
        label.lineBreakMode = .byTruncatingTail
        for (v, parent) in [(box, view!), (label, box), (input, view!)] {
            v.translatesAutoresizingMaskIntoConstraints = false
            parent.addSubview(v)
        }
        NSLayoutConstraint.activate([
            box.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            box.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            box.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: quote == nil ? 0 : 8),
            label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14),
            label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14),
            label.topAnchor.constraint(equalTo: box.topAnchor, constant: 12),
            label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -12),
            input.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            input.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            input.topAnchor.constraint(equalTo: quote == nil ? view.safeAreaLayoutGuide.topAnchor : box.bottomAnchor, constant: 4),
            input.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        setSending(false)
        input.becomeFirstResponder()
    }

    private func setSending(_ on: Bool) {
        if on {
            let spin = UIActivityIndicatorView(style: .medium)
            spin.startAnimating()
            navigationItem.rightBarButtonItem = UIBarButtonItem(customView: spin)
        } else {
            let item = UIBarButtonItem(title: "Send", style: .prominent, target: nil, action: nil)
            item.primaryAction = UIAction(title: "Send") { [weak self] _ in self?.submit() }
            navigationItem.rightBarButtonItem = item
        }
        input.isEditable = !on
    }

    private func submit() {
        let body = input.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else { return }
        setSending(true)
        Task { @MainActor [weak self] in
            guard let self else { return }
            if let failure = await self.send(body) {
                self.setSending(false)
                let alert = UIAlertController(title: "Couldn't comment", message: failure, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                self.present(alert, animated: true)
            } else {
                self.dismiss(animated: true)
            }
        }
    }
}
