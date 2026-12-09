import UIKit

/// The desktop's project monogram: a rounded tile in the project's tone
/// (opaque, tone @ 0.16 over the background, letter in the tone, mono medium) — `ui/src/shell/project_icon.rs`.
enum ProjectTile {
    static func letter(_ name: String) -> String {
        String(name.trimmingCharacters(in: .whitespaces).first ?? "?").uppercased()
    }

    /// The tile as an image (composer chips), light/dark aware.
    static func image(name: String, colorIndex: Int, side: CGFloat = 14) -> UIImage {
        let tone = Palette.projectDots[colorIndex % Palette.projectDots.count]
        let asset = UIImageAsset()
        let scale = UITraitCollection.current.displayScale > 0 ? UITraitCollection.current.displayScale : 3
        let format = UIGraphicsImageRendererFormat()
        format.scale = scale
        for style in [UIUserInterfaceStyle.light, .dark] {
            let traits = UITraitCollection { $0.userInterfaceStyle = style; $0.displayScale = scale }
            let t = tone.resolvedColor(with: traits)
            let img = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format).image { _ in
                let k = side / 13
                // An opaque base under the tint: a see-through tile took on whatever it sat on
                // (the blue of an active filter pill) and the letter vanished into it.
                let tile = UIBezierPath(roundedRect: CGRect(x: 0, y: 0, width: side, height: side), cornerRadius: 3 * k)
                UIColor.systemBackground.resolvedColor(with: traits).setFill()
                tile.fill()
                t.withAlphaComponent(0.16).setFill()
                tile.fill()
                let font = Fonts.ui(.monoMedium, 9 * k)
                let s = NSAttributedString(string: letter(name), attributes: [.font: font, .foregroundColor: t])
                let size = s.size()
                s.draw(at: CGPoint(x: (side - size.width) / 2, y: side / 2 - (font.ascender - font.capHeight / 2)))
            }.withRenderingMode(.alwaysOriginal)
            asset.register(img, with: traits)
        }
        return asset.image(with: UITraitCollection { $0.userInterfaceStyle = UITraitCollection.current.userInterfaceStyle; $0.displayScale = scale })
    }
}

/// The desktop's repository artwork (`project_icon.rs` ICON_PATHS), read
/// over the attachment route, which serves files under any chat's folder.
/// A project with no chats yet, or on a device out of reach, keeps its
/// monogram until the next try. Main thread only.
enum ProjectArt {
    /// Posted when artwork lands: lists redraw their rows.
    static let loaded = Notification.Name("ProjectArtLoaded")
    // ponytail: no SVG (UIImage can't decode it); add a renderer when a project needs one.
    private static let paths = [
        "public/apple-touch-icon.png", "apple-touch-icon.png", "public/favicon.png",
        "public/icon.png", "public/logo.png", "favicon.png", "app/icon.png", "src/app/icon.png",
        "public/favicon.ico", "favicon.ico", "app/favicon.ico", "static/favicon.ico",
        "src-tauri/icons/icon.png", "assets/icon.png", "src/assets/icon.png",
    ]
    private static var art: [String: UIImage] = [:]
    /// Last try per project that found nothing: retried after five minutes, as the desktop refreshes.
    private static var tried: [String: Date] = [:]
    /// Each checkout's project id → its repository's artwork key.
    private static var keyBySpace: [String: String] = [:]
    private static var tiles: [String: UIImage] = [:]

    static func link(spaceId: String, device: String, root: String) {
        keyBySpace[spaceId] = device + ":" + root
    }

    /// A project's artwork clipped to the monogram tile's rounding, at
    /// `side`; nil until loaded.
    static func tile(spaceId: String, side: CGFloat) -> UIImage? {
        guard let key = keyBySpace[spaceId], let img = art[key] else { return nil }
        let id = "\(key)@\(side)"
        if let hit = tiles[id] { return hit }
        let rect = CGRect(x: 0, y: 0, width: side, height: side)
        let tile = UIGraphicsImageRenderer(size: rect.size).image { _ in
            UIBezierPath(roundedRect: rect, cornerRadius: side * 0.23).addClip()
            img.draw(in: rect)
        }
        tiles[id] = tile
        return tile
    }

    /// The artwork without its transparent margin, squared: icons padded inside their
    /// canvas drew smaller than the monograms beside them.
    private static func trimmed(_ img: UIImage) -> UIImage {
        guard let cg = img.cgImage else { return img }
        let w = cg.width, h = cg.height
        var px = [UInt8](repeating: 0, count: w * h * 4)
        let drawn = px.withUnsafeMutableBytes { buf -> Bool in
            guard let ctx = CGContext(data: buf.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                                      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            ctx.draw(cg, in: CGRect(x: 0, y: 0, width: w, height: h))
            return true
        }
        guard drawn else { return img }
        var minX = w, minY = h, maxX = -1, maxY = -1
        for y in 0..<h {
            for x in 0..<w where px[(y * w + x) * 4 + 3] > 8 {
                minX = min(minX, x); maxX = max(maxX, x); minY = min(minY, y); maxY = max(maxY, y)
            }
        }
        guard maxX >= minX else { return img }
        // Square around the opaque part's centre, kept inside the canvas.
        let side = min(max(maxX - minX, maxY - minY) + 1, min(w, h))
        let x = min(max(0, (minX + maxX + 1 - side) / 2), w - side)
        let y = min(max(0, (minY + maxY + 1 - side) / 2), h - side)
        guard side < min(w, h) || x > 0 || y > 0, let crop = cg.cropping(to: CGRect(x: x, y: y, width: side, height: side)) else { return img }
        return UIImage(cgImage: crop, scale: img.scale, orientation: img.imageOrientation)
    }

    /// The artwork if loaded; otherwise starts loading it and calls `loaded` when it lands.
    static func image(client: CoreClient?, device: String, root: String, loaded: @escaping () -> Void) -> UIImage? {
        let key = device + ":" + root
        if let hit = art[key] { return hit }
        guard let client, !root.isEmpty, Date().timeIntervalSince(tried[key] ?? .distantPast) > 300 else { return nil }
        tried[key] = Date()
        Task { @MainActor in
            for p in paths {
                guard let data = try? await client.readAttachment(deviceId: device, path: (root as NSString).appendingPathComponent(p)) else { continue }
                // As the desktop: the first file found decides, even a corrupt one.
                guard let img = UIImage(data: data) else { return }
                art[key] = trimmed(img)
                tried[key] = nil
                NotificationCenter.default.post(name: Self.loaded, object: nil)
                return loaded()
            }
        }
        return nil
    }
}

/// No project's glyph: the desktop's dashed bubble (lucide
/// `message-square-dashed`, as t3code draws its scratch project), template.
enum NoProjectIcon {
    static let image: UIImage? = UIImage(named: "no-project")

    /// Rasterized at `side` points (buttons and menus size images intrinsically).
    static func sized(_ side: CGFloat = 13) -> UIImage? {
        guard let image else { return nil }
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { _ in
            image.draw(in: CGRect(x: 0, y: 0, width: side, height: side))
        }.withRenderingMode(.alwaysTemplate)
    }
}

/// The desktop's `git-branch.svg` (template).
enum BranchIcon {
    static let image: UIImage? = UIImage(named: "tool-git-branch")

    /// Rasterized at `side` points (buttons size images intrinsically).
    static func sized(_ side: CGFloat = 13) -> UIImage? {
        guard let image else { return nil }
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { _ in
            image.draw(in: CGRect(x: 0, y: 0, width: side, height: side))
        }.withRenderingMode(.alwaysTemplate)
    }
}
