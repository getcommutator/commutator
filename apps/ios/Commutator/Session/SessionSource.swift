import UIKit

/// Composer-facing state of a session (the transcript itself flows Rust→Rust
/// into the layout engine and never crosses FFI as rows).
struct SessionChrome: Equatable {
    enum Banner: Equatable {
        case none
        case working(since: Date?, word: String)
        case sending
        case offline
        case reconnecting(in: Int)
        /// "Connecting…" / "Updating…": what's shown may be behind.
        case syncing(String)
        case notDelivered
        case failed(String)
        case editing
    }

    struct Question: Equatable {
        let id: String
        let header: String
        let text: String
        let options: [String]
        let multiSelect: Bool
        var prefill: String? = nil
        var multiline: Bool = false
    }

    /// A credential the agent asks for; the person answers on any device.
    struct SecretPrompt: Equatable {
        struct Field: Equatable {
            let name: String
            let label: String
            let secret: Bool
        }
        let requestId: String
        let label: String
        let reason: String
        let url: URL?
        let fields: [Field]
    }

    /// Attachment upload progress (0…1) while images are escorted to the
    /// host — drawn as a ring on the pending thumbnails, not a banner.
    var uploadProgress: Double?

    struct QueuedItem: Equatable {
        let id: String
        let text: String
        let thumbnail: UIImage?
        let gate: String?
    }

    var title = ""
    var subtitle = ""
    var running = false
    var canSteer = false
    var placeholder = "Message"
    var chips: [ComposerChip] = []
    var banner: Banner = .none
    var questions: (requestId: String, items: [Question])?
    var secret: SecretPrompt?
    var queue: [QueuedItem] = []
    /// The chat's open guest link, while it has one.
    var guest: GuestTray?
    var error: String?
    /// What to say in place of an empty transcript, if anything.
    var emptyNotice: EmptyNotice?

    /// A guest link as its owner sees it: who opened it, until when, and
    /// the guest's messages waiting for Send or Dismiss.
    struct GuestTray: Equatable {
        struct Request: Equatable {
            let id: String
            /// The text on one line, the attached files' names after it.
            let line: String
        }
        /// Nil until someone opens the link.
        let guestName: String?
        let expiresAt: Date
        let autoSend: Bool
        let requests: [Request]
    }

    /// A chat this device has nothing of. Anything it has stored always shows.
    enum EmptyNotice: Equatable {
        case syncing
        case reconnecting
        case offline
        case hostAway

        var text: String {
            switch self {
            case .syncing: "Syncing…"
            case .reconnecting: "Reconnecting…"
            case .offline: "Offline — this chat loads when you're back online"
            case .hostAway: "This chat lives on another device — it loads when that device is back online"
            }
        }

        /// Waiting on something this app is doing. Otherwise a spinner would promise
        /// progress that isn't happening, and it gets the dot the composer uses.
        var isWorking: Bool { self == .syncing || self == .reconnecting }
    }

    static func == (a: SessionChrome, b: SessionChrome) -> Bool {
        a.title == b.title && a.subtitle == b.subtitle && a.running == b.running && a.canSteer == b.canSteer
            && a.placeholder == b.placeholder && a.chips == b.chips && a.banner == b.banner
            && a.questions?.requestId == b.questions?.requestId && a.questions?.items == b.questions?.items
            && a.secret == b.secret && a.queue == b.queue && a.guest == b.guest && a.error == b.error && a.emptyNotice == b.emptyNotice
    }
}

/// A session's data + commands, independent of where it comes from.
protocol SessionSource: AnyObject {
    var chrome: SessionChrome { get }
    var onChange: (() -> Void)? { get set }
    /// Bind the Rust layout engine to this session's transcript.
    func attach(_ engine: TranscriptView)
    func detach()
    /// The session's screen is showing again (another copy may have detached).
    func reattach()
    /// False when the message wasn't taken (it stays in the composer).
    @discardableResult
    func send(text: String, images: [StagedImage], mode: DeliveryMode) -> Bool
    func stop()
    func answer(requestId: String, answers: [(questionId: String, labels: [String])])
    /// nil declines. False when the core did not take it.
    func answerSecret(requestId: String, values: [String: String]?) -> Bool
    func queueAction(_ id: String, _ action: QueueAction)
    func retryDelivery()
    /// Lease a queued message for editing; returns its text when acquired.
    func beginEdit(_ id: String) async -> String?
    /// Commit (text) or cancel (nil) the active edit.
    func finishEdit(text: String?) async
    /// Menu for a composer chip (model, effort, branch…), or nil.
    func chipMenu(_ id: String) -> UIMenu?
    /// The model picker sheet, when this source has one (else the model
    /// chip's menu).
    func modelPicker() -> UIViewController?
    func loadImage(_ reference: String, into view: UIImageView)
    /// An attachment's picture, for opening it full size (an image chip).
    func image(_ reference: String) async -> UIImage?
    /// Workspace files for `@` mentions.
    func searchFiles(_ query: String) async -> [FileMatch]
    /// End the chat's guest link.
    func stopGuestShare() async throws
    /// Send one of the guest's waiting messages to the agent, or dismiss it.
    func resolveGuestRequest(id: String, send: Bool) async throws
    /// Send the guest's messages to the agent as they arrive.
    func setGuestAutoSend(_ on: Bool) async throws
}

enum QueueAction {
    case sendNow
    case edit
    case moveUp
    case moveDown
    case remove
}

/// Scripted source over fixture markdown (lab + UI tests until the core's
/// demo session lands).
final class FixtureSessionSource: SessionSource {
    private(set) var chrome = SessionChrome()
    var onChange: (() -> Void)?
    private weak var engine: TranscriptView?
    private var entries: [DebugEntry] = []
    private var timer: Timer?
    private let fixture = layoutFixtureMarkdown()

