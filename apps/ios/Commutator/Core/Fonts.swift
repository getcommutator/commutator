import CoreText
import UIKit

/// The transcript's and the chrome's faces. Prose is the system font (SF);
/// code is the bundled mono face, whose exact bytes Rust measures and
/// CoreText draws, so measurement and rendering share one source of truth.
enum Fonts {
    static let files: [(FaceRole, String)] = [
        (.mono, "IoskeleyMono-Regular"),
        (.monoMedium, "IoskeleyMono-Medium"),
        (.monoSemibold, "IoskeleyMono-SemiBold"),
        (.monoItalic, "IoskeleyMono-Italic"),
    ]

    /// The sans roles, as the system font. Rust can't shape SF the way
    /// CoreText does (its optical size and tracking follow the point size), so
    /// it gets only SF's metrics, and `CoreTextMeasurer` measures all sans
    /// text with the very font `ctFont` draws it with.
    static let system: [(role: FaceRole, weight: UIFont.Weight, italic: Bool)] = [
        (.sans, .regular, false),
        (.sansMedium, .medium, false),
        (.sansSemibold, .semibold, false),
        (.sansBold, .bold, false),
        (.sansItalic, .regular, true),
        (.sansMediumItalic, .medium, true),
        (.sansSemiboldItalic, .semibold, true),
        (.sansBoldItalic, .bold, true),
    ]

    /// `face` as the system font at `size`; nil for a bundled face.
    private static func systemFont(_ face: FaceRole, size: CGFloat) -> CTFont? {
        guard let entry = system.first(where: { $0.role == face }) else { return nil }
        let font = UIFont.systemFont(ofSize: size, weight: entry.weight)
        guard entry.italic,
              let descriptor = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(.traitItalic))
        else { return font as CTFont }
        return UIFont(descriptor: descriptor, size: size) as CTFont
    }

    private static let registry: (faces: [FaceData], graphics: [FaceRole: CGFont]) = {
        var faces: [FaceData] = []
        var graphics: [FaceRole: CGFont] = [:]
        for (role, name) in files {
            guard let url = Bundle.main.url(forResource: name, withExtension: "ttf"),
                  let data = try? Data(contentsOf: url),
                  let provider = CGDataProvider(data: data as CFData),
                  let font = CGFont(provider)
            else { continue }
            CTFontManagerRegisterGraphicsFont(font, nil)
            faces.append(FaceData(role: role, bytes: data, system: nil))
            graphics[role] = font
        }
        // Line boxes center ascent + descent, so a reference size is enough.
        let reference: CGFloat = 17
        for role in system.map(\.role) {
            guard let font = systemFont(role, size: reference) else { continue }
            let metrics = SystemFaceMetrics(
                ascent: Float(CTFontGetAscent(font) / reference),
                descent: Float(CTFontGetDescent(font) / reference),
                lineGap: Float(CTFontGetLeading(font) / reference)
            )
            faces.append(FaceData(role: role, bytes: Data(), system: metrics))
        }
        return (faces, graphics)
    }()

    static var faceData: [FaceData] { registry.faces }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var cache: [FontKey: CTFont] = [:]

    private struct FontKey: Hashable {
        let face: FaceRole
        let centi: Int
    }

    /// Thread-safe: the Rust layout thread calls through `PlatformMeasurer`.
    static func ctFont(_ face: FaceRole, size: Float) -> CTFont {
        let key = FontKey(face: face, centi: Int((size * 100).rounded()))
        lock.lock()
        defer { lock.unlock() }
        if let font = cache[key] { return font }
        let font: CTFont
        if let system = systemFont(face, size: CGFloat(size)) {
            font = system
        } else if let graphic = registry.graphics[face] ?? registry.graphics[.mono] {
            font = CTFontCreateWithGraphicsFont(graphic, CGFloat(size), nil, nil)
        } else {
            font = CTFontCreateUIFontForLanguage(.system, CGFloat(size), nil)!
        }
        cache[key] = font
        return font
    }

    static func ui(_ face: FaceRole, _ size: CGFloat) -> UIFont {
        ctFont(face, size: Float(size)) as UIFont
    }

    /// The core's math faces, by table index (0 Fira Math, 1 STIX Two Math,
    /// …, whichever face the setting picks; glyph ids index these exact
    /// bytes), each at `mathReferenceSize`. Loaded when a row model first
    /// names its index (models build on the prefetch queue, so drawing never
    /// pays the copy) — a face nobody picks is never copied out of the core — and
    /// kept; a failed load is remembered as nil so it's never retried. Never
    /// registered: they're drawn by glyph id, not by name. Glyphs draw at any
    /// size by scaling the context — no per-size fonts, since shrunk formulas
    /// make sizes continuous (and iOS doesn't hint, so a scaled glyph paints
    /// the same as a sized one).
    private static let mathLock = NSLock()
    nonisolated(unsafe) private static var mathFonts: [UInt8: CTFont?] = [:]

    /// The size `mathFont` fonts are made at; scale by `size / this` to draw.
    static let mathReferenceSize: CGFloat = 16

    /// Math font `index` at `mathReferenceSize` (nil: unknown face).
    /// Thread-safe: row models resolve glyph fonts on the prefetch queue (and
    /// on main for a row needed before its prefetch lands).
    static func mathFont(_ index: UInt8) -> CTFont? {
        mathLock.lock()
        defer { mathLock.unlock() }
        if let font = mathFonts[index] { return font }
        let data = mathFontData(index: index)
        var font: CTFont?
        if !data.isEmpty, let provider = CGDataProvider(data: data as CFData), let graphic = CGFont(provider) {
            font = CTFontCreateWithGraphicsFont(graphic, mathReferenceSize, nil, nil)
        }
        mathFonts[index] = .some(font)
        return font
    }
}

