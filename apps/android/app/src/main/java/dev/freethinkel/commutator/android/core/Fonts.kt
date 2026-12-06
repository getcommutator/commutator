package dev.freethinkel.commutator.android.core

import android.content.res.AssetManager
import android.graphics.Paint
import android.graphics.Typeface
import uniffi.commutator_core.FaceData
import uniffi.commutator_core.FaceRole
import uniffi.commutator_core.PlatformMeasurer
import uniffi.commutator_core.SystemFaceMetrics
import uniffi.commutator_core.TextSystem

/**
 * The transcript's faces. Prose is the system sans (Roboto, or the device's
 * own): Rust gets only its metrics, and [AndroidMeasurer] measures all sans
 * text with the very typeface [paint] draws it with, as Rust can't shape it
 * the way Minikin does (variable weights, an OEM's font). Code is the bundled
 * mono face, whose exact bytes Rust measures and Skia draws (the same files
 * the iOS app registers with CoreText).
 */
object Fonts {
    val files: List<Pair<FaceRole, String>> = listOf(
        FaceRole.MONO to "IoskeleyMono-Regular.ttf",
        FaceRole.MONO_MEDIUM to "IoskeleyMono-Medium.ttf",
        FaceRole.MONO_SEMIBOLD to "IoskeleyMono-SemiBold.ttf",
        FaceRole.MONO_ITALIC to "IoskeleyMono-Italic.ttf",
    )

    /** The sans roles as the system font: (weight, italic). */
    val system: List<Triple<FaceRole, Int, Boolean>> = listOf(
        Triple(FaceRole.SANS, 400, false),
        Triple(FaceRole.SANS_MEDIUM, 500, false),
        Triple(FaceRole.SANS_SEMIBOLD, 600, false),
        Triple(FaceRole.SANS_BOLD, 700, false),
        Triple(FaceRole.SANS_ITALIC, 400, true),
        Triple(FaceRole.SANS_MEDIUM_ITALIC, 500, true),
        Triple(FaceRole.SANS_SEMIBOLD_ITALIC, 600, true),
        Triple(FaceRole.SANS_BOLD_ITALIC, 700, true),
    )

    private lateinit var faces: List<FaceData>
    private val typefaces = HashMap<FaceRole, Typeface>()

    fun init(assets: AssetManager) {
        if (::faces.isInitialized) return
        val bundled = files.mapNotNull { (role, file) ->
            runCatching {
                val bytes = assets.open(file).use { it.readBytes() }
                typefaces[role] = Typeface.createFromAsset(assets, file)
                FaceData(role, bytes, null)
            }.getOrNull()
        }
        val sans = system.map { (role, weight, italic) ->
            val typeface = Typeface.create(Typeface.DEFAULT, weight, italic)
            typefaces[role] = typeface
            // Line boxes center ascent + descent, so one reference size is enough.
            val m = Paint().apply { this.typeface = typeface; textSize = 100f }.fontMetrics
            FaceData(role, ByteArray(0), SystemFaceMetrics(-m.ascent / 100f, m.descent / 100f, m.leading / 100f))
        }
        faces = bundled + sans
    }

    val faceData: List<FaceData> get() = faces

    fun typeface(face: FaceRole): Typeface = typefaces[face] ?: typefaces[FaceRole.SANS] ?: Typeface.DEFAULT

    /** A paint for `face` at `size` px. Linear metrics: advances match Rust's unhinted ones. */
    fun paint(face: FaceRole, size: Float, ligatures: Boolean): Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = typeface(face)
        textSize = size
        isSubpixelText = true
        isLinearText = true
        if (!ligatures) fontFeatureSettings = "'liga' 0, 'calt' 0"
    }
}

/** Skia (via Minikin) as ground truth for the system sans and for glyphs the bundled faces don't cover. */
class AndroidMeasurer : PlatformMeasurer {
    private data class Key(val face: FaceRole, val centi: Int, val ligatures: Boolean)

    // Called on the Rust layout thread; Paint isn't thread-safe.
    private val paints = ThreadLocal.withInitial { HashMap<Key, Paint>() }

    private fun paint(face: FaceRole, size: Float, ligatures: Boolean): Paint =
        paints.get()!!.getOrPut(Key(face, (size * 100).toInt(), ligatures)) { Fonts.paint(face, size, ligatures) }

    override fun measure(face: FaceRole, size: Float, ligatures: Boolean, text: String): Float =
        paint(face, size, ligatures).measureText(text)

    /** Per-scalar advances of `text` laid out as one run, folded from UTF-16 units. */
    override fun measureRun(face: FaceRole, size: Float, ligatures: Boolean, text: String): List<Float> {
        val n = text.length
        if (n == 0) return emptyList()
        val perUnit = FloatArray(n)
        paint(face, size, ligatures).getTextRunAdvances(text.toCharArray(), 0, n, 0, n, false, perUnit, 0)
        val out = ArrayList<Float>(text.codePointCount(0, n))
        var i = 0
        while (i < n) {
            val w = Character.charCount(text.codePointAt(i))
            var sum = 0f
            for (k in i until minOf(n, i + w)) sum += perUnit[k]
            out.add(sum)
            i += w
        }
        return out
    }
}

/** One process-wide text system shared by every transcript. */
object TextEngine {
    val shared: TextSystem by lazy { TextSystem(Fonts.faceData, AndroidMeasurer()) }
}
