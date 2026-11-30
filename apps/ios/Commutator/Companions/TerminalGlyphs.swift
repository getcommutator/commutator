import UIKit

/// Glyphs painted into their cells instead of shaped from a font: the
/// desktop's sprites (box drawing, blocks, Powerline, Braille, legacy
/// computing — Ghostty's, rasterized by the core at the cell's device-pixel
/// size, so they meet across the grid and match the desktop exactly) and the
/// `⏺` bullet, which would otherwise fall back to the color emoji.
enum TerminalGlyphs {
    nonisolated(unsafe) private static var covers: [UInt32: Bool] = [:]

    static func draws(_ scalar: Unicode.Scalar) -> Bool {
        let v = scalar.value
        if v < 0x2500 { return v == 0x23FA }
        if let known = covers[v] { return known }
        let drawn = terminalSpriteCovers(scalar: v)
        covers[v] = drawn
        return drawn
    }

    private struct Key: Hashable {
        let scalar: UInt32
        let cells: UInt32
        let width: UInt32
        let height: UInt32
        let thickness: UInt32
    }

    /// Coverage masks (device gray: white paints), with the overhang the
    /// sprite surface has past its cell, in pixels.
    nonisolated(unsafe) private static var masks: [Key: (CGImage, Int, Int)?] = [:]

    /// `cell` in UIKit coordinates (y down), spanning `cells` columns;
    /// `baseline` and `xHeight` place the bullet like a text glyph.
    static func draw(_ scalar: Unicode.Scalar, in cell: CGRect, cells: Int, fontSize: CGFloat, baseline: CGFloat, xHeight: CGFloat, color: UIColor, ctx: CGContext, scale: CGFloat) {
        ctx.saveGState()
        defer { ctx.restoreGState() }
        ctx.setFillColor(color.cgColor)
        if scalar.value == 0x23FA {
            let snap = { (v: CGFloat) in (v * scale).rounded() / scale }
            let d = snap(min(cell.width / CGFloat(cells) * 0.62, xHeight * 1.15))
            ctx.fillEllipse(in: CGRect(x: cell.midX - d / 2, y: baseline - xHeight / 2 - d / 2, width: d, height: d))
            return
        }
        // The cell on device pixels, as the desktop sizes it.
        let left = (cell.minX * scale).rounded(), top = (cell.minY * scale).rounded()
        let key = Key(scalar: scalar.value, cells: UInt32(cells),
                      width: UInt32(max(1, (cell.maxX * scale).rounded() - left)),
                      height: UInt32(max(1, (cell.maxY * scale).rounded() - top)),
                      // The desktop's stroke: 5% of the font size.
                      thickness: UInt32(max(1, (fontSize * 0.05 * scale).rounded(.up))))
        guard let (mask, padX, padY) = mask(key) else { return }
        // The mask is a bitmap, top row first: flip it upright in this y-down context.
        let rect = CGRect(x: (left - CGFloat(padX)) / scale, y: (top - CGFloat(padY)) / scale,
                          width: CGFloat(mask.width) / scale, height: CGFloat(mask.height) / scale)
        ctx.translateBy(x: rect.minX, y: rect.maxY)
        ctx.scaleBy(x: 1, y: -1)
        let local = CGRect(origin: .zero, size: rect.size)
        ctx.clip(to: local, mask: mask)
        ctx.fill(local)
    }

    private static func mask(_ key: Key) -> (CGImage, Int, Int)? {
        if let hit = masks[key] { return hit }
        var made: (CGImage, Int, Int)?
        if let sprite = terminalSprite(scalar: key.scalar, cells: key.cells, width: key.width, height: key.height, thickness: key.thickness),
           let provider = CGDataProvider(data: Data(sprite.alpha) as CFData),
           let image = CGImage(width: Int(sprite.width), height: Int(sprite.height), bitsPerComponent: 8, bitsPerPixel: 8,
                               bytesPerRow: Int(sprite.width), space: CGColorSpaceCreateDeviceGray(), bitmapInfo: [],
                               provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent) {
            made = (image, Int(sprite.paddingX), Int(sprite.paddingY))
        }
        // ponytail: drop-all at 4096, as the desktop's cache does; LRU if sizes churn.
        if masks.count >= 4096 { masks.removeAll() }
        masks[key] = made
        return made
    }
}
