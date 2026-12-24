// The name a JSON object holds a member under, compared as JSON compares one.

/// The key of a member of a JSON object, ``JSONValue/object(_:)``. Two keys are one only when their Unicode scalars
/// are the same, as the engine tells an object's keys apart. A `String` takes two spellings that read alike for
/// one: `é` as one scalar and as an `e` with a combining accent are equal strings, and two keys.
///
/// A string literal is a key, so an object is written and read by name as a dictionary of strings is,
/// `["name": "Card"]` and `members["name"]`. A name held in a `String` is made a key first, `members[JSONKey(name)]`,
/// and ``text`` is the key as a `String`.
public struct JSONKey: Sendable, Hashable {
    /// The key's text, scalar for scalar as the key was made from it.
    public let text: String

    /// The key `text` spells.
    public init(_ text: String) {
        self.text = text
    }

    /// Whether the two keys hold the same Unicode scalars. UTF-8 writes each scalar one way, so the bytes say it. The
    /// hash is the text's own, which strings of the same scalars always share.
    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.text.utf8.elementsEqual(rhs.text.utf8)
    }
}

extension JSONKey: Comparable {
    /// Whether `lhs` comes first in the order of the keys' Unicode scalars, which is their UTF-8 bytes' order and
    /// the order the engine writes an object's keys in.
    public static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.text.utf8.lexicographicallyPrecedes(rhs.text.utf8)
    }
}

extension JSONKey: ExpressibleByStringInterpolation {
    /// A string literal is the key it spells.
    public init(stringLiteral value: String) {
        self.init(value)
    }
}

extension JSONKey: CustomStringConvertible {
    /// The key's text.
    public var description: String { text }
}
