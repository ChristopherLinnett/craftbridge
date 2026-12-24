// The reader of JSON text behind `JSONValue`, which loses nothing the text says.

import Foundation

/// Reads the one value a JSON text holds, as the engine reads text: an object keeps every key ``JSONKey`` tells
/// apart, a key written twice keeps its last value, and a string keeps every scalar.
///
/// Foundation has two readers, and each drops something without a word. `JSONDecoder` names a member by a `String`,
/// so of two keys that are one `String` it hands over one. `JSONSerialization` drops a byte order mark that opens a
/// string or a key, which the engine writes for a layer named with one, and the sign of a zero written `-0`, which is
/// how `JSONEncoder` writes it. So the brackets, the words and the numbers are read here, and `JSONDecoder` reads the
/// one part it loses nothing of and that is long to read right: a string with an escape in it.
struct JSONReader {
    /// The text is not JSON, holds a number past every double, or stands deeper in itself than ``deepest``.
    struct Refusal: Error {}

    /// How deep arrays and objects may stand in one another, in text that is read and in a value that is written, so
    /// text that was written can be read. Each level is a call inside the one above, so any depth would run out of stack,
    /// which nothing can catch: this many levels fit on the thread a Swift task runs on, in a debug build too. The engine
    /// reads no text of half the depth, and an answer wraps what it read in a few levels more.
    static let deepest = 256

    private let bytes: [UInt8]
    private let decoder = JSONDecoder()
    private var at = 0
    private var depth = 0

    private init(_ text: String) {
        bytes = Array(text.utf8)
    }

    /// The value `text` holds, with nothing but white space around it.
    static func value(of text: String) throws -> JSONValue {
        var reader = JSONReader(text)
        let value = try reader.value()
        reader.skipSpace()
        guard reader.next == nil else { throw Refusal() }
        return value
    }

    private mutating func value() throws -> JSONValue {
        skipSpace()
        switch next {
        case UInt8(ascii: "{"): return .object(try object())
        case UInt8(ascii: "["): return .array(try array())
        case UInt8(ascii: "\""): return .string(try string())
        case UInt8(ascii: "t"): return try word("true", as: true)
        case UInt8(ascii: "f"): return try word("false", as: false)
        case UInt8(ascii: "n"): return try word("null", as: nil)
        default: return .number(try number())
        }
    }

    private mutating func object() throws -> [JSONKey: JSONValue] {
        var members: [JSONKey: JSONValue] = [:]
        try list(to: UInt8(ascii: "}")) { reader in
            reader.skipSpace()
            guard reader.next == UInt8(ascii: "\"") else { throw Refusal() }
            let key = JSONKey(try reader.string())
            reader.skipSpace()
            guard reader.has(UInt8(ascii: ":")) else { throw Refusal() }
            members[key] = try reader.value()
        }
        return members
    }

    private mutating func array() throws -> [JSONValue] {
        var items: [JSONValue] = []
        try list(to: UInt8(ascii: "]")) { items.append(try $0.value()) }
        return items
    }

    /// Reads what stands between the bracket that is next and `end`, each part by `part`, with a comma between two.
    private mutating func list(to end: UInt8, _ part: (inout Self) throws -> Void) throws {
        guard depth < Self.deepest else { throw Refusal() }
        depth += 1
        at += 1
        skipSpace()
        if !has(end) {
            repeat {
                try part(&self)
                skipSpace()
            } while has(UInt8(ascii: ","))
            guard has(end) else { throw Refusal() }
        }
        depth -= 1
    }

    /// The string whose opening quote is next. The text is a `String`'s own UTF-8, so what stands between two of its
    /// quotes is whole.
    private mutating func string() throws -> String {
        let start = at
        var isEscaped = false
        at += 1
        while let byte = next, byte != UInt8(ascii: "\"") {
            guard byte >= UInt8(ascii: " ") else { throw Refusal() }
            if byte == UInt8(ascii: "\\") {
                isEscaped = true
                at += 1
            }
            at += 1
        }
        guard next != nil else { throw Refusal() }
        at += 1
        return isEscaped
            ? try decoder.decode(String.self, from: Data(bytes[start..<at]))
            : String(decoding: bytes[(start + 1)..<(at - 1)], as: UTF8.self)
    }

    /// The number that is next, as the double nearest it. One past every double is refused, as the engine refuses it.
    private mutating func number() throws -> Double {
        let start = at
        _ = has(UInt8(ascii: "-"))
        if !has(UInt8(ascii: "0")) { try digits() }
        if has(UInt8(ascii: ".")) { try digits() }
        if has(UInt8(ascii: "e")) || has(UInt8(ascii: "E")) {
            _ = has(UInt8(ascii: "+")) || has(UInt8(ascii: "-"))
            try digits()
        }
        guard let number = Double(String(decoding: bytes[start..<at], as: UTF8.self)), number.isFinite else {
            throw Refusal()
        }
        return number
    }

    private mutating func digits() throws {
        let start = at
        while let byte = next, byte >= UInt8(ascii: "0"), byte <= UInt8(ascii: "9") { at += 1 }
        guard at > start else { throw Refusal() }
    }

    private mutating func word(_ word: String, as value: JSONValue) throws -> JSONValue {
        for byte in word.utf8 {
            guard has(byte) else { throw Refusal() }
        }
        return value
    }

    /// The byte read next, or none at the text's end.
    private var next: UInt8? { at < bytes.count ? bytes[at] : nil }

    /// Whether `byte` is next, which is then read.
    private mutating func has(_ byte: UInt8) -> Bool {
        guard next == byte else { return false }
        at += 1
        return true
    }

    private mutating func skipSpace() {
        while let byte = next, byte == 0x20 || byte == 0x0A || byte == 0x0D || byte == 0x09 { at += 1 }
    }
}