/// CoreText as ground truth for the system font and for glyphs the bundled
/// faces don't cover.
final class CoreTextMeasurer: PlatformMeasurer {
    func measure(face: FaceRole, size: Float, ligatures: Bool, text: String) -> Float {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: Fonts.ctFont(face, size: size),
            .ligature: ligatures ? 1 : 0,
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attrs))
        return Float(CTLineGetTypographicBounds(line, nil, nil, nil))
    }

    /// Per-scalar advances of `text` laid out as one CoreText line (fallback
    /// font + kerning chosen in context), folded from UTF-16 glyph indices.
    func measureRun(face: FaceRole, size: Float, ligatures: Bool, text: String) -> [Float] {
        let attrs: [NSAttributedString.Key: Any] = [
            .font: Fonts.ctFont(face, size: size),
            .ligature: ligatures ? 1 : 0,
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attrs))
        let units = text.utf16.count
        var perUnit = [Float](repeating: 0, count: units)
        for case let run as CTRun in CTLineGetGlyphRuns(line) as NSArray {
            let n = CTRunGetGlyphCount(run)
            guard n > 0 else { continue }
            var advances = [CGSize](repeating: .zero, count: n)
            var indices = [CFIndex](repeating: 0, count: n)
            CTRunGetAdvances(run, CFRange(location: 0, length: n), &advances)
            CTRunGetStringIndices(run, CFRange(location: 0, length: n), &indices)
            for i in 0..<n where indices[i] >= 0 && indices[i] < units {
                perUnit[indices[i]] += Float(advances[i].width)
            }
            // A run can be wider than its advances (SF Arabic's `في` mid-line);
            // the line is as wide as its runs, so the rest goes on its first glyph.
            let extra = CTRunGetTypographicBounds(run, CFRange(location: 0, length: 0), nil, nil, nil)
                - advances.reduce(0) { $0 + $1.width }
            if abs(extra) > 1e-6, indices[0] >= 0, indices[0] < units {
                perUnit[indices[0]] += Float(extra)
            }
        }
        var out: [Float] = []
        out.reserveCapacity(text.unicodeScalars.count)
        var unit = 0
        for scalar in text.unicodeScalars {
            let width = scalar.utf16.count
            out.append(perUnit[unit..<min(units, unit + width)].reduce(0, +))
            unit += width
        }
        return out
    }
}

/// One process-wide text system shared by every transcript.
enum TextEngine {
    static let shared = TextSystem(faces: Fonts.faceData, measurer: CoreTextMeasurer())
}