    init(title: String, subtitle: String) {
        chrome.title = title
        chrome.subtitle = subtitle
        chrome.placeholder = "Message Claude"
        chrome.chips = [
            ComposerChip(id: "model", title: "Opus 4.5", symbol: nil, icon: BrandMarks.image(for: "claude-code", side: 13)),
            ComposerChip(id: "effort", title: "High", symbol: "gauge.with.dots.needle.67percent"),
            ComposerChip(id: "branch", title: "ios-rewrite", symbol: nil, icon: BranchIcon.sized()),
        ]
        for i in 0..<3 {
            entries.append(DebugEntry(id: "u\(i)", user: true, text: TranscriptLabViewController.prompts[i], streaming: false))
            entries.append(DebugEntry(id: "a\(i)", user: false, text: fixture, streaming: false))
        }
    }

    func attach(_ engine: TranscriptView) {
        self.engine = engine
        engine.setDebugEntries(entries: entries, working: chrome.running)
    }

    func detach() {
        timer?.invalidate()
    }

    func reattach() {}

    private func update(_ change: (inout SessionChrome) -> Void) {
        let old = chrome
        change(&chrome)
        if chrome != old { onChange?() }
    }

    func send(text: String, images: [StagedImage], mode: DeliveryMode) -> Bool {
        if chrome.running, mode == .queue {
            update { $0.queue.append(.init(id: UUID().uuidString, text: text, thumbnail: images.first?.thumbnail, gate: nil)) }
            return true
        }
        timer?.invalidate()
        let n = entries.count
        entries.append(DebugEntry(id: "u\(n)", user: true, text: text, streaming: false))
        entries.append(DebugEntry(id: "a\(n)", user: false, text: "", streaming: true))
        update {
            $0.running = true
            $0.banner = .working(since: Date(), word: "Thinking")
        }
        let words = fixture.split(separator: " ", omittingEmptySubsequences: false).map(String.init)
        var i = 0
        engine?.setDebugEntries(entries: entries, working: true)
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] t in
            guard let self else { return t.invalidate() }
            let step = Int.random(in: 2...4)
            let next = words[i..<min(words.count, i + step)].joined(separator: " ")
            i += step
            var last = self.entries[self.entries.count - 1]
            last.text += (last.text.isEmpty ? "" : " ") + next
            last.streaming = i < words.count
            self.entries[self.entries.count - 1] = last
            self.engine?.setDebugEntries(entries: self.entries, working: last.streaming)
            if !last.streaming { self.finish() }
        }
        return true
    }

    private func finish() {
        timer?.invalidate()
        update {
            $0.running = false
            $0.banner = .none
        }
        if let next = chrome.queue.first {
            update { $0.queue.removeFirst() }
            send(text: next.text, images: [], mode: .queue)
        }
    }

    func stop() {
        guard var last = entries.last, last.streaming else { return }
        last.streaming = false
        entries[entries.count - 1] = last
        engine?.setDebugEntries(entries: entries, working: false)
        timer?.invalidate()
        update {
            $0.running = false
            $0.banner = .none
        }
    }

    func answer(requestId: String, answers: [(questionId: String, labels: [String])]) {
        update { $0.questions = nil }
    }

    func answerSecret(requestId: String, values: [String: String]?) -> Bool { true }

    func queueAction(_ id: String, _ action: QueueAction) {
        update { chrome in
            guard let i = chrome.queue.firstIndex(where: { $0.id == id }) else { return }
            switch action {
            case .remove: chrome.queue.remove(at: i)
            case .moveUp where i > 0: chrome.queue.swapAt(i, i - 1)
            case .moveDown where i + 1 < chrome.queue.count: chrome.queue.swapAt(i, i + 1)
            default: break
            }
        }
    }

    func retryDelivery() {}
    func beginEdit(_ id: String) async -> String? { chrome.queue.first { $0.id == id }?.text }
    func finishEdit(text: String?) async {}
    func chipMenu(_ id: String) -> UIMenu? {
        switch id {
        case "model":
            return UIMenu(title: "Model", children: ["Opus 4.5", "Sonnet 4.5", "Haiku 4.5"].map { m in
                UIAction(title: m, state: chrome.chips.first { $0.id == "model" }?.title == m ? .on : .off) { [weak self] _ in
                    self?.update { c in
                        if let i = c.chips.firstIndex(where: { $0.id == "model" }) { c.chips[i] = ComposerChip(id: "model", title: m, symbol: nil, icon: BrandMarks.image(for: "claude-code", side: 13)) }
                    }
                }
            })
        case "effort":
            return UIMenu(title: "Reasoning effort", children: ["Low", "Medium", "High", "Max"].map { e in
                UIAction(title: e, state: chrome.chips.first { $0.id == "effort" }?.title == e ? .on : .off) { [weak self] _ in
                    self?.update { c in
                        if let i = c.chips.firstIndex(where: { $0.id == "effort" }) { c.chips[i] = ComposerChip(id: "effort", title: e, symbol: "gauge.with.dots.needle.67percent") }
                    }
                }
            })
        default:
            return nil
        }
    }
    func loadImage(_ reference: String, into view: UIImageView) {}
    func image(_ reference: String) async -> UIImage? { nil }
    func searchFiles(_ query: String) async -> [FileMatch] { [] }
}

extension SessionSource {
    /// Nothing was ever sent or queued here.
    var isUnused: Bool { false }
    func modelPicker() -> UIViewController? { nil }
    func stopGuestShare() async throws {}
    func resolveGuestRequest(id: String, send: Bool) async throws {}
    func setGuestAutoSend(_ on: Bool) async throws {}
}
