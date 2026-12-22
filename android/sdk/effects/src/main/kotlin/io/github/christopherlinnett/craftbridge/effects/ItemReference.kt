// How a command names a project item, a layer, an effect or a property.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.JSONRepresentable
import io.github.christopherlinnett.craftbridge.core.JSONValue

/**
 * A reference to an item, as the engine's reference keys take one: by its id, its place, its name, or its id
 * alone. How each kind of item reads each form, and what it falls back to when no item answers, is the facade
 * model's `referenceForms`.
 */
public sealed class ItemReference : JSONRepresentable {
    /** The reference as the engine takes it. */
    public abstract override val jsonValue: JSONValue

    /**
     * An id, written as a number: a composition's or a layer's id, or the uid of a tracker, an effect or a mask.
     * Where no item has that id, a layer, a tracker, an effect and a mask read the number as a place.
     */
    public data class Number(
        public val number: Int,
    ) : ItemReference() {
        override val jsonValue: JSONValue
            get() = JSONValue.Number(number.toDouble())
    }

    /**
     * A name, written as its text. Where no item has that name, a composition and a layer read a name of digits
     * alone as the number it spells; a name spelt as a place or an id is read as that form by the kinds of item
     * that read the form.
     */
    public data class Name(
        public val name: String,
    ) : ItemReference() {
        override val jsonValue: JSONValue
            get() = JSONValue.Text(name)
    }

    /**
     * A place, counted from 1, written `"#"` and the place: a layer's from the top of its composition, a
     * tracker's in the order its layer holds them. A composition, an effect and a mask read the text as a name.
     */
    public data class Place(
        public val place: Int,
    ) : ItemReference() {
        override val jsonValue: JSONValue
            get() = JSONValue.Text("#$place")
    }

    /**
     * An id alone, written `"@"` and the id: a layer, an effect and a mask read it as that id and no other, so a
     * stale id is refused rather than taken for the item now at its place. A composition and a tracker read the
     * text as a name.
     */
    public data class Id(
        public val id: Int,
    ) : ItemReference() {
        override val jsonValue: JSONValue
            get() = JSONValue.Text("@$id")
    }
}
