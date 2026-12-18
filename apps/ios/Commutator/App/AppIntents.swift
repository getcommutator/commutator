import AppIntents
import CoreSpotlight
import Foundation

// Siri, Shortcuts and Spotlight. Not Labs: they act for the person only, on
// what this phone already shows, and give an agent nothing.

// MARK: - Catalog

/// What Siri, Shortcuts and Spotlight know of the workspace: written to the
/// App Group as it changes, read by intents without starting the core.
struct AppCatalog: Codable, Equatable {
    struct Chat: Codable, Equatable {
        var id: String
        var title: String
        var project: String?
        /// working, awaiting, errored, completed or idle.
        var status: String
    }

    struct Project: Codable, Equatable {
        var id: String
        var name: String
        var device: String
    }

    struct Automation: Codable, Equatable {
        var id: String
        var name: String
        var deviceId: String
    }

    var chats: [Chat] = []
    var projects: [Project] = []
    var automations: [Automation] = []
    var at = Date.distantPast

    static var file: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: PhoneWidgetStore.appGroup)?
            .appendingPathComponent("catalog.json")
    }

    static func load() -> AppCatalog {
        guard let file, let data = try? Data(contentsOf: file) else { return AppCatalog() }
        return (try? JSONDecoder().decode(AppCatalog.self, from: data)) ?? AppCatalog()
    }

    private static var saved: AppCatalog?
    private static let index = CSSearchableIndex(name: "chats")

    /// Saves it if it changed, and keeps Spotlight's chats in step: a chat
    /// archived or deleted (gone from the list) leaves the index.
    static func publish(_ new: AppCatalog) {
        var old = saved ?? load()
        old.at = new.at
        guard old != new || saved == nil else { return }
        saved = new
        if let file, let data = try? JSONEncoder().encode(new) { try? data.write(to: file, options: .atomic) }
        func key(_ c: Chat) -> String { "\(c.title)\u{1}\(c.project ?? "")" }
        let before = Dictionary(old.chats.map { ($0.id, key($0)) }, uniquingKeysWith: { a, _ in a })
        let after = Dictionary(new.chats.map { ($0.id, key($0)) }, uniquingKeysWith: { a, _ in a })
        let gone = before.keys.filter { after[$0] == nil }
        let changed = new.chats.filter { before[$0.id] != after[$0.id] }.map(ChatEntity.init)
        // Status only changes what Check Agents says: the index and Siri's
        // parameter list stay as they are.
        let namesChanged = !gone.isEmpty || !changed.isEmpty || old.automations != new.automations
        Task {
            if !gone.isEmpty { try? await index.deleteAppEntities(identifiedBy: gone, ofType: ChatEntity.self) }
            if !changed.isEmpty { try? await index.indexAppEntities(changed) }
        }
        if namesChanged { CommutatorShortcuts.updateAppShortcutParameters() }
    }

    /// Signed out: nothing of the account stays for Siri or Spotlight.
    static func clear() {
        saved = AppCatalog()
        if let file { try? FileManager.default.removeItem(at: file) }
        index.deleteAllSearchableItems()
        CommutatorShortcuts.updateAppShortcutParameters()
    }
}

// MARK: - Entities

struct ChatEntity: IndexedEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Chat"
    static let defaultQuery = ChatQuery()

    let id: String
    let title: String
    let project: String?

    init(_ chat: AppCatalog.Chat) {
        id = chat.id
        title = chat.title
        project = chat.project
    }

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(title)", subtitle: project.map { "\($0)" })
    }
}

struct ChatQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [ChatEntity] {
        AppCatalog.load().chats.filter { identifiers.contains($0.id) }.map(ChatEntity.init)
    }

    func entities(matching string: String) async throws -> [ChatEntity] {
        AppCatalog.load().chats.filter { $0.title.localizedCaseInsensitiveContains(string) }.map(ChatEntity.init)
    }

    func suggestedEntities() async throws -> [ChatEntity] {
        AppCatalog.load().chats.prefix(30).map(ChatEntity.init)
    }
}

struct ProjectEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Project"
    static let defaultQuery = ProjectQuery()

    let id: String
    let name: String
    let device: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(device)")
    }
}

struct ProjectQuery: EntityQuery {
    func entities(for identifiers: [String]) async throws -> [ProjectEntity] {
        try await suggestedEntities().filter { identifiers.contains($0.id) }
    }

    func suggestedEntities() async throws -> [ProjectEntity] {
        AppCatalog.load().projects.map { ProjectEntity(id: $0.id, name: $0.name, device: $0.device) }
    }
}

struct AutomationEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Automation"
    static let defaultQuery = AutomationQuery()

    let id: String
    let name: String
    let deviceId: String

    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct AutomationQuery: EntityQuery {
    func entities(for identifiers: [String]) async throws -> [AutomationEntity] {
        try await suggestedEntities().filter { identifiers.contains($0.id) }
    }

    func suggestedEntities() async throws -> [AutomationEntity] {
        AppCatalog.load().automations.map { AutomationEntity(id: $0.id, name: $0.name, deviceId: $0.deviceId) }
    }
}

// MARK: - Into the app

/// What an intent asks the running app to do: handed over in its own process
/// (never a URL another app could open), held until the core is up.
enum IntentRequest {
    case open(chat: String)
    case send(chat: String, text: String)
    case newChat(project: String, text: String)
    case run(automation: String, deviceId: String, name: String)

    @MainActor private static var pending: [IntentRequest] = []
    /// The app's, once it's signed in; false: not now, keep it.
    @MainActor static var handler: (@MainActor (IntentRequest) -> Bool)?

