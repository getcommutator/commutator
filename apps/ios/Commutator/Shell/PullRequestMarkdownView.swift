import UIKit

/// The chat's markdown rhythm (`markdownTypeScale`) at the chat's text scale, so a pull
/// request's markdown reads as the transcript does.
enum ChatType {
    static let scale = markdownTypeScale()
    /// The transcript's own scale (TranscriptListView's), unclamped.
    static var body: CGFloat { CGFloat(scale.body) * UIFontMetrics(forTextStyle: .body).scaledValue(for: 17) / 17 }
    /// Points per chat point for text of `size`.
    static func k(_ size: CGFloat) -> CGFloat { size / CGFloat(scale.body) }
}

/// A description or comment as the core flattens its markdown (`markdownBlocks`), stacked: runs
/// of text blocks in one selectable text view (links tappable), code blocks in their syntax
/// colours scrolling sideways, tables as grids scrolling sideways, images loaded to the width.
final class PullRequestMarkdownView: UIStackView {
    init() {
        super.init(frame: .zero)
        axis = .vertical
        spacing = CGFloat(ChatType.scale.paraGap)
        setContentCompressionResistancePriority(.required, for: .vertical)
    }

    required init(coder: NSCoder) { fatalError() }

    func set(_ markdown: String, size: CGFloat = ChatType.body) {
        arrangedSubviews.forEach { $0.removeFromSuperview() }
        var text: [MarkdownBlock] = []
        func flushText() {
            guard !text.isEmpty else { return }
            let view = MarkdownTextView()
            view.attributedText = PullRequestViewController.markdown(text, size: size)
            addArrangedSubview(view)
            text.removeAll()
        }
        for block in markdownBlocks(source: markdown) {
            let piece: UIView
            switch block.kind {
            case .paragraph, .heading, .rule:
                text.append(block)
                continue
            case .code: piece = MarkdownCodeView(block, size: size)
            case .table: piece = MarkdownTableView(block.rows, size: size)
            case let .image(url, alt): piece = MarkdownImageView(url: url, alt: alt, size: size)
            }
            flushText()
            let k = ChatType.k(size)
            addArrangedSubview(indented(piece, by: (CGFloat(block.depth) * 22 + CGFloat(block.quote) * CGFloat(ChatType.scale.quoteIndent)) * k))
        }
        flushText()
    }

    private func indented(_ view: UIView, by lead: CGFloat) -> UIView {
        guard lead > 0 else { return view }
        let box = UIView()
        view.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(view)
        NSLayoutConstraint.activate([
            view.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: lead),
            view.trailingAnchor.constraint(equalTo: box.trailingAnchor),
            view.topAnchor.constraint(equalTo: box.topAnchor),
            view.bottomAnchor.constraint(equalTo: box.bottomAnchor),
        ])
        return box
    }
}

extension NSAttributedString.Key {
    /// Inline code's tint, drawn as the chat's rounded chip by `ChipLayoutManager`.
    static let inlineCodeChip = NSAttributedString.Key("commutator.inlineCodeChip")
    /// A paragraph's baseline from its line's top, as the chat places it.
    static let chatBaseline = NSAttributedString.Key("commutator.chatBaseline")
}

/// Lays lines out as the chat does (each line's baseline at its `.chatBaseline`) and draws
/// `.inlineCodeChip` runs as the chat does: a rounded chip from 2pt above the code's ascent to
/// 2pt below its descent on that baseline, over the code and its 4pt kerned either side.
private final class ChipLayoutManager: NSLayoutManager, NSLayoutManagerDelegate {
    override init() {
        super.init()
        delegate = self
    }

    required init?(coder: NSCoder) { fatalError() }

