import UIKit

/// The desktop's Files panel on a phone, read-only: one folder of a chat's (or project's)
/// checkout a screen, folders first; a folder pushes the next, a file its viewer. The bar's
/// search finds files anywhere in the checkout.
final class ProjectFilesViewController: UITableViewController, UISearchResultsUpdating {
    private let app: AppModel
    private let scope: FilesScope
    private let directory: String
    private var entries: [WorkspaceItem] = []
    private var found: [WorkspaceItem]?
    private var note: String?
    private var task: Task<Void, Never>?
    private var searchTask: Task<Void, Never>?

    init(app: AppModel, scope: FilesScope, directory: String = "", title: String = "Files") {
        self.app = app
        self.scope = scope
        self.directory = directory
        super.init(style: .plain)
        self.title = directory.isEmpty ? title : (directory as NSString).lastPathComponent
        if !directory.isEmpty { navigationItem.subtitle = (directory as NSString).deletingLastPathComponent }
        hidesBottomBarWhenPushed = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "item")
        tableView.refreshControl = UIRefreshControl(frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })
        let search = UISearchController(searchResultsController: nil)
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Search files"
        search.searchBar.autocapitalizationType = .none
        search.searchBar.autocorrectionType = .no
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = true
        load()
    }

    private func load() {
        guard let client = app.client else { return show(note: "Not connected to your server.") }
        task?.cancel()
        if entries.isEmpty { show(note: "Loading…") }
        task = Task { @MainActor [weak self, scope, directory] in
            do {
                let folder = try await client.workspaceFolder(scope: scope, directory: directory)
                guard !Task.isCancelled, let self else { return }
                self.entries = folder.entries
                self.show(note: folder.entries.isEmpty ? "This folder is empty." : folder.truncated ? "The host listed only part of this folder." : nil)
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.show(note: "\(PullRequestViewController.message(error))\nPull to try again.")
            }
        }
    }

    private func show(note: String?) {
        self.note = note
        refreshControl?.endRefreshing()
        tableView.reloadData()
    }

    func updateSearchResults(for searchController: UISearchController) {
        let query = searchController.searchBar.text?.trimmingCharacters(in: .whitespaces) ?? ""
        searchTask?.cancel()
        guard !query.isEmpty, let client = app.client else {
            found = nil
            return tableView.reloadData()
        }
        searchTask = Task { @MainActor [weak self, scope] in
            try? await Task.sleep(for: .milliseconds(200))
            guard !Task.isCancelled else { return }
            let hits = (try? await client.workspaceSearch(scope: scope, query: query)) ?? []
            guard !Task.isCancelled, let self else { return }
            self.found = hits
            self.tableView.reloadData()
        }
    }

    private var shown: [WorkspaceItem] { found ?? entries }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { 1 }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { shown.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        found.map { $0.isEmpty ? "No files match." : nil } ?? note
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let item = shown[indexPath.row]
        let cell = tableView.dequeueReusableCell(withIdentifier: "item", for: indexPath)
        cell.backgroundColor = .clear
        var c = UIListContentConfiguration.subtitleCell()
        c.text = item.name
        c.textProperties.font = Fonts.ui(.sans, TypeScale.size(16))
        c.textProperties.color = item.ignored ? Palette.tertiary : Palette.text
        // Search hits anywhere: the folder they're in under the name.
        if found != nil {
            c.secondaryText = (item.path as NSString).deletingLastPathComponent
            c.secondaryTextProperties.font = Fonts.ui(.sans, TypeScale.size(13))
            c.secondaryTextProperties.color = Palette.secondary
        }
        c.image = UIImage(named: fileIconName(path: item.path, isDir: item.isDir))
        c.imageProperties.maximumSize = CGSize(width: 20, height: 20)
        c.imageProperties.reservedLayoutSize = CGSize(width: 20, height: 20)
        cell.contentConfiguration = c
        cell.accessoryType = item.isDir ? .disclosureIndicator : .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let item = shown[indexPath.row]
        let next: UIViewController = item.isDir
            ? ProjectFilesViewController(app: app, scope: scope, directory: item.path)
            : FileViewController(app: app, scope: scope, path: item.path)
        navigationController?.pushViewController(next, animated: true)
    }
}