    @MainActor static func submit(_ request: IntentRequest) {
        if handler?(request) != true { pending.append(request) }
    }

    @MainActor static func drain() {
        let all = pending
        pending = []
        all.forEach(submit)
    }
}

// MARK: - Intents

struct OpenChatIntent: OpenIntent {
    static let title: LocalizedStringResource = "Open Chat"
    static let description = IntentDescription("Opens a chat in Commutator.")

    @Parameter(title: "Chat") var target: ChatEntity

    @MainActor func perform() async throws -> some IntentResult {
        IntentRequest.submit(.open(chat: target.id))
        return .result()
    }
}

struct SendMessageIntent: AppIntent {
    static let title: LocalizedStringResource = "Send Message"
    static let description = IntentDescription("Sends a message to a chat and opens it.")
    static let openAppWhenRun = true

    @Parameter(title: "Chat") var chat: ChatEntity
    @Parameter(title: "Message", inputOptions: String.IntentInputOptions(multiline: true)) var text: String

    static var parameterSummary: some ParameterSummary { Summary("Send \(\.$text) to \(\.$chat)") }

    @MainActor func perform() async throws -> some IntentResult {
        IntentRequest.submit(.send(chat: chat.id, text: text))
        return .result()
    }
}

struct NewChatIntent: AppIntent {
    static let title: LocalizedStringResource = "New Chat"
    static let description = IntentDescription("Starts a chat in a project with a first message, on the model last picked there.")
    static let openAppWhenRun = true

    @Parameter(title: "Project") var project: ProjectEntity
    @Parameter(title: "Message", inputOptions: String.IntentInputOptions(multiline: true)) var text: String

    static var parameterSummary: some ParameterSummary { Summary("Start a chat in \(\.$project): \(\.$text)") }

    @MainActor func perform() async throws -> some IntentResult {
        IntentRequest.submit(.newChat(project: project.id, text: text))
        return .result()
    }
}

struct RunAutomationIntent: AppIntent {
    static let title: LocalizedStringResource = "Run Automation"
    static let description = IntentDescription("Runs an automation now, as its Run now button.")
    static let openAppWhenRun = true

    @Parameter(title: "Automation") var automation: AutomationEntity

    static var parameterSummary: some ParameterSummary { Summary("Run \(\.$automation)") }

    @MainActor func perform() async throws -> some IntentResult {
        IntentRequest.submit(.run(automation: automation.id, deviceId: automation.deviceId, name: automation.name))
        return .result()
    }
}

struct CheckAgentsIntent: AppIntent {
    static let title: LocalizedStringResource = "Check Agents"
    static let description = IntentDescription("Says who is waiting for you, how many agents are working and how many failed.")

    func perform() async throws -> some IntentResult & ProvidesDialog {
        .result(dialog: IntentDialog(stringLiteral: Self.summary(AppCatalog.load())))
    }

    /// In Russian or English, as the app runs.
    static func summary(_ catalog: AppCatalog, now: Date = .now, ru: Bool = Bundle.main.preferredLocalizations.first == "ru") -> String {
        guard catalog.at != .distantPast else {
            return ru ? "Commutator ещё не синхронизировался. Откройте его один раз." : "Commutator hasn't synced yet. Open it once."
        }
        let waiting = catalog.chats.filter { $0.status == "awaiting" }.map(\.title)
        let working = catalog.chats.filter { $0.status == "working" }.count
        let failed = catalog.chats.filter { $0.status == "errored" }.count
        var names = waiting.prefix(3).map { ru ? "«\($0)»" : "“\($0)”" }.joined(separator: ", ")
        if waiting.count > 3 { names += ru ? " и ещё \(waiting.count - 3)" : " and \(waiting.count - 3) more" }
        var out = waiting.isEmpty
            ? (ru ? "Никто не ждёт ответа." : "Nobody is waiting for you.")
            : (ru ? "Ждут ответа: \(names)." : "Waiting for you: \(names).")
        out += ru ? " Работают: \(working). С ошибкой: \(failed)." : " Working: \(working). Failed: \(failed)."
        // ponytail: the app's last look; the engine isn't asked from here.
        if now.timeIntervalSince(catalog.at) > 600 {
            let ago = RelativeDateTimeFormatter()
            ago.locale = Locale(identifier: ru ? "ru" : "en")
            out += ru ? " Данные \(ago.localizedString(for: catalog.at, relativeTo: now))." : " As of \(ago.localizedString(for: catalog.at, relativeTo: now))."
        }
        return out
    }
}

// MARK: - Siri and Shortcuts

struct CommutatorShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: CheckAgentsIntent(), phrases: [
            "Check my agents in \(.applicationName)",
            "What are my agents doing in \(.applicationName)",
        ], shortTitle: "Check Agents", systemImageName: "person.2.wave.2")
        AppShortcut(intent: OpenChatIntent(), phrases: [
            "Open \(\.$target) in \(.applicationName)",
            "Open a chat in \(.applicationName)",
        ], shortTitle: "Open Chat", systemImageName: "bubble.left")
        AppShortcut(intent: SendMessageIntent(), phrases: [
            "Send a message in \(.applicationName)",
        ], shortTitle: "Send Message", systemImageName: "paperplane")
        AppShortcut(intent: NewChatIntent(), phrases: [
            "Start a chat in \(.applicationName)",
        ], shortTitle: "New Chat", systemImageName: "square.and.pencil")
        AppShortcut(intent: RunAutomationIntent(), phrases: [
            "Run \(\.$automation) in \(.applicationName)",
            "Run an automation in \(.applicationName)",
        ], shortTitle: "Run Automation", systemImageName: "play")
    }
}
