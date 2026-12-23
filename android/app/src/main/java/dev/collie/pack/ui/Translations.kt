package dev.collie.pack.ui

import android.content.Context
import java.util.Locale
import org.json.JSONObject

/**
 * The app's text in the phone's language, from the same `desktop/ui/i18n` files as the desktop page.
 * The English text is the key, so anything without a translation stays in English. Run
 * `desktop/test/translations.mjs` after changing any text.
 */
object Translations {
    @Volatile private var language: String? = null
    @Volatile internal var strings: Map<String, String> = emptyMap()

    /** Loads the language [context] is set to. Does nothing if it is already loaded. */
    fun load(context: Context) {
        val locales = context.resources.configuration.locales
        val available = context.assets.list("i18n").orEmpty().map { it.removeSuffix(".json") }.toSet()
        val wanted = pick((0 until locales.size()).map { locales[it] }, available)
        if (wanted == language) return
        strings = if (wanted == "en") emptyMap() else read(context, wanted)
        language = wanted
    }

    private fun read(context: Context, name: String): Map<String, String> {
        val json = JSONObject(context.assets.open("i18n/$name.json").bufferedReader().use { it.readText() })
        return json.keys().asSequence().associateWith { json.getString(it) }.filterValues { it.isNotEmpty() }
    }

    /** The first of the user's languages Pack has, or English. */
    internal fun pick(wanted: List<Locale>, available: Set<String>): String {
        for (locale in wanted) {
            val code = when (val old = locale.language) { "iw" -> "he"; "in" -> "id"; "no", "nn" -> "nb"; else -> old }
            if (code == "en") return "en"
            val names = if (code != "zh") listOf("$code-${locale.country}", code)
            else if (locale.script == "Hant" || (locale.script.isEmpty() && locale.country in setOf("TW", "HK", "MO"))) emptyList()
            else listOf("zh-Hans")
            names.firstOrNull { it in available }?.let { return it }
        }
        return "en"
    }
}

/** [english] in the phone's language, with each `{name}` replaced by its value. */
fun tr(english: String, vararg values: Pair<String, Any?>): String {
    val text = Translations.strings[english] ?: english
    if (values.isEmpty()) return text
    val byName = values.toMap()
    return Regex("""\{(\w+)\}""").replace(text) { if (it.groupValues[1] in byName) byName[it.groupValues[1]].toString() else it.value }
}
