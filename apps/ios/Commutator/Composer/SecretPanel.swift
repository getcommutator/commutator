import UIKit

/// Replaces the composer while the agent asks for a credential: one text
/// field per requested value (masked for secrets), an "Open <host>" link
/// when the agent named where to get it, Decline and Save securely. The
/// values go to the core, which seals them to the chat's host; nothing is
/// kept here after the answer.
final class SecretPanel: UIView, UITextFieldDelegate {
    /// nil declines. Returns whether the core took the answer.
    var onAnswer: (([String: String]?) -> Bool)?
    var onHeightChange: (() -> Void)?

    private let card = Glass.surface(radius: 26)
    private let header = UILabel()
    private let reason = UILabel()
    private let fieldsStack = UIStackView()
    private let openButton = UIButton(type: .system)
    private let decline = UIButton(type: .system)
    private let save = UIButton(type: .system)
    private let note = UILabel()
    private let failure = UILabel()
    private var prompt: SessionChrome.SecretPrompt?
    private var inputs: [(name: String, field: UITextField)] = []
    private var answered = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        card.translatesAutoresizingMaskIntoConstraints = false
        addSubview(card)
        header.font = Fonts.ui(.sansMedium, 12.5)
        header.textColor = Palette.secondary
        reason.font = Fonts.ui(.sans, UIFontMetrics(forTextStyle: .body).scaledValue(for: 16.5))
        reason.textColor = Palette.text
        reason.numberOfLines = 0
        fieldsStack.axis = .vertical
        fieldsStack.spacing = 8

        var openConfig = UIButton.Configuration.plain()
        openConfig.image = UIImage(systemName: "arrow.up.right.square")
        openConfig.imagePadding = 6
        openConfig.baseForegroundColor = Palette.accent
        openConfig.contentInsets = .zero
        openConfig.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { a in
            var a = a
            a.font = Fonts.ui(.sansMedium, 14)
            return a
        }
        openButton.configuration = openConfig
        openButton.contentHorizontalAlignment = .leading
        openButton.accessibilityIdentifier = "secret-open"
        openButton.addAction(UIAction { [weak self] _ in
            if let url = self?.prompt?.url { UIApplication.shared.open(url) }
        }, for: .touchUpInside)

        var declineConfig = UIButton.Configuration.plain()
        declineConfig.title = "Decline"
        declineConfig.baseForegroundColor = Palette.secondary
        decline.configuration = declineConfig
        decline.accessibilityIdentifier = "secret-decline"
        decline.addAction(UIAction { [weak self] _ in self?.finish(save: false) }, for: .touchUpInside)
        var saveConfig = UIButton.Configuration.prominentGlass()
        saveConfig.title = "Save securely"
        saveConfig.baseBackgroundColor = Palette.text
        saveConfig.baseForegroundColor = Palette.background
        saveConfig.cornerStyle = .capsule
        save.configuration = saveConfig
        save.isEnabled = false
        save.accessibilityIdentifier = "secret-save"
        save.addAction(UIAction { [weak self] _ in self?.finish(save: true) }, for: .touchUpInside)

        note.text = "Sent encrypted to the device this chat runs on, where commands can read it from a private file for 24 hours. The agent never sees it."
        note.font = Fonts.ui(.sans, 12)
        note.textColor = Palette.tertiary
        note.numberOfLines = 0

        failure.text = "Not sent. Try again."
        failure.font = Fonts.ui(.sansMedium, 13)
        failure.textColor = .systemRed
        failure.isHidden = true
        failure.accessibilityIdentifier = "secret-error"