    func layoutManager(
        _ layoutManager: NSLayoutManager,
        shouldSetLineFragmentRect lineFragmentRect: UnsafeMutablePointer<CGRect>,
        lineFragmentUsedRect: UnsafeMutablePointer<CGRect>,
        baselineOffset: UnsafeMutablePointer<CGFloat>,
        in textContainer: NSTextContainer,
        forGlyphRange glyphRange: NSRange
    ) -> Bool {
        let at = characterIndexForGlyph(at: glyphRange.location)
        guard let storage = textStorage, at < storage.length,
              let base = storage.attribute(.chatBaseline, at: at, effectiveRange: nil) as? CGFloat else { return false }
        baselineOffset.pointee = base
        return true
    }

    override func drawBackground(forGlyphRange glyphsToShow: NSRange, at origin: CGPoint) {
        super.drawBackground(forGlyphRange: glyphsToShow, at: origin)
        guard let storage = textStorage else { return }
        let characters = characterRange(forGlyphRange: glyphsToShow, actualGlyphRange: nil)
        storage.enumerateAttribute(.inlineCodeChip, in: characters) { value, range, _ in
            guard let tint = value as? UIColor, let font = storage.attribute(.font, at: range.location, effectiveRange: nil) as? UIFont else { return }
            let pad = 4 * ChatType.k(font.pointSize * CGFloat(ChatType.scale.body / ChatType.scale.inlineCode))
            let glyphs = glyphRange(forCharacterRange: range, actualCharacterRange: nil)
            enumerateLineFragments(forGlyphRange: glyphs) { line, _, container, lineGlyphs, _ in
                let part = NSIntersectionRange(glyphs, lineGlyphs)
                guard part.length > 0 else { return }
                var chip = self.boundingRect(forGlyphRange: part, in: container)
                let baseline = line.minY + self.location(forGlyphAt: part.location).y
                chip.origin.y = baseline - font.ascender - 2
                chip.size.height = font.ascender - font.descender + 4
                // The glyphs' rect holds the kern after them; the pad before is the glyph's before.
                chip.origin.x -= pad
                chip.size.width += pad
                chip = chip.offsetBy(dx: origin.x, dy: origin.y)
                tint.setFill()
                UIBezierPath(roundedRect: chip, cornerRadius: 5).fill()
            }
        }
    }
}

