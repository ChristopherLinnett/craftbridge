// Every item reference the conformance corpus writes, made with the form of `ItemReference` that writes it and
// written as the SDK sends it: the list is the one the `effects-corpus-references` generator writes from the
// corpus, packed into the test APK's assets beside it, so a reference the corpus gains joins it with no edit
// here, and a form the SDK cannot make fails naming it.

package io.github.christopherlinnett.craftbridge.effects

import org.json.JSONObject

/** The list's path among the test APK's assets: a generated folder of the corpus folder's own. */
private const val REFERENCES_ASSET = "references/generated/references.json"

/**
 * The SDK's form of the reference the facade model names by [form], naming [argument], or null where
 * [ItemReference] has no form of that word for that argument.
 */
private fun formOf(
    form: String,
    argument: Any,
): ItemReference? =
    when (form) {
        "number" -> (argument as? Int)?.let { ItemReference.Number(it) }
        "place" -> (argument as? Int)?.let { ItemReference.Place(it) }
        "name" -> (argument as? String)?.let { ItemReference.Name(it) }
        "id" -> (argument as? Int)?.let { ItemReference.Id(it) }
        else -> null
    }

/** The checks of the forms an item reference is written in. */
internal val itemReferenceChecks: List<Case> =
    listOf(
        Case("every reference of the corpus is written with its form as the corpus writes it") { context ->
            val text = context.assets.open(REFERENCES_ASSET).use { it.readBytes().decodeToString() }
            val references = JSONObject(text).getJSONArray("references")
            require(references.length() > 0) { "the list holds no reference" }
            val wrong =
                (0 until references.length()).mapNotNull { at ->
                    val reference = references.getJSONObject(at)
                    val form = reference.getString("form")
                    val argument = reference.get("argument")
                    val written = reference.getString("text")
                    val made = formOf(form, argument) ?: return@mapNotNull "ItemReference has no form `$form` of $argument"
                    jsonText(made.jsonValue).takeIf { it != written }?.let { "$made is written $it, where the corpus writes $written" }
                }
            require(wrong.isEmpty()) { wrong.joinToString("; ") }
            say("${references.length()} references written as the corpus writes them")
        },
    )