        let buttons = UIStackView(arrangedSubviews: [decline, UIView(), save])
        buttons.axis = .horizontal
        let stack = UIStackView(arrangedSubviews: [header, reason, fieldsStack, openButton, failure, buttons, note])
        stack.axis = .vertical
        stack.spacing = 10
        stack.setCustomSpacing(14, after: reason)
        stack.setCustomSpacing(4, after: buttons)
        stack.translatesAutoresizingMaskIntoConstraints = false
        card.contentView.addSubview(stack)
        NSLayoutConstraint.activate([
            card.topAnchor.constraint(equalTo: topAnchor),
            card.leadingAnchor.constraint(equalTo: leadingAnchor),
            card.trailingAnchor.constraint(equalTo: trailingAnchor),
            card.bottomAnchor.constraint(equalTo: bottomAnchor),
            stack.topAnchor.constraint(equalTo: card.contentView.topAnchor, constant: 16),
            stack.leadingAnchor.constraint(equalTo: card.contentView.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: card.contentView.trailingAnchor, constant: -16),
            stack.bottomAnchor.constraint(equalTo: card.contentView.bottomAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Glass materializes in/out with the panel.
    func setGlassVisible(_ visible: Bool, animated: Bool) {
        Glass.setVisible(card, visible, animated: animated)
    }

    func configure(_ request: SessionChrome.SecretPrompt) {
        guard request != prompt else { return }
        prompt = request
        answered = false
        failure.isHidden = true
        header.text = request.label.isEmpty ? "Secret requested" : request.label
        reason.text = request.reason
        reason.isHidden = request.reason.isEmpty
        inputs.forEach { $0.field.text = nil }
        fieldsStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        inputs = request.fields.enumerated().map { i, f in
            let field = UITextField()
            field.placeholder = f.label
            field.font = Fonts.ui(.sans, 16)
            field.textColor = Palette.text
            field.borderStyle = .none
            field.backgroundColor = Palette.chip.withAlphaComponent(0.6)
            field.layer.cornerRadius = 12
            field.leftView = UIView(frame: CGRect(x: 0, y: 0, width: 12, height: 1))
            field.leftViewMode = .always
            field.autocorrectionType = .no
            field.autocapitalizationType = .none
            field.spellCheckingType = .no
            if f.secret {
                field.isSecureTextEntry = true
                field.textContentType = .oneTimeCode
            }
            field.returnKeyType = i == request.fields.count - 1 ? .done : .next
            field.delegate = self
            field.addAction(UIAction { [weak self] _ in self?.refreshSave() }, for: .editingChanged)
            field.heightAnchor.constraint(equalToConstant: 44).isActive = true
            field.accessibilityLabel = f.label
            field.accessibilityIdentifier = "secret-field-\(i)"
            fieldsStack.addArrangedSubview(field)
            return (f.name, field)
        }
        // Only an https link is offered, labelled with its host.
        if let url = request.url, url.scheme?.lowercased() == "https", let host = url.host {
            openButton.configuration?.title = "Open \(host)"
            openButton.isHidden = false
        } else {
            openButton.isHidden = true
        }
        refreshSave()
        onHeightChange?()
    }

    private func refreshSave() {
        save.isEnabled = !answered && !inputs.isEmpty && inputs.allSatisfy { !($0.field.text ?? "").isEmpty }
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        if let i = inputs.firstIndex(where: { $0.field === textField }), i + 1 < inputs.count {
            inputs[i + 1].field.becomeFirstResponder()
        } else if save.isEnabled {
            finish(save: true)
        }
        return true
    }

    /// One answer per request; the fields are emptied whether or not the
    /// core took it.
    private func finish(save doSave: Bool) {
        guard !answered, prompt != nil else { return }
        answered = true
        var values: [String: String]?
        if doSave {
            var v: [String: String] = [:]
            for (name, field) in inputs { v[name] = field.text ?? "" }
            values = v
        }
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        let sent = onAnswer?(values) ?? false
        values = nil
        if !sent {
            // Not delivered: the request is still open, so let them retry.
            answered = false
            failure.isHidden = false
            onHeightChange?()
        } else {
            // Sent, but the host may never apply it (offline, the command
            // lost): a panel still showing this request unlatches for a retry.
            // A second answer to a settled request is refused by the host.
            let asked = prompt
            DispatchQueue.main.asyncAfter(deadline: .now() + 15) { [weak self] in
                guard let self, self.answered, self.prompt == asked else { return }
                self.answered = false
                self.failure.isHidden = false
                self.onHeightChange?()
                self.refreshSave()
            }
        }
        inputs.forEach { $0.field.text = nil }
        endEditing(true)
        refreshSave()
    }
}