/// Selectable, tappable-link text that sizes to its content; TextKit 1, for the chips.
private final class MarkdownTextView: UITextView {
    init() {
        let storage = NSTextStorage()
        let manager = ChipLayoutManager()
        storage.addLayoutManager(manager)
        let container = NSTextContainer(size: CGSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        manager.addTextContainer(container)
        super.init(frame: .zero, textContainer: container)
        isEditable = false
        isScrollEnabled = false
        backgroundColor = .clear
        textContainerInset = .zero
        textContainer.lineFragmentPadding = 0
        // The runs carry the chat's link look (its colour, medium, underlined).
        linkTextAttributes = [.foregroundColor: Palette.color(.link)]
        setContentCompressionResistancePriority(.required, for: .vertical)
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// Content that scrolls sideways inside a rounded box: a code block, a table.
private class SidewaysBox: UIScrollView {
    let content: UIView

    init(_ content: UIView, insetX: CGFloat, insetY: CGFloat, radius: CGFloat) {
        self.content = content
        super.init(frame: .zero)
        showsHorizontalScrollIndicator = false
        alwaysBounceHorizontal = false
        layer.cornerRadius = radius
        layer.cornerCurve = .continuous
        content.translatesAutoresizingMaskIntoConstraints = false
        addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: contentLayoutGuide.leadingAnchor, constant: insetX),
            content.trailingAnchor.constraint(equalTo: contentLayoutGuide.trailingAnchor, constant: -insetX),
            content.topAnchor.constraint(equalTo: contentLayoutGuide.topAnchor, constant: insetY),
            content.bottomAnchor.constraint(equalTo: contentLayoutGuide.bottomAnchor, constant: -insetY),
            frameLayoutGuide.heightAnchor.constraint(equalTo: content.heightAnchor, constant: insetY * 2),
            // Narrow content fills the box instead of floating left.
            content.widthAnchor.constraint(greaterThanOrEqualTo: frameLayoutGuide.widthAnchor, constant: -insetX * 2),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// A code block in its syntax colours, unwrapped, at the chat's code size and padding.
private final class MarkdownCodeView: SidewaysBox {
    init(_ block: MarkdownBlock, size: CGFloat) {
        let t = ChatType.scale, k = ChatType.k(size)
        let label = UILabel()
        label.numberOfLines = 0
        let code = block.runs.map(\.text).joined()
        let font = Fonts.ui(.mono, CGFloat(t.code) * k)
        let para = NSMutableParagraphStyle()
        para.minimumLineHeight = CGFloat(t.codeLine) * k
        para.maximumLineHeight = CGFloat(t.codeLine) * k
        let text = NSMutableAttributedString(string: code, attributes: [
            .font: font, .foregroundColor: Palette.text, .paragraphStyle: para,
            .baselineOffset: (CGFloat(t.codeLine) * k - font.lineHeight) / 4,
        ])
        for span in block.spans where span.end <= text.length && span.start < span.end {
            text.addAttribute(.foregroundColor, value: Palette.color(span.color), range: NSRange(location: Int(span.start), length: Int(span.end - span.start)))
        }
        label.attributedText = text
        super.init(label, insetX: CGFloat(t.codePadX) * k, insetY: 12 * k, radius: CGFloat(t.codeRadius))
        backgroundColor = Palette.codeBackground
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// A table: a grid whose columns fit their widest cell (to a cap, past which cells wrap), the
/// header on the chip tone; hairlines are the gaps between cells.
private final class MarkdownTableView: SidewaysBox {
    init(_ rows: [[[MarkdownRun]]], size: CGFloat) {
        let t = ChatType.scale, k = ChatType.k(size)
        let columns = rows.map(\.count).max() ?? 0
        let texts = rows.enumerated().map { r, row in
            (0..<columns).map { c in
                PullRequestViewController.runs(c < row.count ? row[c] : [], face: r == 0 ? .sansSemibold : .sans, size: size, color: Palette.text)
            }
        }
        let pad = CGFloat(t.cellPadX) * k, padY = CGFloat(t.cellPadY) * k
        let widths = (0..<columns).map { c in
            min(240, max(36, texts.map { ceil($0[c].size().width) }.max() ?? 0)) + pad * 2
        }
        let grid = UIStackView()
        grid.axis = .vertical
        grid.spacing = 0.5
        grid.backgroundColor = Palette.hairline
        for (r, row) in texts.enumerated() {
            let line = UIStackView()
            line.spacing = 0.5
            line.alignment = .fill
            for (c, text) in row.enumerated() {
                let label = UILabel()
                label.numberOfLines = 0
                label.attributedText = text
                let cell = UIView()
                cell.backgroundColor = r == 0 ? Palette.chip : Palette.background
                label.translatesAutoresizingMaskIntoConstraints = false
                cell.addSubview(label)
                NSLayoutConstraint.activate([
                    cell.widthAnchor.constraint(equalToConstant: widths[c]),
                    label.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: pad),
                    label.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -pad),
                    label.topAnchor.constraint(equalTo: cell.topAnchor, constant: padY),
                    label.bottomAnchor.constraint(lessThanOrEqualTo: cell.bottomAnchor, constant: -padY),
                ])
                line.addArrangedSubview(cell)
            }
            grid.addArrangedSubview(line)
        }
        // The grid hugs its columns; the box's own fill stays behind narrow tables.
        let holder = UIView()
        grid.translatesAutoresizingMaskIntoConstraints = false
        holder.addSubview(grid)
        NSLayoutConstraint.activate([
            grid.leadingAnchor.constraint(equalTo: holder.leadingAnchor),
            grid.topAnchor.constraint(equalTo: holder.topAnchor),
            grid.bottomAnchor.constraint(equalTo: holder.bottomAnchor),
            grid.trailingAnchor.constraint(lessThanOrEqualTo: holder.trailingAnchor),
            holder.widthAnchor.constraint(equalTo: grid.widthAnchor).withPriority(.defaultLow),
        ])
        super.init(holder, insetX: 0, insetY: 0, radius: CGFloat(t.codeRadius))
        layer.borderWidth = 0.5
        layer.borderColor = Palette.hairline.cgColor
        holder.layer.cornerRadius = CGFloat(t.codeRadius)
        holder.clipsToBounds = true
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// An image, loaded to the width (never wider than its own pixels at screen scale); its alt as
/// a link while it loads or when it can't (a private repository's attachment wants a login).
private final class MarkdownImageView: UIView {
    private static let cache = NSCache<NSURL, UIImage>()
    private let image = UIImageView()
    private let alt = UITextView()
    private var ratio: NSLayoutConstraint?
    private var width: NSLayoutConstraint?

    init(url: String, alt text: String, size: CGFloat) {
        super.init(frame: .zero)
        image.contentMode = .scaleAspectFit
        image.layer.cornerRadius = 8
        image.clipsToBounds = true
        image.isUserInteractionEnabled = true
        image.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(openImage)))
        alt.isEditable = false
        alt.isScrollEnabled = false
        alt.backgroundColor = .clear
        alt.textContainerInset = .zero
        alt.textContainer.lineFragmentPadding = 0
        alt.linkTextAttributes = [.foregroundColor: Palette.accent]
        var attrs: [NSAttributedString.Key: Any] = [.font: Fonts.ui(.sans, size - 1), .foregroundColor: Palette.secondary]
        let link = URL(string: url)
        if let link { attrs[.link] = link }
        alt.attributedText = NSAttributedString(string: "🖼 " + (text.isEmpty ? "Image" : text), attributes: attrs)
        for v in [image, alt] as [UIView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            addSubview(v)
        }
        NSLayoutConstraint.activate([
            alt.leadingAnchor.constraint(equalTo: leadingAnchor),
            alt.trailingAnchor.constraint(equalTo: trailingAnchor),
            alt.topAnchor.constraint(equalTo: topAnchor),
            alt.bottomAnchor.constraint(equalTo: bottomAnchor).withPriority(.defaultHigh),
            image.leadingAnchor.constraint(equalTo: leadingAnchor),
            image.topAnchor.constraint(equalTo: topAnchor),
            image.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor),
        ])
        image.isHidden = true
        guard let link else { return }
        if let cached = Self.cache.object(forKey: link as NSURL) {
            show(cached)
            return
        }
        Task { @MainActor [weak self] in
            guard let (data, _) = try? await URLSession.shared.data(from: link), let picture = UIImage(data: data) else { return }
            Self.cache.setObject(picture, forKey: link as NSURL)
            guard let self else { return }
            self.show(picture)
            // A cell sized for the alt line grows to the picture.
            if let table = sequence(first: self.superview, next: { $0?.superview }).first(where: { $0 is UITableView }) as? UITableView {
                UIView.performWithoutAnimation { table.performBatchUpdates(nil) }
            }
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func openImage() {
        guard let picture = image.image, let vc = findViewController() else { return }
        vc.present(ImageViewer(image: picture, source: image), animated: true)
    }

    private func show(_ picture: UIImage) {
        image.image = picture
        image.isHidden = false
        alt.isHidden = true
        let scale = traitCollection.displayScale > 0 ? traitCollection.displayScale : 3
        let natural = picture.size.width * picture.scale / scale
        width = image.widthAnchor.constraint(equalTo: widthAnchor).withPriority(.defaultHigh)
        ratio = image.heightAnchor.constraint(equalTo: image.widthAnchor, multiplier: picture.size.height / max(picture.size.width, 1))
        NSLayoutConstraint.activate([
            width!, ratio!,
            image.widthAnchor.constraint(lessThanOrEqualToConstant: natural),
            image.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }
}

private extension NSLayoutConstraint {
    func withPriority(_ p: UILayoutPriority) -> NSLayoutConstraint {
        priority = p
        return self
    }
}