/// One file of the checkout as it is on disk: its lines numbered and syntax-coloured, unwrapped
/// and scrolling sideways together (the diff screens' table), or its picture.
final class FileViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private let app: AppModel
    private let scope: FilesScope
    private let path: String
    /// A link's `#L<n>`: scrolled to once loaded.
    private var line: Int?
    private let table = DiffTableView(frame: .zero, style: .plain)
    private lazy var sideways = SidewaysScroll(table: table)
    private let placeholder = UILabel()
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var loaded: WorkspaceFile?
    private var rows: [Row] = []
    private var task: Task<Void, Never>?

    private enum Row {
        case line(Int)
        case note(String)
        case image
    }

    init(app: AppModel, scope: FilesScope, path: String, line: Int? = nil) {
        self.app = app
        self.scope = scope
        self.path = path
        self.line = line
        super.init(nibName: nil, bundle: nil)
        title = (path as NSString).lastPathComponent
        let folder = (path as NSString).deletingLastPathComponent
        navigationItem.subtitle = folder.isEmpty ? nil : folder
        hidesBottomBarWhenPushed = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        navigationItem.largeTitleDisplayMode = .never
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Copy Path", image: UIImage(systemName: "doc.on.doc"), primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            UIPasteboard.general.string = self.path
            Toast.show("Path copied", in: self.view.window)
        })
        table.backgroundColor = .clear
        table.separatorStyle = .none
        table.dataSource = self
        table.delegate = self
        table.estimatedRowHeight = PullRequestDiffLineCell.height
        table.refreshControl = UIRefreshControl(frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })
        table.register(PullRequestDiffLineCell.self, forCellReuseIdentifier: "line")
        table.register(DiffImageCell.self, forCellReuseIdentifier: "image")
        table.register(UITableViewCell.self, forCellReuseIdentifier: "note")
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

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        sideways.yield(to: navigationController)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        sideways.fit(enabled: true)
    }

    private func load() {
        guard let client = app.client else { return fail("Not connected to your server.") }
        task?.cancel()
        if loaded == nil { spinner.startAnimating() }
        task = Task { @MainActor [weak self, scope, path] in
            do {
                let file = try await client.workspaceFile(scope: scope, path: path)
                guard !Task.isCancelled, let self else { return }
                self.show(file)
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.fail("\(PullRequestViewController.message(error))\nPull to try again.")
            }
        }
    }

    private func fail(_ message: String) {
        spinner.stopAnimating()
        table.refreshControl?.endRefreshing()
        if loaded == nil {
            placeholder.text = message
            placeholder.isHidden = false
        }
    }

    private func show(_ file: WorkspaceFile) {
        spinner.stopAnimating()
        table.refreshControl?.endRefreshing()
        placeholder.isHidden = true
        loaded = file
        sideways.measure([file.file])
        var out: [Row] = []
        if file.file.image { out.append(.image) } else if file.file.binary { out.append(.note("Binary file not shown.")) }
        out += file.file.lines.indices.map(Row.line)
        if file.file.truncated { out.append(.note("The rest of this file is too long for here.")) }
        if out.isEmpty { out.append(.note("This file is empty.")) }
        rows = out
        sideways.fit(enabled: true)
        table.reloadData()
        if let line, line > 0, line <= file.file.lines.count {
            self.line = nil
            table.layoutIfNeeded()
            table.scrollToRow(at: IndexPath(row: line - 1, section: 0), at: .middle, animated: false)
        }
    }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rows.count }

    func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
        if case .line = rows[indexPath.row] { return PullRequestDiffLineCell.height }
        return UITableView.automaticDimension
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        switch rows[indexPath.row] {
        case let .line(l):
            let cell = tableView.dequeueReusableCell(withIdentifier: "line", for: indexPath) as! PullRequestDiffLineCell
            if let loaded { cell.configure(loaded.file.lines[l]) }
            cell.shift = sideways.offset
            return cell
        case .image:
            let cell = tableView.dequeueReusableCell(withIdentifier: "image", for: indexPath) as! DiffImageCell
            guard let client = app.client, let loaded else { return cell }
            let scope = scope, path = path, checkout = loaded.checkoutId
            cell.configure(key: "files|\(checkout)|\(path)|\(loaded.size)", in: tableView) {
                try await client.workspaceImage(scope: scope, checkoutId: checkout, path: path)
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
