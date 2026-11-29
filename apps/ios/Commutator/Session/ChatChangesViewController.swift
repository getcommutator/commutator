import UIKit

/// A chat's changes, the desktop's Changes panel on a phone: Working tree (uncommitted) or
/// Latest turn, a section per file under its sticky header with the Viewed box, the lines
/// unwrapped in syntax colours and scrolling sideways together past their numbers.
// ponytail: the pull request screen's Code tab runs the same table; a shared pane once a
// third diff screen turns up.
final class ChatChangesViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private let app: AppModel
    private let chatId: String
    private let table = DiffTableView(frame: .zero, style: .plain)
    private let sideways = UIScrollView()
    private let scope = UISegmentedControl(items: ["Working Tree", "Latest Turn"])
    private let placeholder = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)

    private var changes: ChatChanges?
    private var failure: String?
    private var task: Task<Void, Never>?
    private var collapsed: Set<Int> = []
    /// Each file's rows, a section each; rebuilt by `reload`.
    private var sections: [[Row]] = []
    private var widest: CGFloat = 0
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
    private var latestTurn: Bool { scope.selectedSegmentIndex == 1 }
    private var viewedKey: String { "chatViewed:\(chatId):\(latestTurn ? "turn" : "tree")" }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never
        scope.selectedSegmentIndex = 0
        scope.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            self.changes = nil
            self.load()
        }, for: .valueChanged)
        navigationItem.titleView = scope

        table.backgroundColor = .clear
        table.separatorStyle = .none
        table.dataSource = self
        table.delegate = self
        table.sectionHeaderTopPadding = 0
        table.estimatedRowHeight = PullRequestDiffLineCell.height
        table.refreshControl = UIRefreshControl(frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })
        table.register(PullRequestDiffLineCell.self, forCellReuseIdentifier: "line")
        table.register(UITableViewCell.self, forCellReuseIdentifier: "note")
        table.register(PullRequestFileHeaderView.self, forHeaderFooterViewReuseIdentifier: "file")
        for v in [sideways, table] as [UIScrollView] {
            v.frame = view.bounds
            v.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            view.addSubview(v)
        }
        sideways.showsHorizontalScrollIndicator = false
        sideways.showsVerticalScrollIndicator = false
        sideways.contentInsetAdjustmentBehavior = .never
        sideways.alwaysBounceVertical = false
        sideways.isDirectionalLockEnabled = true
        sideways.scrollsToTop = false
        sideways.delegate = self
        table.sideways = sideways.panGestureRecognizer
        table.addGestureRecognizer(sideways.panGestureRecognizer)
        setContentScrollView(table)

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

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if let back = navigationController?.interactivePopGestureRecognizer { sideways.panGestureRecognizer.require(toFail: back) }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        fitSideways()
    }

    private func fitSideways() {
        let extra = max(0, widest - (table.bounds.width - PullRequestDiffLineCell.gutter))
        let size = CGSize(width: sideways.bounds.width + extra, height: sideways.bounds.height)
        if sideways.contentSize != size { sideways.contentSize = size }
        table.allowsSideways = extra > 0
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard scrollView === sideways else { return }
        for case let cell as PullRequestDiffLineCell in table.visibleCells { cell.shift = sideways.contentOffset.x }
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
        let id = chatId, turn = latestTurn
        task = Task { @MainActor [weak self] in
            do {
                let c = try await client.chatChanges(chatId: id, latestTurn: turn)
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
        failure = nil
        viewed = Set(UserDefaults.standard.stringArray(forKey: viewedKey) ?? [])
        // A long diff opens folded, a file at a time; a short one open; viewed files folded.
        if first {
            collapsed = c.files.count > 15
                ? Set(c.files.indices)
                : Set(c.files.indices.filter { c.files[$0].lines.count > 400 || viewed.contains(c.files[$0].path) })
        }
        let longest = c.files.lazy.flatMap(\.lines).map { $0.text.utf16.count }.max() ?? 0
        widest = CGFloat(longest) * PullRequestDiffLineCell.charWidth + 12
        reload()
    }

    private func reload() {
        if let failure, changes == nil {
            placeholder.text = "\(failure)\nPull to try again."
            placeholder.isHidden = false
        } else if let changes, changes.files.isEmpty {
            placeholder.text = latestTurn ? "No changes in the latest turn." : "No uncommitted changes."
            placeholder.isHidden = false
        } else {
            placeholder.isHidden = true
        }
        sections = files.indices.map(rows)
        fitSideways()
        table.reloadData()
    }

    // MARK: Files

    private enum Row {
        case line(Int)
        case note(String)
    }

    private func rows(_ i: Int) -> [Row] {
        guard !collapsed.contains(i) else { return [] }
        let file = files[i]
        var out: [Row] = []
        if file.binary { out.append(.note("Binary file not shown.")) }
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
            cell.shift = sideways.contentOffset.x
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
